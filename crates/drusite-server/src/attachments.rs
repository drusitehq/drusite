// SPDX-License-Identifier: AGPL-3.0-or-later

//! Attachments over HTTP: `PUT` and `GET /api/v1/workspaces/{ws}/attachments/{blob}`.
//!
//! `blob` is the BLAKE3 hash of the file, as a page's attachment block names it. Uploads are
//! checked against it, so a file can only be stored under its own hash, and storing one twice
//! is harmless.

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
fn lookup(key: &WorkspaceKey, blob: &BlobId) -> String {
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

/// [`find`], for the public host, whose callers have checked the file is on a published page.
pub(crate) async fn find_blob(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    ws: Uuid,
    blob: &BlobId,
) -> anyhow::Result<Option<(i32, String)>> {
    find(state, tx, ws, blob)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// The row for `blob`, under any version of the workspace's key: its key version and address.
async fn find(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    ws: Uuid,
    blob: &BlobId,
) -> Result<Option<(i32, String)>, AuthError> {
    let newest = state
        .keys()
        .current(tx, WorkspaceId::from_uuid(ws))
        .await
        .map_err(AuthError::internal)?;
    let mut lookups = Vec::new();
    for v in 1..=newest.version() {
        let key = state
            .keys()
            .version(tx, WorkspaceId::from_uuid(ws), v)
            .await
            .map_err(AuthError::internal)?;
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
    // Being decrypted (docs/phase11.md §8): files come up readable, kept the standard way.
    let decrypting: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT converting = 'decrypting' FROM workspaces WHERE id = $1), false)",
    )
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    if !decrypting && crate::access::is_encrypted(&state, ws).await? {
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
    if find(&state, &mut tx, ws, &blob).await?.is_some() {
        return Ok(StatusCode::NO_CONTENT);
    }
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
    tx.commit().await?;
    Ok(StatusCode::CREATED)
}

async fn download(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, blob)): Path<(Uuid, String)>,
) -> Result<Response, AuthError> {
    let blob = parse(&blob)?;
    let mut tx = state.db().as_user(auth.user).await?;
    let role = store::role(&mut tx, ws)
        .await
        .map_err(AuthError::internal)?;
    if !allowed(&state, &auth, role, Action::ReadWorkspace, ws) {
        return Err(AuthError::NotFound);
    }
    if crate::access::is_encrypted(&state, ws).await? {
        let address: Option<String> = sqlx::query_scalar(
            "SELECT address FROM attachments WHERE workspace_id = $1 AND lookup = $2 AND key_version = 0",
        )
        .bind(ws)
        .bind(blob.as_str())
        .fetch_optional(&mut *tx)
        .await?;
        // A file kept the standard way (its workspace is being converted): the server still
        // opens it, for the device to seal.
        let Some(address) = address.and_then(|a| BlobId::parse(&a)) else {
            return standard_download(&state, tx, ws, &blob).await;
        };
        tx.commit().await?;
        let bytes = state
            .blobs()
            .get_sealed(WorkspaceId::from_uuid(ws), &address)
            .await
            .map_err(storage)?;
        return Ok((
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                ),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("private, max-age=31536000, immutable"),
                ),
            ],
            bytes,
        )
            .into_response());
    }
    standard_download(&state, tx, ws, &blob).await
}

/// A file kept the standard way, opened with the workspace's key.
async fn standard_download(
    state: &AppState,
    mut tx: crate::db::UserTx<'static>,
    ws: Uuid,
    blob: &BlobId,
) -> Result<Response, AuthError> {
    let Some((version, address)) = find(state, &mut tx, ws, blob).await? else {
        return Err(AuthError::NotFound);
    };
    let key = state
        .keys()
        .version(
            &mut tx,
            WorkspaceId::from_uuid(ws),
            u32::try_from(version).unwrap_or(0),
        )
        .await
        .map_err(AuthError::internal)?;
    tx.commit().await?;
    let address = BlobId::parse(&address)
        .ok_or_else(|| AuthError::internal(anyhow::anyhow!("bad address")))?;
    let bytes = state.blobs().get(&key, &address).await.map_err(storage)?;
    Ok((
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
        .into_response())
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

/// A workspace's file, read as `user` (row-level security decides): for the server's own jobs,
/// such as transcribing a meeting's recording. None if there's no such file.
pub async fn read(
    state: &AppState,
    user: drusite_model::UserId,
    ws: Uuid,
    blob: &str,
) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(blob) = BlobId::parse(blob) else {
        return Ok(None);
    };
    // An end-to-end encrypted workspace's files can't be read here.
    if crate::access::is_encrypted(state, ws)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
    {
        return Ok(None);
    }
    let mut tx = state.db().as_user(user).await?;
    let Some((version, address)) = find_blob(state, &mut tx, ws, &blob).await? else {
        return Ok(None);
    };
    let key = state
        .keys()
        .version(
            &mut tx,
            WorkspaceId::from_uuid(ws),
            u32::try_from(version).unwrap_or(0),
        )
        .await?;
    tx.commit().await?;
    let address = BlobId::parse(&address).ok_or_else(|| anyhow::anyhow!("bad address"))?;
    Ok(Some(state.blobs().get(&key, &address).await?.to_vec()))
}
