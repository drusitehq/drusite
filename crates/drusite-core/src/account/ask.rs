// SPDX-License-Identifier: AGPL-3.0-or-later

//! Ask your notes, through the server: every app asks the same way. The server finds the
//! blocks, writes the answer with its chat model and keeps the conversations, so a phone, a
//! desktop and the browser all see the same ones.

use std::collections::HashMap;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use drusite_model::{BlockId, PageId, WorkspaceId};
use serde::Deserialize;
use url::Url;

use super::{AccountError, HttpError, Supervisor, TokenError, agent, auth, blocking, now, read};
use crate::api::{
    AskMessage, AskRole, AskSource, AskStatus, AskUpdate, Conversation, ConversationSummary,
};

/// The longest an answer may stream (the server's own limit is five minutes by default).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Answers being followed, so the UI can stop following one.
fn following() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static FOLLOWING: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    FOLLOWING.get_or_init(Mutex::default)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerStatus {
    available: bool,
    reason: Option<String>,
    message: Option<String>,
    model: Option<String>,
    #[serde(default)]
    model_ref: Option<String>,
    semantic: bool,
    /// Older servers leave it out.
    #[serde(default)]
    embedding_model: Option<String>,
    indexing: i64,
    /// Older servers leave it out.
    #[serde(default)]
    page_scope: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerSummary {
    id: String,
    title: String,
    updated_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerSource {
    n: u32,
    page: PageId,
    block: Option<BlockId>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    missing: bool,
}

impl From<ServerSource> for AskSource {
    fn from(s: ServerSource) -> Self {
        Self {
            n: s.n,
            page: s.page,
            block: s.block,
            title: s.title,
            missing: s.missing,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerMessage {
    id: String,
    role: String,
    text: String,
    sources: Vec<ServerSource>,
    model: Option<String>,
    #[serde(default)]
    model_ref: Option<String>,
    error: Option<String>,
    at: i64,
}

#[derive(Deserialize)]
struct ServerConversation {
    id: String,
    title: String,
    #[serde(default)]
    model: Option<String>,
    messages: Vec<ServerMessage>,
}

fn not_signed_in() -> AskStatus {
    AskStatus {
        signed_in: false,
        available: false,
        message: Some("Sign in to a Drusite server to ask your notes.".to_owned()),
        reason: Some("not_signed_in".to_owned()),
        model: None,
        model_ref: None,
        semantic: false,
        embedding_model: None,
        indexing: 0,
        page_scope: false,
    }
}

/// A failed call: the server's error code when it gave one, and words for the person.
pub(super) struct Failure {
    pub(super) code: Option<String>,
    pub(super) message: String,
}

impl From<HttpError> for Failure {
    fn from(e: HttpError) -> Self {
        match e {
            HttpError::Refused {
                code, description, ..
            } => Self {
                message: if description.is_empty() {
                    code.clone()
                } else {
                    description
                },
                code: Some(code),
            },
            other => Self {
                code: None,
                message: AccountError::from(other).to_string(),
            },
        }
    }
}

impl From<TokenError> for Failure {
    fn from(e: TokenError) -> Self {
        e.to_string().into()
    }
}

/// The server refused the access token (or its proof): worth refreshing and trying once more.
fn unauthorized(code: Option<&str>) -> bool {
    matches!(code, Some("invalid_token" | "invalid_dpop_proof" | "401"))
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            code: None,
            message,
        }
    }
}

impl Supervisor {
    async fn send_json<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, String> {
        self.call(method, path, body).await.map_err(|f| f.message)
    }

    /// Sends one request with the access token in use. If the server refuses the token (it ran
    /// out, or the server's clock is ahead), refreshes it and tries once more.
    pub(super) async fn call<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, Failure> {
        let (server, token) = self.access(None).await?;
        match self
            .send_once(method, &server, &token, path, body.clone())
            .await
        {
            Err(f) if unauthorized(f.code.as_deref()) => {
                let (server, fresh) = self.access(Some(&token)).await?;
                self.send_once(method, &server, &fresh, path, body).await
            }
            other => other,
        }
    }

    async fn send_once<T: serde::de::DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        server: &Url,
        token: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<T, Failure> {
        let url = server.join(path).map_err(|e| e.to_string())?;
        let mut htu = url.clone();
        htu.set_query(None);
        let token = token.to_owned();
        let key = std::sync::Arc::clone(&self.inner.key);
        let agent = agent();
        blocking(move || {
            // Made here rather than before the wait for a thread, so it's as fresh as it can be.
            let proof = auth::proof(&*key, method, &htu, Some(&token), now())
                .map_err(|e| HttpError::Network(e.to_string()))?;
            let authorization = format!("DPoP {token}");
            let builder = http::Request::builder()
                .method(method)
                .uri(url.as_str())
                .header("Authorization", &authorization)
                .header("DPoP", &proof);
            let request = match body {
                Some(b) => builder
                    .header("Content-Type", "application/json")
                    .body(b.to_string()),
                None => builder.body(String::new()),
            }
            .map_err(|e| HttpError::Network(e.to_string()))?;
            read(agent.run(request))
        })
        .await
        .map_err(Failure::from)
    }

    pub(super) fn ws_path(&self, rest: &str) -> Result<String, String> {
        Ok(format!("api/v1/workspaces/{}/{rest}", self.workspace()?))
    }

    /// Whether the open workspace is end-to-end encrypted, so Ask runs on this device.
    fn asks_here(&self) -> bool {
        self.inner.core.lock().is_ok_and(|c| c.asks_here())
    }

    /// Ask in an end-to-end encrypted workspace: a model on this device answers, and this device
    /// searches by meaning when it has an embedding model.
    fn status_here(&self) -> AskStatus {
        let none = |reason: &str, message: &str| AskStatus {
            signed_in: true,
            available: false,
            message: Some(message.to_owned()),
            reason: Some(reason.to_owned()),
            model: None,
            model_ref: None,
            semantic: false,
            embedding_model: None,
            indexing: 0,
            page_scope: true,
        };
        #[cfg(feature = "ai")]
        {
            let Ok(core) = self.inner.core.lock() else {
                return none("unreachable", "Something went wrong; restart Drusite.");
            };
            let chat = core.device_chat_reference().ok().flatten();
            let embedding = core.embedding_choice().ok().flatten().map(|(n, _, _)| n);
            match chat.and_then(|r| core.device_model(&r).ok()) {
                Some(m) => AskStatus {
                    signed_in: true,
                    available: true,
                    message: None,
                    reason: None,
                    model: Some(m.name),
                    model_ref: Some(m.reference),
                    semantic: embedding.is_some(),
                    embedding_model: embedding,
                    indexing: 0,
                    page_scope: true,
                },
                None => none(
                    "no_device_model",
                    "An owner of this end-to-end encrypted workspace turned off your server's AI \
                     for it. Turn it back on in Settings → AI, or add a model on this device.",
                ),
            }
        }
        #[cfg(not(feature = "ai"))]
        none(
            "no_device_model",
            "This workspace is end-to-end encrypted, so Ask needs a model on the device, which \
             this app can't use.",
        )
    }

    /// Whether Ask works with this device's server.
    pub async fn ask_status(&self) -> AskStatus {
        if self.asks_here() {
            let here = self.status_here();
            let opted = self.inner.core.lock().is_ok_and(|c| c.server_ai_here());
            if here.available || !opted {
                return here;
            }
            // No model here, but the owner lets the server's AI read pages when asked.
            let mut server = self.server_ask_status().await;
            server.page_scope = true;
            server.indexing = 0;
            return server;
        }
        self.server_ask_status().await
    }

    /// Searching by meaning in an encrypted workspace (docs/phase11.md §6.1): this device's
    /// vectors, made with its own embedding model, or with the server's when the owner lets the
    /// server's AI read pages and this device has none. One batch; how many it made.
    pub async fn make_vectors(&self) -> Result<usize, String> {
        #[cfg(feature = "ai")]
        {
            let device = self
                .inner
                .core
                .lock()
                .map_err(|_| "the core crashed".to_owned())?
                .embedding_choice()
                .map_err(|e| e.message)?
                .is_some();
            if device {
                return crate::ai::make_vectors(&self.inner.core)
                    .await
                    .map_err(|e| e.message);
            }
        }
        let opted = self
            .inner
            .core
            .lock()
            .ok()
            .filter(|c| c.asks_here() && c.server_ai_here())
            .map(|c| c.workspace_id());
        let Some(ws) = opted else {
            return Ok(0);
        };
        let Some(model) = self.server_ask_status_of(ws).await.embedding_model else {
            return Ok(0);
        };
        let name = format!("server:{model}");
        let jobs = {
            let mut core = self
                .inner
                .core
                .lock()
                .map_err(|_| "the core crashed".to_owned())?;
            // Another workspace was opened meanwhile, or the server's AI turned off: next time.
            if core.may_send_text(ws).is_err() {
                return Ok(0);
            }
            core.vectors_wanted(&name, 32).map_err(|e| e.message)?
        };
        if jobs.is_empty() {
            return Ok(0);
        }
        let texts: Vec<String> = jobs.iter().map(|j| j.text.clone()).collect();
        let (made_by, vectors) = match self.embed_on_server(ws, &texts).await {
            Ok(made) => made,
            Err(f) => {
                self.note_refusal(ws, &f);
                return Err(f.message);
            }
        };
        if made_by != name {
            return Err("the server's embedding model changed; trying again".to_owned());
        }
        let mut core = self
            .inner
            .core
            .lock()
            .map_err(|_| "the core crashed".to_owned())?;
        if core.still_open(ws).is_err() {
            return Ok(0);
        }
        core.vectors_made(&name, &jobs, &vectors)
            .map_err(|e| e.message)?;
        Ok(jobs.len())
    }

    /// Whether Ask works with this device's server, as the server says.
    async fn server_ask_status(&self) -> AskStatus {
        match self.open_workspace() {
            Ok(ws) => self.server_ask_status_of(ws).await,
            Err(e) => {
                let mut s = not_signed_in();
                s.message = Some(e);
                s
            }
        }
    }

    async fn server_ask_status_of(&self, ws: WorkspaceId) -> AskStatus {
        match self.access(None).await {
            Ok(_) => {}
            Err(TokenError::SignedOut) => return not_signed_in(),
            Err(e @ (TokenError::Network(_) | TokenError::Refused(_))) => {
                let mut status = not_signed_in();
                status.signed_in = true;
                status.reason = Some("unreachable".to_owned());
                status.message = Some(match e {
                    TokenError::Refused(m) => m,
                    _ => "Not connected to the server right now.".to_owned(),
                });
                return status;
            }
        }
        let path = format!("api/v1/ask?workspace={ws}");
        match self.call::<ServerStatus>("GET", &path, None).await {
            Ok(s) => AskStatus {
                signed_in: true,
                available: s.available,
                message: s.message,
                reason: s.reason,
                model: s.model,
                model_ref: s.model_ref,
                semantic: s.semantic,
                embedding_model: s.embedding_model,
                indexing: u32::try_from(s.indexing.max(0)).unwrap_or(u32::MAX),
                page_scope: s.page_scope,
            },
            // A server from before Ask answers 404.
            Err(f) if matches!(f.code.as_deref(), Some("404" | "not_found")) => AskStatus {
                signed_in: true,
                available: false,
                message: Some(
                    "This server is older than Ask your notes; it needs updating.".to_owned(),
                ),
                reason: Some("old_server".to_owned()),
                model: None,
                model_ref: None,
                semantic: false,
                embedding_model: None,
                indexing: 0,
                page_scope: false,
            },
            // The workspace hasn't reached the server yet (a moment after signing in).
            Err(f) if f.code.as_deref() == Some("forbidden") => AskStatus {
                signed_in: true,
                available: false,
                message: Some("Your notes are still syncing with the server.".to_owned()),
                reason: Some("syncing".to_owned()),
                model: None,
                model_ref: None,
                semantic: false,
                embedding_model: None,
                indexing: 0,
                page_scope: false,
            },
            Err(f) => AskStatus {
                signed_in: true,
                available: false,
                message: Some(f.message),
                reason: Some("unreachable".to_owned()),
                model: None,
                model_ref: None,
                semantic: false,
                embedding_model: None,
                indexing: 0,
                page_scope: false,
            },
        }
    }

    /// The saved conversations, most recent first.
    pub async fn conversations(&self) -> Result<Vec<ConversationSummary>, String> {
        if self.asks_here() {
            return self.here(|c| c.local_conversations());
        }
        let list: Vec<ServerSummary> = self
            .send_json("GET", &self.ws_path("conversations")?, None)
            .await?;
        Ok(list
            .into_iter()
            .map(|c| ConversationSummary {
                id: c.id,
                title: c.title,
                updated_at: c.updated_at,
            })
            .collect())
    }

    pub async fn conversation(&self, id: &str) -> Result<Conversation, String> {
        if self.asks_here() {
            return self.here(|c| c.local_conversation(id));
        }
        self.server_conversation(id).await
    }

    /// The chats the server keeps, whatever this workspace is now: for moving them into this
    /// account's own document when it's encrypted (docs/phase11.md §8).
    pub(super) async fn server_conversations(&self) -> Result<Vec<String>, String> {
        let list: Vec<ServerSummary> = self
            .send_json("GET", &self.ws_path("conversations")?, None)
            .await?;
        Ok(list.into_iter().map(|c| c.id).collect())
    }

    pub(super) async fn forget_server_conversation(&self, id: &str) -> Result<(), String> {
        let _: serde_json::Value = self
            .send_json(
                "DELETE",
                &self.ws_path(&format!("conversations/{id}"))?,
                None,
            )
            .await?;
        Ok(())
    }

    pub(super) async fn server_conversation(&self, id: &str) -> Result<Conversation, String> {
        let c: ServerConversation = self
            .send_json("GET", &self.ws_path(&format!("conversations/{id}"))?, None)
            .await?;
        Ok(Conversation {
            id: c.id,
            title: c.title,
            model: c.model,
            messages: c
                .messages
                .into_iter()
                .map(|m| AskMessage {
                    id: m.id,
                    role: if m.role == "user" {
                        AskRole::User
                    } else {
                        AskRole::Assistant
                    },
                    text: m.text,
                    sources: m.sources.into_iter().map(Into::into).collect(),
                    model: m.model,
                    model_ref: m.model_ref,
                    error: m.error,
                    at: m.at,
                })
                .collect(),
        })
    }

    pub async fn rename_conversation(&self, id: &str, title: &str) -> Result<(), String> {
        if self.asks_here() {
            return self.here(|c| c.local_chat_rename(id, title));
        }
        let _: serde_json::Value = self
            .send_json(
                "PATCH",
                &self.ws_path(&format!("conversations/{id}"))?,
                Some(serde_json::json!({ "title": title })),
            )
            .await?;
        Ok(())
    }

    pub async fn delete_conversation(&self, id: &str) -> Result<(), String> {
        if self.asks_here() {
            return self.here(|c| c.local_chat_delete(id));
        }
        let _: serde_json::Value = self
            .send_json(
                "DELETE",
                &self.ws_path(&format!("conversations/{id}"))?,
                None,
            )
            .await?;
        Ok(())
    }

    /// Runs `f` on the core, for the chats kept on this device.
    fn here<T>(
        &self,
        f: impl FnOnce(&mut crate::engine::Core) -> Result<T, crate::api::ApiError>,
    ) -> Result<T, String> {
        let mut core = self
            .inner
            .core
            .lock()
            .map_err(|_| "the core crashed earlier".to_owned())?;
        f(&mut core).map_err(|e| e.message)
    }

    /// Stops following an answer.
    pub fn cancel_ask(request: &str) {
        if let Ok(f) = following().lock()
            && let Some(flag) = f.get(request)
        {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Asks a question. The answer is passed to `on_update` as it streams in, from a thread of
    /// its own; this returns once the request is on its way (or refused).
    pub async fn ask(
        &self,
        q: Question,
        on_update: impl Fn(&str, AskUpdate) + Send + 'static,
    ) -> Result<(), String> {
        if self.asks_here() {
            return self.ask_prompted(q, on_update).await;
        }
        let Question {
            request,
            conversation,
            question,
            today,
            page,
            model,
        } = q;
        let path = self.ws_path("ask")?;
        let body = serde_json::json!({
            "conversation": conversation,
            "question": question,
            "today": today,
            "page": page,
            "model": model,
        });
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(mut f) = following().lock() {
            f.insert(request.clone(), Arc::clone(&cancelled));
        }
        let supervisor = self.clone();
        tokio::spawn(async move {
            let opened = supervisor.open_answer(&path, body).await;
            // Reading the answer blocks: off the async threads.
            let _ = tokio::task::spawn_blocking(move || {
                let result = opened.and_then(|response| {
                    read_answer(response, &cancelled, &|u| on_update(&request, u))
                });
                if let Err(message) = result {
                    on_update(&request, AskUpdate::Failed { message });
                }
                if let Ok(mut f) = following().lock() {
                    f.remove(&request);
                }
            })
            .await;
        });
        Ok(())
    }

    /// A vector of `text` from the server's embedding model, for an encrypted workspace that
    /// lets the server's AI read pages when asked, and the vectors' name.
    async fn embed_on_server(
        &self,
        ws: WorkspaceId,
        texts: &[String],
    ) -> Result<(String, Vec<Vec<f32>>), Failure> {
        #[derive(Deserialize)]
        struct Embedded {
            model: String,
            vectors: Vec<Vec<f32>>,
        }
        let e: Embedded = self
            .call(
                "POST",
                &format!("api/v1/workspaces/{ws}/embed"),
                Some(serde_json::json!({ "texts": texts })),
            )
            .await?;
        Ok((format!("server:{}", e.model), e.vectors))
    }

    /// The server doesn't read workspace `ws` when asked: an owner turned that off since this
    /// device last heard. Nothing more is sent.
    pub(super) fn note_refusal(&self, ws: WorkspaceId, f: &Failure) {
        if f.code
            .as_deref()
            .is_some_and(|c| super::AI_OFF.contains(&c))
            && let Ok(mut core) = self.inner.core.lock()
        {
            let _ = core.set_workspace_server_ai(ws, false);
        }
    }

    /// Asks in an encrypted workspace that lets the server's AI read pages when asked
    /// (docs/phase11.md §6): this device finds the blocks and builds the prompt, the server's
    /// model (or the account's) answers it and keeps nothing, and this device keeps the chat.
    async fn ask_prompted(
        &self,
        q: Question,
        on_update: impl Fn(&str, AskUpdate) + Send + 'static,
    ) -> Result<(), String> {
        let core = Arc::clone(&self.inner.core);
        let lock = || {
            core.lock()
                .map_err(|_| "the core crashed earlier".to_owned())
        };
        let conversation = q.conversation.clone().unwrap_or_else(crate::asking::new_id);
        let (ws, history) = {
            let mut core = lock()?;
            let ws = core.workspace_id();
            core.may_send_text(ws).map_err(|e| e.message)?;
            let history = match &q.conversation {
                Some(id) => core.local_history(id).map_err(|e| e.message)?,
                None => Vec::new(),
            };
            (ws, history)
        };
        let search = match history.iter().rev().find(|t| t.user) {
            Some(p) => format!("{}\n{}", p.text, q.question),
            None => q.question.clone(),
        };
        #[cfg(feature = "ai")]
        let mut meaning = crate::ai::embed_question(&core, &search).await;
        #[cfg(not(feature = "ai"))]
        let mut meaning: Option<(String, Vec<f32>)> = None;
        if meaning.is_none() {
            // Only text this workspace may send, as it is now: the device's own model took a while.
            lock()?.may_send_text(ws).map_err(|e| e.message)?;
            meaning = match self
                .embed_on_server(ws, std::slice::from_ref(&search))
                .await
            {
                Ok((name, mut v)) => v.pop().map(|v| (name, v)),
                Err(f) => {
                    self.note_refusal(ws, &f);
                    None
                }
            };
        }
        let mut tag = [0u8; 6];
        let _ = getrandom::fill(&mut tag);
        let prompt = {
            let mut core = lock()?;
            core.may_send_text(ws).map_err(|e| e.message)?;
            core.ask_prompt(
                &q.question,
                &history,
                q.today.as_deref().unwrap_or_default(),
                q.page,
                meaning.as_ref().map(|(n, v)| (n.as_str(), v.as_slice())),
                tag,
            )
            .map_err(|e| e.message)?
        };
        let blocks: Vec<serde_json::Value> = prompt
            .sources
            .iter()
            .map(|s| serde_json::json!([s.page, s.block]))
            .collect();
        let body = serde_json::json!({
            "model": q.model,
            "system": prompt.system,
            "messages": prompt.messages,
            "blocks": blocks,
        });
        let path = format!("api/v1/workspaces/{ws}/ask/prompted");
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(mut f) = following().lock() {
            f.insert(q.request.clone(), Arc::clone(&cancelled));
        }
        let supervisor = self.clone();
        tokio::spawn(async move {
            let opened = supervisor.open_answer(&path, body).await;
            let _ = tokio::task::spawn_blocking(move || {
                let request = q.request.clone();
                let asked = crate::asking::user_message(&q.question, crate::trash::now_ms());
                let text = Mutex::new(String::new());
                let model: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));
                let ending: Mutex<Option<Option<String>>> = Mutex::new(None);
                let update = |u: AskUpdate| match u {
                    AskUpdate::Started {
                        model: m,
                        model_name,
                        ..
                    } => {
                        if let Ok(mut held) = model.lock() {
                            *held = (m.clone(), model_name.clone());
                        }
                        on_update(
                            &request,
                            AskUpdate::Started {
                                conversation: conversation.clone(),
                                title: q.question.trim().chars().take(80).collect(),
                                message: asked.id.clone(),
                                model: m,
                                model_name,
                            },
                        );
                        on_update(
                            &request,
                            AskUpdate::Sources {
                                sources: crate::asking::numbered(&prompt.sources),
                            },
                        );
                    }
                    AskUpdate::Text { text: t } => {
                        if let Ok(mut all) = text.lock() {
                            all.push_str(&t);
                        }
                        on_update(&request, AskUpdate::Text { text: t });
                    }
                    AskUpdate::Done { .. } => {
                        if let Ok(mut e) = ending.lock() {
                            *e = Some(None);
                        }
                    }
                    AskUpdate::Failed { message } => {
                        if let Ok(mut e) = ending.lock() {
                            *e = Some(Some(message));
                        }
                    }
                    other => on_update(&request, other),
                };
                let read = opened.and_then(|r| read_answer(r, &cancelled, &update));
                if let Ok(mut f) = following().lock() {
                    f.remove(&request);
                }
                let error = match (read, ending.into_inner().ok().flatten()) {
                    (_, Some(e)) => e,
                    (Err(e), None) => Some(e),
                    (Ok(()), None) => None,
                };
                let text = text.into_inner().unwrap_or_default();
                if cancelled.load(Ordering::SeqCst) && text.is_empty() {
                    return;
                }
                let (model_ref, model_name) = model.into_inner().unwrap_or_default();
                let (sources, cited) = crate::asking::cited_sources(&prompt.sources, &text);
                let answer = crate::api::AskMessage {
                    id: crate::asking::new_id(),
                    role: AskRole::Assistant,
                    text,
                    sources,
                    model: model_name.clone(),
                    model_ref: model_ref.clone(),
                    error: error.clone(),
                    at: crate::trash::now_ms() + 1,
                };
                let saved = core
                    .lock()
                    .map_err(|_| "the core crashed earlier".to_owned())
                    .and_then(|mut c| {
                        c.still_open(ws)
                            .and_then(|()| {
                                c.local_chat_add(
                                    &conversation,
                                    &q.question,
                                    &[asked.clone(), answer.clone()],
                                )
                            })
                            .map_err(|e| e.message)
                    });
                let last = match (error, saved) {
                    (Some(message), _) => AskUpdate::Failed { message },
                    (None, Ok(())) => AskUpdate::Done {
                        message: Some(answer.id),
                        cited,
                        model: model_name,
                        model_ref,
                    },
                    (None, Err(why)) => AskUpdate::Failed {
                        message: format!("The answer couldn't be saved: {why}"),
                    },
                };
                on_update(&request, last);
            })
            .await;
        });
        Ok(())
    }

    /// Posts the question and waits for the answer to start, refreshing the access token and
    /// trying once more if the server refuses it.
    async fn open_answer(
        &self,
        path: &str,
        body: serde_json::Value,
    ) -> Result<http::Response<ureq::Body>, String> {
        let mut stale: Option<String> = None;
        loop {
            let (server, token) = self.access(stale.as_deref()).await?;
            let url = server.join(path).map_err(|e| e.to_string())?;
            let proof = auth::proof(&*self.inner.key, "POST", &url, Some(&token), now())
                .map_err(|e| e.to_string())?;
            let authorization = format!("DPoP {token}");
            let body = body.clone();
            let opened =
                tokio::task::spawn_blocking(move || open(&url, &authorization, &proof, &body))
                    .await
                    .map_err(|e| e.to_string())?;
            match opened {
                Ok(response) => return Ok(response),
                Err(Opened::Unauthorized(_)) if stale.is_none() => stale = Some(token),
                Err(Opened::Unauthorized(m) | Opened::Failed(m)) => return Err(m),
            }
        }
    }
}

/// A model kept on this device, ready to answer: the server finds the notes, this device
/// calls the provider (its key never leaves the device), and the server saves the answer.
#[cfg(feature = "ai")]
#[derive(Debug)]
pub struct DeviceModel {
    /// As `device:provider/model`.
    pub reference: String,
    pub name: String,
    pub model: String,
    pub provider: drusite_ai::Provider,
}

#[cfg(feature = "ai")]
#[derive(Deserialize)]
struct ServerContext {
    conversation: String,
    title: String,
    message: String,
    sources: Vec<ServerSource>,
    system: String,
    messages: Vec<ContextMessage>,
}

#[cfg(feature = "ai")]
#[derive(Deserialize)]
struct ContextMessage {
    role: String,
    content: String,
}

#[cfg(feature = "ai")]
#[derive(Deserialize)]
struct SavedAnswer {
    message: Option<String>,
    #[serde(default)]
    cited: Vec<u32>,
}

/// The longest answer a device's model may write, in tokens (thinking counts).
#[cfg(feature = "ai")]
const DEVICE_MAX_TOKENS: u32 = 8192;

#[cfg(feature = "ai")]
impl Supervisor {
    /// Asks with a model on this device. Like [`Supervisor::ask`], the answer arrives through
    /// `on_update`; this returns once the question is on its way.
    pub async fn ask_device(
        &self,
        q: Question,
        model: DeviceModel,
        on_update: impl Fn(&str, AskUpdate) + Send + Sync + 'static,
    ) -> Result<(), String> {
        if self.asks_here() {
            return self.ask_here(q, model, on_update).await;
        }
        let Question {
            request,
            conversation,
            question,
            today,
            page,
            model: _,
        } = q;
        let ws = self.open_workspace()?;
        let context_path = format!("api/v1/workspaces/{ws}/ask/context");
        let body = serde_json::json!({
            "conversation": conversation,
            "question": question,
            "today": today,
            "page": page,
            "model": model.reference,
            "host": model.provider.base().host_str(),
        });
        let context: ServerContext = self.send_json("POST", &context_path, Some(body)).await?;
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(mut f) = following().lock() {
            f.insert(request.clone(), Arc::clone(&cancelled));
        }
        let supervisor = self.clone();
        tokio::spawn(async move {
            let update = |u: AskUpdate| on_update(&request, u);
            update(AskUpdate::Started {
                conversation: context.conversation.clone(),
                title: context.title.clone(),
                message: context.message.clone(),
                model: Some(model.reference.clone()),
                model_name: Some(model.name.clone()),
            });
            update(AskUpdate::Sources {
                sources: context.sources.into_iter().map(Into::into).collect(),
            });
            let messages = context
                .messages
                .into_iter()
                .map(|m| {
                    if m.role == "user" {
                        drusite_ai::Message::user(m.content)
                    } else {
                        drusite_ai::Message::assistant(m.content)
                    }
                })
                .collect();
            let chat = drusite_ai::ChatRequest {
                model: model.model.clone(),
                system: Some(context.system),
                messages,
                max_tokens: DEVICE_MAX_TOKENS,
                temperature: None,
            };
            let (text, error) = stream_device(&model.provider, &chat, &cancelled, &update).await;
            if cancelled.load(Ordering::SeqCst) && error.is_none() && text.is_empty() {
                if let Ok(mut f) = following().lock() {
                    f.remove(&request);
                }
                return;
            }
            let saved: Result<SavedAnswer, String> = supervisor
                .send_json(
                    "POST",
                    &format!(
                        "api/v1/workspaces/{ws}/conversations/{}/answers",
                        context.conversation
                    ),
                    Some(serde_json::json!({
                        "question": context.message,
                        "text": text,
                        "model": model.reference,
                        "modelName": model.name,
                        "error": error,
                    })),
                )
                .await;
            match (error, saved) {
                (Some(message), _) => update(AskUpdate::Failed { message }),
                (None, Ok(saved)) => update(AskUpdate::Done {
                    message: saved.message,
                    cited: saved.cited,
                    model: Some(model.name.clone()),
                    model_ref: Some(model.reference.clone()),
                }),
                (None, Err(why)) => update(AskUpdate::Failed {
                    message: format!("The answer couldn't be saved: {why}"),
                }),
            }
            if let Ok(mut f) = following().lock() {
                f.remove(&request);
            }
        });
        Ok(())
    }
}

#[cfg(feature = "ai")]
impl Supervisor {
    /// Asks in an end-to-end encrypted workspace with a model on this device (docs/phase11.md
    /// §6.2): this device finds the blocks, builds the prompt, asks the model and keeps the chat
    /// in this account's own document. The server sees none of it.
    pub async fn ask_here(
        &self,
        q: Question,
        model: DeviceModel,
        on_update: impl Fn(&str, AskUpdate) + Send + Sync + 'static,
    ) -> Result<(), String> {
        let core = std::sync::Arc::clone(&self.inner.core);
        let lock = || {
            core.lock()
                .map_err(|_| "the core crashed earlier".to_owned())
        };
        let conversation = q.conversation.clone().unwrap_or_else(crate::asking::new_id);
        let (ws, history) = {
            let mut core = lock()?;
            let history = match &q.conversation {
                Some(id) => core.local_history(id).map_err(|e| e.message)?,
                None => Vec::new(),
            };
            (core.workspace_id(), history)
        };
        let search = match history.iter().rev().find(|t| t.user) {
            Some(p) => format!("{}\n{}", p.text, q.question),
            None => q.question.clone(),
        };
        let meaning = crate::ai::embed_question(&core, &search).await;
        let mut tag = [0u8; 6];
        let _ = getrandom::fill(&mut tag);
        let today = q.today.clone().unwrap_or_default();
        let prompt = {
            let mut core = lock()?;
            core.still_open(ws).map_err(|e| e.message)?;
            core.ask_prompt(
                &q.question,
                &history,
                &today,
                q.page,
                meaning.as_ref().map(|(n, v)| (n.as_str(), v.as_slice())),
                tag,
            )
            .map_err(|e| e.message)?
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Ok(mut f) = following().lock() {
            f.insert(q.request.clone(), Arc::clone(&cancelled));
        }
        tokio::spawn(async move {
            let request = q.request.clone();
            let update = |u: AskUpdate| on_update(&request, u);
            let asked = crate::asking::user_message(&q.question, crate::trash::now_ms());
            update(AskUpdate::Started {
                conversation: conversation.clone(),
                title: q.question.trim().chars().take(80).collect(),
                message: asked.id.clone(),
                model: Some(model.reference.clone()),
                model_name: Some(model.name.clone()),
            });
            update(AskUpdate::Sources {
                sources: crate::asking::numbered(&prompt.sources),
            });
            let chat = drusite_ai::ChatRequest {
                model: model.model.clone(),
                system: Some(prompt.system.clone()),
                messages: prompt
                    .messages
                    .iter()
                    .map(|t| {
                        if t.user {
                            drusite_ai::Message::user(t.text.clone())
                        } else {
                            drusite_ai::Message::assistant(t.text.clone())
                        }
                    })
                    .collect(),
                max_tokens: DEVICE_MAX_TOKENS,
                temperature: None,
            };
            let (text, error) = stream_device(&model.provider, &chat, &cancelled, &update).await;
            if let Ok(mut f) = following().lock() {
                f.remove(&request);
            }
            if cancelled.load(Ordering::SeqCst) && error.is_none() && text.is_empty() {
                return;
            }
            let (sources, cited) = crate::asking::cited_sources(&prompt.sources, &text);
            let answer = crate::api::AskMessage {
                id: crate::asking::new_id(),
                role: AskRole::Assistant,
                text,
                sources,
                model: Some(model.name.clone()),
                model_ref: Some(model.reference.clone()),
                error: error.clone(),
                at: crate::trash::now_ms() + 1,
            };
            let saved = core
                .lock()
                .map_err(|_| "the core crashed earlier".to_owned())
                .and_then(|mut c| {
                    c.still_open(ws)
                        .and_then(|()| {
                            c.local_chat_add(&conversation, &q.question, &[asked, answer.clone()])
                        })
                        .map_err(|e| e.message)
                });
            match (error, saved) {
                (Some(message), _) => update(AskUpdate::Failed { message }),
                (None, Ok(())) => update(AskUpdate::Done {
                    message: Some(answer.id),
                    cited,
                    model: Some(model.name.clone()),
                    model_ref: Some(model.reference.clone()),
                }),
                (None, Err(why)) => update(AskUpdate::Failed {
                    message: format!("The answer couldn't be saved: {why}"),
                }),
            }
        });
        Ok(())
    }
}

/// Streams a device model's answer into `update`; returns its text, and why it stopped short
/// if it did.
#[cfg(feature = "ai")]
async fn stream_device(
    provider: &drusite_ai::Provider,
    chat: &drusite_ai::ChatRequest,
    cancelled: &AtomicBool,
    update: &(dyn Fn(AskUpdate) + Send + Sync),
) -> (String, Option<String>) {
    use futures_util::StreamExt as _;
    let mut text = String::new();
    let mut thoughts = drusite_ai::Thoughts::default();
    let mut stream = match tokio::time::timeout(ANSWER_TIMEOUT, provider.chat(chat)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => return (text, Some(format!("The chat model failed: {e}"))),
        Err(_) => {
            return (
                text,
                Some("The chat model took too long to answer.".to_owned()),
            );
        }
    };
    loop {
        if cancelled.load(Ordering::SeqCst) {
            text.push_str(&thoughts.finish());
            return (text, None);
        }
        match tokio::time::timeout(ANSWER_TIMEOUT, stream.next()).await {
            Err(_) => {
                return (
                    text,
                    Some("The chat model took too long to answer.".to_owned()),
                );
            }
            Ok(None) => {
                text.push_str(&thoughts.finish());
                return (text, Some("The answer stopped partway.".to_owned()));
            }
            Ok(Some(Err(e))) => {
                text.push_str(&thoughts.finish());
                return (text, Some(format!("The chat model failed: {e}")));
            }
            Ok(Some(Ok(drusite_ai::ChatEvent::Text(t)))) => {
                let shown = thoughts.push(&t);
                if !shown.is_empty() {
                    text.push_str(&shown);
                    update(AskUpdate::Text { text: shown });
                }
            }
            Ok(Some(Ok(drusite_ai::ChatEvent::Done { stop, .. }))) => {
                let rest = thoughts.finish();
                if !rest.is_empty() {
                    text.push_str(&rest);
                    update(AskUpdate::Text { text: rest });
                }
                if text.trim().is_empty() {
                    let why = if matches!(stop.as_deref(), Some("length" | "max_tokens")) {
                        "The model used all its tokens before answering (its thinking counts)."
                    } else {
                        "The model gave an empty answer."
                    };
                    return (text, Some(why.to_owned()));
                }
                return (text, None);
            }
        }
    }
}

/// A question, as [`Supervisor::ask`] takes it.
#[derive(Debug, Clone)]
pub struct Question {
    /// What the UI follows the answer by.
    pub request: String,
    pub conversation: Option<String>,
    pub question: String,
    /// The asker's local date, `YYYY-MM-DD`.
    pub today: Option<String>,
    /// Keeps the answer to this page and the pages inside it.
    pub page: Option<PageId>,
    /// The model, as `place:provider/model`.
    pub model: Option<String>,
}

/// Why an answer didn't start.
enum Opened {
    Unauthorized(String),
    Failed(String),
}

/// Posts the question; the response, once the server has accepted it.
fn open(
    url: &Url,
    authorization: &str,
    proof: &str,
    body: &serde_json::Value,
) -> Result<http::Response<ureq::Body>, Opened> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(ANSWER_TIMEOUT))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent
        .post(url.as_str())
        .header("Authorization", authorization)
        .header("DPoP", proof)
        .header("Accept", "text/event-stream")
        .send_json(body)
        .map_err(|e| Opened::Failed(format!("can't reach the server: {e}")))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    #[derive(Deserialize)]
    struct Refusal {
        error: Option<String>,
        message: Option<String>,
        error_description: Option<String>,
    }
    let refusal: Option<Refusal> = response.body_mut().read_json().ok();
    let code = refusal.as_ref().and_then(|r| r.error.clone());
    let message = refusal
        .and_then(|r| r.message.or(r.error_description))
        .unwrap_or_else(|| format!("the server answered {status}"));
    if status == http::StatusCode::UNAUTHORIZED || unauthorized(code.as_deref()) {
        Err(Opened::Unauthorized(message))
    } else {
        Err(Opened::Failed(message))
    }
}

/// Reads the server-sent events of one answer, until it ends, fails or is cancelled.
fn read_answer(
    mut response: http::Response<ureq::Body>,
    cancelled: &AtomicBool,
    on_update: &dyn Fn(AskUpdate),
) -> Result<(), String> {
    let reader = std::io::BufReader::new(response.body_mut().as_reader());
    let mut name = String::new();
    let mut data = String::new();
    let mut ended = false;
    for line in reader.lines() {
        if cancelled.load(Ordering::SeqCst) {
            return Ok(());
        }
        let line = line.map_err(|e| format!("the answer stopped: {e}"))?;
        if line.is_empty() {
            if !name.is_empty() {
                ended |= dispatch(&name, &data, on_update);
            }
            name.clear();
            data.clear();
            if ended {
                return Ok(());
            }
        } else if let Some(n) = line.strip_prefix("event:") {
            n.trim().clone_into(&mut name);
        } else if let Some(d) = line.strip_prefix("data:") {
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    if ended {
        Ok(())
    } else {
        Err("the answer stopped partway; it may still be saved in the conversation".to_owned())
    }
}

/// Turns one event into an update; true for the last one.
fn dispatch(name: &str, data: &str, on_update: &dyn Fn(AskUpdate)) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    match name {
        "started" => on_update(AskUpdate::Started {
            conversation: text("conversation"),
            title: text("title"),
            message: text("message"),
            model: v["model"].as_str().map(str::to_owned),
            model_name: v["modelName"].as_str().map(str::to_owned),
        }),
        "notice" => on_update(AskUpdate::Notice { text: text("text") }),
        "sources" => {
            let sources: Vec<ServerSource> = serde_json::from_value(v).unwrap_or_default();
            on_update(AskUpdate::Sources {
                sources: sources.into_iter().map(Into::into).collect(),
            });
        }
        "text" => on_update(AskUpdate::Text { text: text("text") }),
        "done" => {
            on_update(AskUpdate::Done {
                message: v["message"].as_str().map(str::to_owned),
                cited: v["cited"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|n| n.as_u64().and_then(|n| u32::try_from(n).ok()))
                            .collect()
                    })
                    .unwrap_or_default(),
                model: v["model"].as_str().map(str::to_owned),
                model_ref: v["modelRef"].as_str().map(str::to_owned),
            });
            return true;
        }
        "error" => {
            on_update(AskUpdate::Failed {
                message: text("message"),
            });
            return true;
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_become_updates() {
        let seen = Mutex::new(Vec::new());
        let push = |u: AskUpdate| seen.lock().unwrap_or_else(|e| e.into_inner()).push(u);
        assert!(!dispatch("text", r#"{"text":"Hi [1]"}"#, &push));
        assert!(!dispatch("ping", "{}", &push));
        assert!(dispatch(
            "done",
            r#"{"message":"m","cited":[1,2],"model":"q"}"#,
            &push
        ));
        let seen = seen.into_inner().unwrap_or_default();
        assert_eq!(
            seen,
            [
                AskUpdate::Text {
                    text: "Hi [1]".into()
                },
                AskUpdate::Done {
                    message: Some("m".into()),
                    cited: vec![1, 2],
                    model: Some("q".into()),
                    model_ref: None,
                }
            ]
        );
    }
}
