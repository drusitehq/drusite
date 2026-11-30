// SPDX-License-Identifier: AGPL-3.0-or-later

//! Agent devices (docs/phase11.md §6.4): a headless Drusite (`drusite agent`) that serves MCP for
//! end-to-end encrypted workspaces from wherever an agent runs. It belongs to one person, who
//! chooses what it may read; it enrolls with a one-time code, is approved like a new device by
//! comparing six digits, and holds keys only for what it was given: never the root key.
//!
//! - `POST /api/v1/account/agent-devices` `{name, workspaces, private, write}`: a new one, and
//!   its enrollment code (15 minutes, once). `GET` lists them; `DELETE …/{id}` removes one.
//! - `POST /api/v1/agent-devices/enroll` `{code}` with a DPoP proof: the agent device's sign-in.
//! - `PUT /api/v1/agent-devices/me` `{address}`: where agents reach its MCP endpoint.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{delete, post, put};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::session::Method;
use crate::auth::tokens::GrantId;
use crate::auth::tokens::{self, NewGrant};
use crate::auth::{AuthError, Authenticated};

/// How long an enrollment code works.
const CODE_TTL: Duration = Duration::minutes(15);
/// An enrollment code's letters: no 0/O or 1/I/L to misread.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/account/agent-devices", post(create).get(list))
        .route("/api/v1/account/agent-devices/{id}", delete(remove))
        .route("/api/v1/agent-devices/enroll", post(enroll))
        .route("/api/v1/agent-devices/me", put(report))
        .route("/api/v1/agent-devices/introspect", post(introspect))
        .route(
            "/api/v1/workspaces/{ws}/agent-devices",
            axum::routing::get(get_allowed).put(set_allowed),
        )
}

#[derive(Debug, Serialize, Deserialize)]
struct Allowed {
    enabled: bool,
}

/// `GET …/agent-devices`: whether this workspace allows agent devices.
async fn get_allowed(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Allowed>, AuthError> {
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if role.is_none() {
        return Err(AuthError::NotFound);
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let on: bool = sqlx::query_scalar("SELECT agent_devices FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(Allowed {
        enabled: on && state.config().e2ee.agent_devices,
    }))
}

/// `PUT …/agent-devices`: an owner allows agent devices here, or stops them. Stopping takes
/// their keys away and replaces the workspace's keys, so they can't read what's written next.
async fn set_allowed(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<Allowed>,
) -> Result<Json<Allowed>, AuthError> {
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if role != Some(crate::policy::Role::Owner) || !auth.can_write() {
        return Err(AuthError::Forbidden(
            "forbidden",
            "only the workspace's owners can change this",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    sqlx::query("UPDATE workspaces SET agent_devices = $2 WHERE id = $1")
        .bind(ws)
        .bind(body.enabled)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let had = if body.enabled {
        0
    } else {
        sqlx::query("DELETE FROM e2ee_agent_keys WHERE workspace_id = $1")
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?
            .rows_affected()
    };
    if had > 0 {
        crate::sync::keywork::rotation_due(&mut tx, ws)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    if had > 0 {
        crate::sync::keywork::nudge(&state, ws).await;
    }
    Ok(Json(Allowed {
        enabled: body.enabled && state.config().e2ee.agent_devices,
    }))
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// What an agent device may reach, as its person chose.
#[derive(Debug, Clone)]
pub struct Scope {
    pub id: Uuid,
    pub user: Uuid,
    pub name: String,
    pub workspaces: Vec<Uuid>,
    /// Also the trees its person is in.
    pub private: bool,
    pub write: bool,
}

type ScopeRow = (Uuid, Uuid, String, Vec<Uuid>, bool, bool);

/// The agent device signed in with `grant`, if it is one.
pub async fn scope_of(state: &AppState, grant: Uuid) -> Result<Option<Scope>, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: Option<ScopeRow> = sqlx::query_as(
        "SELECT id, user_id, name, workspaces, private, write FROM agent_devices WHERE grant_id = $1",
    )
    .bind(grant)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(
        row.map(|(id, user, name, workspaces, private, write)| Scope {
            id,
            user,
            name,
            workspaces,
            private,
            write,
        }),
    )
}

impl Scope {
    /// Whether it may hold `container`'s key in `ws`: a workspace it was given, while agent
    /// devices are allowed there, and a tree only if it was given its person's trees and they're
    /// in it.
    pub async fn may_hold(
        &self,
        conn: &mut sqlx::PgConnection,
        ws: Uuid,
        container: Uuid,
    ) -> Result<bool, sqlx::Error> {
        if !self.workspaces.contains(&ws) {
            return Ok(false);
        }
        let allowed: bool = sqlx::query_scalar(
            "SELECT coalesce((SELECT agent_devices FROM workspaces WHERE id = $1), false)",
        )
        .bind(ws)
        .fetch_one(&mut *conn)
        .await?;
        if !allowed {
            return Ok(false);
        }
        if container == ws {
            return Ok(true);
        }
        if !self.private {
            return Ok(false);
        }
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM page_access a JOIN documents d ON d.id = a.tree_id
                            WHERE a.tree_id = $1 AND d.kind = 'tree'
                              AND (a.user_id = $2 OR (a.user_id IS NULL AND EXISTS (
                                  SELECT 1 FROM workspace_members m
                                  WHERE m.workspace_id = $3 AND m.user_id = $2))))",
        )
        .bind(container)
        .bind(self.user)
        .bind(ws)
        .fetch_one(&mut *conn)
        .await
    }
}

/// `user`'s enrolled agent devices, by the workspace each serves: only the one at `only`, when
/// an agent signs in for that agent device.
pub async fn serving(
    state: &AppState,
    user: Uuid,
    only: Option<&str>,
) -> std::collections::HashMap<Uuid, String> {
    let mut out = std::collections::HashMap::new();
    let Ok(mut tx) = state.db().as_system().await else {
        return out;
    };
    let rows: Vec<(String, Vec<Uuid>, Option<String>)> = sqlx::query_as(
        "SELECT name, workspaces, address FROM agent_devices
         WHERE user_id = $1 AND grant_id IS NOT NULL ORDER BY last_seen DESC NULLS LAST",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await
    .unwrap_or_default();
    let _ = tx.commit().await;
    let only = only.map(|o| o.trim_end_matches('/'));
    for (name, workspaces, address) in rows {
        if only.is_some() && address.as_deref().map(|a| a.trim_end_matches('/')) != only {
            continue;
        }
        for ws in workspaces {
            out.entry(ws).or_insert_with(|| name.clone());
        }
    }
    out
}

/// Whether `address` is an enrolled agent device's MCP endpoint (an OAuth resource of this
/// server).
pub async fn is_address(state: &AppState, address: &str) -> bool {
    let Ok(mut tx) = state.db().as_system().await else {
        return false;
    };
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_devices
                        WHERE rtrim(address, '/') = $1 AND grant_id IS NOT NULL)",
    )
    .bind(address.trim_end_matches('/'))
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(false);
    let _ = tx.commit().await;
    found
}

/// Whether the agent device at `address` is `user`'s.
pub async fn serves(state: &AppState, address: &str, user: Uuid) -> bool {
    let Ok(mut tx) = state.db().as_system().await else {
        return false;
    };
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_devices
                        WHERE rtrim(address, '/') = $1 AND user_id = $2 AND grant_id IS NOT NULL)",
    )
    .bind(address.trim_end_matches('/'))
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or(false);
    let _ = tx.commit().await;
    found
}

#[derive(Debug, Deserialize)]
struct Introspect {
    token: String,
}

/// `POST /api/v1/agent-devices/introspect` `{token}`: an agent device asks whether a token an
/// agent sent it is good (RFC 7662's answer, as JSON): live, for this agent device's address, and
/// its own person's. What the token may do is narrowed to the workspaces the agent device holds
/// and its own access: a grant never reaches more than that.
async fn introspect(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<Introspect>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let Some(scope) = scope_of(&state, auth.grant.0).await? else {
        return Err(AuthError::Forbidden(
            "not_agent_device",
            "only an agent device asks about its tokens",
        ));
    };
    let inactive = || Json(serde_json::json!({ "active": false }));
    let address: Option<String> = {
        let mut tx = state.db().as_system().await.map_err(internal)?;
        let a = sqlx::query_scalar("SELECT address FROM agent_devices WHERE id = $1")
            .bind(scope.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        a
    };
    let Some(grant) = tokens::lookup_access(&state, body.token.trim()).await? else {
        return Ok(inactive());
    };
    let for_me = matches!(
        (grant.resource.as_deref(), address.as_deref()),
        (Some(r), Some(a)) if r.trim_end_matches('/') == a.trim_end_matches('/')
    );
    if !for_me || *grant.user.as_uuid() != scope.user {
        return Ok(inactive());
    }
    let mut access: drusite_mcp::Access = grant
        .access
        .and_then(|a| serde_json::from_value(a).ok())
        .unwrap_or_else(drusite_mcp::Access::read_only);
    let held: Vec<drusite_model::WorkspaceId> = scope
        .workspaces
        .iter()
        .map(|w| drusite_model::WorkspaceId::from_uuid(*w))
        .collect();
    access.workspaces = Some(match access.workspaces {
        Some(w) => w.into_iter().filter(|w| held.contains(w)).collect(),
        None => held,
    });
    access.write &= scope.write;
    // Publishing reads the page on the server, which can't: never through an agent device.
    access.publish = false;
    Ok(Json(serde_json::json!({
        "active": true,
        "grant": grant.grant.0,
        "user": grant.user.as_uuid(),
        "name": grant.client_name,
        "access": access,
        "dpopJkt": grant.dpop_jkt,
    })))
}

fn code() -> Result<String, AuthError> {
    let raw = crate::crypto::random_bytes::<10>().map_err(internal)?;
    let letters: String = raw
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect();
    Ok(format!("{}-{}", &letters[..5], &letters[5..]))
}

fn code_hash(code: &str) -> Vec<u8> {
    let normal: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    blake3::hash(normal.as_bytes()).as_bytes().to_vec()
}

#[derive(Debug, Deserialize)]
struct NewAgentDevice {
    name: String,
    workspaces: Vec<Uuid>,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    write: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    id: Uuid,
    code: String,
    expires_at: i64,
    /// What to run on the agent's host.
    command: String,
}

/// Refuses an agent device asking for agent devices: only the person's own devices may.
async fn not_an_agent(state: &AppState, auth: &Authenticated) -> Result<(), AuthError> {
    if scope_of(state, auth.grant.0).await?.is_some() {
        return Err(AuthError::Forbidden(
            "agent_device",
            "an agent device can't manage agent devices",
        ));
    }
    Ok(())
}

async fn create(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<NewAgentDevice>,
) -> Result<Json<Created>, AuthError> {
    if !state.config().e2ee.agent_devices {
        return Err(AuthError::Forbidden(
            "agent_devices_off",
            "this server doesn't allow agent devices",
        ));
    }
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change your account",
        ));
    }
    not_an_agent(&state, &auth).await?;
    let name: String = body.name.trim().chars().take(80).collect();
    if name.is_empty() || body.workspaces.is_empty() || body.workspaces.len() > 50 {
        return Err(AuthError::bad(
            "bad_agent_device",
            "an agent device needs a name and at least one workspace",
        ));
    }
    for ws in &body.workspaces {
        let (role, _) = crate::access::standing(&state, auth.user, *ws).await?;
        if role.is_none() {
            return Err(AuthError::NotFound);
        }
        let mut tx = state.db().as_system().await.map_err(internal)?;
        let ok: Option<(bool, bool)> = sqlx::query_as(
            "SELECT encryption = 'encrypted', agent_devices FROM workspaces WHERE id = $1",
        )
        .bind(ws)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        match ok {
            Some((true, true)) => {}
            Some((false, _)) => {
                return Err(AuthError::bad(
                    "not_encrypted",
                    "agents reach a standard workspace through the server's own /mcp",
                ));
            }
            _ => {
                return Err(AuthError::Forbidden(
                    "agent_devices_off",
                    "this workspace's owners have turned agent devices off",
                ));
            }
        }
    }
    let code = code()?;
    let id = Uuid::now_v7();
    let expires = OffsetDateTime::now_utc() + CODE_TTL;
    let mut tx = state.db().as_user(auth.user).await.map_err(internal)?;
    sqlx::query(
        "INSERT INTO agent_devices (id, user_id, name, workspaces, private, write, code_hash,
             code_expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(auth.user.as_uuid())
    .bind(&name)
    .bind(&body.workspaces)
    .bind(body.private)
    .bind(body.write)
    .bind(code_hash(&code))
    .bind(expires)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let server = state.config().public_url.as_str().trim_end_matches('/');
    tracing::info!(agent_device = %id, "agent device added");
    Ok(Json(Created {
        id,
        command: format!("drusite agent enroll {server} --code {code}"),
        code,
        expires_at: expires.unix_timestamp() * 1000,
    }))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentDeviceView {
    id: Uuid,
    name: String,
    workspaces: Vec<Uuid>,
    private: bool,
    write: bool,
    /// It enrolled (used its code).
    enrolled: bool,
    /// A device of its person approved it: it holds keys.
    approved: bool,
    /// Its sign-in, which is also its device ID.
    device: Option<Uuid>,
    address: Option<String>,
    last_seen: Option<i64>,
    created_at: i64,
}

type ListRow = (
    Uuid,
    String,
    Vec<Uuid>,
    bool,
    bool,
    Option<Uuid>,
    bool,
    Option<String>,
    Option<OffsetDateTime>,
    OffsetDateTime,
);

async fn list(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Vec<AgentDeviceView>>, AuthError> {
    let mut tx = state.db().as_user(auth.user).await.map_err(internal)?;
    let rows: Vec<ListRow> = sqlx::query_as(
        "SELECT a.id, a.name, a.workspaces, a.private, a.write, a.grant_id,
                EXISTS (SELECT 1 FROM e2ee_device_keys k WHERE k.grant_id = a.grant_id),
                a.address, a.last_seen, a.created_at
         FROM agent_devices a
         WHERE a.user_id = drusite_user_id()
           AND (a.grant_id IS NOT NULL OR a.code_expires_at > now())
         ORDER BY a.created_at",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let ms = |t: OffsetDateTime| t.unix_timestamp() * 1000;
    Ok(Json(
        rows.into_iter()
            .map(
                |(id, name, workspaces, private, write, grant, approved, address, seen, at)| {
                    AgentDeviceView {
                        id,
                        name,
                        workspaces,
                        private,
                        write,
                        enrolled: grant.is_some(),
                        approved,
                        device: grant,
                        address,
                        last_seen: seen.map(ms),
                        created_at: ms(at),
                    }
                },
            )
            .collect(),
    ))
}

/// Removes one: its sign-in is revoked (and with it every token it gave agents), and every key
/// it held is replaced, as for a lost device (§5.5).
async fn remove(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AuthError> {
    not_an_agent(&state, &auth).await?;
    let mut tx = state.db().as_user(auth.user).await.map_err(internal)?;
    let row: Option<(Option<Uuid>, Vec<Uuid>)> = sqlx::query_as(
        "DELETE FROM agent_devices WHERE id = $1 AND user_id = drusite_user_id()
         RETURNING grant_id, workspaces",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let Some((grant, workspaces)) = row else {
        return Err(AuthError::NotFound);
    };
    if let Some(grant) = grant {
        let held: Vec<Uuid> = {
            let mut tx = state.db().as_system().await.map_err(internal)?;
            let held = sqlx::query_scalar(
                "SELECT DISTINCT workspace_id FROM e2ee_agent_keys WHERE grant_id = $1",
            )
            .bind(grant)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
            tx.commit().await.map_err(internal)?;
            held
        };
        tokens::revoke_grant(&state, GrantId(grant), "agent device removed").await?;
        let mut tx = state.db().as_system().await.map_err(internal)?;
        for ws in held.iter().chain(workspaces.iter()) {
            crate::sync::keywork::rotation_due(&mut tx, *ws)
                .await
                .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
        for ws in &workspaces {
            crate::sync::keywork::nudge(&state, *ws).await;
        }
    }
    tracing::info!(agent_device = %id, "agent device removed");
    Ok(Json(serde_json::json!({ "status": "removed" })))
}

#[derive(Debug, Deserialize)]
struct Enroll {
    code: String,
    /// What it calls itself in logs; its person named it already.
    #[serde(default)]
    host: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Enrolled {
    agent_device: Uuid,
    user: Uuid,
    name: String,
    workspaces: Vec<Uuid>,
    write: bool,
    #[serde(flatten)]
    tokens: tokens::TokenResponse,
}

/// The agent device spends its code for a sign-in bound to its key (the request's DPoP proof).
async fn enroll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Enroll>,
) -> Result<Json<Enrolled>, AuthError> {
    if !state.config().e2ee.agent_devices {
        return Err(AuthError::Forbidden(
            "agent_devices_off",
            "this server doesn't allow agent devices",
        ));
    }
    let proof = crate::auth::dpop::check(
        &state,
        &headers,
        "POST",
        "/api/v1/agent-devices/enroll",
        None,
    )
    .await
    .map_err(|e| AuthError::bad("invalid_dpop_proof", e.to_string()))?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: Option<(Uuid, Uuid, String, Vec<Uuid>, bool)> = sqlx::query_as(
        "SELECT id, user_id, name, workspaces, write FROM agent_devices
         WHERE code_hash = $1 AND code_expires_at > now() AND grant_id IS NULL
         FOR UPDATE",
    )
    .bind(code_hash(&body.code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some((id, user, name, workspaces, write)) = row else {
        return Err(AuthError::bad(
            "bad_code",
            "that code isn't right, or it ran out or was used: make a new one in Settings → Agents",
        ));
    };
    let device_name = match body
        .host
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        Some(host) => format!("{name} ({})", host.chars().take(60).collect::<String>()),
        None => name.clone(),
    };
    let (grant, tokens) = tokens::create_grant(
        &state,
        &mut tx,
        &NewGrant {
            user: drusite_model::UserId::from_uuid(user),
            client_id: crate::auth::clients::APP,
            scope: if write { "read write" } else { "read" }.to_owned(),
            dpop_jkt: Some(&proof.jkt),
            method: Method::Enrollment,
            device_name: &device_name,
            resource: None,
            access: None,
            client_name: "",
        },
    )
    .await?;
    sqlx::query(
        "UPDATE agent_devices SET grant_id = $2, code_hash = NULL, code_expires_at = NULL,
             last_seen = now()
         WHERE id = $1",
    )
    .bind(id)
    .bind(grant.0)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(agent_device = %id, "agent device enrolled");
    Ok(Json(Enrolled {
        agent_device: id,
        user,
        name,
        workspaces,
        write,
        tokens,
    }))
}

#[derive(Debug, Deserialize)]
struct Report {
    address: Option<String>,
}

/// The agent device says where agents reach it, and that it's alive.
async fn report(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<Report>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let Some(scope) = scope_of(&state, auth.grant.0).await? else {
        return Err(AuthError::NotFound);
    };
    let address = body
        .address
        .filter(|a| url::Url::parse(a).is_ok_and(|u| matches!(u.scheme(), "http" | "https")))
        .map(|a| a.chars().take(300).collect::<String>());
    let mut tx = state.db().as_system().await.map_err(internal)?;
    sqlx::query(
        "UPDATE agent_devices SET address = coalesce($2, address), last_seen = now() WHERE id = $1",
    )
    .bind(scope.id)
    .bind(address)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}
