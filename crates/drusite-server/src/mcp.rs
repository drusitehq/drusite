// SPDX-License-Identifier: AGPL-3.0-or-later

//! Agents: the MCP endpoint (`/mcp`, Streamable HTTP), its OAuth protected resource metadata,
//! and the activity log the apps show, with undo.
//!
//! An agent signs in with OAuth ([`crate::auth::oauth`]) and gets a token for this endpoint
//! only. Every request is checked here before it reaches a tool, and every tool acts as the
//! agent's user, through the same policy and row-level security as the apps.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use drusite_crdt::{Page, Workspace};
use drusite_mcp::{
    Access, Activity, Agent, Change, Hit, McpServer, Notes, ToolError, ToolResult, WorkspaceInfo,
};
use drusite_model::{PageId, UserId, WorkspaceId};
use drusite_proto::DocKind;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::AppState;
use crate::attachments::Read;
use crate::auth::oauth::{issuer, mcp_resource};
use crate::auth::tokens;
use crate::auth::{AuthError, Authenticated};
use crate::policy::Role;
use crate::sync::store::{self, DocError};

pub const MCP_PATH: &str = "/mcp";
const METADATA_PATH: &str = "/.well-known/oauth-protected-resource";

/// The MCP endpoint and its metadata; nothing when agents are off.
pub fn routes(state: &AppState) -> Router<AppState> {
    let activity = Router::new()
        .route("/api/v1/workspaces/{ws}/agent-activity", get(list_activity))
        .route(
            "/api/v1/workspaces/{ws}/agent-activity/page",
            get(page_activity),
        )
        .route(
            "/api/v1/workspaces/{ws}/agent-activity/{id}/undo",
            post(undo_activity),
        )
        .route(
            "/api/v1/workspaces/{ws}/agent-activity/{id}/undone",
            post(mark_undone),
        );
    if !state.config().agents.enabled {
        return activity;
    }
    let public = &state.config().public_url;
    let mut hosts = Vec::new();
    if let Some(host) = public.host_str() {
        hosts.push(host.to_owned());
        if let Some(port) = public.port() {
            hosts.push(format!("{host}:{port}"));
        }
    }
    hosts.extend(state.config().agents.mcp_hosts.iter().cloned());
    let notes = Arc::new(ServerNotes {
        state: state.clone(),
    });
    let service = StreamableHttpService::new(
        move || {
            Ok(McpServer::new(
                Arc::clone(&notes),
                env!("CARGO_PKG_VERSION"),
            ))
        },
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            // Stateless (the 2026-07-28 protocol always is), so any node can answer any call.
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_allowed_hosts(hosts)
            // Agents aren't web pages: a browser's request has no business here.
            .enforce_origin_validation(),
    );
    activity
        .route(METADATA_PATH, get(resource_metadata))
        .route(
            &format!("{METADATA_PATH}{MCP_PATH}"),
            get(resource_metadata),
        )
        .route_service(
            MCP_PATH,
            tower::ServiceBuilder::new()
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    require_agent,
                ))
                .service(service),
        )
}

/// RFC 9728: where an agent learns how to sign in for this endpoint.
async fn resource_metadata(State(state): State<AppState>) -> Response {
    (
        [(header::CACHE_CONTROL, "max-age=3600")],
        Json(serde_json::json!({
            "resource": mcp_resource(&state),
            "authorization_servers": [issuer(&state)],
            "scopes_supported": crate::auth::clients::SCOPES,
            "bearer_methods_supported": ["header"],
            "dpop_signing_alg_values_supported": ["ES256"],
            "resource_name": "Drusite",
        })),
    )
        .into_response()
}

fn challenge(state: &AppState, error: Option<&str>) -> Response {
    let base = state.config().public_url.origin().ascii_serialization();
    let mut value = format!(
        r#"Bearer resource_metadata="{base}{METADATA_PATH}{MCP_PATH}", scope="read write""#
    );
    if let Some(e) = error {
        value.push_str(&format!(r#", error="{e}""#));
    }
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "error": error.unwrap_or("invalid_request"),
            "error_description": "sign in to Drusite to use this endpoint",
        })),
    )
        .into_response();
    if let Ok(v) = HeaderValue::from_str(&value) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    response
}

/// Lets a request through only with a live token for this endpoint, and gives the tools the
/// agent it is.
async fn require_agent(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let auth = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let Some(auth) = auth else {
        return challenge(&state, None);
    };
    let (scheme, token) = auth.split_once(' ').unwrap_or((&auth, ""));
    let token = token.trim();
    let grant = match tokens::lookup_access(&state, token).await {
        Ok(Some(g)) => g,
        Ok(None) => return challenge(&state, Some("invalid_token")),
        Err(e) => return e.into_response(),
    };
    // The token must be for this endpoint (RFC 8707): the app's are no good here.
    if grant.resource.as_deref() != Some(mcp_resource(&state).as_str()) {
        return challenge(&state, Some("invalid_token"));
    }
    match &grant.dpop_jkt {
        None if scheme.eq_ignore_ascii_case("bearer") => {}
        Some(bound) if scheme.eq_ignore_ascii_case("dpop") => {
            let proof = crate::auth::dpop::check(
                &state,
                request.headers(),
                request.method().as_str(),
                request.uri().path(),
                Some(token),
            )
            .await;
            match proof {
                Ok(p)
                    if bool::from(subtle::ConstantTimeEq::ct_eq(
                        p.jkt.as_bytes(),
                        bound.as_bytes(),
                    )) => {}
                _ => return challenge(&state, Some("invalid_token")),
            }
        }
        _ => return challenge(&state, Some("invalid_token")),
    }
    let Some(access) = grant
        .access
        .and_then(|a| serde_json::from_value::<Access>(a).ok())
    else {
        return challenge(&state, Some("invalid_token"));
    };
    // A token its person's app made for an encrypted workspace carries its key: derived here for
    // this request only, and dropped with it (docs/security/e2ee.md §6.9).
    let unlock = match crate::agent_tokens::unlock(&state, grant.grant.0, token).await {
        Ok(u) => u.map(|u| u as Arc<dyn std::any::Any + Send + Sync>),
        Err(e) => return e.into_response(),
    };
    request.extensions_mut().insert(Agent {
        name: grant.client_name,
        access,
        user: Some(*grant.user.as_uuid()),
        grant: grant.grant.0,
        unlock,
    });
    next.run(request).await
}

/// What `list_workspaces` tells an agent of `user`'s here: for an encrypted workspace, the agent
/// device that serves it (docs/phase11.md §6.4).
pub async fn list_workspaces_for(state: &AppState, user: UserId) -> String {
    let notes = ServerNotes {
        state: state.clone(),
    };
    let agent = Agent {
        name: "list".to_owned(),
        access: Access::read_only(),
        user: Some(*user.as_uuid()),
        grant: Uuid::nil(),
        unlock: None,
    };
    drusite_mcp::call_tool(&notes, &agent, "list_workspaces", serde_json::json!({}))
        .await
        .unwrap_or_else(|e| e.to_string())
}

/// The documents as an agent's user sees them in Postgres.
#[derive(Debug)]
struct ServerNotes {
    state: AppState,
}

fn user_of(agent: &Agent) -> ToolResult<UserId> {
    agent
        .user
        .map(UserId::from_uuid)
        .ok_or_else(|| ToolError::Server("an agent without a user".to_owned()))
}

fn server<E: std::fmt::Display>(e: E) -> ToolError {
    ToolError::Server(e.to_string())
}

fn doc_error(e: DocError) -> ToolError {
    match e {
        DocError::Forbidden => ToolError::Forbidden("not allowed".to_owned()),
        DocError::NotFound => ToolError::NotFound("no such page".to_owned()),
        DocError::Invalid(m) => ToolError::Invalid(m),
        DocError::TooLarge => ToolError::Invalid("that is too large".to_owned()),
        other => ToolError::Server(other.to_string()),
    }
}

async fn load_doc(
    state: &AppState,
    user: UserId,
    doc: Uuid,
    kind: &str,
) -> ToolResult<Option<store::OpenedDoc>> {
    let mut tx = state.db().as_user(user).await.map_err(server)?;
    let opened = store::load(state, &mut tx, doc).await.map_err(doc_error)?;
    tx.commit().await.map_err(server)?;
    Ok(opened.filter(|d| d.kind == kind))
}

async fn role_in(state: &AppState, user: UserId, ws: Uuid) -> ToolResult<Option<Role>> {
    let mut tx = state.db().as_user(user).await.map_err(server)?;
    let role = store::role(&mut tx, ws).await.map_err(doc_error)?;
    tx.commit().await.map_err(server)?;
    Ok(role)
}

fn activity_context(id: Uuid) -> Vec<u8> {
    let mut c = b"drusite agent activity\0".to_vec();
    c.extend(id.as_bytes());
    c
}

/// Saves `change` to `ws` as `user`: new pages first, then the updates, in one transaction with
/// `record` (an activity to add, or one to mark undone).
async fn save(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    change: Change,
    record: Record<'_>,
) -> ToolResult<()> {
    if !matches!(
        role_in(state, user, ws).await?,
        Some(Role::Owner | Role::Editor)
    ) {
        return Err(ToolError::Forbidden(
            "the person can only read this workspace".to_owned(),
        ));
    }
    let origin = Uuid::now_v7();
    // History names an agent's edits as the agent's, for the person; an undo is the person's.
    let writer = match &record {
        Record::New(agent, _) => store::Writer::agent(agent.grant),
        Record::Undone(_) => store::Writer::SERVER,
    };
    for (page, snapshot) in &change.created {
        store::open(
            state,
            user,
            writer,
            *page.as_uuid(),
            ws,
            DocKind::Page,
            snapshot,
            origin,
            None,
        )
        .await
        .map_err(doc_error)?;
    }
    let mut tx = state.db().as_user(user).await.map_err(server)?;
    let mut compact = Vec::new();
    let updates = change
        .pages
        .iter()
        .map(|(p, u)| (*p.as_uuid(), u))
        .chain(change.workspace.as_ref().map(|u| (ws, u)));
    for (doc, update) in updates {
        let (_, due) =
            store::append_as(state, &mut tx, user, writer, doc, ws, update, Some(origin))
                .await
                .map_err(doc_error)?;
        if due {
            compact.push(doc);
        }
    }
    match record {
        Record::New(agent, activity) => {
            let id = Uuid::now_v7();
            let key = state
                .keys()
                .current(&mut tx, WorkspaceId::from_uuid(ws))
                .await
                .map_err(server)?;
            let summary = key
                .encrypt(&activity_context(id), activity.summary.as_bytes())
                .map_err(server)?;
            sqlx::query(
                "INSERT INTO agent_activity (id, workspace_id, user_id, grant_id, agent_name,
                     tool, summary, effects)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(id)
            .bind(ws)
            .bind(user.as_uuid())
            .bind(agent.grant)
            .bind(&agent.name)
            .bind(&activity.tool)
            .bind(summary)
            .bind(serde_json::to_value(&activity.effects).map_err(server)?)
            .execute(&mut *tx)
            .await
            .map_err(server)?;
        }
        Record::Undone(id) => {
            sqlx::query(
                "UPDATE agent_activity SET undone_at = now(), undone_by = $2
                 WHERE id = $1 AND undone_at IS NULL",
            )
            .bind(id)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(server)?;
        }
    }
    tx.commit().await.map_err(server)?;
    for doc in compact {
        state.hub().request_compaction(doc);
    }
    Ok(())
}

enum Record<'a> {
    New(&'a Agent, Activity),
    Undone(Uuid),
}

impl ServerNotes {
    /// The token's keys, when `ws` is end-to-end encrypted: an error if the token carries none,
    /// so nothing falls back to anything readable. `None` for a standard workspace.
    async fn sealed<'a>(
        &self,
        agent: &'a Agent,
        ws: Uuid,
    ) -> ToolResult<Option<&'a crate::agent_tokens::Unlocked>> {
        let encrypted = crate::access::is_encrypted(&self.state, ws)
            .await
            .map_err(server)?;
        if !encrypted {
            return Ok(None);
        }
        match crate::agent_tokens::unlocked(agent) {
            Some(u) => Ok(Some(u)),
            None => Err(ToolError::Forbidden(NO_TOKEN_KEY.to_owned())),
        }
    }
}

/// What the agent hears of a file the server doesn't have.
fn no_file() -> ToolError {
    ToolError::NotFound(
        "that file isn't on the server: the device that added it may not have sent it yet"
            .to_owned(),
    )
}

/// An encrypted workspace's file, sealed with a key of its own that the page naming it carries
/// (docs/phase11.md §7.1), opened with that key for this request only, as `user`.
async fn open_sealed_file(
    state: &AppState,
    user: UserId,
    ws: WorkspaceId,
    blob: &str,
    sealed: &drusite_model::SealedFile,
) -> ToolResult<Vec<u8>> {
    use base64::Engine as _;
    let id = crate::storage::BlobId::parse(&sealed.id).ok_or_else(no_file)?;
    let mut tx = state.db().as_user(user).await.map_err(server)?;
    let address: Option<String> = sqlx::query_scalar(
        "SELECT address FROM attachments
         WHERE workspace_id = $1 AND lookup = $2 AND key_version = 0",
    )
    .bind(ws.as_uuid())
    .bind(id.as_str())
    .fetch_optional(&mut *tx)
    .await
    .map_err(server)?;
    tx.commit().await.map_err(server)?;
    let address = address
        .and_then(|a| crate::storage::BlobId::parse(&a))
        .ok_or_else(no_file)?;
    let bytes = state
        .blobs()
        .get_sealed(ws, &address)
        .await
        .map_err(server)?;
    if drusite_e2ee::file::file_id(&bytes) != sealed.id {
        return Err(ToolError::Server(
            "a sealed file isn't the one its page names".to_owned(),
        ));
    }
    let raw = zeroize::Zeroizing::new(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(sealed.key.trim_end_matches('='))
            .map_err(server)?,
    );
    let key: [u8; 32] = raw
        .as_slice()
        .try_into()
        .map_err(|_| ToolError::Server("a file's key isn't 32 bytes".to_owned()))?;
    let opened = drusite_e2ee::file::open_file(
        &drusite_e2ee::SymKey::from_bytes(key),
        ws.as_uuid().as_bytes(),
        &bytes,
    )
    .map_err(server)?;
    if blake3::hash(&opened).to_hex().as_str() != blob {
        return Err(ToolError::Server(
            "an opened file isn't the one its page names".to_owned(),
        ));
    }
    Ok(opened)
}

/// Why an agent can't open an encrypted workspace through this server.
const NO_TOKEN_KEY: &str = "this workspace is end-to-end encrypted, and this sign-in doesn't \
    carry its key: its person can make a token for it in the Drusite app (Settings → Agents → \
    Create token)";

impl Notes for ServerNotes {
    async fn workspaces(&self, agent: &Agent) -> ToolResult<Vec<WorkspaceInfo>> {
        let user = user_of(agent)?;
        let list = store::workspaces_with_encryption(&self.state, user)
            .await
            .map_err(doc_error)?;
        let mut out = Vec::with_capacity(list.len());
        for (id, role, encrypted, _) in list {
            // A token that carries this workspace's key opens it here (§6.9).
            let opens = match crate::agent_tokens::unlocked(agent) {
                Some(u) if encrypted => crate::agent_tokens::holds(&self.state, u, id).await?,
                _ => false,
            };
            // Otherwise this server can't open an encrypted workspace: only a token made in
            // the app carries its key (§6.9).
            let elsewhere = (encrypted && !opens).then(|| {
                "this sign-in doesn't carry its key; its person can make a token for it in the \
                 Drusite app (Settings → Agents → Create token)"
                    .to_owned()
            });
            out.push(WorkspaceInfo {
                id: WorkspaceId::from_uuid(id),
                writable: role == "owner" || role == "editor",
                elsewhere,
            });
        }
        Ok(out)
    }

    async fn workspace(&self, agent: &Agent, ws: WorkspaceId) -> ToolResult<Workspace> {
        if let Some(u) = self.sealed(agent, *ws.as_uuid()).await? {
            return crate::agent_tokens::workspace(&self.state, u, user_of(agent)?, *ws.as_uuid())
                .await;
        }
        let doc = load_doc(&self.state, user_of(agent)?, *ws.as_uuid(), "workspace")
            .await?
            .ok_or_else(|| ToolError::NotFound("no such workspace".to_owned()))?;
        Ok(Workspace::load_all(&doc.parts())?)
    }

    async fn find_page(&self, agent: &Agent, page: PageId) -> ToolResult<Option<WorkspaceId>> {
        let mut tx = self
            .state
            .db()
            .as_user(user_of(agent)?)
            .await
            .map_err(server)?;
        let ws: Option<Uuid> = sqlx::query_scalar(
            "SELECT workspace_id FROM documents WHERE id = $1 AND kind = 'page'",
        )
        .bind(page.as_uuid())
        .fetch_optional(&mut *tx)
        .await
        .map_err(server)?;
        tx.commit().await.map_err(server)?;
        Ok(ws.map(WorkspaceId::from_uuid))
    }

    async fn file(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        blob: &str,
        sealed: Option<&drusite_model::SealedFile>,
    ) -> ToolResult<Vec<u8>> {
        let user = user_of(agent)?;
        // Encrypted: only with a token that carries the workspace's key (else an error here),
        // which opened the page naming the file and so its key.
        if self.sealed(agent, *ws.as_uuid()).await?.is_some() {
            let Some(sealed) = sealed else {
                return Err(ToolError::NotFound(
                    "that file isn't sealed with a key of its own yet, so this server can't \
                     open it; open it in the Drusite app instead"
                        .to_owned(),
                ));
            };
            return open_sealed_file(&self.state, user, ws, blob, sealed).await;
        }
        // Standard: through a page agents see that has it, not only names it.
        let blob = crate::storage::BlobId::parse(blob).ok_or_else(no_file)?;
        let to = crate::files::For::Agent(user);
        match crate::attachments::read(&self.state, to, *ws.as_uuid(), &blob)
            .await
            .map_err(server)?
        {
            Read::File(bytes) => Ok(bytes.to_vec()),
            Read::Missing => Err(no_file()),
            Read::Later => Err(ToolError::Server(crate::attachments::NOT_READY.to_owned())),
        }
    }

    async fn page(&self, agent: &Agent, ws: WorkspaceId, page: PageId) -> ToolResult<Page> {
        if let Some(u) = self.sealed(agent, *ws.as_uuid()).await? {
            return crate::agent_tokens::page(
                &self.state,
                u,
                user_of(agent)?,
                *ws.as_uuid(),
                *page.as_uuid(),
            )
            .await;
        }
        let doc = load_doc(&self.state, user_of(agent)?, *page.as_uuid(), "page")
            .await?
            .filter(|d| d.workspace == *ws.as_uuid())
            .ok_or_else(|| {
                ToolError::NotFound("that page hasn't reached the server yet".to_owned())
            })?;
        Ok(Page::load_all(&doc.parts())?)
    }

    async fn search(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        query: &str,
        only: Option<&[PageId]>,
        limit: usize,
    ) -> ToolResult<Vec<Hit>> {
        // Decrypted and scanned in this request; no index is made or kept (§6.9).
        if let Some(u) = self.sealed(agent, *ws.as_uuid()).await? {
            return crate::agent_tokens::search(
                &self.state,
                u,
                user_of(agent)?,
                *ws.as_uuid(),
                query,
                only,
                limit,
            )
            .await;
        }
        if !self.state.config().search.enabled {
            return Err(ToolError::Invalid(
                "search is turned off on this server; use list_pages".to_owned(),
            ));
        }
        let found = crate::search::query::run(
            &self.state,
            user_of(agent)?,
            query,
            limit,
            Some(*ws.as_uuid()),
            only,
        )
        .await
        .map_err(server)?;
        Ok(found
            .hits
            .into_iter()
            .map(|h| Hit {
                page: PageId::from_uuid(h.page),
                block: h.block,
                title: h.title,
                snippet: h.snippet.into_iter().map(|p| p.text).collect(),
            })
            .collect())
    }

    async fn share(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        page: PageId,
        request: drusite_mcp::ShareRequest,
    ) -> ToolResult<String> {
        use crate::publish::{Actor, ShareChange};
        let user = user_of(agent)?;
        if let Some(u) = self.sealed(agent, *ws.as_uuid()).await? {
            let share = crate::agent_tokens::share(
                &self.state,
                u,
                agent,
                user,
                *ws.as_uuid(),
                *page.as_uuid(),
                &request,
            )
            .await?;
            return Ok(match share.url {
                Some(url) => format!(
                    "Published. The server now keeps a readable copy of this one page, and \
                     anyone with this link can read it: {url}"
                ),
                None => {
                    "The page is no longer published; its link doesn't work any more.".to_owned()
                }
            });
        }
        let actor = Actor {
            user,
            agent: Some(crate::policy::AgentRights {
                publish: agent.access.publish,
            }),
        };
        let (ws, page) = (*ws.as_uuid(), *page.as_uuid());
        let result = match &request {
            drusite_mcp::ShareRequest::Publish {
                include_subpages,
                allow_search_engines,
            } => {
                crate::publish::publish(
                    &self.state,
                    actor,
                    ws,
                    page,
                    ShareChange {
                        include_subpages: *include_subpages,
                        allow_indexing: *allow_search_engines,
                        ..ShareChange::default()
                    },
                )
                .await
            }
            drusite_mcp::ShareRequest::Unpublish => {
                crate::publish::unpublish(&self.state, actor, ws, page).await
            }
        };
        let share = result.map_err(|e| match e {
            AuthError::NotFound => ToolError::NotFound("no such page".to_owned()),
            AuthError::Forbidden(_, m) => ToolError::Forbidden(m.to_owned()),
            AuthError::BadRequest(_, m) => ToolError::Invalid(m),
            other => ToolError::Server(other.to_string()),
        })?;
        // The person sees it in the agents' activity, like any other change.
        let summary = match (&request, &share.url) {
            (drusite_mcp::ShareRequest::Unpublish, _) => "Took a page off the web".to_owned(),
            (_, Some(_)) => format!(
                "Published a page to the web{}",
                if share.include_subpages {
                    ", with its subpages"
                } else {
                    ""
                }
            ),
            _ => "Changed how a page is published".to_owned(),
        };
        save(
            &self.state,
            user,
            ws,
            Change::default(),
            Record::New(
                agent,
                Activity {
                    tool: "publish_page".to_owned(),
                    summary,
                    effects: Vec::new(),
                },
            ),
        )
        .await?;
        Ok(match share.url {
            Some(url) => format!(
                "Published. Anyone with this link can read it: {url}{}{}",
                if share.include_subpages {
                    " (with its subpages)"
                } else {
                    ""
                },
                if share.allow_indexing {
                    " Search engines may index it."
                } else {
                    ""
                }
            ),
            None => "The page is no longer published; its link doesn't work any more.".to_owned(),
        })
    }

    async fn commit(
        &self,
        agent: &Agent,
        ws: WorkspaceId,
        change: Change,
        activity: Activity,
    ) -> ToolResult<()> {
        let user = user_of(agent)?;
        if let Some(u) = self.sealed(agent, *ws.as_uuid()).await? {
            if !crate::agent_tokens::may_edit(role_in(&self.state, user, *ws.as_uuid()).await?) {
                return Err(ToolError::Forbidden(
                    "the person can only read this workspace".to_owned(),
                ));
            }
            return crate::agent_tokens::save(
                &self.state,
                u,
                agent,
                user,
                *ws.as_uuid(),
                change,
                activity,
            )
            .await;
        }
        save(
            &self.state,
            user,
            *ws.as_uuid(),
            change,
            Record::New(agent, activity),
        )
        .await
    }
}

/// One agent call, as the apps list it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityItem {
    id: Uuid,
    agent: String,
    tool: String,
    summary: String,
    /// Unix milliseconds.
    at: i64,
    undone_at: Option<i64>,
    pages: Vec<Uuid>,
    /// In an end-to-end encrypted workspace (§6.9) the summary is sealed with the workspace's
    /// key: the device opens it. So is what the call changed, which the device undoes itself.
    /// (`effects` says the same in the clear, for apps before 0.14.1; none for calls before it.)
    #[serde(skip_serializing_if = "Option::is_none")]
    sealed_summary: Option<crate::e2ee::B64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sealed_effects: Option<crate::e2ee::B64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effects: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default = "default_list")]
    limit: i64,
}

const fn default_list() -> i64 {
    50
}

fn millis(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
}

type ActivityPageRow = (
    i64,
    Uuid,
    String,
    String,
    Vec<u8>,
    serde_json::Value,
    OffsetDateTime,
    Option<OffsetDateTime>,
    bool,
    Option<Vec<u8>>,
);

type ActivityRow = (
    Uuid,
    String,
    String,
    Vec<u8>,
    serde_json::Value,
    OffsetDateTime,
    Option<OffsetDateTime>,
    bool,
    Option<Vec<u8>>,
);

/// The workspace's keys a request has read, by version: a list of agent calls reads each key once
/// (through the request's transaction, so row-level security decides), not once a call.
type Keys = HashMap<u32, Arc<crate::crypto::WorkspaceKey>>;

async fn open_summary(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    keys: &mut Keys,
    ws: Uuid,
    id: Uuid,
    sealed: &[u8],
) -> Result<String, AuthError> {
    let version = crate::crypto::sealed_key_version(sealed).map_err(AuthError::internal)?;
    let key = match keys.get(&version) {
        Some(key) => Arc::clone(key),
        None => {
            let key = state
                .keys()
                .version(tx, WorkspaceId::from_uuid(ws), version)
                .await
                .map_err(AuthError::internal)?;
            keys.insert(version, Arc::clone(&key));
            key
        }
    };
    let plain = key
        .decrypt(&activity_context(id), sealed)
        .map_err(AuthError::internal)?;
    Ok(String::from_utf8_lossy(&plain).into_owned())
}

/// `GET /api/v1/workspaces/{ws}/agent-activity`: what agents did there, newest first.
async fn list_activity(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<ActivityItem>>, AuthError> {
    let mut tx = state
        .db()
        .as_user(auth.user)
        .await
        .map_err(AuthError::internal)?;
    let rows: Vec<ActivityRow> = sqlx::query_as(
        "SELECT id, agent_name, tool, summary, effects, created_at, undone_at, e2ee,
                sealed_effects
         FROM agent_activity WHERE workspace_id = $1 ORDER BY created_at DESC LIMIT $2",
    )
    .bind(ws)
    .bind(q.limit.clamp(1, 200))
    .fetch_all(&mut *tx)
    .await?;
    let mut items = Vec::with_capacity(rows.len());
    let mut keys = Keys::new();
    for row in rows {
        items.push(activity_item(&state, &mut tx, &mut keys, ws, row).await?);
    }
    tx.commit().await?;
    Ok(Json(items))
}

/// One row of `agent_activity` as the apps list it: its summary opened with the workspace's key,
/// or left sealed for the device in an end-to-end encrypted workspace.
async fn activity_item(
    state: &AppState,
    tx: &mut sqlx::PgConnection,
    keys: &mut Keys,
    ws: Uuid,
    (id, agent, tool, sealed, effects_json, at, undone, e2ee, sealed_effects): ActivityRow,
) -> Result<ActivityItem, AuthError> {
    let (summary, sealed_summary) = if e2ee {
        (String::new(), Some(crate::e2ee::B64(sealed)))
    } else {
        (open_summary(state, tx, keys, ws, id, &sealed).await?, None)
    };
    let effects: Vec<drusite_mcp::Effect> =
        serde_json::from_value(effects_json.clone()).unwrap_or_default();
    let activity = Activity {
        tool: tool.clone(),
        summary: String::new(),
        effects,
    };
    let mut pages: Vec<Uuid> = activity.pages().iter().map(|p| *p.as_uuid()).collect();
    pages.extend(activity.effects.iter().filter_map(|e| match e {
        drusite_mcp::Effect::Created { page } => Some(*page.as_uuid()),
        _ => None,
    }));
    Ok(ActivityItem {
        id,
        agent,
        tool,
        summary,
        at: millis(at),
        undone_at: undone.map(millis),
        pages,
        effects: e2ee.then_some(effects_json),
        sealed_summary,
        sealed_effects: sealed_effects.map(crate::e2ee::B64),
    })
}

/// Which calls `page_activity` lists: one page, newest first, after `before` (the last call of
/// the page before), with the filters the apps offer.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageQuery {
    #[serde(default = "default_page")]
    limit: i64,
    /// The last call shown: its time (unix milliseconds) and ID.
    before: Option<i64>,
    before_id: Option<Uuid>,
    /// One agent's calls, by its name.
    agent: Option<String>,
    /// From this time on, and before this one (unix milliseconds).
    since: Option<i64>,
    until: Option<i64>,
    /// Only undone calls (true), or only those that can still be undone (false).
    undone: Option<bool>,
    /// Words each call's summary holds, case ignored (`drusite_model::search::summary_matches`).
    q: Option<String>,
}

const fn default_page() -> i64 {
    25
}

/// Where the next page starts: after this call.
#[derive(Debug, Serialize)]
struct Cursor {
    at: i64,
    id: Uuid,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityPage {
    items: Vec<ActivityItem>,
    /// Set when older calls may match: ask again with it as `before`.
    next: Option<Cursor>,
    /// The agents with calls in the workspace, for the agent filter: on the first page only.
    #[serde(skip_serializing_if = "Option::is_none")]
    agents: Option<Vec<String>>,
}

/// The most rows one request reads looking for a search's matches. Summaries are sealed, so a
/// search can't be a query: each is opened and read. A rare word in a long history is found a
/// page at a time, `next` saying where the reading stopped.
const SEARCH_SCAN: usize = 2_000;
const SEARCH_BATCH: i64 = 200;

/// `GET /api/v1/workspaces/{ws}/agent-activity/page`: what agents did there, a page at a time,
/// newest first, filtered (DRU-23). In an end-to-end encrypted workspace a summary can't be read
/// here: such calls pass the search, and the device that opens them searches them.
async fn page_activity(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Query(q): Query<PageQuery>,
) -> Result<Json<ActivityPage>, AuthError> {
    let limit = q.limit.clamp(1, 100);
    let search = q.q.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut tx = state
        .db()
        .as_user(auth.user)
        .await
        .map_err(AuthError::internal)?;
    let agents = match q.before {
        None => Some(
            sqlx::query_scalar(
                "SELECT DISTINCT agent_name FROM agent_activity WHERE workspace_id = $1
                 ORDER BY agent_name LIMIT 200",
            )
            .bind(ws)
            .fetch_all(&mut *tx)
            .await?,
        ),
        Some(_) => None,
    };
    let mut items = Vec::new();
    let mut keys = Keys::new();
    let mut after = q.before.map(|at| (at, q.before_id.unwrap_or(Uuid::max())));
    let mut scanned = 0usize;
    let next = 'pages: loop {
        // Without a search every row matches: a page and one more, to know if there are more.
        let batch = if search.is_some() {
            SEARCH_BATCH
        } else {
            limit + 1
        };
        let rows: Vec<ActivityPageRow> = sqlx::query_as(
            "SELECT at_ms, id, agent_name, tool, summary, effects, created_at, undone_at, e2ee,
                sealed_effects
             FROM agent_activity
             WHERE workspace_id = $1
               AND ($2::bigint IS NULL OR (at_ms, id) < ($2, $3))
               AND ($4::text IS NULL OR agent_name = $4)
               AND ($5::bigint IS NULL OR at_ms >= $5)
               AND ($6::bigint IS NULL OR at_ms < $6)
               AND ($7::boolean IS NULL OR (undone_at IS NOT NULL) = $7)
             ORDER BY at_ms DESC, id DESC
             LIMIT $8",
        )
        .bind(ws)
        .bind(after.map(|(at, _)| at))
        .bind(after.map(|(_, id)| id))
        .bind(q.agent.as_deref())
        .bind(q.since)
        .bind(q.until)
        .bind(q.undone)
        .bind(batch)
        .fetch_all(&mut *tx)
        .await?;
        let read_all = (rows.len() as i64) < batch;
        for (at_ms, id, agent, tool, summary, effects, created, undone, e2ee, sealed) in rows {
            let row = (
                id, agent, tool, summary, effects, created, undone, e2ee, sealed,
            );
            let item = activity_item(&state, &mut tx, &mut keys, ws, row).await?;
            // A sealed summary can't be read here: the device searches it.
            let found = search.is_none_or(|words| {
                item.sealed_summary.is_some()
                    || drusite_model::search::summary_matches(&item.summary, words)
            });
            if found && items.len() as i64 == limit {
                // A match past a full page: there are more, after the page's last call.
                break 'pages after.map(|(at, id)| Cursor { at, id });
            }
            scanned += 1;
            after = Some((at_ms, id));
            if found {
                items.push(item);
            }
        }
        if read_all {
            break None;
        }
        if scanned >= SEARCH_SCAN {
            // Stopped reading: the next page goes on from the last row read.
            break after.map(|(at, id)| Cursor { at, id });
        }
    };
    tx.commit().await?;
    Ok(Json(ActivityPage {
        items,
        next,
        agents,
    }))
}

/// `POST /api/v1/workspaces/{ws}/agent-activity/{id}/undone`: a device undid a call in an
/// end-to-end encrypted workspace itself (its edit came by sync, sealed): it's marked undone.
async fn mark_undone(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can only read",
        ));
    }
    let mut tx = state
        .db()
        .as_user(auth.user)
        .await
        .map_err(AuthError::internal)?;
    let done = sqlx::query(
        "UPDATE agent_activity SET undone_at = now(), undone_by = $3
         WHERE id = $1 AND workspace_id = $2 AND e2ee AND undone_at IS NULL",
    )
    .bind(id)
    .bind(ws)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::json!({
        "status": if done.rows_affected() > 0 { "undone" } else { "unchanged" }
    })))
}

/// `POST /api/v1/workspaces/{ws}/agent-activity/{id}/undo`: takes back what one call did,
/// keeping everything that changed since.
async fn undo_activity(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AuthError> {
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can only read",
        ));
    }
    let mut tx = state
        .db()
        .as_user(auth.user)
        .await
        .map_err(AuthError::internal)?;
    let row: Option<(String, serde_json::Value, Option<OffsetDateTime>, bool)> = sqlx::query_as(
        "SELECT tool, effects, undone_at, e2ee FROM agent_activity WHERE id = $1 AND workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some((tool, effects, undone, e2ee)) = row else {
        return Err(AuthError::NotFound);
    };
    if undone.is_some() {
        return Ok(Json(serde_json::json!({ "status": "already_undone" })));
    }
    if e2ee {
        // The server can't open an encrypted workspace outside an agent's own request: the
        // person's device undoes it, then says so (`…/undone`).
        return Err(AuthError::BadRequest(
            "on_device",
            "this workspace is end-to-end encrypted: undo it in the Drusite app".to_owned(),
        ));
    }
    let activity = Activity {
        tool,
        summary: String::new(),
        effects: serde_json::from_value(effects).map_err(AuthError::internal)?,
    };
    let tool_error = |e: ToolError| match e {
        ToolError::Forbidden(m) => AuthError::BadRequest("forbidden", m),
        ToolError::NotFound(_) => AuthError::NotFound,
        other => AuthError::internal(anyhow::anyhow!("{other:?}")),
    };
    let doc = load_doc(&state, auth.user, ws, "workspace")
        .await
        .map_err(tool_error)?
        .ok_or(AuthError::NotFound)?;
    let mut workspace = Workspace::load_all(&doc.parts()).map_err(AuthError::internal)?;
    let mut pages = HashMap::new();
    for page in activity.pages() {
        let doc = load_doc(&state, auth.user, *page.as_uuid(), "page")
            .await
            .map_err(tool_error)?
            .ok_or(AuthError::NotFound)?;
        pages.insert(
            page,
            Page::load_all(&doc.parts()).map_err(AuthError::internal)?,
        );
    }
    let now = millis(OffsetDateTime::now_utc());
    let change =
        drusite_mcp::undo(&activity, &mut workspace, &mut pages, now).map_err(tool_error)?;
    save(&state, auth.user, ws, change, Record::Undone(id))
        .await
        .map_err(tool_error)?;
    Ok(Json(serde_json::json!({ "status": "undone" })))
}
