// SPDX-License-Identifier: AGPL-3.0-or-later

//! Publish to web: a page shared as a read-only link, rendered by this server as plain HTML,
//! like Notion's "Share to web".
//!
//! - **Live.** A link shows the page as it is now. Unpublishing, or making a new link, takes the
//!   old address down at once.
//! - **Links are tokens**, 256 random bits, never a page's ID. The server finds a link by the
//!   token's hash and keeps the token itself sealed with the workspace key, so the person can
//!   copy the link again. Subpages and files are named by keyed hashes of the token, so no
//!   address says which page or file it is, and none outlives its link.
//! - **The server's record counts.** [`published_pages`] decides what's served. After every
//!   change the server writes the share state into the workspace document as the person who
//!   changed it, so every device shows it; that copy is only for showing.
//! - **Who may publish** is Cedar's `publish_document` (editors and owners; an agent only when
//!   its person allowed it), for a page they can edit. Someone who can read a page sees how it's
//!   shared; to anyone else it isn't.
//! - **Options**, each off by default: subpages as a small site, search engines, an expiry
//!   date, and a password (argon2id, a rate-limited form, a signed cookie, never in the URL).
//!
//! The pages are read on `[publish] public_url` when one is set: a host that serves nothing but
//! published pages and their files ([`public`]), on a listener of its own if wanted ([`tls`]).
//!
//! [`published_pages`]: ../../migrations/0008_publish.sql

mod highlight;
pub mod public;
pub mod render;
pub mod tls;

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_crdt::{ShareMirror, Workspace};
use drusite_model::{PageId, UserId, WorkspaceId};
use serde::{Deserialize, Deserializer, Serialize};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::policy::{Action, AgentRights, Principal, Resource};
use crate::storage::Apart;
use crate::sync::store;

pub use public::{PublicState, public_router};

/// The owner side: the share state of a page, changed by its workspace's editors.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/share",
            get(get_share).put(put_share).delete(delete_share),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/share/regenerate",
            post(regenerate_share),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/share/copy",
            axum::routing::put(put_copy),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/share/files/{blob}",
            axum::routing::put(put_file),
        )
        .route("/api/v1/workspaces/{ws}/shares", get(list_shares))
}

/// How a page is shared, as the apps and agents see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareState {
    pub page: Uuid,
    pub published: bool,
    /// The public link, while it's published.
    pub url: Option<String>,
    pub include_subpages: bool,
    pub allow_indexing: bool,
    /// Unix milliseconds.
    pub expires_at: Option<i64>,
    /// The expiry date has passed: the link shows "not found" until it's moved or removed.
    pub expired: bool,
    pub has_password: bool,
    /// Whether the asker may change it (an editor or owner, and publishing is on).
    pub can_publish: bool,
    /// Unix milliseconds.
    pub published_at: Option<i64>,
    /// Where links go: `[publish] public_url`, or the server's own address.
    pub public_base: String,
}

/// A change to how a page is shared. Absent fields stay as they are (off, for a new link).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShareChange {
    #[serde(default)]
    pub include_subpages: Option<bool>,
    #[serde(default)]
    pub allow_indexing: Option<bool>,
    /// Unix milliseconds; `null` removes the expiry.
    #[serde(default, deserialize_with = "present")]
    pub expires_at: Option<Option<i64>>,
    /// The new password; `null` removes it.
    #[serde(default, deserialize_with = "present")]
    pub password: Option<Option<String>>,
}

/// A field that's present, even as `null`, is `Some`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// The shortest password a page may have, and the longest.
pub const MIN_PASSWORD: usize = 4;
pub const MAX_PASSWORD: usize = 256;

/// Who is changing a share: a person through an app, or an agent for its person.
#[derive(Debug, Clone, Copy)]
pub struct Actor {
    pub user: UserId,
    pub agent: Option<AgentRights>,
}

impl Actor {
    pub const fn person(user: UserId) -> Self {
        Self { user, agent: None }
    }
}

/// A new link's token: 256 random bits, as 43 URL-safe characters.
fn new_token() -> Result<String, AuthError> {
    Ok(URL_SAFE_NO_PAD.encode(crate::crypto::random_bytes::<32>()?.as_ref()))
}

/// What a link is found by.
pub(crate) fn token_hash(token: &str) -> Vec<u8> {
    blake3::hash(token.as_bytes()).as_bytes().to_vec()
}

/// Whether `token` could be a link's token at all (so junk never reaches the database).
pub(crate) fn plausible_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn token_context(page: Uuid) -> Vec<u8> {
    let mut c = b"drusite publish token\0".to_vec();
    c.extend(page.as_bytes());
    c
}

/// The public address of a page shared with `token`.
pub fn link(base: &url::Url, token: &str) -> String {
    format!("{}p/{token}", base.as_str())
}

fn millis(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

fn from_millis(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

#[derive(sqlx::FromRow)]
struct Row {
    token: Vec<u8>,
    include_subpages: bool,
    allow_indexing: bool,
    expires_at: Option<OffsetDateTime>,
    has_password: bool,
    published_at: OffsetDateTime,
}

async fn row(conn: &mut PgConnection, ws: Uuid, page: Uuid) -> Result<Option<Row>, AuthError> {
    Ok(sqlx::query_as(
        "SELECT token, include_subpages, allow_indexing, expires_at,
                password_phc IS NOT NULL AS has_password, published_at
         FROM published_pages WHERE page_id = $1 AND workspace_id = $2",
    )
    .bind(page)
    .bind(ws)
    .fetch_optional(&mut *conn)
    .await?)
}

/// What the asker can do with a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Edit,
    Read,
    /// It's there, but not for them.
    Hidden,
    /// It isn't in the workspace: never synced, or deleted for good.
    Missing,
}

/// The asker's reach of `page` in `ws`, as row-level security has it for the page's document.
async fn reach(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
) -> Result<Reach, AuthError> {
    let mine: Option<bool> = sqlx::query_scalar(
        "SELECT drusite_doc_writable(id, workspace_id) FROM documents
         WHERE id = $1 AND workspace_id = $2 AND kind = 'page'",
    )
    .bind(page)
    .bind(ws)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(edits) = mine {
        return Ok(if edits { Reach::Edit } else { Reach::Read });
    }
    let mut tx = state.db().as_system().await?;
    let there: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
        .bind(page)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(if there { Reach::Hidden } else { Reach::Missing })
}

/// Whether nobody can reach `page` any more: it's in a restricted tree, and everyone who had that
/// has left. Its owners can still take it off the web.
async fn left_behind(state: &AppState, ws: Uuid, page: Uuid) -> Result<bool, AuthError> {
    let mut tx = state.db().as_system().await?;
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM documents d
                        WHERE d.id = $1 AND d.workspace_id = $2 AND d.tree_id IS NOT NULL
                          AND NOT EXISTS (SELECT 1 FROM page_access a WHERE a.tree_id = d.tree_id))",
    )
    .bind(page)
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(left)
}

const ONLY_ITS_EDITORS: AuthError = AuthError::Forbidden(
    "forbidden",
    "only people who can edit this page can publish it",
);

fn may_publish(
    state: &AppState,
    actor: Actor,
    role: Option<crate::policy::Role>,
    ws: Uuid,
    page: Uuid,
) -> bool {
    state.config().publish.enabled
        && state.policy().is_allowed(
            &Principal {
                user: actor.user,
                disabled: false,
                role,
                agent: actor.agent,
            },
            Action::PublishDocument,
            &Resource::Document {
                workspace: WorkspaceId::from_uuid(ws),
                document: page,
            },
        )
}

/// The workspace document, as the transaction's user sees it.
async fn workspace(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<Workspace, AuthError> {
    let doc = store::load(state, conn, ws)
        .await
        .map_err(AuthError::internal)?
        .filter(|d| d.kind == "workspace")
        .ok_or(AuthError::NotFound)?;
    Workspace::load_all(&doc.parts()).map_err(AuthError::internal)
}

async fn state_of(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
    can_publish: bool,
) -> Result<ShareState, AuthError> {
    let base = state.config().publish_base();
    let mut out = ShareState {
        page,
        published: false,
        url: None,
        include_subpages: false,
        allow_indexing: false,
        expires_at: None,
        expired: false,
        has_password: false,
        can_publish,
        published_at: None,
        public_base: base.to_string(),
    };
    if let Some(r) = row(conn, ws, page).await? {
        let plain: Option<String> =
            sqlx::query_scalar("SELECT token_plain FROM published_pages WHERE page_id = $1")
                .bind(page)
                .fetch_one(&mut *conn)
                .await?;
        let token = match plain {
            Some(t) => t,
            None => {
                let key = state
                    .keys()
                    .version(
                        conn,
                        WorkspaceId::from_uuid(ws),
                        crate::crypto::sealed_key_version(&r.token)?,
                    )
                    .await
                    .map_err(AuthError::internal)?;
                let token = key.decrypt(&token_context(page), &r.token)?;
                String::from_utf8(token).map_err(AuthError::internal)?
            }
        };
        out.published = true;
        out.url = Some(link(&base, &token));
        out.include_subpages = r.include_subpages;
        out.allow_indexing = r.allow_indexing;
        out.expires_at = r.expires_at.map(millis);
        out.expired = r.expires_at.is_some_and(|e| e <= OffsetDateTime::now_utc());
        out.has_password = r.has_password;
        out.published_at = Some(millis(r.published_at));
    }
    Ok(out)
}

/// Checks the actor's membership and returns their role; a stranger gets "not found".
async fn member(conn: &mut PgConnection, ws: Uuid) -> Result<crate::policy::Role, AuthError> {
    store::role(conn, ws)
        .await
        .map_err(AuthError::internal)?
        .ok_or(AuthError::NotFound)
}

/// How a page is shared, for a member of its workspace who can read it. For anyone else it isn't.
pub async fn status(
    state: &AppState,
    actor: Actor,
    ws: Uuid,
    page: Uuid,
) -> Result<ShareState, AuthError> {
    let mut tx = state.db().as_user(actor.user).await?;
    let role = member(&mut tx, ws).await?;
    let can = reach(state, &mut tx, ws, page).await? == Reach::Edit
        && may_publish(state, actor, Some(role), ws, page);
    let out = state_of(state, &mut tx, ws, page, can).await?;
    tx.commit().await?;
    Ok(out)
}

/// The published pages in a workspace that a member can read.
pub async fn list(state: &AppState, actor: Actor, ws: Uuid) -> Result<Vec<ShareState>, AuthError> {
    let mut tx = state.db().as_user(actor.user).await?;
    let role = member(&mut tx, ws).await?;
    let pages: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT p.page_id, drusite_doc_writable(p.page_id, p.workspace_id) FROM published_pages p
         JOIN documents d ON d.id = p.page_id AND d.workspace_id = p.workspace_id
         WHERE p.workspace_id = $1 ORDER BY p.published_at",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = Vec::with_capacity(pages.len());
    for (page, edits) in pages {
        let can = edits && may_publish(state, actor, Some(role), ws, page);
        out.push(state_of(state, &mut tx, ws, page, can).await?);
    }
    tx.commit().await?;
    Ok(out)
}

/// The checks every change makes: a member who may publish, a page they can edit that has reached
/// the server and is in the tree, not the trash. Returns the workspace document.
async fn may_change(
    state: &AppState,
    tx: &mut PgConnection,
    actor: Actor,
    ws: Uuid,
    page: Uuid,
) -> Result<Option<Workspace>, AuthError> {
    let role = member(tx, ws).await?;
    if !state.config().publish.enabled {
        return Err(AuthError::Forbidden(
            "publish_off",
            "publishing to the web is turned off on this server",
        ));
    }
    if !may_publish(state, actor, Some(role), ws, page) {
        return Err(AuthError::Forbidden(
            "forbidden",
            if actor.agent.is_some() {
                "this agent isn't allowed to publish pages; its person can allow it when connecting it"
            } else {
                "only the workspace's editors and owners can publish pages"
            },
        ));
    }
    match reach(state, tx, ws, page).await? {
        Reach::Edit => {}
        Reach::Read => return Err(ONLY_ITS_EDITORS),
        Reach::Hidden | Reach::Missing => {
            return Err(AuthError::bad(
                "not_synced",
                "this page hasn't reached the server yet; try again once it has synced",
            ));
        }
    }
    // An end-to-end encrypted workspace can't be read here: its device says whether the page is
    // in the trash, in the copy it sends (docs/phase11.md §6).
    if crate::access::is_encrypted(state, ws).await? {
        return Ok(None);
    }
    let tree = workspace(state, tx, ws).await?;
    match tree.is_trashed(PageId::from_uuid(page)) {
        Ok(false) => Ok(Some(tree)),
        Ok(true) => Err(AuthError::bad(
            "in_trash",
            "this page is in the trash; restore it to publish it",
        )),
        Err(_) => Err(AuthError::bad(
            "not_synced",
            "this page isn't in the workspace on the server yet",
        )),
    }
}

/// Writes the share state into the workspace document as the actor, so every device shows it.
async fn mirror(
    state: &AppState,
    tx: &mut PgConnection,
    actor: Actor,
    ws: Uuid,
    mut tree: Workspace,
    page: Uuid,
    share: &ShareState,
) -> Result<bool, AuthError> {
    let id = PageId::from_uuid(page);
    let wanted = share.url.as_ref().map(|url| ShareMirror {
        url: url.clone(),
        include_subpages: share.include_subpages,
        allow_indexing: share.allow_indexing,
        expires_at: share.expires_at,
        has_password: share.has_password,
    });
    if tree.share(id).map_err(AuthError::internal)? == wanted {
        return Ok(false);
    }
    let before = tree.version();
    tree.set_share(id, wanted.as_ref())
        .map_err(AuthError::internal)?;
    let update = tree.export_updates(&before).map_err(AuthError::internal)?;
    let (_, compact) =
        store::append_in(state, tx, actor.user, ws, ws, &update, Some(Uuid::now_v7()))
            .await
            .map_err(|e| AuthError::internal(anyhow::anyhow!("{e}")))?;
    Ok(compact)
}

fn check_change(change: &ShareChange) -> Result<(), AuthError> {
    if let Some(Some(at)) = change.expires_at
        && from_millis(at).is_none_or(|t| t <= OffsetDateTime::now_utc())
    {
        return Err(AuthError::bad(
            "bad_expiry",
            "the expiry date must be in the future",
        ));
    }
    if let Some(Some(p)) = &change.password {
        let n = p.chars().count();
        if n < MIN_PASSWORD || p.len() > MAX_PASSWORD {
            return Err(AuthError::bad(
                "bad_password",
                format!("a page's password needs {MIN_PASSWORD} to {MAX_PASSWORD} characters"),
            ));
        }
    }
    Ok(())
}

/// How a link's token is kept: sealed with the workspace's key, or readable in an encrypted
/// workspace, which has none on the server (`token_plain`; the token is the address of a page the
/// server serves to anyone who has it anyway).
async fn keep_token(
    state: &AppState,
    tx: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
    token: &str,
) -> Result<(Vec<u8>, Option<String>), AuthError> {
    if crate::access::is_encrypted(state, ws).await? {
        return Ok((Vec::new(), Some(token.to_owned())));
    }
    let key = state
        .keys()
        .current(tx, WorkspaceId::from_uuid(ws))
        .await
        .map_err(AuthError::internal)?;
    Ok((key.encrypt(&token_context(page), token.as_bytes())?, None))
}

/// Publishes a page, or changes how it's published.
pub async fn publish(
    state: &AppState,
    actor: Actor,
    ws: Uuid,
    page: Uuid,
    change: ShareChange,
) -> Result<ShareState, AuthError> {
    check_change(&change)?;
    let phc = match &change.password {
        Some(Some(p)) => Some(Some(crate::auth::password::hash_page_password(p).await?)),
        Some(None) => Some(None),
        None => None,
    };
    let mut tx = state.db().as_user(actor.user).await?;
    let tree = may_change(state, &mut tx, actor, ws, page).await?;
    let existing = row(&mut tx, ws, page).await?;
    if existing.is_none() {
        let token = new_token()?;
        let (sealed, plain) = keep_token(state, &mut tx, ws, page, &token).await?;
        sqlx::query(
            "INSERT INTO published_pages (page_id, workspace_id, token_hash, token, published_by, token_plain)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(page)
        .bind(ws)
        .bind(token_hash(&token))
        .bind(sealed)
        .bind(actor.user.as_uuid())
        .bind(plain)
        .execute(&mut *tx)
        .await?;
        tracing::info!(%ws, %page, "page published");
    }
    sqlx::query(
        "UPDATE published_pages SET
             include_subpages = coalesce($2, include_subpages),
             allow_indexing = coalesce($3, allow_indexing),
             expires_at = CASE WHEN $4 THEN $5 ELSE expires_at END,
             password_phc = CASE WHEN $6 THEN $7 ELSE password_phc END,
             secret_version = secret_version + CASE WHEN $6 THEN 1 ELSE 0 END,
             failed_unlocks = CASE WHEN $6 THEN 0 ELSE failed_unlocks END,
             updated_at = now()
         WHERE page_id = $1 AND workspace_id = $8",
    )
    .bind(page)
    .bind(change.include_subpages)
    .bind(change.allow_indexing)
    .bind(change.expires_at.is_some())
    .bind(change.expires_at.flatten().and_then(from_millis))
    .bind(phc.is_some())
    .bind(phc.flatten())
    .bind(ws)
    .execute(&mut *tx)
    .await?;
    let out = state_of(state, &mut tx, ws, page, true).await?;
    // In an encrypted workspace the publishing device writes the share state into the workspace
    // document itself.
    let compact = match tree {
        Some(tree) => mirror(state, &mut tx, actor, ws, tree, page, &out).await?,
        None => false,
    };
    tx.commit().await?;
    if compact {
        state.hub().request_compaction(ws);
    }
    Ok(out)
}

/// Gives a published page a new link. The old one stops working at once, and so do readers'
/// password cookies.
pub async fn regenerate(
    state: &AppState,
    actor: Actor,
    ws: Uuid,
    page: Uuid,
) -> Result<ShareState, AuthError> {
    let mut tx = state.db().as_user(actor.user).await?;
    let tree = may_change(state, &mut tx, actor, ws, page).await?;
    if row(&mut tx, ws, page).await?.is_none() {
        return Err(AuthError::bad("not_published", "this page isn't published"));
    }
    let token = new_token()?;
    let (sealed, plain) = keep_token(state, &mut tx, ws, page, &token).await?;
    sqlx::query(
        "UPDATE published_pages SET token_hash = $2, token = $3, token_plain = $4,
             secret_version = secret_version + 1, failed_unlocks = 0, updated_at = now()
         WHERE page_id = $1 AND workspace_id = $5",
    )
    .bind(page)
    .bind(token_hash(&token))
    .bind(sealed)
    .bind(plain)
    .bind(ws)
    .execute(&mut *tx)
    .await?;
    let out = state_of(state, &mut tx, ws, page, true).await?;
    let compact = match tree {
        Some(tree) => mirror(state, &mut tx, actor, ws, tree, page, &out).await?,
        None => false,
    };
    tx.commit().await?;
    if compact {
        state.hub().request_compaction(ws);
    }
    tracing::info!(%ws, %page, "published page given a new link");
    Ok(out)
}

/// Takes a page off the web at once. Allowed for a page in the trash too, and to an owner for one
/// nobody can reach any more.
pub async fn unpublish(
    state: &AppState,
    actor: Actor,
    ws: Uuid,
    page: Uuid,
) -> Result<ShareState, AuthError> {
    let mut tx = state.db().as_user(actor.user).await?;
    let role = member(&mut tx, ws).await?;
    // With publishing turned off on the server, editors can still take pages down.
    let allowed = if state.config().publish.enabled {
        may_publish(state, actor, Some(role), ws, page)
    } else {
        actor.agent.is_none()
            && matches!(
                role,
                crate::policy::Role::Owner | crate::policy::Role::Editor
            )
    };
    if !allowed {
        return Err(AuthError::Forbidden(
            "forbidden",
            "only the workspace's editors and owners can unpublish pages",
        ));
    }
    match reach(state, &mut tx, ws, page).await? {
        // One deleted for good has no link left; the workspace document may still say it does.
        Reach::Edit | Reach::Missing => {}
        Reach::Read => return Err(ONLY_ITS_EDITORS),
        Reach::Hidden => {
            if role != crate::policy::Role::Owner || !left_behind(state, ws, page).await? {
                return Err(AuthError::NotFound);
            }
            sqlx::query("SELECT set_config('drusite.system', 'on', true)")
                .execute(&mut *tx)
                .await?;
        }
    }
    // A copy's readable files (an encrypted workspace's) go with it.
    let files: Vec<(String, bool)> = sqlx::query_as(
        "SELECT address, apart FROM published_files WHERE page_id = $1 AND workspace_id = $2",
    )
    .bind(page)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM published_pages WHERE page_id = $1 AND workspace_id = $2")
        .bind(page)
        .bind(ws)
        .execute(&mut *tx)
        .await?;
    let out = state_of(state, &mut tx, ws, page, true).await?;
    let compact = if crate::access::is_encrypted(state, ws).await? {
        false
    } else {
        let tree = workspace(state, &mut tx, ws).await?;
        if tree.share(PageId::from_uuid(page)).is_ok() {
            mirror(state, &mut tx, actor, ws, tree, page, &out).await?
        } else {
            false
        }
    };
    tx.commit().await?;
    for (address, apart) in files {
        let Some(address) = crate::storage::BlobId::parse(&address) else {
            continue;
        };
        let ws = WorkspaceId::from_uuid(ws);
        let gone = if apart {
            state
                .blobs()
                .delete_apart(ws, Apart::Published(page), &address)
                .await
                .map_err(anyhow::Error::from)
        } else {
            crate::attachments::delete_unused(state, ws, &address).await
        };
        if let Err(e) = gone {
            tracing::warn!(%ws, %page, error = %e, "a published copy's file wasn't deleted");
        }
    }
    if compact {
        state.hub().request_compaction(ws);
    }
    tracing::info!(%ws, %page, "page unpublished");
    Ok(out)
}

async fn get_share(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<ShareState>, AuthError> {
    Ok(Json(
        status(&state, Actor::person(auth.user), ws, page).await?,
    ))
}

fn writable(auth: &Authenticated) -> Result<(), AuthError> {
    if auth.can_write() {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change notes",
        ))
    }
}

async fn put_share(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(change): Json<ShareChange>,
) -> Result<Json<ShareState>, AuthError> {
    writable(&auth)?;
    Ok(Json(
        publish(&state, Actor::person(auth.user), ws, page, change).await?,
    ))
}

async fn delete_share(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<ShareState>, AuthError> {
    writable(&auth)?;
    Ok(Json(
        unpublish(&state, Actor::person(auth.user), ws, page).await?,
    ))
}

async fn regenerate_share(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<ShareState>, AuthError> {
    writable(&auth)?;
    Ok(Json(
        regenerate(&state, Actor::person(auth.user), ws, page).await?,
    ))
}

async fn list_shares(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Vec<ShareState>>, AuthError> {
    Ok(Json(list(&state, Actor::person(auth.user), ws).await?))
}

/// An encrypted workspace's published page: whether `auth` may send its copy, which needs the
/// page published, and the right to publish it.
async fn may_send_copy(
    state: &AppState,
    auth: &Authenticated,
    ws: Uuid,
    page: Uuid,
) -> Result<(), AuthError> {
    writable(auth)?;
    if !crate::access::is_encrypted(state, ws).await? {
        return Err(AuthError::bad(
            "not_encrypted",
            "only an end-to-end encrypted workspace's pages are sent as copies",
        ));
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let role = member(&mut tx, ws).await?;
    if !may_publish(state, Actor::person(auth.user), Some(role), ws, page) {
        return Err(AuthError::Forbidden(
            "forbidden",
            "only the workspace's editors and owners can publish pages",
        ));
    }
    match reach(state, &mut tx, ws, page).await? {
        Reach::Edit => {}
        Reach::Read => return Err(ONLY_ITS_EDITORS),
        Reach::Hidden | Reach::Missing => return Err(AuthError::NotFound),
    }
    if row(&mut tx, ws, page).await?.is_none() {
        return Err(AuthError::bad("not_published", "this page isn't published"));
    }
    tx.commit().await?;
    Ok(())
}

/// Whether a copy's pages are one tree under `root`, as every app sends them: each page once,
/// each listed once by the page it says it's in, and all of them reached from `root`. A page may
/// list subpages the copy leaves out: a link without subpages has them too.
fn is_one_tree(copy: &drusite_model::published::PublishedCopy, root: Uuid) -> bool {
    let root = PageId::from_uuid(root);
    let nodes: HashMap<PageId, _> = copy.nodes.iter().map(|n| (n.id, n)).collect();
    let pages: HashSet<PageId> = copy.pages.iter().map(|p| p.id).collect();
    if nodes.len() != copy.nodes.len()
        || pages.len() != copy.pages.len()
        || !pages.iter().all(|p| nodes.contains_key(p))
    {
        return false;
    }
    let mut listed = HashSet::from([root]);
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = nodes.get(&id) else {
            return false;
        };
        for child in &node.children {
            let Some(n) = nodes.get(child) else { continue };
            if n.parent != Some(id) || !listed.insert(*child) {
                return false;
            }
            stack.push(*child);
        }
    }
    listed.len() == nodes.len()
}

/// `PUT …/share/copy`: what a published page of an encrypted workspace shows, as its device
/// sends it (docs/phase11.md §6). The public host renders it.
async fn put_copy(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(copy): Json<drusite_model::published::PublishedCopy>,
) -> Result<Json<serde_json::Value>, AuthError> {
    may_send_copy(&state, &auth, ws, page).await?;
    if !copy.trashed && !copy.nodes.iter().any(|n| *n.id.as_uuid() == page) {
        return Err(AuthError::bad(
            "bad_copy",
            "the copy doesn't have the published page",
        ));
    }
    if !copy.trashed && !is_one_tree(&copy, page) {
        return Err(AuthError::bad(
            "bad_copy",
            "the copy's pages aren't one tree under the published page",
        ));
    }
    let json = serde_json::to_value(&copy).map_err(AuthError::internal)?;
    let mut tx = state.db().as_user(auth.user).await?;
    sqlx::query(
        "INSERT INTO published_copies (page_id, workspace_id, copy, updated_by)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (page_id) DO UPDATE
             SET copy = excluded.copy, updated_by = excluded.updated_by, updated_at = now()",
    )
    .bind(page)
    .bind(ws)
    .bind(json)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({ "status": "ok" })))
}

/// `PUT …/share/files/{blob}`: a file the copy shows, readable, checked against its content ID.
async fn put_file(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page, blob)): Path<(Uuid, Uuid, String)>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, AuthError> {
    may_send_copy(&state, &auth, ws, page).await?;
    if blake3::hash(&body).to_hex().as_str() != blob {
        return Err(AuthError::bad(
            "hash_mismatch",
            "the file doesn't match its ID",
        ));
    }
    let address = crate::storage::BlobId::parse(&blob)
        .ok_or_else(|| AuthError::bad("hash_mismatch", "the file doesn't match its ID"))?;
    // Apart from the workspace's own files, so taking the page down never takes one of those.
    let kept = Apart::Published(page);
    state
        .blobs()
        .put_apart(WorkspaceId::from_uuid(ws), kept, &address, &body)
        .await
        .map_err(AuthError::internal)?;
    let stored = async {
        let mut tx = state.db().as_user(auth.user).await?;
        sqlx::query(
            "INSERT INTO published_files (page_id, workspace_id, blob, address, size, apart)
             VALUES ($1, $2, $3, $4, $5, true) ON CONFLICT (page_id, blob) DO NOTHING",
        )
        .bind(page)
        .bind(ws)
        .bind(&blob)
        .bind(address.as_str())
        .bind(i64::try_from(body.len()).unwrap_or(i64::MAX))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok::<_, AuthError>(())
    }
    .await;
    if let Err(e) = stored {
        // Unpublished meanwhile, say: nothing would ever delete it.
        let _ = state
            .blobs()
            .delete_apart(WorkspaceId::from_uuid(ws), kept, &address)
            .await;
        return Err(e);
    }
    Ok(Json(serde_json::json!({ "status": "ok" })))
}
