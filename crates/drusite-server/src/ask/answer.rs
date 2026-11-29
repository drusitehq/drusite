// SPDX-License-Identifier: AGPL-3.0-or-later

//! `POST /api/v1/workspaces/{ws}/ask`: one question, answered as a stream of server-sent
//! events.
//!
//! Events, each with JSON data:
//! - `started` `{conversation, title, message, model, modelName}`: the question is saved
//!   (`message` is its ID); `model` is what answers it, as `place:provider/model`.
//! - `notice` `{text}`: the model asked for can't answer, and which one does instead.
//! - `sources` `[{n, page, block, title}]`: the blocks the answer may cite, by number.
//! - `text` `{text}`: more of the answer.
//! - `done` `{message, cited, model, stop}`: the answer is saved; `cited` are the numbers it
//!   cited.
//! - `error` `{error, message}`: it stopped; whatever came before is saved.
//!
//! The model is the one asked for, else the one the conversation last used, else the asker's
//! default, else the server's. A model kept on a device answers through
//! `POST …/ask/context` and `POST …/conversations/{id}/answers` instead (see [`context`]).
//!
//! The answer is written by a task of its own, so a connection that drops (a phone going to
//! sleep) doesn't lose it: it's saved, and the conversation shows it when opened again.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use drusite_ai::{ChatEvent, ChatRequest, Message, Role};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::audit::{self, Call};
use super::conversations::{self, NewMessage, SourceRef};
use super::prompt::{self, Source, Thoughts};
use super::retrieve::{self, Found, Scope};
use super::{AskError, readable_pages, require_reader};
use crate::ai::refs::{ModelRef, Place};
use crate::ai::{self, Feature, Resolved, Unusable};
use crate::app::AppState;
use crate::auth::Authenticated;

/// The longest question taken, in characters.
const MAX_QUESTION: usize = 4_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AskBody {
    /// Continues this conversation; a new one if none.
    conversation: Option<Uuid>,
    question: String,
    /// The asker's local date (`YYYY-MM-DD`), so "yesterday" means theirs.
    today: Option<String>,
    /// Keeps the answer to this page and the pages inside it: asked from that page.
    #[serde(default)]
    page: Option<Uuid>,
    /// The model to answer with, as `place:provider/model`. Older apps leave it out.
    #[serde(default)]
    model: Option<String>,
}

fn event(name: &str, data: &serde_json::Value) -> Event {
    Event::default().event(name).data(data.to_string())
}

fn valid_day(day: &str) -> bool {
    let b = day.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

pub(super) async fn ask(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<AskBody>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AskError> {
    let config = state.config();
    if !config.ask.enabled {
        return Err(AskError::Unavailable(
            "disabled",
            "Ask is turned off on this server.".to_owned(),
        ));
    }
    if !config.search.enabled {
        return Err(AskError::Unavailable(
            "search_off",
            "Ask needs server search, which is turned off on this server.".to_owned(),
        ));
    }
    let requested = match body.model.as_deref() {
        Some(m) => Some(
            ModelRef::parse(m).ok_or_else(|| AskError::Invalid("That isn't a model.".into()))?,
        ),
        None => None,
    };
    if requested.as_ref().is_some_and(|r| r.place == Place::Device) {
        return Err(AskError::Invalid(
            "A model on a device answers through ask/context.".into(),
        ));
    }
    let question = body.question.trim().to_owned();
    if question.is_empty() || question.chars().count() > MAX_QUESTION {
        return Err(AskError::Invalid(format!(
            "a question has 1 to {MAX_QUESTION} characters"
        )));
    }
    let today = body
        .today
        .filter(|d| valid_day(d))
        .unwrap_or_else(|| time::OffsetDateTime::now_utc().date().to_string());
    let user = *auth.user.as_uuid();

    // The limits count every node's questions, so they're read as the system.
    {
        let mut tx = state.db().as_system().await?;
        audit::check_limits(&state, &mut tx, user).await?;
        tx.commit().await?;
    }

    let mut tx = state.db().as_user(auth.user).await?;
    require_reader(&state, &mut tx, auth.user, ws).await?;
    let mut readable = readable_pages(&state, &mut tx, ws)
        .await?
        .ok_or(AskError::NotFound)?;
    if let Some(page) = body.page {
        readable.within(page);
    }
    let saved_model = match body.conversation {
        Some(id) => conversations::model_of(&mut tx, ws, id)
            .await?
            .and_then(|m| ModelRef::parse(&m)),
        None => None,
    };
    let wanted = requested.or(saved_model);
    let wanted_name = match (&wanted, body.conversation) {
        (Some(r), Some(id)) => conversations::model_name(&mut tx, ws, id, &r.to_string()).await?,
        _ => None,
    };
    let (chat, notice) = choose(&state, &mut tx, auth.user, wanted.as_ref(), wanted_name).await?;
    let (conversation, title, history) =
        open_conversation(&state, &mut tx, ws, user, body.conversation, &question).await?;
    let asked = conversations::add_message(
        &state,
        &mut tx,
        &NewMessage {
            conversation,
            ws,
            user,
            role: "user",
            text: &question,
            sources: &[],
            model: None,
            model_ref: None,
            error: None,
        },
    )
    .await?;
    conversations::set_model(&mut tx, ws, conversation, &chat.reference.to_string()).await?;
    tx.commit().await?;

    let (send, receive) = mpsc::channel::<Event>(64);
    let _ = send
        .send(event(
            "started",
            &json!({
                "conversation": conversation,
                "title": title,
                "message": asked,
                "model": chat.reference.to_string(),
                "modelName": chat.name,
            }),
        ))
        .await;
    if let Some(text) = notice {
        let _ = send.send(event("notice", &json!({ "text": text }))).await;
    }
    let job = Job {
        asking: Asking {
            state: state.clone(),
            auth_user: auth.user,
            ws,
            user,
            question,
            today,
            history,
            readable,
        },
        conversation,
        chat,
    };
    tokio::spawn(async move {
        job.run(send).await;
    });
    let stream = futures_util::stream::unfold(receive, |mut r| async move {
        r.recv().await.map(|e| (Ok(e), r))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

/// Picks the model: `wanted` when it can answer here, else the asker's default, else the
/// server's; with a notice when it isn't the one wanted.
async fn choose(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    user: drusite_model::UserId,
    wanted: Option<&ModelRef>,
    wanted_name: Option<String>,
) -> Result<(Resolved, Option<String>), AskError> {
    let mut why: Option<(String, Unusable)> = None;
    if let Some(r) = wanted {
        match ai::resolve(state, conn, user, r, Feature::Chat).await? {
            Ok(found) => return Ok((found, None)),
            Err(e) => why = Some((wanted_name.unwrap_or_else(|| ai::fallback_name(r)), e)),
        }
    }
    let Some(fallback) = ai::default_for(state, conn, user, Feature::Chat).await? else {
        return Err(AskError::Unavailable("no_chat_model", NO_MODELS.to_owned()));
    };
    let notice = why.map(|(name, e)| match e {
        Unusable::Device => format!(
            "{name} is set up on another device, so this answer uses {}.",
            fallback.name
        ),
        Unusable::Broken(reason) => format!(
            "{name} can't be used ({reason}), so this answer uses {}.",
            fallback.name
        ),
        Unusable::Gone | Unusable::Wrong => format!(
            "{name} isn't available any more, so this answer uses {}.",
            fallback.name
        ),
    });
    Ok((fallback, notice))
}

/// What the apps say when there's no model at all.
pub const NO_MODELS: &str = "No AI models yet. Your server has none set up, and you haven't \
     added a provider. Add one in Settings › AI.";

/// The conversation a question continues, or a new one titled after it.
async fn open_conversation(
    state: &AppState,
    conn: &mut sqlx::PgConnection,
    ws: Uuid,
    user: Uuid,
    id: Option<Uuid>,
    question: &str,
) -> Result<(Uuid, String, Vec<conversations::Stored>), AskError> {
    Ok(match id {
        Some(id) => {
            let title = conversations::find(state, conn, ws, id)
                .await?
                .ok_or(AskError::NotFound)?;
            let history = conversations::messages(state, conn, ws, id).await?;
            (id, title, history)
        }
        None => {
            let title = conversations::title_of(question);
            let id = conversations::create(state, conn, ws, user, &title).await?;
            (id, title, Vec::new())
        }
    })
}

/// A question, and everything needed to find what answers it.
struct Asking {
    state: AppState,
    auth_user: drusite_model::UserId,
    ws: Uuid,
    user: Uuid,
    question: String,
    today: String,
    history: Vec<conversations::Stored>,
    readable: super::Readable,
}

/// The blocks found for a question, and the prompt made of them.
struct Prepared {
    found: Vec<Found>,
    refs: Vec<SourceRef>,
    system: String,
    messages: Vec<Message>,
    /// The characters of the question's turn, sources included.
    chars: usize,
}

struct Job {
    asking: Asking,
    conversation: Uuid,
    chat: Resolved,
}

/// How an answer ended.
struct Ending {
    text: String,
    sources: Vec<SourceRef>,
    error: Option<(&'static str, String)>,
}

impl Job {
    async fn run(self, send: mpsc::Sender<Event>) {
        let Self {
            asking,
            conversation,
            chat,
        } = self;
        let job = Answering {
            asking,
            conversation,
            chat,
        };
        job.run(send).await;
    }
}

struct Answering {
    asking: Asking,
    conversation: Uuid,
    chat: Resolved,
}

impl Answering {
    async fn run(self, send: mpsc::Sender<Event>) {
        let ending = match self.answer(&send).await {
            Ok(e) => e,
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), "answering a question");
                Ending {
                    text: String::new(),
                    sources: Vec::new(),
                    error: Some((
                        "server_error",
                        "Something went wrong on the server.".to_owned(),
                    )),
                }
            }
        };
        let chat = &self.chat;
        let model_ref = chat.reference.to_string();
        let a = &self.asking;
        let saved = async {
            let mut tx = a.state.db().as_user(a.auth_user).await?;
            let id = conversations::add_message(
                &a.state,
                &mut tx,
                &NewMessage {
                    conversation: self.conversation,
                    ws: a.ws,
                    user: a.user,
                    role: "assistant",
                    text: &ending.text,
                    sources: &ending.sources,
                    model: Some(chat.name.as_str()),
                    model_ref: Some(&model_ref),
                    error: ending.error.as_ref().map(|(_, m)| m.as_str()),
                },
            )
            .await?;
            tx.commit().await?;
            anyhow::Ok(id)
        }
        .await;
        let message = match saved {
            Ok(id) => Some(id),
            Err(error) => {
                tracing::error!(error = format!("{error:#}"), "saving an answer");
                None
            }
        };
        let last = match &ending.error {
            Some((code, m)) => event(
                "error",
                &json!({ "error": code, "message": m, "message_id": message }),
            ),
            None => event(
                "done",
                &json!({
                    "message": message,
                    "cited": ending.sources.iter().map(|s| s.n).collect::<Vec<_>>(),
                    "model": chat.name,
                    "modelRef": model_ref,
                }),
            ),
        };
        let _ = send.send(last).await;
    }

    async fn answer(&self, send: &mpsc::Sender<Event>) -> anyhow::Result<Ending> {
        let a = &self.asking;
        let state = &a.state;
        let chat = &self.chat;
        let prepared = a.prepare().await?;
        let _ = send
            .send(event("sources", &sources_json(&prepared.found)))
            .await;
        let request = ChatRequest {
            model: chat.model.clone(),
            system: Some(prepared.system.clone()),
            messages: prepared.messages.clone(),
            max_tokens: chat.max_tokens,
            temperature: chat.temperature,
        };
        let audit_id = {
            let mut tx = state.db().as_user(a.auth_user).await?;
            let id = audit::begin(
                &mut tx,
                &Call {
                    workspace: Some(a.ws),
                    user: Some(a.user),
                    feature: "ask",
                    provider: &chat.provider,
                    model: &chat.model,
                    blocks: blocks_json(&prepared.found),
                    items: prepared.found.len(),
                    chars: prepared.chars,
                },
            )
            .await?;
            tx.commit().await?;
            id
        };
        let (text, outcome, usage, error) = self.stream(chat, &request, send).await;
        audit::finish(state, audit_id, outcome, usage.input, usage.output).await;
        let cited = prompt::cited(&text, prepared.refs.len());
        let sources = prepared
            .refs
            .into_iter()
            .filter(|r| cited.contains(&r.n))
            .collect();
        Ok(Ending {
            text,
            sources,
            error,
        })
    }

    /// Streams the answer to the client; returns its text, how it went, and the tokens used.
    async fn stream(
        &self,
        chat: &Resolved,
        request: &ChatRequest,
        send: &mpsc::Sender<Event>,
    ) -> (
        String,
        &'static str,
        drusite_ai::Usage,
        Option<(&'static str, String)>,
    ) {
        let config = &self.asking.state.config().ask;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(config.timeout_secs);
        let idle = Duration::from_secs(config.idle_secs);
        let mut text = String::new();
        let mut thoughts = Thoughts::default();
        let mut usage = drusite_ai::Usage::default();
        let failed = |e: &drusite_ai::AiError| {
            tracing::warn!(error = audit::outcome_of(e), "the chat model failed");
            (
                audit::outcome_of(e),
                Some(("provider", format!("The chat model failed: {e}"))),
            )
        };
        let mut stream = match tokio::time::timeout_at(deadline, chat.provider.chat(request)).await
        {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                let (o, err) = failed(&e);
                return (text, o, usage, err);
            }
            Err(_) => return (text, "timeout", usage, Some(timeout())),
        };
        loop {
            // Until the first words, a reasoning model may think quietly for a while; after
            // that, a long silence means it's stuck.
            let wait = if text.is_empty() {
                deadline
            } else {
                deadline.min(tokio::time::Instant::now() + idle)
            };
            match tokio::time::timeout_at(wait, stream.next()).await {
                Err(_) => {
                    text.push_str(&thoughts.finish());
                    return (text, "timeout", usage, Some(timeout()));
                }
                Ok(None) => {
                    text.push_str(&thoughts.finish());
                    let e = drusite_ai::AiError::Malformed("the answer stopped partway".into());
                    let (o, err) = failed(&e);
                    return (text, o, usage, err);
                }
                Ok(Some(Err(e))) => {
                    text.push_str(&thoughts.finish());
                    let (o, err) = failed(&e);
                    return (text, o, usage, err);
                }
                Ok(Some(Ok(ChatEvent::Text(t)))) => {
                    let shown = thoughts.push(&t);
                    if !shown.is_empty() {
                        text.push_str(&shown);
                        let _ = send.send(event("text", &json!({ "text": shown }))).await;
                    }
                }
                Ok(Some(Ok(ChatEvent::Done { usage: u, stop }))) => {
                    usage = u;
                    let rest = thoughts.finish();
                    if !rest.is_empty() {
                        text.push_str(&rest);
                        let _ = send.send(event("text", &json!({ "text": rest }))).await;
                    }
                    if text.trim().is_empty() {
                        let why = if stop.as_deref() == Some("length")
                            || stop.as_deref() == Some("max_tokens")
                        {
                            "The model used all its tokens before answering (its thinking counts). Raise its max_tokens."
                        } else {
                            "The model gave an empty answer."
                        };
                        return (text, "empty", usage, Some(("empty", why.to_owned())));
                    }
                    return (text, "ok", usage, None);
                }
            }
        }
    }
}

fn sources_json(found: &[Found]) -> serde_json::Value {
    json!(
        found
            .iter()
            .enumerate()
            .map(|(i, f)| json!({
                "n": i + 1, "page": f.page, "block": f.block, "title": f.title,
            }))
            .collect::<Vec<_>>()
    )
}

fn blocks_json(found: &[Found]) -> serde_json::Value {
    json!(
        found
            .iter()
            .map(|f| json!([f.page, f.block]))
            .collect::<Vec<_>>()
    )
}

impl Asking {
    /// The vector of what's being asked, recorded as sent.
    async fn embed_question(&self, text: &str) -> Option<Vec<f32>> {
        let embedder = self.state.embedder()?;
        let call = Call {
            workspace: Some(self.ws),
            user: Some(self.user),
            feature: "ask-embed",
            provider: embedder.provider(),
            model: embedder.model_id(),
            blocks: json!([]),
            items: 1,
            chars: text.chars().count(),
        };
        let id = {
            let mut tx = self.state.db().as_user(self.auth_user).await.ok()?;
            let id = audit::begin(&mut tx, &call).await.ok()?;
            tx.commit().await.ok()?;
            id
        };
        match embedder.embed(&[text.to_owned()]).await {
            Ok(mut v) => {
                audit::finish(&self.state, id, "ok", None, None).await;
                v.pop()
            }
            Err(e) => {
                tracing::warn!(
                    error = audit::outcome_of(&e),
                    "embedding a question; searching words only"
                );
                audit::finish(&self.state, id, audit::outcome_of(&e), None, None).await;
                None
            }
        }
    }

    /// Finds the blocks and builds the prompt: the conversation so far, then this question with
    /// its sources.
    async fn prepare(&self) -> anyhow::Result<Prepared> {
        let state = &self.state;
        let config = &state.config().ask;
        // A follow-up ("and the year before?") is searched with the question before it.
        let previous = self
            .history
            .iter()
            .rev()
            .find(|m| m.role == "user")
            .map(|m| m.text.clone());
        let search_text = match &previous {
            Some(p) => format!("{p}\n{}", self.question),
            None => self.question.clone(),
        };
        let vector = self.embed_question(&search_text).await;
        let found: Vec<Found> = {
            let mut tx = state.db().as_user(self.auth_user).await?;
            let scope = Scope {
                workspace: self.ws,
                pages: &self.readable.pages,
                excluded: &self.readable.excluded,
                values: &self.readable.values,
            };
            let found =
                retrieve::find(state, &mut tx, &scope, &search_text, vector.as_deref()).await?;
            tx.commit().await?;
            found
        };
        let sources: Vec<Source> = found
            .iter()
            .enumerate()
            .map(|(i, f)| Source {
                n: i + 1,
                page_title: f.title.clone(),
                text: f.text.clone(),
            })
            .collect();
        let refs: Vec<SourceRef> = found
            .iter()
            .enumerate()
            .map(|(i, f)| SourceRef {
                n: i + 1,
                page: f.page,
                block: f.block,
            })
            .collect();
        let tag = prompt::random_tag();
        let mut messages = Vec::new();
        let turns = config.history_turns * 2;
        let start = self.history.len().saturating_sub(turns);
        for m in &self.history[start..] {
            match m.role.as_str() {
                "user" => messages.push(Message::user(m.text.clone())),
                _ if !m.text.trim().is_empty() => {
                    messages.push(Message::assistant(prompt::without_citations(&m.text)));
                }
                _ => {}
            }
        }
        // Providers want turns to alternate, starting with the user's.
        let mut alternating: Vec<Message> = Vec::new();
        for m in messages {
            match alternating.last_mut() {
                Some(last) if last.role == m.role => {
                    last.content.push_str("\n\n");
                    last.content.push_str(&m.content);
                }
                None if m.role == Role::Assistant => {}
                _ => alternating.push(m),
            }
        }
        if alternating.last().is_some_and(|m| m.role == Role::User) {
            alternating.push(Message::assistant("(no answer)"));
        }
        let user_turn = prompt::question(&tag, &sources, &self.question);
        let chars = user_turn.chars().count();
        alternating.push(Message::user(user_turn));
        Ok(Prepared {
            found,
            refs,
            system: prompt::system(&tag, &self.today),
            messages: alternating,
            chars,
        })
    }
}

/// The longest answer a device may save, in characters.
const MAX_ANSWER: usize = 200_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContextBody {
    conversation: Option<Uuid>,
    question: String,
    today: Option<String>,
    #[serde(default)]
    page: Option<Uuid>,
    /// The device's model, as `device:provider/model`.
    model: String,
    /// What the device's provider is called, and its host, for the record of what went where.
    #[serde(default)]
    host: Option<String>,
}

/// `POST /api/v1/workspaces/{ws}/ask/context`: for a model kept on a device. The server finds
/// the blocks as it would for its own models, saves the question, and returns the prompt; the
/// device sends it to its provider (the key never leaves the device) and saves the answer with
/// [`save_answer`].
pub(super) async fn context(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<ContextBody>,
) -> Result<Json<serde_json::Value>, AskError> {
    let config = state.config();
    if !config.ask.enabled {
        return Err(AskError::Unavailable(
            "disabled",
            "Ask is turned off on this server.".to_owned(),
        ));
    }
    if !config.search.enabled {
        return Err(AskError::Unavailable(
            "search_off",
            "Ask needs server search, which is turned off on this server.".to_owned(),
        ));
    }
    let model = ModelRef::parse(&body.model)
        .filter(|r| r.place == Place::Device)
        .ok_or_else(|| AskError::Invalid("That isn't a model on a device.".into()))?;
    let question = body.question.trim().to_owned();
    if question.is_empty() || question.chars().count() > MAX_QUESTION {
        return Err(AskError::Invalid(format!(
            "a question has 1 to {MAX_QUESTION} characters"
        )));
    }
    let today = body
        .today
        .filter(|d| valid_day(d))
        .unwrap_or_else(|| time::OffsetDateTime::now_utc().date().to_string());
    let user = *auth.user.as_uuid();
    {
        let mut tx = state.db().as_system().await?;
        audit::check_limits(&state, &mut tx, user).await?;
        tx.commit().await?;
    }
    let mut tx = state.db().as_user(auth.user).await?;
    require_reader(&state, &mut tx, auth.user, ws).await?;
    let mut readable = readable_pages(&state, &mut tx, ws)
        .await?
        .ok_or(AskError::NotFound)?;
    if let Some(page) = body.page {
        readable.within(page);
    }
    let (conversation, title, history) =
        open_conversation(&state, &mut tx, ws, user, body.conversation, &question).await?;
    tx.commit().await?;
    let asking = Asking {
        state: state.clone(),
        auth_user: auth.user,
        ws,
        user,
        question: question.clone(),
        today,
        history,
        readable,
    };
    let prepared = asking.prepare().await?;
    let mut tx = state.db().as_user(auth.user).await?;
    let asked = conversations::add_message(
        &state,
        &mut tx,
        &NewMessage {
            conversation,
            ws,
            user,
            role: "user",
            text: &question,
            sources: &prepared.refs,
            model: None,
            model_ref: None,
            error: None,
        },
    )
    .await?;
    conversations::set_model(&mut tx, ws, conversation, &model.to_string()).await?;
    let host: String = body
        .host
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    audit::begin_device(
        &mut tx,
        &audit::DeviceCall {
            workspace: ws,
            user,
            host: &host,
            model: &model.model,
            blocks: blocks_json(&prepared.found),
            items: prepared.found.len(),
            chars: prepared.chars,
        },
    )
    .await?;
    tx.commit().await?;
    let messages: Vec<serde_json::Value> = prepared
        .messages
        .iter()
        .map(|m| {
            json!({
                "role": if m.role == Role::User { "user" } else { "assistant" },
                "content": m.content,
            })
        })
        .collect();
    Ok(Json(json!({
        "conversation": conversation,
        "title": title,
        "message": asked,
        "sources": sources_json(&prepared.found),
        "system": prepared.system,
        "messages": messages,
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AnswerBody {
    /// The question it answers, as `ask/context` returned it.
    question: Uuid,
    text: String,
    /// As `device:provider/model`.
    model: String,
    model_name: String,
    #[serde(default)]
    error: Option<String>,
}

/// `POST /api/v1/workspaces/{ws}/conversations/{id}/answers`: an answer a device's model wrote,
/// saved in the conversation with the sources its question was given.
pub(super) async fn save_answer(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AnswerBody>,
) -> Result<Json<serde_json::Value>, AskError> {
    let model = ModelRef::parse(&body.model)
        .filter(|r| r.place == Place::Device)
        .ok_or_else(|| AskError::Invalid("That isn't a model on a device.".into()))?;
    if body.text.chars().count() > MAX_ANSWER {
        return Err(AskError::Invalid("That answer is too long to keep.".into()));
    }
    let name: String = body.model_name.trim().chars().take(200).collect();
    let error: Option<String> = body
        .error
        .map(|e| e.trim().chars().take(1000).collect())
        .filter(|e: &String| !e.is_empty());
    let mut tx = state.db().as_user(auth.user).await?;
    require_reader(&state, &mut tx, auth.user, ws).await?;
    let refs = conversations::question_sources(&mut tx, ws, id, body.question)
        .await?
        .ok_or(AskError::NotFound)?;
    let cited = prompt::cited(&body.text, refs.len());
    let sources: Vec<SourceRef> = refs.into_iter().filter(|r| cited.contains(&r.n)).collect();
    let message = conversations::add_message(
        &state,
        &mut tx,
        &NewMessage {
            conversation: id,
            ws,
            user: *auth.user.as_uuid(),
            role: "assistant",
            text: &body.text,
            sources: &sources,
            model: Some(if name.is_empty() { &model.model } else { &name }),
            model_ref: Some(&model.to_string()),
            error: error.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({
        "message": message,
        "cited": sources.iter().map(|s| s.n).collect::<Vec<_>>(),
    })))
}

fn timeout() -> (&'static str, String) {
    (
        "timeout",
        "The chat model took too long to answer.".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days() {
        assert!(valid_day("2026-11-27"));
        assert!(!valid_day("2026-1-27"));
        assert!(!valid_day("27/11/2026"));
    }
}
