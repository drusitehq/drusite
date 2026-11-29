// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who can reach a page that isn't for the whole workspace: private pages, pages shared with
//! some members, and pages shared with guests from outside.
//!
//! Such a page is listed in a **tree** document of its own (with the pages inside it) instead
//! of the workspace document, so a member who can't see it never receives even its title. The
//! tree's ID is its top page's. `page_access` says who has a tree: people by name, or every
//! member (for a workspace page that's also shared with guests). The server checks it on every
//! subscription, and Postgres again through row-level security.

use drusite_model::UserId;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::AuthError;
use crate::policy::Role;

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// Whether `ws` lets pages be shared with guests: its owners' setting, and the server's.
pub(crate) async fn guests_allowed(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<bool, AuthError> {
    if !state.config().workspaces.guests {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT allow_guests FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)
}

/// Records `user` as a guest of `ws`.
pub(crate) async fn add_guest(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
) -> Result<(), AuthError> {
    sqlx::query(
        "INSERT INTO workspace_guests (workspace_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// The tree a page is listed in: its own tree document's ID, or `None` for the workspace's.
pub(crate) async fn tree_of(
    conn: &mut PgConnection,
    page: Uuid,
) -> Result<Option<Uuid>, AuthError> {
    let row: Option<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT kind, tree_id FROM documents WHERE id = $1")
            .bind(page)
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?;
    Ok(match row {
        Some((kind, _)) if kind == "tree" => Some(page),
        Some((_, tree)) => tree,
        None => None,
    })
}

/// Gives `user` the tree `page` is in, as `role` (`editor` or `viewer`; an owner's invitation
/// role counts as editor). A page still in the workspace tree has to be moved to a tree of its
/// own first (the apps do that before sharing it with someone outside); for a member that's not
/// needed: they already see it.
pub(crate) async fn grant(
    conn: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
    user: Uuid,
    role: &str,
) -> Result<(), AuthError> {
    let role = if role == "viewer" { "viewer" } else { "editor" };
    let Some(tree) = tree_of(conn, page).await? else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role) VALUES ($1, $2, $3, $4)
         ON CONFLICT (tree_id, user_id) WHERE user_id IS NOT NULL DO UPDATE SET role = excluded.role",
    )
    .bind(tree)
    .bind(ws)
    .bind(user)
    .bind(role)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Whether `user` (with `role` in the workspace, if a member) may share `page` with others:
/// an owner or editor of the workspace for its pages, or an editor of the page's tree. Guests
/// and viewers can't, and nobody shares further than the workspace allows.
pub(crate) async fn check_may_share(
    state: &AppState,
    user: UserId,
    _ws: Uuid,
    role: Role,
    page: Option<Uuid>,
) -> Result<(), AuthError> {
    let Some(page) = page else {
        return Ok(());
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let tree = tree_of(&mut tx, page).await?;
    let ok = match tree {
        None => matches!(role, Role::Owner | Role::Editor),
        Some(tree) => {
            let mine: Option<String> = sqlx::query_scalar(
                "SELECT role FROM page_access WHERE tree_id = $1 AND user_id = $2",
            )
            .bind(tree)
            .bind(user.as_uuid())
            .fetch_optional(&mut *tx)
            .await
            .map_err(internal)?;
            mine.as_deref() == Some("editor")
        }
    };
    tx.commit().await.map_err(internal)?;
    if ok {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "may_not_share",
            "only people who can edit this page can share it",
        ))
    }
}

/// Everyone who can reach the tree `page` is in hears that it changed (it was shared, or taken
/// away), so their devices sync it, or drop it.
pub(crate) async fn changed(state: &AppState, ws: Uuid, page: Uuid) {
    let people: Result<Vec<Uuid>, AuthError> = async {
        let mut tx = state.db().as_system().await.map_err(internal)?;
        let tree = tree_of(&mut tx, page).await?;
        let people: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM page_access WHERE tree_id = $1 AND user_id IS NOT NULL
             UNION SELECT user_id FROM workspace_members WHERE workspace_id = $2",
        )
        .bind(tree)
        .bind(ws)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(people)
    }
    .await;
    for user in people.unwrap_or_default() {
        crate::members::notify_member(state, UserId::from_uuid(user)).await;
    }
}
