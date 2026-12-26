// SPDX-License-Identifier: AGPL-3.0-or-later

//! Staying signed in to a server, and in sync with it: what the apps run.
//!
//! A [`Supervisor`] owns the device's connection. Signed in, it keeps one sync connection open
//! ([`crate::sync::net::run`]), refreshing the access token before it runs out and reconnecting
//! with backoff when the network goes away. It reports how things stand as an
//! [`AccountStatus`], which the app forwards to the UI.
//!
//! Every request to the server (sync, attachments, Ask, sharing) uses the one access token the
//! supervisor holds. It's refreshed a minute before it runs out, even while the connection stays
//! open, and a request the server refuses with `invalid_token` refreshes and tries once more.
//!
//! The refresh token is kept in the encrypted store, and rotates on every refresh: the new one
//! is saved before the access token is used. The device key never leaves the platform's key
//! store; it signs a DPoP proof per connection and per refresh.
//!
//! Signing in is two halves, because the middle happens in the system browser:
//! [`Supervisor::begin_sign_in`] gives the page to open, and [`Supervisor::finish_sign_in`]
//! takes the redirect the browser came back with.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use drusite_model::WorkspaceId;
use serde::Deserialize;
use tokio::sync::Notify;
use url::Url;

use crate::api::{AccountStatus, SyncPhase};
use crate::auth::{self, Authorization, DeviceKey};
use crate::engine::Core;
use crate::sync::SyncError;
use crate::sync::net::{self, NetError};

pub mod ai;
mod api;
pub(crate) mod ask;
mod convert;
mod share;

#[cfg(feature = "ai")]
pub use ask::DeviceModel;
pub use ask::Question;

/// Refresh the access token when it has less than this left (or less than half its life, for
/// tokens shorter than two minutes).
const REFRESH_BEFORE: Duration = Duration::from_secs(60);
/// How long to wait before trying again after refreshing ahead of time failed.
const REFRESH_RETRY: Duration = Duration::from_secs(30);
/// How many times a refresh goes, with a new proof each time, while the server refuses the
/// proof; and the wait before the second (doubled before each after).
const PROOF_TRIES: u32 = 3;
const PROOF_RETRY: Duration = Duration::from_secs(1);
/// How long one HTTP request may take.
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// The shortest and longest wait before reconnecting.
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
/// How long to wait after a failure a retry is unlikely to fix.
const FAILED_RETRY: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    NotDrusite(String),
    #[error("the server refused: {0}")]
    Refused(String),
    #[error("no sign-in is waiting for that answer")]
    NoSignIn,
    #[error(transparent)]
    Auth(#[from] auth::AuthError),
    #[error(transparent)]
    Core(#[from] crate::Error),
    #[error("the core is unusable after a panic elsewhere")]
    Poisoned,
}

/// The device key, shared with the connection task.
pub type SharedKey = Arc<dyn DeviceKey + Send + Sync>;

/// Turns what someone typed into a server's base URL: `https://` when no scheme is given, and a
/// trailing slash, so paths join under it.
pub fn server_url(typed: &str) -> Result<Url, AccountError> {
    let typed = typed.trim();
    let with_scheme = if typed.contains("://") {
        typed.to_owned()
    } else {
        format!("https://{typed}")
    };
    let mut url = Url::parse(&with_scheme)
        .map_err(|_| AccountError::NotDrusite(format!("“{typed}” isn't a server address")))?;
    if !matches!(url.scheme(), "https" | "http") || url.host().is_none() {
        return Err(AccountError::NotDrusite(format!(
            "“{typed}” isn't a server address"
        )));
    }
    url.set_query(None);
    url.set_fragment(None);
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    Ok(url)
}

#[derive(Debug, Deserialize)]
struct Metadata {
    issuer: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    expires_in: u64,
    refresh_token: String,
}

#[derive(Debug, Deserialize)]
struct OAuthError {
    error: String,
    /// Drusite's own API calls it `message`.
    #[serde(default, alias = "message")]
    error_description: String,
}

/// A workspace as `GET /api/v1/workspaces` lists it (in camelCase, as all of the server's API).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceInfo {
    id: WorkspaceId,
    role: String,
    /// Older servers don't name workspaces.
    #[serde(default)]
    name: String,
    /// End-to-end encrypted (newer servers say).
    #[serde(default)]
    encrypted: bool,
    /// Its owner lets the server's AI read pages when asked (newer servers say). Read as
    /// `serverAi`: read as `server_ai`, it was always missing, so every sign-in and restart noted
    /// it as off and Ask stopped using the server.
    #[serde(default)]
    server_ai: bool,
}

#[derive(Debug, Deserialize)]
struct Me {
    id: String,
    email: String,
}

/// A blocking HTTP call failed.
enum HttpError {
    /// The network, or a server that answers garbage: worth retrying.
    Network(String),
    /// The server said no (an OAuth error, or another 4xx). `server_time` is its `Date` header,
    /// if it sent one.
    Refused {
        code: String,
        description: String,
        server_time: Option<i64>,
    },
}

impl From<HttpError> for AccountError {
    fn from(e: HttpError) -> Self {
        match e {
            HttpError::Network(m) => Self::Unreachable(m),
            HttpError::Refused {
                code, description, ..
            } => Self::Refused(format!("{code}: {description}")),
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into()
}

fn read<T: serde::de::DeserializeOwned>(
    response: Result<http::Response<ureq::Body>, ureq::Error>,
) -> Result<T, HttpError> {
    let mut response = response.map_err(|e| HttpError::Network(e.to_string()))?;
    let status = response.status();
    if status.is_success() {
        let unexpected =
            |e: &dyn std::fmt::Display| HttpError::Network(format!("unexpected answer: {e}"));
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|e| unexpected(&e))?;
        // Nothing to say (a member removed): as JSON, `null`.
        let json = if body.is_empty() { "null" } else { &body };
        return serde_json::from_str(json).map_err(|e| unexpected(&e));
    }
    if status.is_client_error() {
        let server_time = response
            .headers()
            .get(http::header::DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(auth::http_date);
        let body: Option<OAuthError> = response.body_mut().read_json().ok();
        return Err(match body {
            Some(e) => HttpError::Refused {
                code: e.error,
                description: e.error_description,
                server_time,
            },
            None => HttpError::Refused {
                code: status.as_u16().to_string(),
                description: status.canonical_reason().unwrap_or_default().to_owned(),
                server_time,
            },
        });
    }
    // "Not now" from the server itself, with a reason that isn't its being down.
    if status == http::StatusCode::SERVICE_UNAVAILABLE
        && let Ok(e) = response.body_mut().read_json::<OAuthError>()
        && AI_OFF.contains(&e.error.as_str())
    {
        return Err(HttpError::Refused {
            code: e.error,
            description: e.error_description,
            server_time: None,
        });
    }
    Err(HttpError::Network(format!("the server answered {status}")))
}

/// The server's codes for not reading an encrypted workspace when asked: its owner said no, or its
/// own configuration does.
pub(crate) const AI_OFF: [&str; 2] = [NOT_OPTED_IN, "server_ai_off"];
pub(crate) const NOT_OPTED_IN: &str = "not_opted_in";

/// Runs a blocking HTTP call off the async threads.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, HttpError> + Send + 'static,
) -> Result<T, HttpError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| HttpError::Network(e.to_string()))?
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

struct Inner {
    core: Arc<Mutex<Core>>,
    key: SharedKey,
    device_name: String,
    on_status: Box<dyn Fn(&AccountStatus) + Send + Sync>,
    status: Mutex<AccountStatus>,
    /// The sign-in waiting in the browser, if any.
    pending: Mutex<Option<Authorization>>,
    /// Wakes the loop: drop the connection or the wait, and look again.
    wake: Notify,
    /// Set by [`Supervisor::stop`]: the loop ends when it next wakes.
    stopped: AtomicBool,
    /// The server and the access token every request uses: the sync connection, attachments,
    /// Ask, sharing. Only [`access`] changes it once signed in.
    current: Mutex<Option<Session>>,
    /// Held while refreshing, so the sync loop and a request never both spend the refresh token
    /// (it rotates on every use).
    refreshing: tokio::sync::Mutex<()>,
    /// The server, and the version it gave when sync last connected to it.
    server_version: Mutex<Option<(String, String)>>,
}

#[derive(Clone)]
struct Session {
    server: Url,
    access: Access,
}

/// The device's connection to its server. Cheap to clone; every clone is the same supervisor.
#[derive(Clone)]
pub struct Supervisor {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> Result<MutexGuard<'_, T>, AccountError> {
    m.lock().map_err(|_| AccountError::Poisoned)
}

impl Supervisor {
    /// Starts supervising `core`'s connection on `runtime`, signing with `key`. `device_name`
    /// is how the server lists this device. `on_status` hears every change of status.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        core: Arc<Mutex<Core>>,
        key: SharedKey,
        device_name: impl Into<String>,
        on_status: impl Fn(&AccountStatus) + Send + Sync + 'static,
    ) -> Self {
        // Both rustls users (the WebSocket and HTTP) take the process's default provider. Only
        // one may be installed; a second install is refused, which is fine.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let initial = match core
            .lock()
            .ok()
            .and_then(|c| c.store.account().ok())
            .flatten()
        {
            Some(a) if a.refresh_token.is_some() => AccountStatus {
                server: Some(a.server),
                email: a.email,
                phase: SyncPhase::Connecting,
                message: None,
                server_version: None,
            },
            _ => AccountStatus::signed_out(None),
        };
        let inner = Arc::new(Inner {
            core,
            key,
            device_name: device_name.into(),
            on_status: Box::new(on_status),
            status: Mutex::new(initial),
            pending: Mutex::new(None),
            wake: Notify::new(),
            stopped: AtomicBool::new(false),
            current: Mutex::new(None),
            refreshing: tokio::sync::Mutex::new(()),
            server_version: Mutex::new(None),
        });
        // Opening another workspace reconnects, for it.
        if let Ok(mut core) = inner.core.lock() {
            let weak = Arc::downgrade(&inner);
            core.set_switch_listener(Some(Box::new(move || {
                if let Some(inner) = weak.upgrade() {
                    inner.wake.notify_one();
                }
            })));
        }
        runtime.spawn(run(Arc::clone(&inner)));
        Self { inner }
    }

    pub fn status(&self) -> AccountStatus {
        self.inner
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| AccountStatus::signed_out(None))
    }

    /// Drops the connection and ends the supervisor, for good. The store keeps the account, so
    /// a supervisor started later on the same store carries on.
    pub fn stop(&self) {
        self.inner.stopped.store(true, Ordering::SeqCst);
        self.inner.wake.notify_one();
    }

    /// Reconnects now instead of after the backoff: the app came back to the foreground, or the
    /// network came back.
    pub fn kick(&self) {
        self.inner.wake.notify_one();
    }

    /// Starts signing in to the server at `typed` (as the person typed it), coming back to
    /// `redirect_uri`. Returns the page to open in the browser.
    pub async fn begin_sign_in(
        &self,
        typed: &str,
        redirect_uri: &str,
    ) -> Result<Url, AccountError> {
        let typed_url = server_url(typed)?;
        let metadata_url = typed_url
            .join(".well-known/oauth-authorization-server")
            .map_err(|e| AccountError::NotDrusite(e.to_string()))?;
        let agent = agent();
        let metadata: Metadata = blocking(move || read(agent.get(metadata_url.as_str()).call()))
            .await
            .map_err(|e| match e {
                HttpError::Network(m) => {
                    AccountError::Unreachable(format!("can't reach {typed_url}: {m}"))
                }
                HttpError::Refused { .. } => AccountError::NotDrusite(format!(
                    "{typed_url} doesn't look like a Drusite server"
                )),
            })?;
        // The issuer is the server's own idea of its address; sign-in answers and proofs are
        // checked against it, so use it rather than what was typed.
        let server = server_url(&metadata.issuer)?;
        if server != typed_url {
            // Reached under another name (an IP address, a LAN name): the browser and sync will
            // both go to the issuer, so make sure this device can reach it before sending the
            // person to a page that won't load.
            let probe = server
                .join(".well-known/oauth-authorization-server")
                .map_err(|e| AccountError::NotDrusite(e.to_string()))?;
            let http = self::agent();
            if let Err(HttpError::Network(m)) =
                blocking(move || read::<Metadata>(http.get(probe.as_str()).call())).await
            {
                return Err(AccountError::Unreachable(format!(
                    "{typed_url} answers as {server}, but this device can't reach {server} ({m}). \
                     The server's public_url should be an address its devices can reach."
                )));
            }
        }
        let auth = Authorization::new(&server, redirect_uri, &self.inner.key.jwk().thumbprint())?;
        let url = auth.url().clone();
        *lock(&self.inner.pending)? = Some(auth);
        self.set(AccountStatus {
            server: Some(server.to_string()),
            email: None,
            phase: SyncPhase::SigningIn,
            message: None,
            server_version: None,
        });
        Ok(url)
    }

    /// Finishes signing in with the redirect the browser came back with.
    pub async fn finish_sign_in(&self, callback: &Url) -> Result<(), AccountError> {
        let auth = lock(&self.inner.pending)?
            .take()
            .ok_or(AccountError::NoSignIn)?;
        let result = self.exchange(&auth, callback).await;
        match &result {
            Ok(()) => self.inner.wake.notify_one(),
            Err(e) => self.set(AccountStatus::signed_out(Some(format!(
                "Signing in didn't work: {e}"
            )))),
        }
        result
    }

    async fn exchange(&self, auth: &Authorization, callback: &Url) -> Result<(), AccountError> {
        let code = auth.code_from(callback)?;
        let server = server_url(auth.server().as_str())?;
        let endpoint = auth::token_endpoint(&server)?;
        let proof = auth::proof(&*self.inner.key, "POST", &endpoint, None, now())?;
        let form = auth.token_form(&code, &self.inner.device_name);
        let agent = agent();
        let tokens: Tokens = blocking(move || {
            read(
                agent
                    .post(endpoint.as_str())
                    .header("DPoP", &proof)
                    .send_form(form.iter().map(|(k, v)| (*k, v.as_str()))),
            )
        })
        .await?;
        // Who this is there, first: a server set up again at its old address knows the same
        // person under a new ID, and has nothing this device remembers it having.
        let me = get_json::<Me>(&server, "api/v1/me", &tokens.access_token, &self.inner.key)
            .await
            .ok();
        {
            let mut core = lock(&self.inner.core)?;
            core.signed_in(
                server.as_str(),
                &tokens.refresh_token,
                me.as_ref().map(|m| m.id.as_str()),
            )?;
            if let Some(me) = &me {
                core.store.set_account_email(&me.email)?;
            }
        }
        *lock(&self.inner.current)? = Some(Session {
            server,
            access: Access::new(tokens.access_token, tokens.expires_in),
        });
        Ok(())
    }

    /// The browser half of a sign-in failed before there was an answer to finish with.
    pub fn sign_in_failed(&self, message: &str) {
        if let Ok(mut pending) = self.inner.pending.lock() {
            pending.take();
        }
        self.set(AccountStatus::signed_out(Some(format!(
            "Signing in didn't work: {message}"
        ))));
        self.inner.wake.notify_one();
    }

    /// Gives up a sign-in still waiting in the browser.
    pub fn cancel_sign_in(&self) {
        if let Ok(mut pending) = self.inner.pending.lock()
            && pending.take().is_some()
        {
            self.inner.wake.notify_one();
        }
    }

    /// Signs out: drops the connection, forgets the refresh token, and asks the server to
    /// revoke it (best effort: offline, the server's grant simply goes unused).
    pub async fn sign_out(&self) -> Result<(), AccountError> {
        let account = {
            let mut core = lock(&self.inner.core)?;
            let account = core.store.account()?;
            core.store.sign_out()?;
            account
        };
        *lock(&self.inner.current)? = None;
        self.inner.wake.notify_one();
        if let Some(account) = account
            && let Some(token) = account.refresh_token
            && let Ok(server) = server_url(&account.server)
            && let Ok(endpoint) = server.join("oauth/revoke")
        {
            let agent = agent();
            let form = [
                ("token", token),
                ("token_type_hint", "refresh_token".to_owned()),
                ("client_id", auth::CLIENT_ID.to_owned()),
            ];
            let _ = blocking(move || {
                agent
                    .post(endpoint.as_str())
                    .send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
                    .map(drop)
                    .map_err(|e| HttpError::Network(e.to_string()))
            })
            .await;
        }
        Ok(())
    }

    fn set(&self, status: AccountStatus) {
        set_status(&self.inner, status);
    }

    /// The server and an access token that isn't about to run out, refreshing it if it is.
    /// `stale` is a token the server just refused: it's replaced even if it should still be
    /// good (the server's clock, or a token revoked early).
    async fn access(&self, stale: Option<&str>) -> Result<(Url, String), TokenError> {
        access(&self.inner, stale).await
    }

    pub(crate) fn workspace(&self) -> Result<String, String> {
        self.open_workspace().map(|ws| ws.to_string())
    }

    /// The open workspace, for a request to name from start to end: another may be opened while
    /// it's out ([`Core::still_open`]).
    pub(crate) fn open_workspace(&self) -> Result<WorkspaceId, String> {
        self.inner
            .core
            .lock()
            .map(|c| c.workspace_id())
            .map_err(|_| "the core crashed".to_owned())
    }

    /// The newest 200 things agents did through the server in this device's workspace, newest
    /// first, as a server from before `server_agent_activity_page` lists them. In an end-to-end
    /// encrypted workspace, each call's summary is sealed with the workspace's key and opened
    /// here.
    async fn server_agent_activity(&self) -> Result<Vec<crate::api::AgentCall>, String> {
        let ws = self.workspace()?;
        let items: serde_json::Value = self
            .call(
                "GET",
                &format!("api/v1/workspaces/{ws}/agent-activity?limit=200"),
                None,
            )
            .await
            .map_err(|f| f.message)?;
        let core = lock(&self.inner.core).map_err(|e| e.to_string())?;
        core.open_server_agent_calls(&items.to_string())
            .map_err(|e| e.message)
    }

    /// A page of what agents did through the server in this device's workspace (DRU-23),
    /// newest first, filtered, with the agents there are on the first page. In an end-to-end
    /// encrypted workspace the server can't read the summaries to search them: this device
    /// searches them once opened. A server from before these pages lists only its newest 200
    /// calls, which are filtered here.
    pub async fn server_agent_activity_page(
        &self,
        query: &crate::api::AgentActivityQuery,
    ) -> Result<(crate::agent_activity::SourcePage, Vec<String>), String> {
        use crate::agent_activity::SourcePage;
        #[derive(Deserialize)]
        struct Page {
            items: serde_json::Value,
            next: Option<crate::api::AgentCursor>,
            agents: Option<Vec<String>>,
        }
        let ws = self.workspace()?;
        let path = format!(
            "api/v1/workspaces/{ws}/agent-activity/page?{}",
            activity_params(query)
        );
        match self.call::<Page>("GET", &path, None).await {
            Ok(page) => {
                let calls = {
                    let core = lock(&self.inner.core).map_err(|e| e.to_string())?;
                    core.open_server_agent_calls(&page.items.to_string())
                        .map_err(|e| e.message)?
                };
                // The server let sealed summaries through a search: they're read here.
                let calls = calls.into_iter().filter(|c| query.passes(c)).collect();
                Ok((
                    SourcePage {
                        calls,
                        next: page.next,
                    },
                    page.agents.unwrap_or_default(),
                ))
            }
            Err(f) if matches!(f.code.as_deref(), Some("404" | "not_found")) => {
                let mut calls: Vec<crate::api::AgentCall> = self
                    .server_agent_activity()
                    .await?
                    .into_iter()
                    .filter(|c| query.passes(c) && query.after_cursor(c))
                    .collect();
                let mut agents: Vec<String> = calls.iter().map(|c| c.agent.clone()).collect();
                agents.sort();
                agents.dedup();
                calls.sort_by(|a, b| (b.at, &b.id).cmp(&(a.at, &a.id)));
                Ok((SourcePage { calls, next: None }, agents))
            }
            Err(f) => Err(f.message),
        }
    }

    /// Undoes an agent's call on the server; the change comes back here by sync. In an
    /// end-to-end encrypted workspace the server can't: this device undoes it, and says so.
    pub async fn undo_server_agent_call(&self, id: &str) -> Result<(), String> {
        let ws = self.open_workspace()?;
        let done: Result<serde_json::Value, _> = self
            .call(
                "POST",
                &format!("api/v1/workspaces/{ws}/agent-activity/{id}/undo"),
                None,
            )
            .await;
        match done {
            Ok(_) => Ok(()),
            Err(f) if f.code.as_deref() == Some("on_device") => {
                let items: Vec<serde_json::Value> = self
                    .call(
                        "GET",
                        &format!("api/v1/workspaces/{ws}/agent-activity?limit=200"),
                        None,
                    )
                    .await
                    .map_err(|f| f.message)?;
                let item = items
                    .iter()
                    .find(|i| i["id"].as_str() == Some(id))
                    .ok_or_else(|| "that agent call isn't listed any more".to_owned())?;
                {
                    let mut core = lock(&self.inner.core).map_err(|e| e.to_string())?;
                    core.still_open(ws).map_err(|e| e.message)?;
                    core.undo_sealed_agent_call(
                        id,
                        item["sealedSummary"].as_str(),
                        &item["effects"].to_string(),
                    )
                    .map_err(|e| e.message)?;
                }
                let _: serde_json::Value = self
                    .call(
                        "POST",
                        &format!("api/v1/workspaces/{ws}/agent-activity/{id}/undone"),
                        None,
                    )
                    .await
                    .map_err(|f| f.message)?;
                Ok(())
            }
            Err(f) => Err(f.message),
        }
    }
}

/// The query string of `GET ws/agent-activity/page` for a page of agent calls.
fn activity_params(query: &crate::api::AgentActivityQuery) -> String {
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    params.append_pair("limit", &query.page_size().to_string());
    if let Some(after) = &query.after {
        params.append_pair("before", &after.at.to_string());
        params.append_pair("beforeId", &after.id);
    }
    if let Some(words) = query.words() {
        params.append_pair("q", words);
    }
    if let Some(agent) = &query.agent {
        params.append_pair("agent", agent);
    }
    if let Some(since) = query.since {
        params.append_pair("since", &since.to_string());
    }
    if let Some(until) = query.until {
        params.append_pair("until", &until.to_string());
    }
    if let Some(undone) = query.undone {
        params.append_pair("undone", if undone { "true" } else { "false" });
    }
    params.finish()
}

fn set_status(inner: &Inner, mut status: AccountStatus) {
    // The server's version stays known while it's the same server, offline or not.
    if let Ok(known) = inner.server_version.lock() {
        status.server_version = known
            .as_ref()
            .filter(|(server, _)| status.server.as_ref() == Some(server))
            .map(|(_, version)| version.clone());
    }
    let Ok(mut current) = inner.status.lock() else {
        return;
    };
    if *current != status {
        current.clone_from(&status);
        drop(current);
        (inner.on_status)(&status);
    }
}

/// GETs `path` on `server` as JSON, with the access token and a proof.
async fn get_json<T: serde::de::DeserializeOwned + Send + 'static>(
    server: &Url,
    path: &str,
    access_token: &str,
    key: &SharedKey,
) -> Result<T, HttpError> {
    let url = server
        .join(path)
        .map_err(|e| HttpError::Network(e.to_string()))?;
    let access_token = access_token.to_owned();
    let key = Arc::clone(key);
    let agent = agent();
    blocking(move || {
        // Made here rather than before the wait for a thread, so it's as fresh as it can be.
        let proof = auth::proof(&*key, "GET", &url, Some(&access_token), now())
            .map_err(|e| HttpError::Network(e.to_string()))?;
        let authorization = format!("DPoP {access_token}");
        read(
            agent
                .get(url.as_str())
                .header("Authorization", &authorization)
                .header("DPoP", &proof)
                .call(),
        )
    })
    .await
}

/// What to do after an attempt.
enum Next {
    /// Go again now.
    Now,
    /// Wait this long (or until woken), then go again.
    Wait(Duration),
    /// Wait until woken.
    Idle,
}

#[derive(Clone)]
struct Access {
    token: String,
    expires: tokio::time::Instant,
    lifetime: Duration,
}

impl Access {
    fn new(token: String, expires_in: u64) -> Self {
        let lifetime = Duration::from_secs(expires_in);
        Self {
            token,
            expires: tokio::time::Instant::now() + lifetime,
            lifetime,
        }
    }

    /// When to refresh it: a minute before it runs out, or halfway for a short one, so a
    /// one-minute token isn't refreshed on every request.
    fn refresh_at(&self) -> tokio::time::Instant {
        self.expires
            .checked_sub(REFRESH_BEFORE.min(self.lifetime / 2))
            .unwrap_or(self.expires)
    }

    fn usable(&self) -> bool {
        tokio::time::Instant::now() < self.refresh_at()
    }
}

/// Why there's no access token to use.
#[derive(Debug)]
pub(crate) enum TokenError {
    /// No account on this device, or the server just signed it out.
    SignedOut,
    /// The server can't be reached to refresh it.
    Network(String),
    /// The server didn't take the refresh, but didn't say the sign-in is gone: the words for the
    /// person. Signed in still, and tried again later.
    Refused(String),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut => f.write_str("not signed in to a server"),
            Self::Network(m) | Self::Refused(m) => f.write_str(m),
        }
    }
}

impl From<TokenError> for String {
    fn from(e: TokenError) -> Self {
        e.to_string()
    }
}

/// The token in use, refreshed first if it's about to run out or is `stale`. One refresh at a
/// time: whoever waited behind another's refresh takes its result.
async fn access(inner: &Inner, stale: Option<&str>) -> Result<(Url, String), TokenError> {
    let _one = inner.refreshing.lock().await;
    let account = inner
        .core
        .lock()
        .map_err(|_| TokenError::Network("the core crashed".to_owned()))?
        .store
        .account()
        .map_err(|e| TokenError::Network(format!("can't read the store: {e}")))?;
    let Some((server, refresh_token)) =
        account.and_then(|a| a.refresh_token.map(|t| (a.server, t)))
    else {
        if let Ok(mut current) = inner.current.lock() {
            *current = None;
        }
        return Err(TokenError::SignedOut);
    };
    let server = server_url(&server).map_err(|e| TokenError::Network(e.to_string()))?;
    let held = inner.current.lock().ok().and_then(|c| c.clone());
    if let Some(s) = held
        && s.server == server
        && s.access.usable()
        && stale != Some(s.access.token.as_str())
    {
        return Ok((s.server, s.access.token));
    }
    let mut tries = 0;
    let mut wait = PROOF_RETRY;
    let (code, description) = loop {
        match refresh(inner, &server, &refresh_token).await {
            // Signed out, or in again, while the server answered: that stands.
            Ok(None) => return Err(TokenError::SignedOut),
            Ok(Some((a, kept))) => {
                let token = a.token.clone();
                let Ok(core) = inner.core.lock() else {
                    return Err(TokenError::Network("the core crashed".to_owned()));
                };
                if !core.store.is_signed_in_with(&kept).unwrap_or(false) {
                    return Err(TokenError::SignedOut);
                }
                if let Ok(mut current) = inner.current.lock() {
                    *current = Some(Session {
                        server: server.clone(),
                        access: a,
                    });
                }
                return Ok((server, token));
            }
            Err(HttpError::Network(m)) => return Err(TokenError::Network(m)),
            Err(HttpError::Refused {
                code,
                description,
                server_time,
            }) => {
                // The proof, not the sign-in: too old (made before the device slept), too new,
                // used before, or from another key. The server refuses it without spending the
                // refresh token, so the token is still good: make a new proof and go again, on
                // the server's time if this device's clock is out.
                if code == "invalid_dpop_proof" {
                    if let Some(server_time) = server_time {
                        auth::learn_clock_offset(server_time, now());
                    }
                    tries += 1;
                    if tries < PROOF_TRIES {
                        tokio::time::sleep(wait).await;
                        wait *= 2;
                        continue;
                    }
                }
                break (code, description);
            }
        }
    };
    // Only `invalid_grant` means the sign-in is gone (revoked, run out, or the refresh token
    // used twice). Anything else (a proof still refused, a proxy's 404 or 429) leaves the
    // device signed in, to try again later.
    if code != "invalid_grant" {
        return Err(TokenError::Refused(format!(
            "The server didn't take this device's sign-in just now ({code}: {description}). \
             Drusite will try again; if this keeps happening, sign out and in again."
        )));
    }
    if let Ok(mut core) = inner.core.lock() {
        // The sign-in that's gone may not be the one this device has by now.
        if !core
            .store
            .is_signed_in_with(&refresh_token)
            .unwrap_or(false)
        {
            return Err(TokenError::SignedOut);
        }
        let _ = core.store.sign_out();
    }
    if let Ok(mut current) = inner.current.lock() {
        *current = None;
    }
    eprintln!("drusite: the server ended this device's sign-in ({code}: {description})");
    set_status(
        inner,
        AccountStatus::signed_out(Some(
            "The server no longer accepts this device's sign-in. Your notes are safe on this \
             device: sign in again to keep syncing."
                .to_owned(),
        )),
    );
    inner.wake.notify_one();
    Err(TokenError::SignedOut)
}

/// When the token in use should be refreshed.
fn refresh_due(inner: &Inner) -> tokio::time::Instant {
    inner
        .current
        .lock()
        .ok()
        .and_then(|c| c.as_ref().map(|s| s.access.refresh_at()))
        .unwrap_or_else(|| tokio::time::Instant::now() + REFRESH_BEFORE)
}

/// The supervisor's loop: one attempt at a time, until the app exits.
async fn run(inner: Arc<Inner>) {
    let mut backoff = BACKOFF_MIN;
    while !inner.stopped.load(Ordering::SeqCst) {
        let next = attempt(&inner, &mut backoff).await;
        if inner.stopped.load(Ordering::SeqCst) {
            break;
        }
        match next {
            Next::Now => {}
            Next::Wait(d) => {
                tokio::select! {
                    () = tokio::time::sleep(d) => {}
                    () = inner.wake.notified() => {}
                }
            }
            Next::Idle => inner.wake.notified().await,
        }
    }
}

/// The next backoff: doubled up to the maximum, with up to a quarter of jitter so devices don't
/// all come back at once after the server restarts.
fn grow(backoff: &mut Duration) -> Duration {
    let current = *backoff;
    *backoff = (current * 2).min(BACKOFF_MAX);
    let mut byte = [0u8; 1];
    let _ = getrandom::fill(&mut byte);
    current + current.mul_f64(f64::from(byte[0]) / 1024.0)
}

async fn attempt(inner: &Arc<Inner>, backoff: &mut Duration) -> Next {
    let account = match inner.core.lock().map(|c| c.store.account()) {
        Ok(Ok(a)) => a,
        Ok(Err(e)) => return failed(inner, None, None, &format!("can't read the store: {e}")),
        Err(_) => return failed(inner, None, None, "the core crashed; restart Drusite"),
    };
    let signing_in = inner.pending.lock().is_ok_and(|p| p.is_some());
    let Some(account) = account.filter(|a| a.refresh_token.is_some()) else {
        if let Ok(mut current) = inner.current.lock() {
            *current = None;
        }
        if !signing_in {
            let message = inner.status.lock().ok().and_then(|s| {
                (s.phase == SyncPhase::SignedOut)
                    .then(|| s.message.clone())
                    .flatten()
            });
            set_status(inner, AccountStatus::signed_out(message));
        }
        return Next::Idle;
    };
    let status = |phase, message: Option<String>| AccountStatus {
        server: Some(account.server.clone()),
        email: account.email.clone(),
        phase,
        message,
        server_version: None,
    };

    let usable = inner
        .current
        .lock()
        .is_ok_and(|c| c.as_ref().is_some_and(|s| s.access.usable()));
    if !usable {
        set_status(inner, status(SyncPhase::Connecting, None));
    }
    let (server, token) = match access(inner, None).await {
        Ok(ok) => ok,
        // The status already says so.
        Err(TokenError::SignedOut) => return Next::Idle,
        Err(TokenError::Network(m)) => {
            set_status(inner, status(SyncPhase::Offline, Some(offline(&m))));
            return Next::Wait(grow(backoff));
        }
        Err(TokenError::Refused(m)) => {
            return failed(inner, Some(&account.server), account.email.clone(), &m);
        }
    };

    let join = match workspace_to_join(inner, &server, &token).await {
        Ok(join) => join,
        Err(JoinProblem::Network(m)) => {
            set_status(inner, status(SyncPhase::Offline, Some(offline(&m))));
            return Next::Wait(grow(backoff));
        }
        Err(JoinProblem::Unauthorized) => {
            invalidate(inner, &token);
            return Next::Wait(grow(backoff));
        }
        Err(JoinProblem::Conflict) => {
            set_status(
                inner,
                status(
                    SyncPhase::Failed,
                    Some(
                        "This device has notes of its own, and the account already has notes from \
                         another device. Drusite can't merge two sets of notes yet, so this device \
                         isn't syncing."
                            .to_owned(),
                    ),
                ),
            );
            return Next::Idle;
        }
    };

    if join.is_none() {
        let supervisor = Supervisor {
            inner: Arc::clone(inner),
        };
        tokio::spawn(async move { supervisor.keep_server_ai_off().await });
    }
    set_status(inner, status(SyncPhase::Connecting, None));
    let online = {
        let inner = Arc::clone(inner);
        // An encrypted workspace whose keys this device doesn't have on this server: connected,
        // and nothing moves.
        let locked = inner.core.lock().is_ok_and(|c| c.waits_for_keys());
        let online = status(
            SyncPhase::Online,
            (locked && join.is_none()).then(|| crate::sync::NO_KEYS.to_owned()),
        );
        move |version: &str| {
            if let Ok(mut known) = inner.server_version.lock() {
                *known = online
                    .server
                    .clone()
                    .zip(Some(version.trim().to_owned()).filter(|v| !v.is_empty()));
            }
            set_status(&inner, online);
        }
    };
    // Attachments and requests take the token in use when they start, which is refreshed
    // ahead of time below while the connection stays open.
    let in_use = {
        let inner = Arc::clone(inner);
        let first = token.clone();
        move || {
            inner
                .current
                .lock()
                .ok()
                .and_then(|c| c.as_ref().map(|s| s.access.token.clone()))
                .unwrap_or_else(|| first.clone())
        }
    };
    let connected = net::run_observed(
        Arc::clone(&inner.core),
        &server,
        in_use,
        &*inner.key,
        join,
        now(),
        online,
    );
    tokio::pin!(connected);
    let mut refreshing: Option<tokio::task::JoinHandle<bool>> = None;
    let mut retry_at: Option<tokio::time::Instant> = None;
    let ended = loop {
        let due = retry_at.unwrap_or_else(|| refresh_due(inner));
        tokio::select! {
            ended = &mut connected => break Some(ended),
            () = inner.wake.notified() => break None,
            refreshed = async {
                match refreshing.as_mut() {
                    Some(h) => h.await.unwrap_or(false),
                    None => false,
                }
            }, if refreshing.is_some() => {
                refreshing = None;
                retry_at = (!refreshed).then(|| tokio::time::Instant::now() + REFRESH_RETRY);
            }
            () = tokio::time::sleep_until(due), if refreshing.is_none() => {
                // Off the loop, so the connection keeps going while the server answers.
                let inner = Arc::clone(inner);
                refreshing = Some(tokio::spawn(async move { access(&inner, None).await.is_ok() }));
            }
        }
    };
    let was_online = inner
        .status
        .lock()
        .is_ok_and(|s| s.phase == SyncPhase::Online);
    let Some(ended) = ended else {
        // Woken: dropped the connection on purpose. Tidy what the driver would have.
        if let Ok(mut core) = inner.core.lock() {
            core.sync_stop();
            core.set_change_listener(None);
        }
        *backoff = BACKOFF_MIN;
        return Next::Now;
    };
    if was_online {
        *backoff = BACKOFF_MIN;
    }
    match ended {
        Ok(()) => {
            set_status(inner, status(SyncPhase::Connecting, None));
            Next::Wait(grow(backoff))
        }
        Err(NetError::Unauthorized) => {
            invalidate(inner, &token);
            Next::Wait(grow(backoff))
        }
        Err(NetError::SignedOut) => {
            // The connection says the sign-in is gone. Only the token endpoint's
            // `invalid_grant` signs this device out, so ask it: if the sign-in really is gone,
            // that signs out and says so; if not, this connects again like after any drop.
            invalidate(inner, &token);
            match access(inner, Some(&token)).await {
                Err(TokenError::SignedOut) => Next::Idle,
                _ => Next::Wait(grow(backoff)),
            }
        }
        Err(NetError::Connect(m)) => {
            set_status(inner, status(SyncPhase::Offline, Some(offline(&m))));
            Next::Wait(grow(backoff))
        }
        Err(NetError::Sync(SyncError::Forbidden(_))) => failed(
            inner,
            Some(&account.server),
            account.email.clone(),
            crate::sync::NOT_YOURS,
        ),
        Err(e) => failed(
            inner,
            Some(&account.server),
            account.email.clone(),
            &e.to_string(),
        ),
    }
}

/// What to say while the server can't be reached. The cause goes to the log: it's in the words of
/// whatever failed ("io: Peer disconnected").
fn offline(cause: &str) -> String {
    eprintln!("drusite: not connected: {cause}");
    // This device's own trouble, not the network's.
    if ["can't read the store", "can't save", "the core crashed"]
        .iter()
        .any(|own| cause.starts_with(own))
    {
        return cause.to_owned();
    }
    "Can't reach the server right now. Your notes are on this device, and sync when it's back."
        .to_owned()
}

/// The server refused `token`: refresh before using it again (unless that already happened).
fn invalidate(inner: &Inner, token: &str) {
    if let Ok(mut current) = inner.current.lock()
        && current.as_ref().is_some_and(|s| s.access.token == token)
    {
        *current = None;
    }
}

fn failed(inner: &Inner, server: Option<&str>, email: Option<String>, message: &str) -> Next {
    set_status(
        inner,
        AccountStatus {
            server: server.map(str::to_owned),
            email,
            phase: SyncPhase::Failed,
            message: Some(message.to_owned()),
            server_version: None,
        },
    );
    Next::Wait(FAILED_RETRY)
}

/// Spends `refresh_token`: the access token it gives, and the refresh token kept in its place.
/// `None` if this device has signed out or in again meanwhile.
async fn refresh(
    inner: &Inner,
    server: &Url,
    refresh_token: &str,
) -> Result<Option<(Access, String)>, HttpError> {
    let endpoint = auth::token_endpoint(server).map_err(|e| HttpError::Network(e.to_string()))?;
    let form = auth::refresh_form(refresh_token);
    let key = Arc::clone(&inner.key);
    let agent = agent();
    let tokens: Tokens = blocking(move || {
        // Made at the last moment: a proof made before the device slept is refused as stale.
        let proof = auth::proof(&*key, "POST", &endpoint, None, now())
            .map_err(|e| HttpError::Network(e.to_string()))?;
        read(
            agent
                .post(endpoint.as_str())
                .header("DPoP", &proof)
                .send_form(form.iter().map(|(k, v)| (*k, v.as_str()))),
        )
    })
    .await?;
    // Saved before use: the old one is spent. (The server takes the old one again for a short
    // while, in case this write is lost to a crash.)
    let kept = inner
        .core
        .lock()
        .map_err(|_| HttpError::Network("the core crashed".to_owned()))?
        .store
        .replace_refresh_token(refresh_token, &tokens.refresh_token)
        .map_err(|e| HttpError::Network(format!("can't save the new token: {e}")))?;
    Ok(kept.then(|| {
        (
            Access::new(tokens.access_token, tokens.expires_in),
            tokens.refresh_token,
        )
    }))
}

enum JoinProblem {
    Network(String),
    Unauthorized,
    /// This device has notes, and the account has a workspace from elsewhere.
    Conflict,
}

/// Which workspace to sync: `None` for this device's own (already on the server, or becoming the
/// account's first), or the account's, for a blank device to take.
///
/// The server is asked every time rather than trusting that this device synced before: the
/// server may have lost the workspace (its data reset or restored), or this may be another
/// account. Then what this device believed the server had is forgotten, and it goes on as a
/// device that never synced.
async fn workspace_to_join(
    inner: &Inner,
    server: &Url,
    access_token: &str,
) -> Result<Option<WorkspaceId>, JoinProblem> {
    let before = inner.core.lock().map_or(0, |c| c.back_to_standard);
    let list: Vec<WorkspaceInfo> = get_json(server, "api/v1/workspaces", access_token, &inner.key)
        .await
        .map_err(|e| match e {
            HttpError::Network(m) => JoinProblem::Network(m),
            HttpError::Refused { .. } => JoinProblem::Unauthorized,
        })?;
    // The open workspace was on the server and isn't in the list now: ask what became of it.
    let lost = {
        let core = inner
            .core
            .lock()
            .map_err(|_| JoinProblem::Network("the core crashed".to_owned()))?;
        let mine = core.workspace_id();
        (core.current_on_server() && !list.iter().any(|w| w.id == mine)).then_some(mine)
    };
    if let Some(mine) = lost {
        #[derive(Deserialize)]
        struct State {
            state: String,
        }
        let path = format!("api/v1/workspaces/{mine}/membership");
        if let Ok(s) = get_json::<State>(server, &path, access_token, &inner.key).await
            && (s.state == "removed" || s.state == "deleted")
        {
            let mut core = inner
                .core
                .lock()
                .map_err(|_| JoinProblem::Network("the core crashed".to_owned()))?;
            core.lose_workspace(mine, &s.state)
                .map_err(|e| JoinProblem::Network(e.to_string()))?;
        }
    }
    // Signed in since before this device kept who it is there: from now on it knows.
    let unknown = inner
        .core
        .lock()
        .is_ok_and(|c| c.store.account_user().is_ok_and(|u| u.is_none()));
    if unknown
        && let Ok(me) = get_json::<Me>(server, "api/v1/me", access_token, &inner.key).await
        && let Ok(mut core) = inner.core.lock()
    {
        let _ = core.store.set_account_user(&me.id);
    }
    // A guest's workspaces aren't anyone's to take or sync whole: only their trees sync.
    let ids: Vec<(WorkspaceId, bool)> = list
        .iter()
        .filter(|w| w.role != "guest")
        .map(|w| (w.id, w.role == "owner"))
        .collect();
    // The restricted trees of the open workspace this person can reach (an older server has
    // none to list).
    let open_ws = inner
        .core
        .lock()
        .map_err(|_| JoinProblem::Network("the core crashed".to_owned()))?
        .workspace_id();
    if list.iter().any(|w| w.id == open_ws) {
        let path = format!("api/v1/workspaces/{open_ws}/trees");
        match get_json::<Vec<crate::trees::TreeAccess>>(server, &path, access_token, &inner.key)
            .await
        {
            Ok(trees) => {
                let doubt = inner
                    .core
                    .lock()
                    .ok()
                    .and_then(|c| c.trees_in_doubt(&trees).ok())
                    .unwrap_or_default();
                let lost =
                    net::lost_documents(server, open_ws, access_token, &*inner.key, &doubt).await;
                if let Ok(mut core) = inner.core.lock()
                    && core.workspace_id() == open_ws
                {
                    let _ = core.set_trees(&trees, lost.as_deref());
                }
            }
            Err(HttpError::Network(m)) => return Err(JoinProblem::Network(m)),
            Err(HttpError::Refused { .. }) => {}
        }
    }
    let mut core = inner
        .core
        .lock()
        .map_err(|_| JoinProblem::Network("the core crashed".to_owned()))?;
    let named: Vec<(String, String, String)> = list
        .iter()
        .map(|w| (w.id.to_string(), w.name.clone(), w.role.clone()))
        .collect();
    let _ = core.set_account_workspaces(&named);
    // Encryption was turned off here while the server answered: that it was on is old news.
    let old_news = core.back_to_standard != before;
    for w in list.iter().filter(|w| !(w.encrypted && old_news)) {
        let _ = core.workspace_listed(w.id, w.encrypted);
        if w.encrypted {
            let _ = core.set_workspace_server_ai(w.id, w.server_ai);
        }
    }
    match core.workspace_to_join(&ids) {
        Ok(crate::sync::Join::Own) => Ok(None),
        Ok(crate::sync::Join::Take(id)) => Ok(Some(id)),
        Ok(crate::sync::Join::Conflict) => Err(JoinProblem::Conflict),
        Err(e) => Err(JoinProblem::Network(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_server_ai_choice_is_read_as_the_server_lists_it() {
        let listed = r#"[{"id":"0193f2a0-0000-7000-8000-000000000001","role":"owner","name":"",
            "encrypted":true,"serverAi":true}]"#;
        let list: Vec<WorkspaceInfo> = serde_json::from_str(listed).unwrap();
        assert!(list[0].encrypted);
        assert!(
            list[0].server_ai,
            "serverAi must be read, or a restart turns it off"
        );
    }

    #[test]
    fn typed_addresses_become_base_urls() {
        let s = |t: &str| server_url(t).map(|u| u.to_string()).ok();
        assert_eq!(
            s("notes.example").as_deref(),
            Some("https://notes.example/")
        );
        assert_eq!(
            s(" http://127.0.0.1:18080 ").as_deref(),
            Some("http://127.0.0.1:18080/")
        );
        assert_eq!(
            s("https://example.org/notes?x=1#y").as_deref(),
            Some("https://example.org/notes/")
        );
        assert_eq!(s("ftp://example.org"), None);
        assert_eq!(s(""), None);
    }

    #[test]
    fn backoff_grows_to_a_ceiling() {
        let mut b = BACKOFF_MIN;
        let mut last = Duration::ZERO;
        for _ in 0..20 {
            last = grow(&mut b);
        }
        assert!(last >= BACKOFF_MAX && last <= BACKOFF_MAX + BACKOFF_MAX / 4);
    }
}
