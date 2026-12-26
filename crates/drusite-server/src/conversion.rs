// SPDX-License-Identifier: AGPL-3.0-or-later

//! Converting a workspace (docs/phase11.md §8): turning end-to-end encryption on for a standard
//! workspace, or off again, which is the same process the other way.
//!
//! An owner starts it. From then on the workspace is `encrypted`, `converting` says which way, and
//! each document has its own state, so the work is resumable and edits never stop. Devices do the
//! work (the server can't seal): each pushes a sealed snapshot of a document it has whole (or, to
//! turn it off, a readable one), and the server switches that document's log in one transaction.
//! A device still subscribed to the old kind of a document is told to subscribe again. People's
//! restricted trees are converted by their own devices. When every document is done, the server
//! drops what it no longer needs.
//!
//! - `GET /api/v1/workspaces/{ws}/encryption?checks=files`: where it's up to. An app that doesn't say
//!   it checks files (from before 0.14.1) isn't told while encryption is being turned on: it would
//!   write a file's key wherever someone named the file, and others convert its part.
//! - `POST /api/v1/workspaces/{ws}/encryption` `{to, keys, proof}`: an owner starts it. Turning
//!   it off takes a proof, which the other devices check before they go along (`e2ee_turned_off`).
//! - `POST /api/v1/workspaces/{ws}/encryption/files` `{docs: [{doc, files}]}`: before a device seals
//!   documents, which of the files they name are really there, so that it writes their keys nowhere
//!   else ([`crate::files`]).
//! - `POST /api/v1/workspaces/{ws}/encryption/documents` `{docs, proofs}`: a device's converted
//!   documents.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_e2ee::entry::EntryKind;
use drusite_model::{UserId, WorkspaceId};
use drusite_proto::DocKind;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::e2ee::B64;
use crate::policy::Role;
use crate::storage::BlobId;
use crate::sync::sealed;
use crate::sync::store::{DocError, Writer};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/encryption",
            get(status).post(start),
        )
        .route(
            "/api/v1/workspaces/{ws}/encryption/documents",
            post(documents),
        )
        .route("/api/v1/workspaces/{ws}/encryption/files", post(files))
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

fn doc(e: DocError) -> AuthError {
    match e {
        DocError::Forbidden => AuthError::Forbidden("forbidden", "you can't change this document"),
        DocError::NotFound => AuthError::NotFound,
        DocError::StaleEpoch => AuthError::bad(
            "stale_key",
            "a key here was just replaced: sync, then convert it again",
        ),
        DocError::BadEntry(m) | DocError::Invalid(m) => AuthError::bad("bad_document", m),
        other => internal(other),
    }
}

/// Which way a workspace is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum To {
    Encrypted,
    Standard,
}

async fn state_of(
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<Option<(bool, Option<String>)>, sqlx::Error> {
    sqlx::query_as("SELECT encryption = 'encrypted', converting FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_optional(&mut *conn)
        .await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    user: Uuid,
    name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    /// `standard` or `encrypted`.
    encryption: &'static str,
    /// `encrypting` or `decrypting` while it runs.
    converting: Option<String>,
    documents: i64,
    /// Documents still to do (in the direction it's going).
    documents_left: i64,
    /// Documents in restricted trees still to do: their people's devices do them.
    trees_left: i64,
    /// Files still stored the old way.
    files_left: i64,
    /// Members with no encryption keys yet, asked when they next open it.
    without_keys: Vec<Waiting>,
    /// Agents connected through this server's `/mcp` that can reach it (they lose it).
    agents: Vec<Waiting>,
    /// In an encrypted workspace, the asker's own Ask chats the server still keeps from before:
    /// their device moves them into their sealed document, whenever it next looks.
    chats_left: i64,
    /// Shows a device that someone with the workspace's key turned encryption off, once they did.
    proof: Option<String>,
    /// This server passes such proofs on.
    passes_proofs: bool,
    /// This server says which files are really in a document (`…/encryption/files`).
    checks_files: bool,
}

/// Keeps the proofs a device made that encryption of `ws` was turned off, each for the workspace or
/// a restricted tree of it. Only their form is checked: the server has no key to check more.
async fn keep_proofs(conn: &mut PgConnection, ws: Uuid, proofs: &[B64]) -> Result<(), AuthError> {
    let bad = || AuthError::bad("bad_proof", "that isn't a proof for this workspace");
    for p in proofs {
        if p.0.len() > drusite_e2ee::proof::MAX_LEN {
            return Err(bad());
        }
        let container = drusite_e2ee::proof::container_of(&p.0)
            .map(Uuid::from_bytes)
            .map_err(|_| bad())?;
        let kept = sqlx::query(
            "INSERT INTO e2ee_turned_off (container, workspace_id, proof)
             SELECT $2, $1, $3
             WHERE $2 = $1 OR EXISTS (SELECT 1 FROM documents
                                      WHERE id = $2 AND workspace_id = $1 AND kind = 'tree')
             ON CONFLICT (container) DO UPDATE SET proof = excluded.proof, made_at = now()
                 WHERE e2ee_turned_off.workspace_id = excluded.workspace_id",
        )
        .bind(ws)
        .bind(container)
        .bind(&p.0)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        if kept.rows_affected() == 0 {
            return Err(bad());
        }
    }
    Ok(())
}

/// The proof kept for `container`, if encryption was ever turned off there.
pub(crate) async fn proof_for(
    conn: &mut PgConnection,
    container: Uuid,
) -> Result<Option<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT proof FROM e2ee_turned_off WHERE container = $1")
        .bind(container)
        .fetch_optional(&mut *conn)
        .await
}

/// The proofs kept for `ws` that the person asking has the key to check: the workspace's, for a
/// member, and those of the trees they have (by row-level security).
pub(crate) async fn proofs_of(
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<Vec<Vec<u8>>, sqlx::Error> {
    sqlx::query_scalar("SELECT proof FROM e2ee_turned_off WHERE workspace_id = $1")
        .bind(ws)
        .fetch_all(&mut *conn)
        .await
}

/// What the app asking where converting is up to can do.
#[derive(Debug, Deserialize)]
struct Asker {
    checks: Option<String>,
}

const UPDATE_TO_ENCRYPT: &str = "Update Drusite on this device to turn on end-to-end encryption";

async fn status(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Query(asker): Query<Asker>,
) -> Result<Json<Status>, AuthError> {
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if role.is_none() {
        return Err(AuthError::NotFound);
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let (encrypted, converting) = state_of(&mut tx, ws)
        .await
        .map_err(internal)?
        .ok_or(AuthError::NotFound)?;
    if converting.as_deref() == Some("encrypting") && asker.checks.as_deref() != Some("files") {
        return Err(AuthError::bad("update_app", UPDATE_TO_ENCRYPT));
    }
    let target = converting.as_deref() != Some("decrypting") && encrypted;
    let converting_now = converting.is_some();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*),
                count(*) FILTER (WHERE encrypted <> $2),
                count(*) FILTER (WHERE encrypted <> $2 AND tree_id IS NOT NULL AND kind <> 'account')
         FROM documents WHERE workspace_id = $1 AND kind <> 'account'",
    )
    .bind(ws)
    .bind(target)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let files_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM attachments WHERE workspace_id = $1
           AND (key_version > 0) = $2",
    )
    .bind(ws)
    .bind(target)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let chats_left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ask_conversations
         WHERE workspace_id = $1 AND user_id = $2 AND $3",
    )
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(target)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let without_keys: Vec<(Uuid, Option<String>, String)> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.email FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND NOT EXISTS (SELECT 1 FROM e2ee_account_keys k WHERE k.user_id = m.user_id)",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let resource = crate::auth::oauth::mcp_resource(&state);
    let agents: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT g.id, coalesce(nullif(g.client_name, ''), 'An agent') FROM oauth_grants g
         JOIN workspace_members m ON m.user_id = g.user_id AND m.workspace_id = $1
         WHERE g.revoked_at IS NULL AND g.resource = $2
           AND (g.access->'workspaces' IS NULL OR g.access->'workspaces' = 'null'::jsonb
                OR g.access->'workspaces' ? $1::text)",
    )
    .bind(ws)
    .bind(&resource)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let proof = if !encrypted || converting.as_deref() == Some("decrypting") {
        proof_for(&mut tx, ws).await.map_err(internal)?
    } else {
        None
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(Status {
        proof: proof.map(|p| URL_SAFE_NO_PAD.encode(p)),
        passes_proofs: true,
        checks_files: true,
        encryption: if encrypted { "encrypted" } else { "standard" },
        converting,
        documents: counts.0,
        documents_left: counts.1,
        trees_left: counts.2,
        files_left: if converting_now { files_left } else { 0 },
        without_keys: without_keys
            .into_iter()
            .map(|(user, name, email)| Waiting {
                user,
                name: name
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| email.split('@').next().unwrap_or(&email).to_owned()),
            })
            .collect(),
        agents: agents
            .into_iter()
            .map(|(user, name)| Waiting { user, name })
            .collect(),
        chats_left,
    }))
}

#[derive(Debug)]
struct Start {
    to: To,
    /// Turning it on: the workspace's first key, wrapped to the owner who starts it.
    keys: Vec<drusite_proto::ContainerKey>,
    /// Turning it off: what shows the other devices that someone with the key did.
    proof: Option<B64>,
    /// Turning it on: the app seals a file only where it's really from.
    checks_files: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireKey {
    container: B64,
    epoch: u32,
    account_version: u32,
    wrapped: B64,
}

async fn start(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, AuthError> {
    let keys: Vec<WireKey> = serde_json::from_value(body["keys"].clone()).unwrap_or_default();
    let body = Start {
        to: serde_json::from_value(body["to"].clone())
            .map_err(|_| AuthError::bad("bad_request", "to is encrypted or standard"))?,
        keys: keys
            .into_iter()
            .map(|k| drusite_proto::ContainerKey {
                container: k.container.0,
                epoch: k.epoch,
                account_version: k.account_version,
                wrapped: k.wrapped.0,
                chain: Vec::new(),
                user: Vec::new(),
            })
            .collect(),
        proof: serde_json::from_value(body["proof"].clone()).unwrap_or_default(),
        checks_files: body["checksFiles"] == true,
    };
    if !state.config().e2ee.enabled {
        return Err(AuthError::Forbidden(
            "e2ee_off",
            "this server doesn't offer end-to-end encryption",
        ));
    }
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change workspaces",
        ));
    }
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if role != Some(Role::Owner) {
        return Err(AuthError::Forbidden(
            "forbidden",
            "only the workspace's owners can change its encryption",
        ));
    }
    let proof = match (body.to, &body.proof) {
        (To::Encrypted, _) if !body.checks_files => {
            return Err(AuthError::bad("update_app", UPDATE_TO_ENCRYPT));
        }
        (To::Encrypted, _) => &[][..],
        (To::Standard, Some(p)) => std::slice::from_ref(p),
        // An app from before 0.14: the other devices would stay as they are, and stop syncing.
        (To::Standard, None) => {
            return Err(AuthError::bad(
                "update_app",
                "Update Drusite on this device to turn off end-to-end encryption",
            ));
        }
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // Locked, so a group can't be mapped between the check below and the conversion.
    crate::groups::lock_workspaces(&mut tx, &[ws])
        .await
        .map_err(internal)?;
    let (encrypted, converting) = state_of(&mut tx, ws)
        .await
        .map_err(internal)?
        .ok_or(AuthError::NotFound)?;
    match (body.to, encrypted, converting.as_deref()) {
        (To::Encrypted, false, None) => {
            sealed::create_keys(&mut tx, auth.user, Some(auth.grant.0), ws, &body.keys)
                .await
                .map_err(doc)?;
            sqlx::query(
                "UPDATE workspaces SET encryption = 'encrypted', converting = 'encrypting',
                     server_ai = true WHERE id = $1",
            )
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            // Its server-side features stop: indexing, meeting jobs.
            sqlx::query("DELETE FROM search_queue WHERE workspace_id = $1")
                .bind(ws)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            sqlx::query(
                "UPDATE meeting_jobs SET state = 'cancelled', updated_at = now()
                 WHERE workspace_id = $1 AND state IN ('queued', 'running')",
            )
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        (To::Standard, true, None) => {
            sqlx::query("UPDATE workspaces SET converting = 'decrypting' WHERE id = $1")
                .bind(ws)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        // Turning it back while it runs: the same documents, the other way.
        (To::Standard, true, Some("encrypting")) => {
            sqlx::query("UPDATE workspaces SET converting = 'decrypting' WHERE id = $1")
                .bind(ws)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        // Started by an app from before proofs, or made again: the devices waiting for one go on.
        (To::Standard, true, Some("decrypting")) => {}
        (To::Encrypted, true, Some("decrypting")) => {
            // The same keys go on, so the proof made with them no longer holds.
            sqlx::query("DELETE FROM e2ee_turned_off WHERE workspace_id = $1")
                .bind(ws)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            sqlx::query("UPDATE workspaces SET converting = 'encrypting' WHERE id = $1")
                .bind(ws)
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
        }
        _ => {
            return Err(AuthError::bad(
                "already",
                "the workspace is that way already, or on its way",
            ));
        }
    }
    if body.to == To::Standard {
        // One made encrypted never had a key of the server's, which its documents are kept under now.
        let has_key: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_keys WHERE workspace_id = $1)",
        )
        .bind(ws)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
        if !has_key {
            state
                .keys()
                .create(&mut tx, WorkspaceId::from_uuid(ws))
                .await
                .map_err(internal)?;
        }
    }
    keep_proofs(&mut tx, ws, proof).await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(%ws, to = ?body.to, "workspace conversion started");
    crate::sync::keywork::nudge(&state, ws).await;
    Ok(Json(serde_json::json!({ "status": "started" })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TreeKey {
    account_version: u32,
    wrapped: B64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Converted {
    doc: Uuid,
    /// `workspace`, `page` or `tree`.
    kind: String,
    /// Turning it on: a sealed snapshot of the whole document, through the server's head.
    #[serde(default)]
    entry: Option<B64>,
    /// Turning it off: a readable snapshot, and how far the device had synced.
    #[serde(default)]
    plain: Option<B64>,
    #[serde(default)]
    through_seq: Option<i64>,
    /// A restricted tree converted for the first time: its first key, wrapped to this person.
    #[serde(default)]
    tree_key: Option<TreeKey>,
}

#[derive(Debug, Deserialize)]
struct Batch {
    docs: Vec<Converted>,
    /// Turning it off: the proof made with the keys of these documents' containers.
    #[serde(default)]
    proofs: Vec<B64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchDone {
    done: Vec<Uuid>,
    /// Changed on the server since the device's copy: sync, then send again.
    stale: Vec<Uuid>,
    /// Trees whose first key the server already had: the device's goes, and it waits for key
    /// work to give it the right one.
    rekey: Vec<Uuid>,
    finished: bool,
}

fn kind_of(k: &str) -> Option<DocKind> {
    match k {
        "workspace" => Some(DocKind::Workspace),
        "page" => Some(DocKind::Page),
        "tree" => Some(DocKind::Tree),
        _ => None,
    }
}

/// Whether `user` may rewrite `doc` of `ws`: an editor of the workspace for its own documents, of
/// the tree for a tree and the pages in it.
async fn may_rewrite(
    conn: &mut PgConnection,
    user: UserId,
    role: Option<Role>,
    doc: Uuid,
    tree: Option<Uuid>,
    kind: DocKind,
) -> Result<bool, AuthError> {
    let tree = if kind == DocKind::Tree {
        Some(doc)
    } else {
        tree
    };
    match tree {
        Some(t) => Ok(crate::access::tree_role(conn, t, user, role.is_some())
            .await?
            .as_deref()
            == Some("editor")),
        None => Ok(matches!(role, Some(Role::Owner | Role::Editor))),
    }
}

/// Files of a document.
#[derive(Debug, Serialize, Deserialize)]
struct FilesOf {
    doc: Uuid,
    files: Vec<String>,
    /// In an answer: those the server can't say yet.
    #[serde(default, skip_deserializing)]
    later: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Files {
    docs: Vec<FilesOf>,
}

/// The most files asked about at once.
const MAX_FILES: usize = 5000;

async fn files(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(asked): Json<Files>,
) -> Result<Json<Files>, AuthError> {
    crate::access::standing(&state, auth.user, ws).await?;
    let pairs: Vec<(Uuid, BlobId)> = asked
        .docs
        .iter()
        .flat_map(|d| {
            d.files
                .iter()
                .filter_map(|f| Some((d.doc, BlobId::parse(f)?)))
        })
        .take(MAX_FILES + 1)
        .collect();
    if pairs.len() > MAX_FILES || asked.docs.len() > MAX_FILES {
        return Err(AuthError::bad("too_many", "at most 5000 files at once"));
    }
    let placed = crate::files::placed(&state, ws, auth.user, &pairs)
        .await
        .map_err(internal)?;
    let docs = asked
        .docs
        .into_iter()
        .map(|d| {
            let (files, rest): (Vec<_>, Vec<_>) = d
                .files
                .into_iter()
                .partition(|f| placed.there.contains(&(d.doc, f.clone())));
            FilesOf {
                doc: d.doc,
                files,
                later: if placed.later { rest } else { Vec::new() },
            }
        })
        .collect();
    Ok(Json(Files { docs }))
}

async fn documents(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(batch): Json<Batch>,
) -> Result<Json<BatchDone>, AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change notes",
        ));
    }
    if batch.docs.len() > 100 || batch.proofs.len() > 101 {
        return Err(AuthError::bad("too_many", "at most 100 documents at once"));
    }
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    // Which files are on them is found while they can still be read: until the workspace is done,
    // the files kept the standard way are still given out.
    let docs: Vec<Uuid> = batch.docs.iter().map(|c| c.doc).collect();
    crate::files::look_if_due(&state, ws, &docs)
        .await
        .map_err(internal)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let (_, converting) = state_of(&mut tx, ws)
        .await
        .map_err(internal)?
        .ok_or(AuthError::NotFound)?;
    let encrypting = match converting.as_deref() {
        Some("encrypting") => true,
        Some("decrypting") => false,
        _ => {
            return Err(AuthError::bad(
                "not_converting",
                "this workspace isn't being converted",
            ));
        }
    };
    // Whoever may rewrite something here may say so for it, and nothing else (checked below).
    let mut proofs = Vec::new();
    let mut done = Vec::new();
    let mut stale = Vec::new();
    let mut rekey = Vec::new();
    for c in &batch.docs {
        let kind = kind_of(&c.kind).ok_or_else(|| AuthError::bad("bad_kind", "no such kind"))?;
        let row: Option<(String, Option<Uuid>, bool, i64)> = sqlx::query_as(
            "SELECT kind, tree_id, encrypted, head_seq FROM documents
             WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
        )
        .bind(c.doc)
        .bind(ws)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        let Some((stored, tree, sealed_now, head)) = row else {
            return Err(AuthError::NotFound);
        };
        let expected = match kind {
            DocKind::Workspace => "workspace",
            DocKind::Tree => "tree",
            _ => "page",
        };
        if stored != expected || (kind == DocKind::Workspace && c.doc != ws) {
            return Err(AuthError::bad("bad_kind", "that document is another kind"));
        }
        if sealed_now == encrypting {
            done.push(c.doc);
            continue;
        }
        if !may_rewrite(&mut tx, auth.user, role, c.doc, tree, kind).await? {
            return Err(AuthError::Forbidden(
                "forbidden",
                "only someone who can edit a document converts it",
            ));
        }
        if encrypting {
            // A tree's own key, the first time one of its documents is converted.
            let container = if kind == DocKind::Tree {
                Some(c.doc)
            } else {
                tree
            };
            if let Some(t) = container
                && c.tree_key.is_some()
                && sealed::current_epoch(&mut tx, t)
                    .await
                    .map_err(doc)?
                    .is_some()
            {
                rekey.push(t);
                continue;
            }
            if let Some(t) = container
                && sealed::current_epoch(&mut tx, t)
                    .await
                    .map_err(doc)?
                    .is_none()
            {
                let key = c.tree_key.as_ref().ok_or_else(|| {
                    AuthError::bad("needs_tree_key", "this tree needs its first key")
                })?;
                sealed::create_container_key(
                    &mut tx,
                    auth.user,
                    Some(auth.grant.0),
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
            }
            let bytes = c
                .entry
                .as_ref()
                .ok_or_else(|| AuthError::bad("no_entry", "a sealed snapshot, to encrypt"))?;
            let entry = sealed::check(
                &mut tx,
                auth.user,
                Some(auth.grant.0),
                c.doc,
                ws,
                kind,
                &bytes.0,
            )
            .await
            .map_err(doc)?;
            if entry.header.kind != EntryKind::Snapshot {
                return Err(AuthError::bad(
                    "not_snapshot",
                    "a whole document, as a snapshot",
                ));
            }
            if i64::try_from(entry.header.through_seq).ok() != Some(head) {
                stale.push(c.doc);
                continue;
            }
            switch(&mut tx, ws, c.doc, head, &bytes.0, auth.grant.0, true).await?;
        } else {
            // The proof for the container it's in goes with the document.
            let container = if kind == DocKind::Tree {
                c.doc
            } else {
                tree.unwrap_or(ws)
            };
            if !proofs.contains(&container) {
                proofs.push(container);
            }
            let (Some(plain), Some(through)) = (&c.plain, c.through_seq) else {
                return Err(AuthError::bad(
                    "no_snapshot",
                    "a readable snapshot and how far it reaches, to decrypt",
                ));
            };
            if through != head {
                stale.push(c.doc);
                continue;
            }
            // Readable again: the server seals it with its own key, as any standard document. It's
            // everyone's changes, whoever converts it.
            switch(&mut tx, ws, c.doc, head, &[], auth.grant.0, false).await?;
            crate::sync::store::append_converted(
                &state,
                &mut tx,
                auth.user,
                Writer::app(auth.grant.0),
                c.doc,
                ws,
                &plain.0,
            )
            .await
            .map_err(doc)?;
        }
        done.push(c.doc);
    }
    let given: Vec<B64> = batch
        .proofs
        .into_iter()
        .filter(|p| {
            drusite_e2ee::proof::container_of(&p.0)
                .is_ok_and(|c| proofs.contains(&Uuid::from_bytes(c)))
        })
        .collect();
    keep_proofs(&mut tx, ws, &given).await?;
    let finished = finish(&state, &mut tx, ws, encrypting).await?;
    tx.commit().await.map_err(internal)?;
    if !done.is_empty() {
        // Whoever has these documents open subscribes again, the new way.
        crate::sync::keywork::nudge(&state, ws).await;
    }
    Ok(Json(BatchDone {
        done,
        stale,
        rekey,
        finished,
    }))
}

/// Replaces a document's log: with a sealed snapshot, or (to decrypt) with nothing, for the
/// readable snapshot to follow.
async fn switch(
    conn: &mut PgConnection,
    ws: Uuid,
    doc: Uuid,
    head: i64,
    sealed: &[u8],
    grant: Uuid,
    encrypted: bool,
) -> Result<(), AuthError> {
    sqlx::query("DELETE FROM document_updates WHERE doc_id = $1")
        .bind(doc)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM document_snapshots WHERE doc_id = $1")
        .bind(doc)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    if encrypted {
        sqlx::query(
            "INSERT INTO document_snapshots (doc_id, workspace_id, through_seq, data, made_by)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(doc)
        .bind(ws)
        .bind(head)
        .bind(sealed)
        .bind(grant)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    }
    sqlx::query(
        "UPDATE documents SET encrypted = $2, snapshot_seq = $3, known_version = '',
             files_due = NULL, files_before = NULL, updated_at = now() WHERE id = $1",
    )
    .bind(doc)
    .bind(encrypted)
    .bind(head)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Ends the conversion once every document is done: the server drops what it no longer needs,
/// files kept the old way among it (each page's files were converted before its snapshot was).
/// Returns whether it's over.
async fn finish(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    encrypting: bool,
) -> Result<bool, AuthError> {
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM documents
         WHERE workspace_id = $1 AND kind <> 'account' AND encrypted <> $2",
    )
    .bind(ws)
    .bind(encrypting)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    if left > 0 {
        return Ok(false);
    }
    if encrypting {
        // The server isn't to know any more which pages show the same file.
        for q in [
            "DELETE FROM file_places WHERE workspace_id = $1",
            "DELETE FROM file_holders WHERE workspace_id = $1",
        ] {
            sqlx::query(q)
                .bind(ws)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
        }
    }
    let old: Vec<String> = sqlx::query_scalar(
        "DELETE FROM attachments WHERE workspace_id = $1 AND (key_version > 0) = $2
         RETURNING address",
    )
    .bind(ws)
    .bind(encrypting)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    for address in old.iter().filter_map(|a| crate::storage::BlobId::parse(a)) {
        if let Err(e) = state
            .blobs()
            .delete(WorkspaceId::from_uuid(ws), &address)
            .await
        {
            tracing::warn!(%ws, error = %e, "an old copy of a file wasn't deleted");
        }
    }
    if encrypting {
        // Nothing here is readable now: what the server kept to read it goes. Each person's Ask
        // chats stay until their own device moves them into their sealed document (§6.3), however
        // long it's away: `status` goes on saying there are some.
        for q in [
            "DELETE FROM search_blocks WHERE workspace_id = $1",
            "DELETE FROM search_embeddings WHERE workspace_id = $1",
            "UPDATE workspaces SET converting = NULL WHERE id = $1",
        ] {
            sqlx::query(q)
                .bind(ws)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
        }
    } else {
        // Standard again: its keys and its people's own documents go.
        for q in [
            "DELETE FROM e2ee_container_epochs WHERE workspace_id = $1",
            "DELETE FROM documents WHERE workspace_id = $1 AND kind = 'account'",
            "DELETE FROM published_copies WHERE workspace_id = $1",
            "UPDATE workspaces SET encryption = 'standard', converting = NULL, server_ai = false
             WHERE id = $1",
            // Its mappings are applied again: whoever was waiting for an owner's approval
            // (DRU-15) is simply a member now, as in any standard workspace.
            "UPDATE group_mappings SET version = version + 1 WHERE workspace_id = $1",
        ] {
            sqlx::query(q)
                .bind(ws)
                .execute(&mut *conn)
                .await
                .map_err(internal)?;
        }
    }
    tracing::info!(%ws, encrypted = encrypting, "workspace conversion finished");
    Ok(true)
}
