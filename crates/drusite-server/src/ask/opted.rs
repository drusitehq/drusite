// SPDX-License-Identifier: AGPL-3.0-or-later

//! The opt-in for end-to-end encrypted workspaces (docs/phase11.md §6): Workspace settings → AI →
//! "Let your server's AI read pages when asked". Off unless an owner turns it on, and never on
//! while `[e2ee] server_ai` is off.
//!
//! With it on, a device sends the server what one request needs and nothing more: the prompt it
//! built from the blocks it found (Ask), or the texts to make vectors of (search by meaning). The
//! server answers with its own model or the account's, keeps nothing, and records the call in
//! `ai_audit` without the text, as for any other.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use drusite_ai::{ChatRequest, Message};
use futures_util::Stream;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::answer::{choose, event, stream_answer};
use super::audit::{self, Call};
use super::{AskError, require_reader};
use crate::ai::refs::{ModelRef, Place};
use crate::app::AppState;
use crate::auth::Authenticated;

/// The most a device may send for one answer, and for one batch of vectors.
const MAX_PROMPT_CHARS: usize = 200_000;
const MAX_TEXTS: usize = 64;
const MAX_TEXT_CHARS: usize = 4_000;

/// Whether the server may read `ws`'s pages when asked: encrypted, opted in, and allowed here.
pub async fn opted_in(state: &AppState, ws: Uuid) -> Result<(), AskError> {
    if !state.config().e2ee.server_ai {
        return Err(AskError::Unavailable(
            "server_ai_off",
            "This server doesn't read end-to-end encrypted workspaces.".to_owned(),
        ));
    }
    let mut tx = state.db().as_system().await?;
    let on: Option<(bool, bool)> =
        sqlx::query_as("SELECT encryption = 'encrypted', server_ai FROM workspaces WHERE id = $1")
            .bind(ws)
            .fetch_optional(&mut *tx)
            .await?;
    tx.commit().await?;
    match on {
        Some((true, true)) => Ok(()),
        Some((true, false)) => Err(AskError::Unavailable(
            "not_opted_in",
            "This workspace is end-to-end encrypted, and its owner hasn't let your server's AI \
             read pages."
                .to_owned(),
        )),
        Some((false, _)) => Err(AskError::Invalid(
            "This workspace isn't end-to-end encrypted; ask it as usual.".to_owned(),
        )),
        None => Err(AskError::NotFound),
    }
}

#[derive(Deserialize)]
pub(super) struct ServerAiBody {
    enabled: bool,
}

/// `PUT /api/v1/workspaces/{ws}/server-ai`: an owner turns the opt-in on or off.
pub(super) async fn set(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<ServerAiBody>,
) -> Result<Json<serde_json::Value>, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let (role, _) = crate::access::standing(&state, auth.user, ws)
        .await
        .map_err(|_| AskError::Forbidden)?;
    if role != Some(crate::policy::Role::Owner) {
        return Err(AskError::Forbidden);
    }
    if body.enabled && !state.config().e2ee.server_ai {
        return Err(AskError::Unavailable(
            "server_ai_off",
            "This server doesn't read end-to-end encrypted workspaces.".to_owned(),
        ));
    }
    let mut tx = state.db().as_system().await?;
    let changed = sqlx::query(
        "UPDATE workspaces SET server_ai = $2 WHERE id = $1 AND encryption = 'encrypted'",
    )
    .bind(ws)
    .bind(body.enabled)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if changed.rows_affected() == 0 {
        return Err(AskError::Invalid(
            "Only an end-to-end encrypted workspace has this choice.".to_owned(),
        ));
    }
    tracing::info!(%ws, enabled = body.enabled, "server AI for an encrypted workspace");
    Ok(Json(json!({ "serverAi": body.enabled })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Turn {
    user: bool,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PromptBody {
    /// As `place:provider/model`: the server's or the account's.
    #[serde(default)]
    model: Option<String>,
    system: String,
    messages: Vec<Turn>,
    /// The blocks the device's sources came from, `[[page, block], …]`, for the record.
    #[serde(default)]
    blocks: serde_json::Value,
}

/// `POST /api/v1/workspaces/{ws}/ask/prompted`: answers a prompt a device built from what it
/// found in an encrypted workspace, with the server's model or the account's. Streams the answer
/// as `ask` does (`text`, then `done` or `error`), and keeps none of it: the device keeps the
/// chat in its account's own document.
pub(super) async fn prompted(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<PromptBody>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AskError> {
    if !state.config().ask.enabled {
        return Err(AskError::Unavailable(
            "disabled",
            "Ask is turned off on this server.".to_owned(),
        ));
    }
    opted_in(&state, ws).await?;
    let chars: usize = body.system.chars().count()
        + body
            .messages
            .iter()
            .map(|m| m.text.chars().count())
            .sum::<usize>();
    if body.messages.last().is_none_or(|m| !m.user) || chars > MAX_PROMPT_CHARS {
        return Err(AskError::Invalid(
            "a prompt ends with the question, and isn't too long".to_owned(),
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
            "A model on a device answers on that device.".into(),
        ));
    }
    let user = *auth.user.as_uuid();
    {
        let mut tx = state.db().as_system().await?;
        audit::check_limits(&state, &mut tx, user).await?;
        tx.commit().await?;
    }
    let mut tx = state.db().as_user(auth.user).await?;
    require_reader(&state, &mut tx, auth.user, ws).await?;
    let (chat, notice) = choose(&state, &mut tx, auth.user, requested.as_ref(), None).await?;
    let items = body.blocks.as_array().map_or(0, Vec::len);
    let audit_id = audit::begin(
        &mut tx,
        &Call {
            workspace: Some(ws),
            user: Some(user),
            feature: "ask-e2ee",
            provider: &chat.provider,
            model: &chat.model,
            blocks: body.blocks.clone(),
            items,
            chars,
        },
    )
    .await?;
    tx.commit().await?;

    let request = ChatRequest {
        model: chat.model.clone(),
        system: Some(body.system),
        messages: body
            .messages
            .into_iter()
            .map(|m| {
                if m.user {
                    Message::user(m.text)
                } else {
                    Message::assistant(m.text)
                }
            })
            .collect(),
        max_tokens: chat.max_tokens,
        temperature: chat.temperature,
    };
    let (send, receive) = mpsc::channel::<Event>(64);
    let _ = send
        .send(event(
            "started",
            &json!({ "model": chat.reference.to_string(), "modelName": chat.name }),
        ))
        .await;
    if let Some(text) = notice {
        let _ = send.send(event("notice", &json!({ "text": text }))).await;
    }
    tokio::spawn(async move {
        let (_, outcome, usage, error) = stream_answer(&state, &chat, &request, &send).await;
        audit::finish(&state, audit_id, outcome, usage.input, usage.output).await;
        let last = match error {
            Some((code, m)) => event("error", &json!({ "error": code, "message": m })),
            None => event(
                "done",
                &json!({ "model": chat.name, "modelRef": chat.reference.to_string() }),
            ),
        };
        let _ = send.send(last).await;
    });
    let stream = futures_util::stream::unfold(receive, |mut r| async move {
        r.recv().await.map(|e| (Ok(e), r))
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Deserialize)]
pub(super) struct EmbedBody {
    texts: Vec<String>,
}

/// `POST /api/v1/workspaces/{ws}/embed`: vectors of texts a device sends from an encrypted
/// workspace, with the server's embedding model. The device keeps them; the server keeps
/// nothing.
pub(super) async fn embed(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<EmbedBody>,
) -> Result<Json<serde_json::Value>, AskError> {
    opted_in(&state, ws).await?;
    let Some(embedder) = state.embedder() else {
        return Err(AskError::Unavailable(
            "no_embedding_model",
            "Your server has no embedding model.".to_owned(),
        ));
    };
    if body.texts.is_empty()
        || body.texts.len() > MAX_TEXTS
        || body
            .texts
            .iter()
            .any(|t| t.chars().count() > MAX_TEXT_CHARS)
    {
        return Err(AskError::Invalid(format!(
            "1 to {MAX_TEXTS} texts of at most {MAX_TEXT_CHARS} characters"
        )));
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    require_reader(&state, &mut tx, auth.user, ws).await?;
    let id = audit::begin(
        &mut tx,
        &Call {
            workspace: Some(ws),
            user: Some(user),
            feature: "embed-e2ee",
            provider: embedder.provider(),
            model: embedder.model_id(),
            blocks: json!([]),
            items: body.texts.len(),
            chars: body.texts.iter().map(|t| t.chars().count()).sum(),
        },
    )
    .await?;
    tx.commit().await?;
    match embedder.embed(&body.texts).await {
        Ok(vectors) => {
            audit::finish(&state, id, "ok", None, None).await;
            Ok(Json(
                json!({ "model": embedder.model_id(), "vectors": vectors }),
            ))
        }
        Err(e) => {
            audit::finish(&state, id, audit::outcome_of(&e), None, None).await;
            Err(AskError::Unavailable(
                "provider",
                format!("The embedding model failed: {e}"),
            ))
        }
    }
}
