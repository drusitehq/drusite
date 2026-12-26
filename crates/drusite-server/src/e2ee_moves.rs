// SPDX-License-Identifier: AGPL-3.0-or-later

//! Moving a page in an encrypted workspace (docs/phase11.md §5.3): between the workspace's own
//! tree and a restricted one (Private, or shared with chosen people and guests).
//!
//! The server can't edit the workspace's documents, so the device makes the move and sends it
//! all at once: the workspace document's change, the tree's (or a new tree's first snapshot and
//! its key, wrapped to the mover), and a fresh snapshot of each moved page sealed under the key
//! of where it's going. The server checks each sealed entry as it checks any push, applies
//! everything in one transaction, and deletes the pages' old logs, so it never keeps a page under
//! a key people who just lost access hold. Everyone who could reach either side reconnects and
//! syncs the result.
//!
//! `POST /api/v1/workspaces/{ws}/pages/{page}/move-sealed`

use axum::Json;
use axum::extract::{Path, State};
use drusite_e2ee::entry::EntryKind;
use drusite_model::UserId;
use drusite_proto::DocKind;
use serde::Deserialize;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::e2ee::B64;
use crate::policy::Role;
use crate::sync::sealed;
use crate::sync::store::{DocError, Writer};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SealedMove {
    /// `private`, `shared` (a tree every member has too, for sharing with guests) or `workspace`.
    to: String,
    /// For `shared`: what every member may do (`editor` or `viewer`).
    everyone: Option<String>,
    /// For `private` and `shared`: the new tree's ID.
    tree: Option<Uuid>,
    /// The workspace document's change (the entry taken out of it, or put back).
    workspace_update: B64,
    /// The change to the tree the page leaves, when it leaves one.
    from_tree_update: Option<B64>,
    /// The new tree's first snapshot.
    tree_create: Option<B64>,
    /// The new tree's first key, wrapped to the mover.
    tree_key: Option<TreeKey>,
    /// Each moved page (the page and its subpages): a snapshot sealed under the new key.
    pages: Vec<MovedPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TreeKey {
    account_version: u32,
    wrapped: B64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MovedPage {
    page: Uuid,
    snapshot: B64,
}

fn doc(e: DocError) -> AuthError {
    match e {
        DocError::Forbidden => AuthError::Forbidden("may_not_move", "you can't move this page"),
        DocError::NotFound => AuthError::NotFound,
        DocError::StaleEpoch => AuthError::bad(
            "stale_key",
            "a key here was just replaced: wait for your device to sync, then move it again",
        ),
        DocError::BadEntry(m) | DocError::Invalid(m) => AuthError::bad("bad_move", m),
        other => AuthError::internal(anyhow::anyhow!("{other}")),
    }
}

/// A page snapshot that replaces its whole log, under the key of where it's going.
async fn replace_log(
    conn: &mut PgConnection,
    user: UserId,
    grant: Uuid,
    ws: Uuid,
    page: Uuid,
    bytes: &[u8],
) -> Result<(), AuthError> {
    let entry = sealed::check(conn, user, Some(grant), page, ws, DocKind::Page, bytes)
        .await
        .map_err(doc)?;
    if entry.header.kind != EntryKind::Snapshot {
        return Err(AuthError::bad(
            "bad_move",
            "a moved page goes as a snapshot",
        ));
    }
    let head: i64 = sqlx::query_scalar("SELECT head_seq FROM documents WHERE id = $1 FOR UPDATE")
        .bind(page)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| doc(e.into()))?;
    if i64::try_from(entry.header.through_seq).ok() != Some(head) {
        return Err(AuthError::bad(
            "not_synced",
            "this device hasn't synced the page yet: try again in a moment",
        ));
    }
    sqlx::query(
        "INSERT INTO document_snapshots (doc_id, workspace_id, through_seq, data, made_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (doc_id) DO UPDATE
             SET through_seq = excluded.through_seq, data = excluded.data, made_by = excluded.made_by,
                 previous_through = NULL, previous_data = NULL, created_at = now()",
    )
    .bind(page)
    .bind(ws)
    .bind(head)
    .bind(bytes)
    .bind(grant)
    .execute(&mut *conn)
    .await
    .map_err(|e| doc(e.into()))?;
    // The old log was sealed under the key of where it was: gone, not kept.
    sqlx::query("DELETE FROM document_updates WHERE doc_id = $1")
        .bind(page)
        .execute(&mut *conn)
        .await
        .map_err(|e| doc(e.into()))?;
    sqlx::query("UPDATE documents SET snapshot_seq = $2, updated_at = now() WHERE id = $1")
        .bind(page)
        .bind(head)
        .execute(&mut *conn)
        .await
        .map_err(|e| doc(e.into()))?;
    Ok(())
}

pub(crate) async fn move_sealed(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(m): Json<SealedMove>,
) -> Result<Json<serde_json::Value>, AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change notes",
        ));
    }
    if !crate::access::is_encrypted(&state, ws).await? {
        return Err(AuthError::bad(
            "not_encrypted",
            "this workspace isn't end-to-end encrypted",
        ));
    }
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if !matches!(role, Some(Role::Owner | Role::Editor)) {
        return Err(AuthError::Forbidden(
            "may_not_move",
            "only members who can edit can move pages",
        ));
    }
    let user = auth.user;
    let grant = auth.grant.0;
    let writer = Writer::app(grant);
    let mut tx = state.db().as_system().await.map_err(|e| doc(e.into()))?;
    let from = crate::access::tree_in(&mut tx, ws, page).await?;
    if let Some(t) = from {
        let mine = crate::access::tree_role(&mut tx, t, user, true).await?;
        if mine.as_deref() != Some("editor") {
            return Err(AuthError::Forbidden(
                "may_not_move",
                "only people who can edit this page can move it",
            ));
        }
    }
    let to = match m.to.as_str() {
        "workspace" => None,
        "private" | "shared" => Some(
            m.tree
                .ok_or_else(|| AuthError::bad("bad_move", "a new tree needs its ID"))?,
        ),
        _ => {
            return Err(AuthError::bad(
                "bad_target",
                "a page moves to private, shared or workspace",
            ));
        }
    };
    if to == from {
        return Err(AuthError::bad("bad_move", "the page is there already"));
    }
    if !m.pages.iter().any(|p| p.page == page) {
        return Err(AuthError::bad(
            "bad_move",
            "the page itself must be among the pages moved",
        ));
    }
    // Every page moved is where the page is now.
    for p in &m.pages {
        let at: Option<(Uuid, Option<Uuid>, bool)> =
            sqlx::query_as("SELECT workspace_id, tree_id, encrypted FROM documents WHERE id = $1 AND kind = 'page'")
                .bind(p.page)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| doc(e.into()))?;
        match at {
            Some((w, t, true)) if w == ws && t == from => {}
            _ => {
                return Err(AuthError::bad(
                    "bad_move",
                    "a page in the move isn't with the page",
                ));
            }
        }
    }

    if m.to == "private" {
        let pages: Vec<Uuid> = m.pages.iter().map(|p| p.page).collect();
        crate::access::revoke_page_invites(&mut tx, ws, &pages).await?;
    }

    // The workspace document, and the tree the page leaves.
    sealed::append(
        &mut tx,
        user,
        writer,
        ws,
        ws,
        DocKind::Workspace,
        &m.workspace_update.0,
        None,
    )
    .await
    .map_err(doc)?;
    if let Some(t) = from {
        let update = m
            .from_tree_update
            .as_ref()
            .ok_or_else(|| AuthError::bad("bad_move", "leaving a tree changes it too"))?;
        sealed::append(&mut tx, user, writer, t, ws, DocKind::Tree, &update.0, None)
            .await
            .map_err(doc)?;
    }

    // A new tree: its document, its first key (the mover's), and who has it.
    if let Some(t) = to {
        let create = m
            .tree_create
            .as_ref()
            .ok_or_else(|| AuthError::bad("bad_move", "a new tree needs its first snapshot"))?;
        let key = m
            .tree_key
            .as_ref()
            .ok_or_else(|| AuthError::bad("bad_move", "a new tree needs its first key"))?;
        let inserted = sqlx::query(
            "INSERT INTO documents (id, workspace_id, kind, created_by, encrypted)
             VALUES ($1, $2, 'tree', $3, true) ON CONFLICT DO NOTHING",
        )
        .bind(t)
        .bind(ws)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(|e| doc(e.into()))?;
        if inserted.rows_affected() == 0 {
            return Err(AuthError::bad("bad_move", "that tree exists already"));
        }
        sealed::create_container_key(
            &mut tx,
            user,
            Some(grant),
            ws,
            t,
            &drusite_proto::ContainerKey {
                container: t.as_bytes().to_vec(),
                epoch: 1,
                account_version: key.account_version,
                wrapped: key.wrapped.0.clone(),
                chain: Vec::new(),
                user: Vec::new(),
            },
        )
        .await
        .map_err(doc)?;
        sqlx::query(
            "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
             VALUES ($1, $2, $3, 'editor', 'editor', $3)",
        )
        .bind(t)
        .bind(ws)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(|e| doc(e.into()))?;
        if m.to == "shared" {
            let everyone = if m.everyone.as_deref() == Some("viewer") {
                "viewer"
            } else {
                "editor"
            };
            sqlx::query(
                "INSERT INTO page_access (tree_id, workspace_id, user_id, role, added_by)
                 VALUES ($1, $2, NULL, $3, $4)",
            )
            .bind(t)
            .bind(ws)
            .bind(everyone)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(|e| doc(e.into()))?;
        }
        sealed::append(&mut tx, user, writer, t, ws, DocKind::Tree, &create.0, None)
            .await
            .map_err(doc)?;
    }

    // The pages: listed where they're going, each log replaced by a snapshot under its new key.
    for p in &m.pages {
        sqlx::query("UPDATE documents SET tree_id = $2 WHERE id = $1")
            .bind(p.page)
            .bind(to)
            .execute(&mut *tx)
            .await
            .map_err(|e| doc(e.into()))?;
        replace_log(&mut tx, user, grant, ws, p.page, &p.snapshot.0).await?;
    }

    // Who could reach either side hears of it.
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_members WHERE workspace_id = $1
         UNION SELECT user_id FROM page_access WHERE workspace_id = $1 AND user_id IS NOT NULL",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| doc(e.into()))?;
    // No key needs replacing: the moved pages' logs under the old key are gone, and the people
    // still in the tree they left keep what's left in it.
    tx.commit().await.map_err(|e| doc(e.into()))?;
    crate::sync::keywork::tell(&state, &people).await;
    tracing::info!(%ws, %page, pages = m.pages.len(), "moved in an encrypted workspace");
    Ok(Json(serde_json::json!({ "tree": to })))
}
