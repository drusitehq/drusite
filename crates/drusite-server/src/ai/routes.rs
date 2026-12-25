// SPDX-License-Identifier: AGPL-3.0-or-later

//! The AI settings of an account, over HTTP:
//!
//! - `GET /api/v1/ai`: the server's providers and models, the account's own providers (never
//!   their keys), the account's choices per feature and the server's defaults.
//! - `POST /api/v1/ai/providers`, `PATCH`/`DELETE /api/v1/ai/providers/{id}`: the account's own
//!   providers.
//! - `GET /api/v1/ai/providers/{id}/models`: what the provider lists now (`{id}` may be a
//!   server provider's too).
//! - `PUT /api/v1/ai/providers/{id}/models`: which of them Ask shows, and models added by hand.
//! - `POST /api/v1/ai/providers/{id}/test`: *Test connection*, from the server.
//! - `PUT /api/v1/ai/choices/{feature}`: the model a feature starts with.

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use drusite_ai::{Kind, Provider, Use};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::accounts::{self, AccountError, AccountProvider, Save};
use super::catalog::ModelInfo;
use super::refs::{ModelRef, Place};
use super::{Feature, net};
use crate::app::AppState;
use crate::ask::AskError;
use crate::auth::Authenticated;
use crate::config::Reach;

/// The most providers one account may keep.
const MAX_PROVIDERS: i64 = 50;
/// The most models one provider may show.
const MAX_MODELS: usize = 500;

impl From<AccountError> for AskError {
    fn from(e: AccountError) -> Self {
        Self::Internal(e.into())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerProviderView {
    id: String,
    name: String,
    kind: Kind,
    models: Vec<ModelInfo>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountProviderView {
    id: Uuid,
    kind: Kind,
    name: String,
    base_url: Option<String>,
    key_hint: Option<String>,
    models: Vec<ModelInfo>,
}

impl From<AccountProvider> for AccountProviderView {
    fn from(p: AccountProvider) -> Self {
        Self {
            id: p.id,
            kind: p.kind,
            name: p.name,
            base_url: p.base_url,
            key_hint: p.key_hint,
            models: p.models,
        }
    }
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Choices {
    chat: Option<String>,
    summaries: Option<String>,
    transcription: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    server: Vec<ServerProviderView>,
    account: Vec<AccountProviderView>,
    /// Whether people may add providers to their account, and which addresses they may use.
    accounts_enabled: bool,
    accounts_private: bool,
    /// The account's own choices, as `place:provider/model`.
    choices: Choices,
    /// The server's defaults.
    server_defaults: Choices,
}

fn choices_from(get: impl Fn(Feature) -> Option<String>) -> Choices {
    Choices {
        chat: get(Feature::Chat),
        summaries: get(Feature::Summaries),
        transcription: get(Feature::Transcription),
    }
}

async fn overview(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Overview>, AskError> {
    let ai = state.ai();
    let config = &state.config().ai.accounts;
    let mut tx = state.db().as_user(auth.user).await?;
    let user = *auth.user.as_uuid();
    let account = if config.enabled {
        accounts::list(&mut tx, user).await?
    } else {
        Vec::new()
    };
    let chosen = accounts::choices(&mut tx, user).await?;
    tx.commit().await?;
    Ok(Json(Overview {
        server: ai
            .catalog
            .providers()
            .iter()
            .map(|p| ServerProviderView {
                id: p.id.clone(),
                name: p.name.clone(),
                kind: p.kind,
                models: p.models(),
            })
            .collect(),
        account: account.into_iter().map(Into::into).collect(),
        accounts_enabled: config.enabled,
        accounts_private: config.reach == Reach::Any,
        choices: choices_from(|f| chosen.get(f.name()).cloned()),
        server_defaults: choices_from(|f| ai.catalog.default_for(f).map(|r| r.to_string())),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProviderBody {
    kind: Kind,
    #[serde(default)]
    name: String,
    #[serde(default)]
    base_url: Option<String>,
    /// Unset keeps the saved key; empty removes it.
    #[serde(default)]
    api_key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    provider: AccountProviderView,
    /// The saved key was removed because the address changed: it goes only where it was
    /// saved for.
    key_dropped: bool,
}

fn checked(state: &AppState, body: &ProviderBody) -> Result<(String, Option<String>), AskError> {
    if !state.config().ai.accounts.enabled {
        return Err(AskError::Forbidden);
    }
    let name = body.name.trim();
    let name = if name.is_empty() {
        body.kind.label()
    } else {
        name
    };
    if name.chars().count() > 80 {
        return Err(AskError::Invalid(
            "A provider's name is at most 80 characters.".into(),
        ));
    }
    let base_url = match body
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        Some(u) => {
            let url = drusite_ai::check_address(u).map_err(|p| AskError::Invalid(p.message))?;
            if let Some(why) = net::refused(&url, state.config().ai.accounts.reach) {
                return Err(AskError::Invalid(why));
            }
            Some(url.to_string())
        }
        None if body.kind.default_base().is_none() => {
            return Err(AskError::Invalid(
                "An OpenAI-compatible provider needs its address, such as https://example.com/v1."
                    .into(),
            ));
        }
        None => None,
    };
    Ok((name.to_owned(), base_url))
}

async fn create(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<ProviderBody>,
) -> Result<(StatusCode, Json<Saved>), AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let (name, base_url) = checked(&state, &body)?;
    let key = body
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if body.kind.needs_key() && key.is_none() {
        return Err(AskError::Invalid(format!(
            "{} needs an API key.",
            body.kind.label()
        )));
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM ai_providers WHERE user_id = $1")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_PROVIDERS {
        return Err(AskError::Invalid(format!(
            "An account can keep up to {MAX_PROVIDERS} providers."
        )));
    }
    let ai = state.ai();
    let saved = accounts::save(
        &ai.account_keys,
        state.keys().source(),
        &mut tx,
        user,
        Save {
            id: None,
            kind: body.kind,
            name: &name,
            base_url: base_url.as_deref(),
            api_key: key.map(|k| Zeroizing::new(k.to_owned())),
        },
    )
    .await?;
    let Some((id, _)) = saved else {
        return Err(AskError::NotFound);
    };
    let provider = accounts::get(&mut tx, user, id)
        .await?
        .ok_or(AskError::NotFound)?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(Saved {
            provider: provider.into(),
            key_dropped: false,
        }),
    ))
}

async fn update(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(body): Json<ProviderBody>,
) -> Result<Json<Saved>, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let (name, base_url) = checked(&state, &body)?;
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let ai = state.ai();
    let saved = accounts::save(
        &ai.account_keys,
        state.keys().source(),
        &mut tx,
        user,
        Save {
            id: Some(id),
            kind: body.kind,
            name: &name,
            base_url: base_url.as_deref(),
            api_key: body.api_key.map(Zeroizing::new),
        },
    )
    .await?;
    let Some((_, key_dropped)) = saved else {
        return Err(AskError::NotFound);
    };
    let provider = accounts::get(&mut tx, user, id)
        .await?
        .ok_or(AskError::NotFound)?;
    if body.kind.needs_key() && provider.key_hint.is_none() {
        return Err(AskError::Invalid(if key_dropped {
            "The provider or its address changed, so type the API key again: a key goes only \
             where it was saved for."
                .into()
        } else {
            format!("{} needs an API key.", body.kind.label())
        }));
    }
    tx.commit().await?;
    Ok(Json(Saved {
        provider: provider.into(),
        key_dropped,
    }))
}

async fn remove(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let gone = accounts::delete(&mut tx, *auth.user.as_uuid(), id).await?;
    tx.commit().await?;
    if gone {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AskError::NotFound)
    }
}

/// One of the account's providers to call, by its UUID.
async fn account_provider(
    state: &AppState,
    auth: &Authenticated,
    id: &str,
) -> Result<Provider, AskError> {
    let id = Uuid::parse_str(id).map_err(|_| AskError::NotFound)?;
    let ai = state.ai();
    let mut tx = state.db().as_user(auth.user).await?;
    let opened = accounts::open(
        &ai.account_keys,
        state.keys().source(),
        (&ai.account_http, state.config().ai.accounts.reach),
        &mut tx,
        auth.user,
        id,
    )
    .await?;
    tx.commit().await?;
    match opened {
        None => Err(AskError::NotFound),
        Some(Err(why)) => Err(AskError::Invalid(why)),
        Some(Ok((_, provider))) => Ok(provider),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    models: Vec<ModelInfo>,
}

async fn list_models(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<String>,
) -> Result<Json<Listed>, AskError> {
    // The server's own offers what its admin chose, whatever else its key could use.
    if let Some(p) = state.ai().catalog.provider(&id) {
        return Ok(Json(Listed { models: p.models() }));
    }
    let provider = account_provider(&state, &auth, &id).await?;
    let models = provider
        .models()
        .await
        .map_err(|e| AskError::Unavailable("provider", e.to_string()))?;
    Ok(Json(Listed {
        models: models
            .into_iter()
            .map(|m| ModelInfo {
                id: m.id,
                name: m.name,
                used_for: m.used_for,
                manual: false,
            })
            .collect(),
    }))
}

async fn set_models(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
    Json(models): Json<Vec<ModelInfo>>,
) -> Result<StatusCode, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    if models.len() > MAX_MODELS {
        return Err(AskError::Invalid(format!(
            "A provider can show up to {MAX_MODELS} models."
        )));
    }
    let mut clean: Vec<ModelInfo> = Vec::new();
    for mut m in models {
        m.id = m.id.trim().to_owned();
        m.name = m
            .name
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty());
        if m.id.is_empty() || m.id.len() > 300 || m.name.as_ref().is_some_and(|n| n.len() > 200) {
            return Err(AskError::Invalid(
                "A model's ID is 1 to 300 characters, and its name up to 200.".into(),
            ));
        }
        if !clean.iter().any(|c| c.id == m.id) {
            clean.push(m);
        }
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let found = accounts::set_models(&mut tx, *auth.user.as_uuid(), id, &clean).await?;
    tx.commit().await?;
    if found {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AskError::NotFound)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestBody {
    #[serde(default)]
    chat_model: Option<String>,
    #[serde(default)]
    embedding_model: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Steps {
    steps: Vec<drusite_ai::CheckStep>,
}

async fn test(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<String>,
    Json(body): Json<TestBody>,
) -> Result<Json<Steps>, AskError> {
    let provider = match state.ai().catalog.provider(&id) {
        Some(p) => {
            for (model, wanted) in [
                (&body.chat_model, Use::Chat),
                (&body.embedding_model, Use::Embeddings),
            ] {
                let Some(m) = model.as_deref().map(str::trim).filter(|m| !m.is_empty()) else {
                    continue;
                };
                if p.model(m).is_none_or(|found| found.used_for != wanted) {
                    return Err(AskError::Invalid(format!("{} doesn't offer {m}.", p.name)));
                }
            }
            p.provider.clone()
        }
        None => account_provider(&state, &auth, &id).await?,
    };
    let embedding = body.embedding_model.filter(|_| provider.kind().embeds());
    let steps =
        drusite_ai::check(&provider, body.chat_model.as_deref(), embedding.as_deref()).await;
    Ok(Json(Steps { steps }))
}

#[derive(Deserialize)]
struct ChoiceBody {
    model: Option<String>,
}

async fn set_choice(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(feature): Path<String>,
    Json(body): Json<ChoiceBody>,
) -> Result<StatusCode, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let feature = Feature::parse(&feature).ok_or(AskError::NotFound)?;
    let model = match body.model.as_deref() {
        None => None,
        Some(s) => {
            let r = ModelRef::parse(s)
                .ok_or_else(|| AskError::Invalid("That isn't a model.".into()))?;
            if r.place != Place::Device {
                let mut tx = state.db().as_user(auth.user).await?;
                let found = super::resolve(&state, &mut tx, auth.user, &r, feature).await?;
                tx.commit().await?;
                match found {
                    Ok(_) => {}
                    Err(super::Unusable::Wrong) => {
                        return Err(AskError::Invalid(match feature.needs() {
                            Use::Transcription => format!(
                                "{} doesn't take audio. Choose a transcription model.",
                                r.model
                            ),
                            _ => format!("{} isn't a chat model.", r.model),
                        }));
                    }
                    Err(_) => {
                        return Err(AskError::Invalid(format!(
                            "{} isn't available any more.",
                            r.model
                        )));
                    }
                }
            }
            Some(r.to_string())
        }
    };
    let mut tx = state.db().as_user(auth.user).await?;
    accounts::set_choice(
        &mut tx,
        *auth.user.as_uuid(),
        feature.name(),
        model.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/ai", get(overview))
        .route("/api/v1/ai/providers", post(create))
        .route(
            "/api/v1/ai/providers/{id}",
            axum::routing::patch(update).delete(remove),
        )
        .route(
            "/api/v1/ai/providers/{id}/models",
            get(list_models).put(set_models),
        )
        .route("/api/v1/ai/providers/{id}/test", post(test))
        .route("/api/v1/ai/choices/{feature}", put(set_choice))
}
