// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encryption, the account half (docs/phase11.md §3): each account's keys, the
//! devices that hold them, and approving a new device with a six-digit code.
//!
//! The server never holds a key that opens anything. It stores what devices give it and checks
//! every signature it can: each device certificate against the account's signing key, each new
//! key version against the one before it, and each approval's commitment. A device that asks for
//! keys is always a signed-in grant of the same account.
//!
//! - `GET  /api/v1/account/keys?since=N`: the account's current keys, this device's wrap, the
//!   devices that hold them, and the signed key changes after version N.
//! - `POST /api/v1/account/keys`: `setup` (version 1), `rotate` (signed by the previous
//!   version) or `reset` (starting over, unsigned).
//! - `POST /api/v1/account/keys/recovery`: a new recovery key for the current version.
//! - `POST /api/v1/account/keys/earlier`: the earlier versions' keys, sealed by the current
//!   root key, from a device that holds them (an account rotated before they came with rotations).
//! - `POST /api/v1/account/devices/keys`: this device, recovered with the recovery key.
//! - `POST /api/v1/account/devices/{id}/sign-out`: signs out another of this person's devices,
//!   from an app (after new keys that leave it out, when it was lost).
//! - `POST /api/v1/account/approvals`, `GET …/approvals`, `GET …/approvals/{id}`, and
//!   `POST …/approvals/{id}/{answer,reveal,approve,deny}`: the approval exchange (§3.3).
//!   `GET …/approvals?all=true` lists every open request of the account (from 0.8.0, each
//!   approving device keeps them in a list), `GET …/approvals/mine` is the asking device's own,
//!   and `POST …/approvals/{id}/release` hands back a request this or another device took up.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_e2ee::identity::{DeviceCertificate, EncryptionPublic, KeyChange, SigningPublic};
use drusite_e2ee::sas;
use drusite_e2ee::wrap::ENCAPPED_LEN;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::tokens::{self, GrantId};
use crate::auth::{AuthError, Authenticated};

/// The most an approving device's statement can be: it has one public encryption key in it.
const MAX_STATEMENT: usize = 4096;
/// How long a device has to be approved after it asks.
const APPROVAL_TTL: Duration = Duration::minutes(30);
/// A wrapped 32-byte key: format, suite, encapsulated key, key and tag.
const WRAPPED_KEY_LEN: usize = 2 + ENCAPPED_LEN + 32 + 16;
/// The most devices one key version can list.
const MAX_DEVICES: usize = 200;
/// The most bytes of sealed earlier keys: 100 bytes a version, so a few hundred rotations.
const MAX_EARLIER_LEN: usize = 64 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/account/keys", get(get_keys).post(post_keys))
        .route("/api/v1/account/keys/recovery", post(new_recovery))
        .route("/api/v1/account/keys/earlier", post(earlier_keys))
        .route("/api/v1/account/devices/keys", post(recovered_device))
        .route(
            "/api/v1/account/devices/{id}/sign-out",
            post(sign_out_device),
        )
        .route(
            "/api/v1/account/approvals",
            get(list_approvals).post(ask_approval),
        )
        .route("/api/v1/account/approvals/mine", get(my_approval))
        .route("/api/v1/account/approvals/{id}", get(get_approval))
        .route(
            "/api/v1/account/approvals/{id}/release",
            post(release_approval),
        )
        .route(
            "/api/v1/account/approvals/{id}/answer",
            post(answer_approval),
        )
        .route(
            "/api/v1/account/approvals/{id}/reveal",
            post(reveal_approval),
        )
        .route("/api/v1/account/approvals/{id}/approve", post(approve))
        .route("/api/v1/account/approvals/{id}/deny", post(deny))
}

/// Bytes in JSON: base64url without padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct B64(pub Vec<u8>);

impl Serialize for B64 {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&URL_SAFE_NO_PAD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for B64 {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(s.trim_end_matches('='))
            .map(B64)
            .map_err(serde::de::Error::custom)
    }
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn signing(bytes: &[u8]) -> Result<SigningPublic, AuthError> {
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| AuthError::bad("bad_key", "a signing key is 32 bytes"))?;
    Ok(SigningPublic(arr))
}

/// Sealed earlier keys: this crate's format, and not more than [`MAX_EARLIER_LEN`]. What's in them
/// only a holder of the root key can tell.
fn check_earlier(bytes: &[u8]) -> Result<(), AuthError> {
    if bytes.len() >= 2 + 24 + 16 && bytes.len() <= MAX_EARLIER_LEN && bytes[..2] == [1, 1] {
        Ok(())
    } else {
        Err(AuthError::bad(
            "bad_earlier",
            "those aren't sealed earlier keys",
        ))
    }
}

fn check_wrapped(bytes: &[u8]) -> Result<(), AuthError> {
    if bytes.len() == WRAPPED_KEY_LEN && bytes[..2] == [1, 1] {
        Ok(())
    } else {
        Err(AuthError::bad("bad_wrap", "that isn't a wrapped key"))
    }
}

// ---- Reading ---------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct KeysRow {
    version: i32,
    signing_public: Vec<u8>,
    encryption_public: Vec<u8>,
    sealed_private: Vec<u8>,
    recovery_public: Vec<u8>,
    root_wrapped_recovery: Vec<u8>,
    recovery_made_at: OffsetDateTime,
    reset: bool,
    sealed_earlier: Option<Vec<u8>>,
}

async fn current(
    conn: &mut PgConnection,
    user: Uuid,
    lock: bool,
) -> Result<Option<KeysRow>, AuthError> {
    macro_rules! select {
        () => {
            "SELECT version, signing_public, encryption_public, sealed_private, recovery_public,
                    root_wrapped_recovery, recovery_made_at, reset, sealed_earlier
             FROM e2ee_account_keys WHERE user_id = $1 ORDER BY version DESC LIMIT 1"
        };
    }
    type Row = (
        i32,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        Vec<u8>,
        OffsetDateTime,
        bool,
        Option<Vec<u8>>,
    );
    let query = if lock {
        sqlx::query_as::<_, Row>(concat!(select!(), " FOR UPDATE"))
    } else {
        sqlx::query_as::<_, Row>(select!())
    };
    let row: Option<Row> = query.bind(user).fetch_optional(&mut *conn).await?;
    Ok(row.map(|r| KeysRow {
        version: r.0,
        signing_public: r.1,
        encryption_public: r.2,
        sealed_private: r.3,
        recovery_public: r.4,
        root_wrapped_recovery: r.5,
        recovery_made_at: r.6,
        reset: r.7,
        sealed_earlier: r.8,
    }))
}

/// Whether `grant` holds the keys at `version`.
async fn holds(conn: &mut PgConnection, grant: Uuid, version: i32) -> Result<bool, AuthError> {
    Ok(sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM e2ee_device_keys WHERE grant_id = $1 AND version = $2)",
    )
    .bind(grant)
    .bind(version)
    .fetch_one(&mut *conn)
    .await?)
}

#[derive(Debug, Deserialize)]
struct Since {
    since: Option<i32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KeysView {
    version: i32,
    signing_public: B64,
    encryption_public: B64,
    sealed_private: B64,
    recovery_public: B64,
    root_wrapped_recovery: B64,
    recovery_made_at: String,
    reset: bool,
    /// The earlier versions' private keys, sealed by this version's root key, once a device that
    /// holds them gave them.
    sealed_earlier: Option<B64>,
    /// The key changes after `since`, oldest first; `null` for a version that was a reset.
    key_changes: Vec<KeyChangeView>,
    /// This device's wrap of the current version's root key, if it holds it.
    device: Option<DeviceWrap>,
    devices: Vec<DeviceView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyChangeView {
    version: i32,
    key_change: Option<B64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceWrap {
    certificate: B64,
    root_wrapped: B64,
    /// What the device that approved this one said of the account, for this one to check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    statement: Option<B64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Approval {
    certificate: B64,
    /// The account's root key, wrapped to the device.
    root_wrapped: B64,
    /// What this device tells the new one about the account, signed (apps from 0.14.1).
    #[serde(default)]
    statement: Option<B64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceView {
    device: Uuid,
    name: String,
    how: String,
    approved_by: Option<Uuid>,
    created_at: String,
    certificate: B64,
    this_device: bool,
}

/// A device holding the keys: its grant, name, how it got them, by whom, when, certificate and wrap.
type DeviceRow = (
    Uuid,
    String,
    String,
    Option<Uuid>,
    OffsetDateTime,
    Vec<u8>,
    Vec<u8>,
);

async fn get_keys(
    State(state): State<AppState>,
    auth: Authenticated,
    Query(q): Query<Since>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let me = auth.grant.0;
    let Some(row) = current(&mut tx, user, false).await? else {
        return Ok(Json(
            serde_json::json!({ "keys": null, "user": user, "thisDevice": me }),
        ));
    };
    let key_changes = match q.since {
        Some(since) => {
            let rows: Vec<(i32, Option<Vec<u8>>)> = sqlx::query_as(
                "SELECT version, key_change FROM e2ee_account_keys
                 WHERE user_id = $1 AND version > $2 ORDER BY version",
            )
            .bind(user)
            .bind(since)
            .fetch_all(&mut *tx)
            .await?;
            rows.into_iter()
                .map(|(version, kc)| KeyChangeView {
                    version,
                    key_change: kc.map(B64),
                })
                .collect()
        }
        None => Vec::new(),
    };
    let devices: Vec<DeviceRow> = sqlx::query_as(
        "SELECT d.grant_id, coalesce(g.device_name, ''), d.how, d.approved_by, d.created_at,
                    d.certificate, d.root_wrapped
             FROM e2ee_device_keys d JOIN oauth_grants g ON g.id = d.grant_id
             WHERE d.user_id = $1 AND d.version = $2 AND g.revoked_at IS NULL
             ORDER BY d.created_at",
    )
    .bind(user)
    .bind(row.version)
    .fetch_all(&mut *tx)
    .await?;
    // Of the version it was approved at: the keys can be replaced before the device takes them.
    let statement: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT statement FROM e2ee_device_keys
         WHERE grant_id = $1 AND user_id = $2 AND statement IS NOT NULL
         ORDER BY version DESC LIMIT 1",
    )
    .bind(me)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let device = devices.iter().find(|d| d.0 == me).map(|d| DeviceWrap {
        certificate: B64(d.5.clone()),
        root_wrapped: B64(d.6.clone()),
        statement: statement.map(B64),
    });
    let view = KeysView {
        version: row.version,
        signing_public: B64(row.signing_public),
        encryption_public: B64(row.encryption_public),
        sealed_private: B64(row.sealed_private),
        recovery_public: B64(row.recovery_public),
        root_wrapped_recovery: B64(row.root_wrapped_recovery),
        recovery_made_at: rfc3339(row.recovery_made_at),
        reset: row.reset,
        sealed_earlier: row.sealed_earlier.map(B64),
        key_changes,
        device,
        devices: devices
            .into_iter()
            .map(|(device, name, how, approved_by, at, cert, _)| DeviceView {
                device,
                name,
                how,
                approved_by,
                created_at: rfc3339(at),
                certificate: B64(cert),
                this_device: device == me,
            })
            .collect(),
    };
    Ok(Json(
        serde_json::json!({ "keys": view, "user": user, "thisDevice": me }),
    ))
}

// ---- Setting up, rotating, resetting ---------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostKeys {
    kind: Kind,
    version: i32,
    signing_public: B64,
    encryption_public: B64,
    sealed_private: B64,
    recovery_public: B64,
    root_wrapped_recovery: B64,
    key_change: Option<B64>,
    /// With a rotation: the earlier versions' keys, sealed by the new root key.
    #[serde(default)]
    sealed_earlier: Option<B64>,
    devices: Vec<NewDevice>,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Setup,
    Rotate,
    Reset,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewDevice {
    device: Uuid,
    certificate: B64,
    root_wrapped: B64,
}

/// The live sign-in grants of `user` among `grants`.
async fn live_grants(
    state: &AppState,
    user: Uuid,
    grants: &[Uuid],
) -> Result<Vec<Uuid>, AuthError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM oauth_grants
         WHERE id = ANY($1) AND user_id = $2 AND revoked_at IS NULL AND resource IS NULL
           AND idle_expires_at > now() AND absolute_expires_at > now()",
    )
    .bind(grants)
    .bind(user)
    .fetch_all(state.db().pool())
    .await?)
}

/// Checks a device's certificate: signed by `account` at `version`, for this person and grant.
fn check_certificate(
    bytes: &[u8],
    account: &SigningPublic,
    user: Uuid,
    version: i32,
    device: Uuid,
) -> Result<DeviceCertificate, AuthError> {
    let Ok(cert) = DeviceCertificate::verify(bytes, account) else {
        return Err(AuthError::bad(
            "bad_certificate",
            "a device certificate doesn't verify against your keys now: if they were just replaced, \
             the approving device catches up and tries again",
        ));
    };
    if cert.user != *user.as_bytes()
        || cert.device != *device.as_bytes()
        || i64::from(cert.account_version) != i64::from(version)
    {
        return Err(AuthError::bad(
            "bad_certificate",
            "a device certificate is for another account, device or key version",
        ));
    }
    Ok(cert)
}

async fn post_keys(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<PostKeys>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let account = signing(&body.signing_public.0)?;
    EncryptionPublic::from_bytes(&body.encryption_public.0)
        .map_err(|_| AuthError::bad("bad_key", "that isn't an encryption key"))?;
    EncryptionPublic::from_bytes(&body.recovery_public.0)
        .map_err(|_| AuthError::bad("bad_key", "that isn't a recovery key"))?;
    check_wrapped(&body.root_wrapped_recovery.0)?;
    if let Some(e) = &body.sealed_earlier {
        // Earlier keys follow a signed rotation only: first keys have none, and keys made from
        // scratch must not vouch for the ones they replace.
        if body.kind != Kind::Rotate {
            return Err(AuthError::bad(
                "bad_earlier",
                "only a rotation carries earlier keys",
            ));
        }
        check_earlier(&e.0)?;
    }
    if body.devices.is_empty() || body.devices.len() > MAX_DEVICES {
        return Err(AuthError::bad(
            "bad_devices",
            "list the devices that get the keys",
        ));
    }
    if !body.devices.iter().any(|d| d.device == me) {
        return Err(AuthError::bad(
            "bad_devices",
            "the device making new keys must be one of the devices that holds them",
        ));
    }
    let grants: Vec<Uuid> = body.devices.iter().map(|d| d.device).collect();
    let live = live_grants(&state, user, &grants).await?;
    for d in &body.devices {
        if !live.contains(&d.device) {
            return Err(AuthError::bad(
                "bad_devices",
                "a device isn't one of yours, or is signed out",
            ));
        }
        let cert = check_certificate(&d.certificate.0, &account, user, body.version, d.device)?;
        // Agent certificates are for agent tokens only.
        if cert.agent {
            return Err(AuthError::bad(
                "bad_devices",
                "a device's certificate can't be an agent's",
            ));
        }
        check_wrapped(&d.root_wrapped.0)?;
    }

    let mut tx = state.db().as_user(auth.user).await?;
    let now = current(&mut tx, user, true).await?;
    let (how, reset) = match (body.kind, &now) {
        (Kind::Setup, None) if body.version == 1 => ("setup", false),
        (Kind::Setup, Some(_)) => {
            return Err(AuthError::bad(
                "keys_exist",
                "this account already has encryption keys",
            ));
        }
        (Kind::Rotate, Some(cur)) if body.version == cur.version + 1 => {
            if !holds(&mut tx, me, cur.version).await? {
                return Err(AuthError::Forbidden(
                    "no_keys",
                    "only a device that holds the account's keys can replace them",
                ));
            }
            let change = body.key_change.as_ref().ok_or_else(|| {
                AuthError::bad("bad_key_change", "new keys need the old key's signature")
            })?;
            let previous = signing(&cur.signing_public)?;
            let from = u32::try_from(cur.version).map_err(internal)?;
            let verified = KeyChange::verify(&change.0, &previous, user.as_bytes(), from)
                .map_err(|_| AuthError::bad("bad_key_change", "the key change doesn't verify"))?;
            if verified.new.signing != account
                || verified.new.encryption.as_bytes() != body.encryption_public.0
            {
                return Err(AuthError::bad(
                    "bad_key_change",
                    "the key change is for other keys",
                ));
            }
            ("rotation", false)
        }
        (Kind::Reset, Some(cur)) if body.version == cur.version + 1 => ("setup", true),
        _ => {
            return Err(AuthError::bad(
                "bad_version",
                "that isn't the next key version",
            ));
        }
    };
    sqlx::query(
        "INSERT INTO e2ee_account_keys (user_id, version, signing_public, encryption_public,
             sealed_private, recovery_public, root_wrapped_recovery, key_change, reset,
             sealed_earlier)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(user)
    .bind(body.version)
    .bind(&body.signing_public.0)
    .bind(&body.encryption_public.0)
    .bind(&body.sealed_private.0)
    .bind(&body.recovery_public.0)
    .bind(&body.root_wrapped_recovery.0)
    .bind(
        body.key_change
            .as_ref()
            .map(|k| k.0.clone())
            .filter(|_| body.kind == Kind::Rotate),
    )
    .bind(reset)
    .bind(body.sealed_earlier.as_ref().map(|e| e.0.clone()))
    .execute(&mut *tx)
    .await?;
    for d in &body.devices {
        let device_how = if d.device == me { how } else { "rotation" };
        sqlx::query(
            "INSERT INTO e2ee_device_keys (grant_id, user_id, version, certificate, root_wrapped, how, approved_by)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(d.device)
        .bind(user)
        .bind(body.version)
        .bind(&d.certificate.0)
        .bind(&d.root_wrapped.0)
        .bind(device_how)
        .bind((d.device != me).then_some(me))
        .execute(&mut *tx)
        .await?;
    }
    // Requests to approve a device are for the old keys; they start again.
    sqlx::query("DELETE FROM e2ee_device_approvals WHERE user_id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    // Their encrypted workspaces: new keys (or first keys) mean their wraps are to make again.
    // After a rotation or reset, a device of theirs that was lost could read those workspaces'
    // keys, so they're replaced too (§3.5).
    let workspaces = async {
        let mut sys = state.db().as_system().await?;
        let list = crate::sync::keywork::encrypted_workspaces(&mut sys, user).await?;
        if body.kind != Kind::Setup {
            for ws in &list {
                crate::sync::keywork::rotation_due(&mut sys, *ws).await?;
            }
        }
        sys.commit().await?;
        Ok::<_, crate::sync::store::DocError>(list)
    }
    .await
    .map_err(internal)?;
    for ws in workspaces {
        crate::sync::keywork::nudge(&state, ws).await;
    }
    Ok(Json(serde_json::json!({ "version": body.version })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewRecovery {
    version: i32,
    recovery_public: B64,
    root_wrapped_recovery: B64,
}

async fn new_recovery(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<NewRecovery>,
) -> Result<Json<serde_json::Value>, AuthError> {
    EncryptionPublic::from_bytes(&body.recovery_public.0)
        .map_err(|_| AuthError::bad("bad_key", "that isn't a recovery key"))?;
    check_wrapped(&body.root_wrapped_recovery.0)?;
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let cur = current(&mut tx, user, true)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "set up encryption first"))?;
    if cur.version != body.version {
        return Err(AuthError::bad(
            "bad_version",
            "your keys changed; try again",
        ));
    }
    if !holds(&mut tx, auth.grant.0, cur.version).await? {
        return Err(AuthError::Forbidden(
            "no_keys",
            "only a device that holds your keys can do this",
        ));
    }
    sqlx::query(
        "UPDATE e2ee_account_keys SET recovery_public = $3, root_wrapped_recovery = $4, recovery_made_at = now()
         WHERE user_id = $1 AND version = $2",
    )
    .bind(user)
    .bind(cur.version)
    .bind(&body.recovery_public.0)
    .bind(&body.root_wrapped_recovery.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EarlierKeys {
    version: i32,
    sealed_earlier: B64,
}

/// The earlier versions' keys, sealed by the current root key, from a device that holds them: for
/// an account whose keys were rotated before rotations carried them (0.7.2). A device gives them
/// only when it holds more versions than what's here, so this replaces what was.
async fn earlier_keys(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<EarlierKeys>,
) -> Result<Json<serde_json::Value>, AuthError> {
    check_earlier(&body.sealed_earlier.0)?;
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let cur = current(&mut tx, user, true)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "set up encryption first"))?;
    if cur.version != body.version {
        return Err(AuthError::bad(
            "bad_version",
            "your keys changed; try again",
        ));
    }
    if cur.reset {
        return Err(AuthError::bad(
            "bad_earlier",
            "keys made from scratch don't vouch for the ones they replaced",
        ));
    }
    if !holds(&mut tx, auth.grant.0, cur.version).await? {
        return Err(AuthError::Forbidden(
            "no_keys",
            "only a device that holds your keys can do this",
        ));
    }
    sqlx::query(
        "UPDATE e2ee_account_keys SET sealed_earlier = $3 WHERE user_id = $1 AND version = $2",
    )
    .bind(user)
    .bind(cur.version)
    .bind(&body.sealed_earlier.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // This person's other devices start their connections over, and so look at their keys again:
    // one approved after a rotation takes the earlier keys now, not at its next restart.
    crate::members::notify_member(&state, auth.user).await;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

/// A device that unlocked the keys with the recovery key, and certified itself with the account
/// key it opened (only someone with the root key can make that signature).
async fn recovered_device(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<NewDevice>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let user = *auth.user.as_uuid();
    if body.device != auth.grant.0 {
        return Err(AuthError::Forbidden(
            "not_this_device",
            "a device can only add itself",
        ));
    }
    check_wrapped(&body.root_wrapped.0)?;
    let mut tx = state.db().as_user(auth.user).await?;
    let cur = current(&mut tx, user, true)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "this account has no encryption keys"))?;
    check_certificate(
        &body.certificate.0,
        &signing(&cur.signing_public)?,
        user,
        cur.version,
        body.device,
    )?;
    sqlx::query(
        "INSERT INTO e2ee_device_keys (grant_id, user_id, version, certificate, root_wrapped, how)
         VALUES ($1, $2, $3, $4, $5, 'recovery')
         ON CONFLICT (grant_id, version) DO UPDATE
         SET certificate = excluded.certificate, root_wrapped = excluded.root_wrapped",
    )
    .bind(body.device)
    .bind(user)
    .bind(cur.version)
    .bind(&body.certificate.0)
    .bind(&body.root_wrapped.0)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "version": cur.version })))
}

/// Signs out another of this person's devices, from a device that holds the keys.
async fn sign_out_device(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let user = *auth.user.as_uuid();
    if id == auth.grant.0 {
        return Err(AuthError::bad(
            "this_device",
            "sign out of this device from Account & sync",
        ));
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let holds_keys = match current(&mut tx, user, false).await? {
        Some(cur) => holds(&mut tx, auth.grant.0, cur.version).await?,
        None => false,
    };
    tx.commit().await?;
    if !holds_keys {
        return Err(AuthError::Forbidden(
            "no_keys",
            "only a device that holds your keys can do this",
        ));
    }
    if live_grants(&state, user, &[id]).await?.is_empty() {
        return Err(AuthError::NotFound);
    }
    tokens::revoke_grant(
        &state,
        GrantId(id),
        "removed from Security on another device",
    )
    .await?;
    Ok(Json(serde_json::json!({ "status": "signed_out" })))
}

// ---- Approving a new device ------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalView {
    id: Uuid,
    state: String,
    device: Uuid,
    device_name: String,
    created_at: String,
    expires_at: String,
    signing_public: B64,
    encryption_public: B64,
    commitment: B64,
    approver_nonce: Option<B64>,
    new_nonce: Option<B64>,
    /// The approving device's certificate, once one has answered.
    approver_certificate: Option<B64>,
    /// Whether this request is this device's own.
    mine: bool,
    /// The account's key version now: the one an approving device must sign with.
    account_version: Option<i32>,
    /// What the asking device runs on ("macos", "ios", "web", …), or "" from apps before 0.8.0.
    platform: String,
    /// The device checking it, once one has taken it up, and its name.
    approver: Option<Uuid>,
    approver_name: Option<String>,
    /// Why it ended, when it was turned down: "cancelled" (by the asking device), "rejected",
    /// "restart" (handed back after the new device's code was out: it asks again) or "mismatch".
    reason: Option<String>,
}

/// A request as `approval_select!` reads it (a tuple struct: more columns than sqlx's tuples take).
#[derive(sqlx::FromRow)]
struct ApprovalRow(
    Uuid,
    String,
    Uuid,
    String,
    OffsetDateTime,
    OffsetDateTime,
    Vec<u8>,
    Vec<u8>,
    Vec<u8>,
    Option<Vec<u8>>,
    Option<Vec<u8>>,
    Option<Uuid>,
    Option<Vec<u8>>,
    Option<i32>,
    String,
    Option<String>,
    Option<String>,
);

macro_rules! approval_select {
    () => {
        "SELECT a.id, a.state, a.grant_id, coalesce(g.device_name, ''), a.created_at,
        a.expires_at, a.signing_public, a.encryption_public, a.commitment, a.approver_nonce,
        a.new_nonce, a.approver_grant,
        (SELECT d.certificate FROM e2ee_device_keys d WHERE d.grant_id = a.approver_grant
         ORDER BY d.version DESC LIMIT 1),
        (SELECT max(k.version) FROM e2ee_account_keys k WHERE k.user_id = a.user_id),
        a.platform, (SELECT ag.device_name FROM oauth_grants ag WHERE ag.id = a.approver_grant),
        a.ended_reason
     FROM e2ee_device_approvals a JOIN oauth_grants g ON g.id = a.grant_id"
    };
}

fn approval_view(r: ApprovalRow, me: Uuid) -> ApprovalView {
    ApprovalView {
        id: r.0,
        state: r.1,
        device: r.2,
        device_name: r.3,
        created_at: rfc3339(r.4),
        expires_at: rfc3339(r.5),
        signing_public: B64(r.6),
        encryption_public: B64(r.7),
        commitment: B64(r.8),
        approver_nonce: r.9.map(B64),
        new_nonce: r.10.map(B64),
        approver_certificate: r.12.map(B64),
        mine: r.2 == me,
        account_version: r.13,
        platform: r.14,
        approver: r.11,
        approver_name: r.15,
        reason: r.16,
    }
}

async fn one(conn: &mut PgConnection, id: Uuid, lock: bool) -> Result<ApprovalRow, AuthError> {
    let query = if lock {
        sqlx::query_as::<_, ApprovalRow>(concat!(
            approval_select!(),
            " WHERE a.id = $1 AND a.expires_at > now() FOR UPDATE OF a"
        ))
    } else {
        sqlx::query_as::<_, ApprovalRow>(concat!(
            approval_select!(),
            " WHERE a.id = $1 AND a.expires_at > now()"
        ))
    };
    query
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(AuthError::NotFound)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskApproval {
    signing_public: B64,
    encryption_public: B64,
    commitment: B64,
    /// What the asking device runs on, for the approving device to show (apps from 0.8.0).
    #[serde(default)]
    platform: String,
}

/// The platforms a request can name; anything else is shown as nothing.
const PLATFORMS: &[&str] = &[
    "macos", "windows", "linux", "ios", "ipados", "android", "web",
];

async fn ask_approval(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<AskApproval>,
) -> Result<Json<ApprovalView>, AuthError> {
    signing(&body.signing_public.0)?;
    EncryptionPublic::from_bytes(&body.encryption_public.0)
        .map_err(|_| AuthError::bad("bad_key", "that isn't an encryption key"))?;
    if body.commitment.0.len() != 32 {
        return Err(AuthError::bad("bad_commitment", "a commitment is 32 bytes"));
    }
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    // A device listed as holding the keys may ask too: approved, it takes them only if it can check
    // whose they are, and asks again otherwise.
    current(&mut tx, user, false)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "this account has no encryption keys yet"))?;
    sqlx::query("DELETE FROM e2ee_device_approvals WHERE grant_id = $1")
        .bind(me)
        .execute(&mut *tx)
        .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO e2ee_device_approvals (id, user_id, grant_id, signing_public, encryption_public,
             commitment, expires_at, platform)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(user)
    .bind(me)
    .bind(&body.signing_public.0)
    .bind(&body.encryption_public.0)
    .bind(&body.commitment.0)
    .bind(OffsetDateTime::now_utc() + APPROVAL_TTL)
    .bind(if PLATFORMS.contains(&body.platform.as_str()) {
        body.platform.as_str()
    } else {
        ""
    })
    .execute(&mut *tx)
    .await?;
    let row = one(&mut tx, id, false).await?;
    tx.commit().await?;
    Ok(Json(approval_view(row, me)))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    /// Every open request of the account, including those another device is checking (0.8.0),
    /// rather than only those waiting for this one.
    #[serde(default)]
    all: bool,
}

/// Requests waiting for this device's answer: only a device that holds the keys sees any.
async fn list_approvals(
    State(state): State<AppState>,
    auth: Authenticated,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<ApprovalView>>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let Some(cur) = current(&mut tx, user, false).await? else {
        return Ok(Json(Vec::new()));
    };
    if !holds(&mut tx, me, cur.version).await? {
        return Ok(Json(Vec::new()));
    }
    let rows: Vec<ApprovalRow> = sqlx::query_as(concat!(
        approval_select!(),
        " WHERE a.user_id = $1 AND a.expires_at > now()
           AND a.state IN ('waiting', 'answered', 'revealed') AND a.grant_id <> $2
           AND (a.approver_grant IS NULL OR a.approver_grant = $2 OR $3)
           AND g.revoked_at IS NULL
         ORDER BY a.created_at"
    ))
    .bind(user)
    .bind(me)
    .bind(q.all)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut views = Vec::with_capacity(rows.len());
    for r in rows {
        views.push(approval_view(r, me));
    }
    Ok(Json(views))
}

async fn get_approval(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<ApprovalView>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let row = one(&mut tx, id, false).await?;
    // Another device's request that a third is checking: only a device with the keys sees how
    // it's going (to show "being checked on …" in its list).
    let others = row.2 != me && row.11.is_some_and(|a| a != me);
    let seen = !others || holds_current(&mut tx, user, me).await?;
    tx.commit().await?;
    if !seen {
        return Err(AuthError::NotFound);
    }
    Ok(Json(approval_view(row, me)))
}

/// Whether `grant` holds the account's keys at their current version.
async fn holds_current(
    conn: &mut PgConnection,
    user: Uuid,
    grant: Uuid,
) -> Result<bool, AuthError> {
    match current(conn, user, false).await? {
        Some(cur) => holds(conn, grant, cur.version).await,
        None => Ok(false),
    }
}

/// The asking device's own request, the latest it made, even once it ended or ran out (as
/// `"expired"`), so an app that restarts while waiting picks it up again and shows how it ended.
async fn my_approval(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<ApprovalView>, AuthError> {
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let row: Option<(ApprovalRow, bool)> = sqlx::query_as::<_, ApprovalRow>(concat!(
        approval_select!(),
        " WHERE a.grant_id = $1 ORDER BY a.created_at DESC LIMIT 1"
    ))
    .bind(me)
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| {
        let expired = r.5 <= OffsetDateTime::now_utc();
        (r, expired)
    });
    tx.commit().await?;
    let (row, expired) = row.ok_or(AuthError::NotFound)?;
    let mut view = approval_view(row, me);
    if expired && matches!(view.state.as_str(), "waiting" | "answered" | "revealed") {
        view.state = "expired".to_owned();
    }
    Ok(Json(view))
}

/// Hands back a request a device took up and didn't finish: another device checks it instead,
/// or the same one starts over (it lost its half after a restart). Any device with the keys may.
/// Before the new device revealed its nonce, the request just waits again. After, that nonce is
/// out, and a new approver's nonce must never meet it (a server in the middle would get a fresh
/// try at the code each time): the request ends as `restart`, and the new device asks again with
/// a new commitment (apps from 0.8.0 do so by themselves).
async fn release_approval(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<ApprovalView>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    if !holds_current(&mut tx, user, me).await? {
        return Err(AuthError::Forbidden(
            "no_keys",
            "only a device that holds your keys can hand a request back",
        ));
    }
    let row = one(&mut tx, id, true).await?;
    match row.1.as_str() {
        "answered" => {
            sqlx::query(
                "UPDATE e2ee_device_approvals
                 SET state = 'waiting', approver_grant = NULL, approver_nonce = NULL
                 WHERE id = $1",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        "revealed" => {
            sqlx::query(
                "UPDATE e2ee_device_approvals SET state = 'denied', ended_reason = 'restart'
                 WHERE id = $1",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
        "waiting" => {}
        _ => {
            return Err(AuthError::bad("ended", "that request has ended"));
        }
    }
    let row = one(&mut tx, id, false).await?;
    tx.commit().await?;
    Ok(Json(approval_view(row, me)))
}

#[derive(Debug, Deserialize)]
struct Nonce {
    nonce: B64,
}

fn nonce(b: &B64) -> Result<[u8; 32], AuthError> {
    b.0.as_slice()
        .try_into()
        .map_err(|_| AuthError::bad("bad_nonce", "a nonce is 32 bytes"))
}

async fn answer_approval(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<Nonce>,
) -> Result<Json<ApprovalView>, AuthError> {
    let n = nonce(&body.nonce)?;
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let cur = current(&mut tx, user, false)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "this account has no encryption keys"))?;
    if !holds(&mut tx, me, cur.version).await? {
        return Err(AuthError::Forbidden(
            "no_keys",
            "only a device that holds your keys can approve one",
        ));
    }
    let row = one(&mut tx, id, true).await?;
    if row.2 == me {
        return Err(AuthError::Forbidden(
            "own_request",
            "a device can't approve itself",
        ));
    }
    if row.1 != "waiting" {
        return Err(AuthError::bad(
            "answered",
            "another device is already approving it",
        ));
    }
    sqlx::query(
        "UPDATE e2ee_device_approvals SET state = 'answered', approver_grant = $2, approver_nonce = $3
         WHERE id = $1",
    )
    .bind(id)
    .bind(me)
    .bind(n.as_slice())
    .execute(&mut *tx)
    .await?;
    let row = one(&mut tx, id, false).await?;
    tx.commit().await?;
    Ok(Json(approval_view(row, me)))
}

async fn reveal_approval(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<Nonce>,
) -> Result<Json<ApprovalView>, AuthError> {
    let n = nonce(&body.nonce)?;
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let row = one(&mut tx, id, true).await?;
    if row.2 != me {
        return Err(AuthError::NotFound);
    }
    if row.1 != "answered" {
        return Err(AuthError::bad("not_answered", "no device has answered yet"));
    }
    let signing_public = signing(&row.6)?;
    let encryption = EncryptionPublic::from_bytes(&row.7).map_err(internal)?;
    let commitment: [u8; 32] = row.8.as_slice().try_into().map_err(internal)?;
    let side = sas::Side {
        signing: &signing_public,
        encryption: &encryption,
    };
    // A reveal that doesn't match the commitment ends the request.
    let ok = sas::check(side, &n, &commitment).is_ok();
    sqlx::query(
        "UPDATE e2ee_device_approvals SET state = $2, new_nonce = $3, ended_reason = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(if ok { "revealed" } else { "denied" })
    .bind(n.as_slice())
    .bind(if ok { None } else { Some("mismatch") })
        .execute(&mut *tx)
        .await?;
    let row = one(&mut tx, id, false).await?;
    tx.commit().await?;
    if !ok {
        return Err(AuthError::bad(
            "bad_reveal",
            "that doesn't match what this device sent first",
        ));
    }
    Ok(Json(approval_view(row, me)))
}

async fn approve(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<Approval>,
) -> Result<Json<ApprovalView>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let cur = current(&mut tx, user, false)
        .await?
        .ok_or_else(|| AuthError::bad("no_keys", "this account has no encryption keys"))?;
    let row = one(&mut tx, id, true).await?;
    if row.11 != Some(me) {
        return Err(AuthError::NotFound);
    }
    if row.1 != "revealed" {
        return Err(AuthError::bad(
            "not_revealed",
            "the new device hasn't shown its code yet",
        ));
    }
    let cert = check_certificate(
        &body.certificate.0,
        &signing(&cur.signing_public)?,
        user,
        cur.version,
        row.2,
    )?;
    if cert.signing.0.as_slice() != row.6.as_slice()
        || cert.encryption.as_bytes() != row.7.as_slice()
    {
        return Err(AuthError::bad(
            "bad_certificate",
            "that certificate is for other keys",
        ));
    }
    // A device gets the root key, with a device's certificate (agent certificates are tokens').
    if cert.agent {
        return Err(AuthError::bad(
            "bad_approval",
            "a device gets a device's certificate and the root key",
        ));
    }
    check_wrapped(&body.root_wrapped.0)?;
    if body
        .statement
        .as_ref()
        .is_some_and(|s| s.0.len() > MAX_STATEMENT)
    {
        return Err(AuthError::bad("bad_approval", "that statement is too long"));
    }
    let root_wrapped = body.root_wrapped.0.clone();
    sqlx::query(
        "INSERT INTO e2ee_device_keys (grant_id, user_id, version, certificate, root_wrapped, how,
             approved_by, statement)
         VALUES ($1, $2, $3, $4, $5, 'approval', $6, $7)
         ON CONFLICT (grant_id, version) DO UPDATE
         SET certificate = excluded.certificate, root_wrapped = excluded.root_wrapped,
             how = 'approval', approved_by = excluded.approved_by, statement = excluded.statement",
    )
    .bind(row.2)
    .bind(user)
    .bind(cur.version)
    .bind(&body.certificate.0)
    .bind(&root_wrapped)
    .bind(me)
    .bind(body.statement.as_ref().map(|s| &s.0))
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE e2ee_device_approvals SET state = 'approved' WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let row = one(&mut tx, id, false).await?;
    tx.commit().await?;
    Ok(Json(approval_view(row, me)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deny {
    #[serde(default)]
    sign_out: bool,
}

/// Turns a request down: by the device that asked (cancel), or by any device that holds the keys,
/// which may also sign the asking device out.
async fn deny(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<Deny>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let user = *auth.user.as_uuid();
    let me = auth.grant.0;
    let mut tx = state.db().as_user(auth.user).await?;
    let row = one(&mut tx, id, true).await?;
    let mine = row.2 == me;
    if !mine {
        let holds_keys = match current(&mut tx, user, false).await? {
            Some(cur) => holds(&mut tx, me, cur.version).await?,
            None => false,
        };
        if !holds_keys {
            return Err(AuthError::NotFound);
        }
    }
    sqlx::query(
        "UPDATE e2ee_device_approvals SET state = 'denied', ended_reason = $2 WHERE id = $1",
    )
    .bind(id)
    .bind(if mine { "cancelled" } else { "rejected" })
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if body.sign_out && !mine {
        tokens::revoke_grant(&state, GrantId(row.2), "denied keys from another device").await?;
    }
    Ok(Json(serde_json::json!({ "status": "denied" })))
}
