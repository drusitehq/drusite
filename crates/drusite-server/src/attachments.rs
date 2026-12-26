// SPDX-License-Identifier: AGPL-3.0-or-later

//! Attachments over HTTP: `PUT` and `GET /api/v1/workspaces/{ws}/attachments/{blob}`.
//!
//! `blob` is the BLAKE3 hash of the file, as a page's attachment block names it. Uploads are
//! checked against it, so a file can only be stored under its own hash, and storing one twice
//! is harmless. Who may have one is [`crate::files`]'s to say.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use drusite_model::WorkspaceId;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::crypto::WorkspaceKey;
use crate::files::{For, Found};
use crate::policy::{Action, Principal, Resource};
use crate::storage::{BlobId, StorageError};
use crate::sync::store;

pub fn routes(state: &AppState) -> Router<AppState> {
    let limit = usize::try_from(state.config().attachments.max_bytes).unwrap_or(usize::MAX);
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/attachments/{blob}",
            put(upload).get(download),
        )
        .layer(DefaultBodyLimit::max(limit))
}

/// The hash a row is found by: the content hash keyed with one version of the workspace key.
pub(crate) fn lookup(key: &WorkspaceKey, blob: &BlobId) -> String {
    let k = key.derive("drusite 2026 attachment lookup");
    blake3::keyed_hash(&k, blob.as_str().as_bytes())
        .to_hex()
        .to_string()
}

fn parse(blob: &str) -> Result<BlobId, AuthError> {
    BlobId::parse(blob).ok_or_else(|| AuthError::bad("bad_blob", "not an attachment ID"))
}

fn storage(e: StorageError) -> AuthError {
    AuthError::internal(e)
}

/// The row for `blob`, under any version of the workspace's key: its key version and address. It
/// says nothing of who may have the file: [`crate::files::find`] does, and is what to ask.
pub(crate) async fn row_of(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    ws: Uuid,
    blob: &BlobId,
) -> anyhow::Result<Option<(i32, String)>> {
    let newest = state.keys().current(tx, WorkspaceId::from_uuid(ws)).await?;
    let mut lookups = Vec::new();
    for v in 1..=newest.version() {
        let key = state
            .keys()
            .version(tx, WorkspaceId::from_uuid(ws), v)
            .await?;
        lookups.push(lookup(&key, blob));
    }
    Ok(sqlx::query_as(
        "SELECT key_version, address FROM attachments WHERE workspace_id = $1 AND lookup = ANY($2)",
    )
    .bind(ws)
    .bind(&lookups)
    .fetch_optional(&mut *tx)
    .await?)
}

fn allowed(
    state: &AppState,
    auth: &Authenticated,
    role: Option<crate::policy::Role>,
    action: Action,
    ws: Uuid,
) -> bool {
    state.policy().is_allowed(
        &Principal {
            user: auth.user,
            disabled: false,
            role,
            agent: None,
        },
        action,
        &Resource::Workspace(WorkspaceId::from_uuid(ws)),
    )
}

async fn upload(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, blob)): Path<(Uuid, String)>,
    body: Bytes,
) -> Result<StatusCode, AuthError> {
    let blob = parse(&blob)?;
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change notes",
        ));
    }
    if blake3::hash(&body).to_hex().as_str() != blob.as_str() {
        return Err(AuthError::bad(
            "hash_mismatch",
            "the file doesn't match its ID",
        ));
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let role = store::role(&mut tx, ws)
        .await
        .map_err(AuthError::internal)?;
    if !allowed(&state, &auth, role, Action::CreateDocument, ws) {
        // Not a member: as if the workspace weren't there.
        return Err(if role.is_none() {
            AuthError::NotFound
        } else {
            AuthError::Forbidden("forbidden", "you can't add files to this workspace")
        });
    }
    // Being decrypted (docs/phase11.md §8): files come up readable, kept the standard way. (Asked in
    // this transaction: uploads at once mustn't each hold a connection and wait for another.)
    let sealed: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT encryption = 'encrypted' AND converting IS DISTINCT FROM 'decrypting'
                          FROM workspaces WHERE id = $1), false)",
    )
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    if sealed {
        // End-to-end encrypted (docs/phase11.md §7.1): the device sealed the file with a key of
        // its own, and its ID is the hash of those bytes, checked above. Stored as it came.
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM attachments WHERE workspace_id = $1 AND lookup = $2)",
        )
        .bind(ws)
        .bind(blob.as_str())
        .fetch_one(&mut *tx)
        .await?;
        if exists {
            return Ok(StatusCode::NO_CONTENT);
        }
        let address = state
            .blobs()
            .put_sealed(WorkspaceId::from_uuid(ws), &body)
            .await
            .map_err(storage)?;
        sqlx::query(
            "INSERT INTO attachments (workspace_id, lookup, key_version, address, size, created_by)
             VALUES ($1, $2, 0, $3, $4, $5) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(blob.as_str())
        .bind(address.as_str())
        .bind(i64::try_from(body.len()).unwrap_or(i64::MAX))
        .bind(auth.user.as_uuid())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(StatusCode::CREATED);
    }
    if row_of(&state, &mut tx, ws, &blob).await?.is_none() {
        let key = state
            .keys()
            .current(&mut tx, WorkspaceId::from_uuid(ws))
            .await
            .map_err(AuthError::internal)?;
        let address = state.blobs().put(&key, &body).await.map_err(storage)?;
        sqlx::query(
            "INSERT INTO attachments (workspace_id, lookup, key_version, address, size, created_by)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(lookup(&key, &blob))
        .bind(i32::try_from(key.version()).unwrap_or(i32::MAX))
        .bind(address.as_str())
        .bind(i64::try_from(body.len()).unwrap_or(i64::MAX))
        .bind(auth.user.as_uuid())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    // They have it: a page of theirs may show it. The answer says whether it's the first time they
    // sent it, not whether someone else's page has it already.
    Ok(if crate::files::held(&state, ws, &blob, auth.user).await? {
        StatusCode::CREATED
    } else {
        StatusCode::NO_CONTENT
    })
}

async fn download(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, blob)): Path<(Uuid, String)>,
) -> Result<Response, AuthError> {
    let blob = parse(&blob)?;
    // Someone who isn't in the workspace is told nothing of it. A guest reads the files of the pages
    // they were given.
    let (role, _) = crate::access::standing(&state, auth.user, ws).await?;
    if role.is_some() && !allowed(&state, &auth, role, Action::ReadWorkspace, ws) {
        return Err(AuthError::NotFound);
    }
    if role.is_some() && crate::access::is_encrypted(&state, ws).await? {
        let mut tx = state.db().as_user(auth.user).await?;
        let address: Option<String> = sqlx::query_scalar(
            "SELECT address FROM attachments WHERE workspace_id = $1 AND lookup = $2 AND key_version = 0",
        )
        .bind(ws)
        .bind(blob.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        // Without one, it may be a file kept the standard way (its workspace is being converted):
        // the server still opens it, for the device to seal.
        if let Some(address) = address.and_then(|a| BlobId::parse(&a)) {
            let bytes = state
                .blobs()
                .get_sealed(WorkspaceId::from_uuid(ws), &address)
                .await
                .map_err(storage)?;
            return Ok(as_file(bytes));
        }
    }
    Ok(
        match read(&state, For::Person(auth.user), ws, &blob).await? {
            Read::File(bytes) => as_file(bytes),
            Read::Missing => return Err(AuthError::NotFound),
            // Not a 404, which the apps take for an answer: they ask again.
            Read::Later => (
                StatusCode::SERVICE_UNAVAILABLE,
                [
                    (header::RETRY_AFTER, "5"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                axum::Json(serde_json::json!({ "error": "not_ready", "message": NOT_READY })),
            )
                .into_response(),
        },
    )
}

/// Said when a file may be found once the server has looked through the pages from before it kept
/// track of files.
pub(crate) const NOT_READY: &str = "The server is still going through this workspace's pages after an update. Try again in a \
     minute.";

fn as_file(bytes: Bytes) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            // The same ID is always the same file.
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=31536000, immutable"),
            ),
        ],
        bytes,
    )
        .into_response()
}

/// Deletes a readable object stored among the workspace's files, as older servers stored recordings
/// and published files, unless something still uses its address: a file has the address
/// its bytes give it, so another one with the same bytes is the same object.
pub(crate) async fn delete_unused(
    state: &AppState,
    ws: WorkspaceId,
    address: &BlobId,
) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM attachments WHERE workspace_id = $1 AND address = $2)
             OR EXISTS (SELECT 1 FROM published_files
                        WHERE workspace_id = $1 AND address = $2 AND NOT apart)
             OR EXISTS (SELECT 1 FROM meeting_jobs
                        WHERE workspace_id = $1 AND readable = $2)",
    )
    .bind(ws.as_uuid())
    .bind(address.as_str())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if used {
        return Ok(());
    }
    match state.blobs().delete(ws, address).await {
        Ok(()) | Err(StorageError::Store(object_store::Error::NotFound { .. })) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// What [`read`] found.
#[derive(Debug)]
pub(crate) enum Read {
    File(Bytes),
    /// It isn't on the server, or isn't for them.
    Missing,
    /// It may be found later: [`NOT_READY`].
    Later,
}

/// A standard workspace's file, if it may be given to `to`, opened with the workspace's key.
pub(crate) async fn read(
    state: &AppState,
    to: For,
    ws: Uuid,
    blob: &BlobId,
) -> anyhow::Result<Read> {
    let (version, address) = match crate::files::find(state, ws, blob, to).await? {
        Found::File(version, address) => (version, address),
        Found::Missing => return Ok(Read::Missing),
        Found::Later => return Ok(Read::Later),
    };
    let mut tx = state.db().as_system().await?;
    let key = state
        .keys()
        .version(
            &mut tx,
            WorkspaceId::from_uuid(ws),
            u32::try_from(version).unwrap_or(0),
        )
        .await?;
    tx.commit().await?;
    Ok(Read::File(state.blobs().get(&key, &address).await?))
}
