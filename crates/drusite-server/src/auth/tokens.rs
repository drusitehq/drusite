// SPDX-License-Identifier: AGPL-3.0-or-later

//! Grants, refresh tokens and access tokens.
//!
//! A grant is one device's sign-in, bound to its DPoP key. Its refresh token rotates on every
//! use: each refresh returns a new one and retires the old. Presenting a retired refresh token
//! means two parties hold it, so the grant is revoked. Access tokens are opaque and short-lived,
//! and checked against the database on every connection, so revoking a grant ends its access at
//! once.

use drusite_model::UserId;
use serde::Serialize;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use super::error::AuthError;
use super::secret::{self, Kind};
use super::session::{BrowserSession, Method};
use super::users;
use crate::app::AppState;

#[derive(Debug, Serialize)]
pub struct TokenResponse {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_in: i64,
    pub refresh_token: String,
    pub scope: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct GrantId(pub Uuid);

fn hashed(kind: Kind, token: &str) -> Result<Vec<u8>, AuthError> {
    secret::hash(kind, token)
        .map(|h| h.to_vec())
        .ok_or_else(|| AuthError::internal(anyhow::anyhow!("a new token didn't hash")))
}

async fn issue_pair(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    grant: Uuid,
    scope: String,
    dpop: bool,
) -> Result<TokenResponse, AuthError> {
    let minutes = i64::from(state.config().auth.access_token_minutes);
    let access = secret::generate(Kind::Access)?;
    let refresh = secret::generate(Kind::Refresh)?;
    sqlx::query("INSERT INTO access_tokens (token_hash, grant_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hashed(Kind::Access, &access)?)
        .bind(grant)
        .bind(OffsetDateTime::now_utc() + Duration::minutes(minutes))
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO refresh_tokens (token_hash, grant_id) VALUES ($1, $2)")
        .bind(hashed(Kind::Refresh, &refresh)?)
        .bind(grant)
        .execute(&mut *conn)
        .await?;
    Ok(TokenResponse {
        access_token: access,
        token_type: if dpop { "DPoP" } else { "Bearer" },
        expires_in: minutes * 60,
        refresh_token: refresh,
        scope,
    })
}

/// What a new grant is for.
#[derive(Debug)]
pub struct NewGrant<'a> {
    pub user: UserId,
    pub client_id: &'a str,
    pub scope: String,
    /// The device key its tokens are bound to. Agents may have none: their tokens are bearer
    /// tokens, good only at their resource.
    pub dpop_jkt: Option<&'a str>,
    pub method: Method,
    pub device_name: &'a str,
    /// The resource its tokens are for (RFC 8707): the MCP endpoint, for agents.
    pub resource: Option<&'a str>,
    /// What an agent may do.
    pub access: Option<serde_json::Value>,
    pub client_name: &'a str,
}

/// Starts a device's sign-in, inside the caller's transaction (which also spends the code).
pub async fn create_grant(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    grant: &NewGrant<'_>,
) -> Result<(GrantId, TokenResponse), AuthError> {
    let auth = &state.config().auth;
    let now = OffsetDateTime::now_utc();
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO oauth_grants (id, user_id, client_id, scope, dpop_jkt, auth_method,
             device_name, idle_expires_at, absolute_expires_at, resource, access, client_name)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(grant.user.as_uuid())
    .bind(grant.client_id)
    .bind(&grant.scope)
    .bind(grant.dpop_jkt)
    .bind(grant.method.as_str())
    .bind(grant.device_name.chars().take(100).collect::<String>())
    .bind(now + Duration::days(i64::from(auth.device_idle_days)))
    .bind(now + Duration::days(i64::from(auth.device_max_days)))
    .bind(grant.resource)
    .bind(&grant.access)
    .bind(grant.client_name.chars().take(100).collect::<String>())
    .execute(&mut *conn)
    .await?;
    let tokens = issue_pair(
        state,
        conn,
        id,
        grant.scope.clone(),
        grant.dpop_jkt.is_some(),
    )
    .await?;
    Ok((GrantId(id), tokens))
}

/// A token for an agent that can't sign in with a browser (one running on a server): a
/// grant for the MCP endpoint with one long-lived bearer token and no refresh token, made on
/// the account page and shown once. It lasts `days`, or until the person disconnects it.
pub async fn create_agent_token(
    state: &AppState,
    browser: BrowserSession,
    name: &str,
    access: &drusite_mcp::Access,
    days: u32,
) -> Result<(GrantId, String, OffsetDateTime), AuthError> {
    let id = Uuid::now_v7();
    let until = OffsetDateTime::now_utc() + Duration::days(i64::from(days));
    let scope = match (access.write, access.journal) {
        (false, _) => "read",
        (true, false) => "read write",
        (true, true) => "read write journal",
    };
    let token = secret::generate(Kind::Access)?;
    let mut tx = state.db().pool().begin().await?;
    users::hold(&mut tx, browser.user, browser.epoch).await?;
    sqlx::query(
        "INSERT INTO oauth_grants (id, user_id, client_id, scope, dpop_jkt, auth_method,
             device_name, idle_expires_at, absolute_expires_at, resource, access, client_name)
         VALUES ($1, $2, 'drusite-agent-token', $3, NULL, $4, '', $5, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(browser.user.as_uuid())
    .bind(scope)
    .bind(browser.method.as_str())
    .bind(until)
    .bind(crate::auth::oauth::mcp_resource(state))
    .bind(serde_json::to_value(access)?)
    .bind(name.chars().take(100).collect::<String>())
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO access_tokens (token_hash, grant_id, expires_at) VALUES ($1, $2, $3)")
        .bind(hashed(Kind::Access, &token)?)
        .bind(id)
        .bind(until)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((GrantId(id), token, until))
}

/// How long after a refresh the device may retry it with the same refresh token.
const REFRESH_RETRY_GRACE: Duration = Duration::seconds(60);

#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("the refresh token isn't valid")]
    Invalid,
    #[error("the refresh token is bound to another key")]
    WrongKey,
    #[error(transparent)]
    Server(#[from] AuthError),
}

impl From<sqlx::Error> for RefreshError {
    fn from(e: sqlx::Error) -> Self {
        Self::Server(e.into())
    }
}

/// Swaps a refresh token for a new pair. `jkt` is the thumbprint of the key that signed the
/// request's DPoP proof, if it had one; a grant bound to a key needs it.
pub async fn refresh(
    state: &AppState,
    refresh_token: &str,
    jkt: Option<&str>,
) -> Result<TokenResponse, RefreshError> {
    let hash = secret::hash(Kind::Refresh, refresh_token).ok_or(RefreshError::Invalid)?;
    let mut tx = state.db().pool().begin().await?;
    // Lock the grant's row, so two refreshes of one grant run one after the other.
    type Row = (Uuid, Option<OffsetDateTime>, Option<String>, String, bool);
    let row: Option<Row> = sqlx::query_as(
        "SELECT g.id, r.used_at, g.dpop_jkt, g.scope,
                g.revoked_at IS NULL AND g.idle_expires_at > now()
                    AND g.absolute_expires_at > now() AND u.disabled_at IS NULL
         FROM refresh_tokens r
         JOIN oauth_grants g ON g.id = r.grant_id
         JOIN users u ON u.id = g.user_id
         WHERE r.token_hash = $1
         FOR UPDATE OF g, r",
    )
    .bind(hash.as_slice())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((grant, used_at, bound_jkt, scope, live)) = row else {
        return Err(RefreshError::Invalid);
    };
    if !live {
        return Err(RefreshError::Invalid);
    }
    // The token alone is worth nothing without the device's key: refuse, but don't punish the
    // grant for it.
    if let Some(bound) = &bound_jkt
        && !jkt.is_some_and(|jkt| {
            bool::from(subtle::ConstantTimeEq::ct_eq(
                bound.as_bytes(),
                jkt.as_bytes(),
            ))
        })
    {
        return Err(RefreshError::WrongKey);
    }
    match used_at {
        // Retired within the last minute: most likely the device's own retry after the
        // response to its refresh was lost on a bad network. The proof shows it holds the key,
        // which never leaves the device, so start the chain again from here: the token it never
        // received is retired, and it gets a new pair.
        Some(used) if OffsetDateTime::now_utc() - used < REFRESH_RETRY_GRACE => {
            sqlx::query("DELETE FROM refresh_tokens WHERE grant_id = $1 AND used_at IS NULL")
                .bind(grant)
                .execute(&mut *tx)
                .await?;
        }
        // Retired longer ago: two copies of the grant are refreshing. Revoke it.
        Some(_) => {
            sqlx::query(
                "UPDATE oauth_grants SET revoked_at = now(),
                     revoked_reason = 'refresh token reused'
                 WHERE id = $1",
            )
            .bind(grant)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            tracing::warn!(%grant, "an old refresh token came back; the device's sign-in is revoked");
            return Err(RefreshError::Invalid);
        }
        None => {
            sqlx::query("UPDATE refresh_tokens SET used_at = now() WHERE token_hash = $1")
                .bind(hash.as_slice())
                .execute(&mut *tx)
                .await?;
        }
    }
    let idle = Duration::days(i64::from(state.config().auth.device_idle_days));
    sqlx::query(
        "UPDATE oauth_grants SET last_used_at = now(),
             idle_expires_at = least(now() + $2, absolute_expires_at)
         WHERE id = $1",
    )
    .bind(grant)
    .bind(idle)
    .execute(&mut *tx)
    .await?;
    // Older access tokens of this grant stop working: a device holds one at a time.
    sqlx::query("DELETE FROM access_tokens WHERE grant_id = $1")
        .bind(grant)
        .execute(&mut *tx)
        .await?;
    let tokens = issue_pair(state, &mut tx, grant, scope, bound_jkt.is_some()).await?;
    tx.commit().await?;
    Ok(tokens)
}

/// A live access token, as the resource endpoints see it.
#[derive(Debug, Clone)]
pub struct AccessGrant {
    pub grant: GrantId,
    pub user: UserId,
    pub dpop_jkt: Option<String>,
    pub scope: String,
    /// `None` for the app's tokens; the MCP endpoint's URL for an agent's.
    pub resource: Option<String>,
    pub access: Option<serde_json::Value>,
    pub client_name: String,
}

pub async fn lookup_access(
    state: &AppState,
    token: &str,
) -> Result<Option<AccessGrant>, AuthError> {
    let Some(hash) = secret::hash(Kind::Access, token) else {
        return Ok(None);
    };
    type Row = (
        Uuid,
        Uuid,
        Option<String>,
        String,
        Option<String>,
        Option<serde_json::Value>,
        String,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT g.id, g.user_id, g.dpop_jkt, g.scope, g.resource, g.access, g.client_name
         FROM access_tokens a
         JOIN oauth_grants g ON g.id = a.grant_id
         JOIN users u ON u.id = g.user_id
         WHERE a.token_hash = $1 AND a.expires_at > now()
           AND g.revoked_at IS NULL AND g.absolute_expires_at > now() AND u.disabled_at IS NULL",
    )
    .bind(hash.as_slice())
    .fetch_optional(state.db().pool())
    .await?;
    Ok(row.map(
        |(grant, user, dpop_jkt, scope, resource, access, client_name)| AccessGrant {
            grant: GrantId(grant),
            user: UserId::from_uuid(user),
            dpop_jkt,
            scope,
            resource,
            access,
            client_name,
        },
    ))
}

/// Whether a device's sign-in still stands: not revoked or expired, its account not disabled.
/// Long-lived connections check this now and then.
pub async fn grant_is_live(state: &AppState, grant: GrantId) -> Result<bool, AuthError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM oauth_grants g JOIN users u ON u.id = g.user_id
         WHERE g.id = $1 AND g.revoked_at IS NULL AND g.idle_expires_at > now()
           AND g.absolute_expires_at > now() AND u.disabled_at IS NULL)",
    )
    .bind(grant.0)
    .fetch_one(state.db().pool())
    .await?)
}

/// Keeps `user` signed in with `grant` until the caller's transaction ends, for making another
/// sign-in from it: refuses if it was signed out since the request was let in, and signing out
/// everywhere waits, then ends the new one too.
pub(crate) async fn hold_grant(
    conn: &mut sqlx::PgConnection,
    user: UserId,
    grant: GrantId,
) -> Result<(), AuthError> {
    // The account first, as `end_all` does; the grant is read once it's locked.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR SHARE")
        .bind(user.as_uuid())
        .execute(&mut *conn)
        .await?;
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM oauth_grants g JOIN users u ON u.id = g.user_id
         WHERE g.id = $1 AND g.user_id = $2 AND g.revoked_at IS NULL AND u.disabled_at IS NULL)",
    )
    .bind(grant.0)
    .bind(user.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    if live {
        Ok(())
    } else {
        Err(AuthError::Unauthorized(
            "signed_out",
            "this device was signed out; sign in again",
        ))
    }
}

/// Revokes the grant a refresh or access token belongs to (RFC 7009). Unknown tokens are
/// ignored, as the RFC asks.
pub async fn revoke_by_token(state: &AppState, token: &str) -> Result<(), AuthError> {
    let grant: Option<Uuid> = if let Some(hash) = secret::hash(Kind::Refresh, token) {
        sqlx::query_scalar("SELECT grant_id FROM refresh_tokens WHERE token_hash = $1")
            .bind(hash.as_slice())
            .fetch_optional(state.db().pool())
            .await?
    } else if let Some(hash) = secret::hash(Kind::Access, token) {
        sqlx::query_scalar("SELECT grant_id FROM access_tokens WHERE token_hash = $1")
            .bind(hash.as_slice())
            .fetch_optional(state.db().pool())
            .await?
    } else {
        None
    };
    if let Some(grant) = grant {
        revoke_grant(state, GrantId(grant), "signed out").await?;
    }
    Ok(())
}

pub async fn revoke_grant(state: &AppState, grant: GrantId, reason: &str) -> Result<(), AuthError> {
    let mut tx = state.db().pool().begin().await?;
    sqlx::query(
        "UPDATE oauth_grants SET revoked_at = now(), revoked_reason = $2
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(grant.0)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM access_tokens WHERE grant_id = $1")
        .bind(grant.0)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM refresh_tokens WHERE grant_id = $1")
        .bind(grant.0)
        .execute(&mut *tx)
        .await?;
    // An agent token that carried keys (docs/security/e2ee.md §6.9): its wraps go in the same
    // transaction, and the keys it could open are due to be replaced. Written as the system: the
    // checks are done.
    sqlx::query("SELECT set_config('drusite.system', 'on', true)")
        .execute(&mut *tx)
        .await?;
    let keyed = crate::agent_tokens::forget(&mut tx, grant.0).await?;
    tx.commit().await?;
    for ws in keyed {
        crate::sync::keywork::nudge(state, ws).await;
    }
    Ok(())
}

/// What [`end_all`] did, to tell the people it concerns once it's committed.
#[derive(Debug)]
#[must_use]
pub(super) struct Ended {
    /// The account's epoch from now on.
    pub epoch: i64,
    /// Encrypted workspaces whose keys are due to be replaced.
    keyed: Vec<Uuid>,
}

impl Ended {
    pub(super) async fn announce(self, state: &AppState, user: UserId) {
        for ws in self.keyed {
            crate::sync::keywork::nudge(state, ws).await;
        }
        crate::members::notify_member(state, user).await;
    }
}

/// Ends every sign-in of `user`, inside the caller's transaction (the system's): devices, agents,
/// browsers, and codes not used yet. Sign-ins still going on are refused when they finish, as the
/// account's epoch moves on.
pub(super) async fn end_all(
    conn: &mut sqlx::PgConnection,
    user: UserId,
    reason: &str,
) -> Result<Ended, AuthError> {
    // First, for its lock: nothing new can be added for this account until the caller commits.
    let epoch: Option<i64> = sqlx::query_scalar(
        "UPDATE users SET sign_in_epoch = sign_in_epoch + 1 WHERE id = $1 RETURNING sign_in_epoch",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let epoch = epoch.ok_or(AuthError::NotFound)?;
    sqlx::query("DELETE FROM browser_sessions WHERE user_id = $1")
        .bind(user.as_uuid())
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM oauth_codes WHERE user_id = $1 AND used_at IS NULL")
        .bind(user.as_uuid())
        .execute(&mut *conn)
        .await?;
    let grants: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE oauth_grants SET revoked_at = now(), revoked_reason = $2
         WHERE user_id = $1 AND revoked_at IS NULL RETURNING id",
    )
    .bind(user.as_uuid())
    .bind(reason)
    .fetch_all(&mut *conn)
    .await?;
    for sql in [
        "DELETE FROM access_tokens WHERE grant_id = ANY($1)",
        "DELETE FROM refresh_tokens WHERE grant_id = ANY($1)",
    ] {
        sqlx::query(sql).bind(&grants).execute(&mut *conn).await?;
    }
    // Agent tokens that carried keys, as in `revoke_grant`.
    let carried: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT grant_id FROM e2ee_token_keys WHERE grant_id = ANY($1)",
    )
    .bind(&grants)
    .fetch_all(&mut *conn)
    .await?;
    let mut keyed = Vec::new();
    for grant in carried {
        keyed.extend(crate::agent_tokens::forget(&mut *conn, grant).await?);
    }
    keyed.sort_unstable();
    keyed.dedup();
    Ok(Ended { epoch, keyed })
}

/// Signs `user` out of every device, agent and browser at once, and drops their live
/// connections.
pub async fn sign_out_everywhere(
    state: &AppState,
    user: drusite_model::UserId,
    reason: &str,
) -> Result<(), AuthError> {
    let mut tx = state.db().as_system().await?;
    let ended = end_all(&mut tx, user, reason).await?;
    tx.commit().await?;
    ended.announce(state, user).await;
    Ok(())
}

/// Deletes what has expired. Run now and then by any node.
pub async fn sweep(state: &AppState) -> Result<(), sqlx::Error> {
    let pool = state.db().pool();
    // Agent tokens that ran out: their wraps go, and the keys they could open are replaced.
    // Before the grants below, which take the wraps with them: after 30 days without a sweep both
    // are due at once.
    let mut tx = state
        .db()
        .as_system()
        .await
        .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    let expired: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT k.grant_id FROM e2ee_token_keys k JOIN oauth_grants g ON g.id = k.grant_id
         WHERE g.absolute_expires_at < now() OR g.idle_expires_at < now()
            OR g.revoked_at IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut keyed = Vec::new();
    for grant in expired {
        keyed.extend(crate::agent_tokens::forget(&mut tx, grant).await?);
    }
    tx.commit().await?;
    keyed.sort_unstable();
    keyed.dedup();
    for ws in keyed {
        crate::sync::keywork::nudge(state, ws).await;
    }
    for sql in [
        "DELETE FROM dpop_proofs WHERE expires_at < now()",
        "DELETE FROM access_tokens WHERE expires_at < now()",
        "DELETE FROM auth_challenges WHERE expires_at < now()",
        "DELETE FROM browser_sessions WHERE expires_at < now()",
        "DELETE FROM oauth_codes WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM login_tokens WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM recovery_tokens WHERE expires_at < now() - interval '1 day'",
        "DELETE FROM auth_attempts WHERE at < now() - interval '1 day'",
        // Keep a revoked or expired grant for a while, so the account page can show it.
        "DELETE FROM oauth_grants WHERE (revoked_at < now() - interval '30 days')
             OR absolute_expires_at < now() - interval '30 days'
             OR idle_expires_at < now() - interval '30 days'",
    ] {
        sqlx::query(sql).execute(pool).await?;
    }
    Ok(())
}
