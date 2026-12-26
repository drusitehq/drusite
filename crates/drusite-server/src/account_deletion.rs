// SPDX-License-Identifier: AGPL-3.0-or-later

//! Deleting your own account (docs/phase11.md §14, item 8), from Settings → Account.
//!
//! What goes: the account, every sign-in (devices and agents), its keys and every
//! wrap made to it, its AI providers, its Ask chats, and the workspaces only it was in (as a
//! workspace's deletion does, at once rather than after 30 days). What stays: the workspaces it
//! shared with others and what it wrote there, which belong to the workspace. Those it left have
//! their keys replaced, as when someone is removed (§5.5), so nothing written after can be read
//! with anything it held. The same for pages shared with it as a guest.
//!
//! It's refused while the account is the last owner of a workspace that has other members: an
//! owner makes someone else one first, or deletes the workspace.

use axum::extract::State;
use axum::{Json, Router, routing::get};
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::tokens::{self, GrantId};
use crate::auth::{AuthError, Authenticated};

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/account/deletion",
        get(check).delete(delete_account),
    )
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// What deleting would do, for the confirmation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Workspaces only this account is in: deleted with it.
    pub deleted: Vec<Uuid>,
    /// Workspaces it leaves; their keys are replaced if they're encrypted.
    pub left: Vec<Uuid>,
    /// Workspaces where it's the last owner and others are members: it can't be deleted yet.
    pub last_owner: Vec<Uuid>,
}

#[derive(Debug, Deserialize)]
struct Confirm {
    /// The account's email, typed again.
    email: String,
}

/// Only the person, from one of their own apps: not an agent's token.
async fn only_the_person(state: &AppState, auth: &Authenticated) -> Result<(), AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change the account",
        ));
    }
    let resource: Option<Option<String>> =
        sqlx::query_scalar("SELECT resource FROM oauth_grants WHERE id = $1")
            .bind(auth.grant.0)
            .fetch_optional(state.db().pool())
            .await
            .map_err(internal)?;
    if matches!(resource, Some(Some(_))) {
        return Err(AuthError::Forbidden(
            "agent",
            "only you can delete your account, from one of your own apps",
        ));
    }
    Ok(())
}

/// Sorts the account's workspaces into those it would delete, leave, or must hand over first.
pub async fn plan(conn: &mut PgConnection, user: Uuid) -> Result<Plan, sqlx::Error> {
    let rows: Vec<(Uuid, String, i64, i64)> = sqlx::query_as(
        "SELECT m.workspace_id, m.role,
                (SELECT count(*) FROM workspace_members o WHERE o.workspace_id = m.workspace_id),
                (SELECT count(*) FROM workspace_members o
                 WHERE o.workspace_id = m.workspace_id AND o.role = 'owner')
         FROM workspace_members m WHERE m.user_id = $1
         ORDER BY m.added_at",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Plan {
        deleted: Vec::new(),
        left: Vec::new(),
        last_owner: Vec::new(),
    };
    for (ws, role, members, owners) in rows {
        if members <= 1 {
            out.deleted.push(ws);
        } else if role == "owner" && owners <= 1 {
            out.last_owner.push(ws);
        } else {
            out.left.push(ws);
        }
    }
    Ok(out)
}

async fn check(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Plan>, AuthError> {
    only_the_person(&state, &auth).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let plan = plan(&mut tx, *auth.user.as_uuid())
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(plan))
}

async fn delete_account(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(confirm): Json<Confirm>,
) -> Result<Json<serde_json::Value>, AuthError> {
    only_the_person(&state, &auth).await?;
    let user = *auth.user.as_uuid();
    let email: Option<String> = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(user)
        .fetch_optional(state.db().pool())
        .await
        .map_err(internal)?;
    let Some(email) = email else {
        return Err(AuthError::NotFound);
    };
    if !email.trim().eq_ignore_ascii_case(confirm.email.trim()) {
        return Err(AuthError::bad(
            "confirm",
            "type your account's email to confirm",
        ));
    }

    crate::files::settle_all_of(&state, auth.user)
        .await
        .map_err(internal)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // Memberships can't change under it: their groups aren't applied meanwhile, and nobody
    // in their workspaces changes roles (so the owners counted stay counted).
    crate::groups::lock_person(&mut tx, user)
        .await
        .map_err(internal)?;
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let theirs: Vec<Uuid> =
        sqlx::query_scalar("SELECT workspace_id FROM workspace_members WHERE user_id = $1")
            .bind(user)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
    crate::groups::lock_workspaces(&mut tx, &theirs)
        .await
        .map_err(internal)?;
    let plan = plan(&mut tx, user).await.map_err(internal)?;
    if !plan.last_owner.is_empty() {
        return Err(AuthError::bad(
            "last_owner",
            "you're the last owner of a workspace others are in: make someone else an owner, \
             or delete the workspace, first",
        ));
    }
    let grants: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM oauth_grants WHERE user_id = $1")
        .bind(user)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
    // Pages shared with it in workspaces it isn't a member of: their trees get new keys.
    let guest_trees: Vec<Uuid> = sqlx::query_scalar(
        "SELECT p.tree_id FROM page_access p
         WHERE p.user_id = $1
           AND NOT EXISTS (SELECT 1 FROM workspace_members m
                           WHERE m.workspace_id = p.workspace_id AND m.user_id = $1)",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut nudge = Vec::new();
    for tree in &guest_trees {
        crate::sync::keywork::tree_rotation_due(&mut tx, *tree)
            .await
            .map_err(internal)?;
    }
    for ws in &plan.left {
        crate::members::remove_in(&mut tx, *ws, user).await?;
        if crate::sync::keywork::rotation_due(&mut tx, *ws)
            .await
            .map_err(internal)?
        {
            nudge.push(*ws);
        }
    }
    let guest_workspaces: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT workspace_id FROM page_access WHERE tree_id = ANY ($1)",
    )
    .bind(&guest_trees)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    nudge.extend(guest_workspaces);
    // Its own workspaces go now, with their documents, files' records, history and keys.
    sqlx::query("DELETE FROM workspaces WHERE id = ANY ($1)")
        .bind(&plan.deleted)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    // Everything else that's only its own goes with the account row.
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    // Its live connections end; the grants went with the account, so the revocations only
    // clear whatever a node still has cached.
    for grant in grants {
        let _ = tokens::revoke_grant(&state, GrantId(grant), "account deleted").await;
    }
    crate::members::notify_member(&state, UserId::from_uuid(user)).await;
    nudge.sort_unstable();
    nudge.dedup();
    for ws in &nudge {
        crate::sync::keywork::nudge(&state, *ws).await;
    }
    tracing::info!(
        deleted = plan.deleted.len(),
        left = plan.left.len(),
        "account deleted"
    );
    Ok(Json(serde_json::json!({
        "status": "deleted",
        "deletedWorkspaces": plan.deleted,
    })))
}
