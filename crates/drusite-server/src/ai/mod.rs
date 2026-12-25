// SPDX-License-Identifier: AGPL-3.0-or-later

//! The AI the server offers, and the AI people keep in their accounts on it.
//!
//! Three kinds of provider, each named by where it runs ([`refs::Place`]):
//! - **server**: the owner's, from `[ai.providers]` (and `[ask.chat]`), for everyone signed in;
//! - **account**: someone's own, added in the apps, with its key sealed on the server
//!   ([`accounts`]);
//! - **device**: kept on one device. The server never calls it; it only finds the notes for it
//!   and saves what it wrote.

pub mod accounts;
pub mod catalog;
pub mod net;
pub mod refs;
pub mod routes;

use std::sync::Arc;

use drusite_ai::{Kind, Provider, Use};
use drusite_model::UserId;
use sqlx::PgConnection;
use uuid::Uuid;

use self::accounts::AccountKeys;
use self::catalog::Catalog;
use self::refs::{ModelRef, Place};
use crate::config::Config;
use crate::keys::KeySource;

/// The provider ID `[ask.chat]` is offered under.
pub const ASK_CHAT_ID: &str = "ask";

/// The longest answer from a model in someone's account, in tokens (reasoning models count
/// their thinking in it).
const ACCOUNT_MAX_TOKENS: u32 = 8192;

/// A feature that picks its own model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Chat,
    Summaries,
    Transcription,
}

impl Feature {
    pub const ALL: [Self; 3] = [Self::Chat, Self::Summaries, Self::Transcription];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Summaries => "summaries",
            Self::Transcription => "transcription",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }

    /// What a model has to be for, to do this.
    pub const fn needs(self) -> Use {
        match self {
            Self::Chat | Self::Summaries => Use::Chat,
            Self::Transcription => Use::Transcription,
        }
    }
}

#[derive(Debug)]
pub struct AiState {
    pub catalog: Arc<Catalog>,
    /// Calls providers in people's accounts, within `[ai.accounts] reach`.
    pub account_http: reqwest::Client,
    pub account_keys: AccountKeys,
}

impl AiState {
    pub fn from_config(config: &Config) -> Self {
        // Never another client instead: it would go anywhere.
        let account_http = net::account_client(config.ai.accounts.reach)
            .expect("the account providers' HTTP client is made of fixed settings");
        Self {
            catalog: Arc::new(Catalog::from_config(config)),
            account_http,
            account_keys: AccountKeys::default(),
        }
    }
}

/// A model ready to call.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub reference: ModelRef,
    pub provider: Provider,
    pub model: String,
    /// What the apps show it as.
    pub name: String,
    pub max_tokens: u32,
    pub temperature: Option<f32>,
}

impl Resolved {
    pub fn kind(&self) -> Kind {
        self.provider.kind()
    }
}

/// Why a model can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unusable {
    /// It's not offered any more (removed, unticked, not listed).
    Gone,
    /// It's kept on a device: the device calls it, not the server.
    Device,
    /// It doesn't do what's asked of it (a chat model for transcription).
    Wrong,
    /// Its provider can't be set up.
    Broken(String),
}

/// The model `r` names, ready to call for `feature`, as `user` sees it.
pub async fn resolve(
    state: &crate::app::AppState,
    conn: &mut PgConnection,
    user: UserId,
    r: &ModelRef,
    feature: Feature,
) -> anyhow::Result<Result<Resolved, Unusable>> {
    let ai = state.ai();
    match r.place {
        Place::Device => Ok(Err(Unusable::Device)),
        Place::Server => {
            let Some(p) = ai.catalog.provider(&r.provider) else {
                return Ok(Err(Unusable::Gone));
            };
            let Some(m) = p.model(&r.model) else {
                return Ok(Err(Unusable::Gone));
            };
            if m.used_for != feature.needs() {
                return Ok(Err(Unusable::Wrong));
            }
            Ok(Ok(Resolved {
                reference: r.clone(),
                provider: p.provider.clone(),
                model: m.id.clone(),
                name: m.label().to_owned(),
                max_tokens: p.max_tokens,
                temperature: p.temperature,
            }))
        }
        Place::Account => {
            if !state.config().ai.accounts.enabled {
                return Ok(Err(Unusable::Gone));
            }
            let Ok(id) = Uuid::parse_str(&r.provider) else {
                return Ok(Err(Unusable::Gone));
            };
            let opened = accounts::open(
                &ai.account_keys,
                state.keys().source(),
                (&ai.account_http, state.config().ai.accounts.reach),
                conn,
                user,
                id,
            )
            .await?;
            let (p, provider) = match opened {
                None => return Ok(Err(Unusable::Gone)),
                Some(Err(why)) => return Ok(Err(Unusable::Broken(why))),
                Some(Ok(found)) => found,
            };
            let Some(m) = p.models.iter().find(|m| m.id == r.model) else {
                return Ok(Err(Unusable::Gone));
            };
            if m.used_for != feature.needs() {
                return Ok(Err(Unusable::Wrong));
            }
            Ok(Ok(Resolved {
                reference: r.clone(),
                provider,
                model: m.id.clone(),
                name: m.label().to_owned(),
                max_tokens: ACCOUNT_MAX_TOKENS,
                temperature: None,
            }))
        }
    }
}

/// The model `user` starts `feature` with: their own choice when the server can use it, else
/// the server's default. Their choice is returned too, when it's a device's, for the apps.
pub async fn default_for(
    state: &crate::app::AppState,
    conn: &mut PgConnection,
    user: UserId,
    feature: Feature,
) -> anyhow::Result<Option<Resolved>> {
    let chosen = accounts::choices(conn, *user.as_uuid()).await?;
    let mut candidates: Vec<ModelRef> = Vec::new();
    if let Some(r) = chosen.get(feature.name()).and_then(|s| ModelRef::parse(s)) {
        candidates.push(r);
    }
    if feature == Feature::Summaries
        && let Some(r) = chosen
            .get(Feature::Chat.name())
            .and_then(|s| ModelRef::parse(s))
    {
        candidates.push(r);
    }
    candidates.extend(state.ai().catalog.default_for(feature));
    for r in candidates {
        if let Ok(found) = resolve(state, conn, user, &r, feature).await? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The name a model is shown by, when it can't be resolved (it's gone, or on a device).
pub fn fallback_name(r: &ModelRef) -> String {
    r.model.clone()
}

/// The key source, for sealing account keys.
pub fn key_source(state: &crate::app::AppState) -> &KeySource {
    state.keys().source()
}
