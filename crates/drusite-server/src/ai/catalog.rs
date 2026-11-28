// SPDX-License-Identifier: AGPL-3.0-or-later

//! The server's own providers and models, from `[ai.providers]` and `[ask.chat]`, and the
//! server's defaults.
//!
//! A provider whose models are `"listed"` is asked for its list when the server starts and every
//! hour after; until the first answer it offers nothing, and if it stops answering it keeps the
//! last list it gave.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use drusite_ai::{Kind, Provider, Use};
use serde::{Deserialize, Serialize};

use super::refs::{ModelRef, Place};
use super::{ASK_CHAT_ID, Feature, net};
use crate::config::{AiModelConfig, AiModelsConfig, Config};

/// A model as the apps see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub used_for: Use,
    /// Added by hand rather than listed by the provider.
    #[serde(default)]
    pub manual: bool,
}

impl ModelInfo {
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

#[derive(Debug)]
pub struct ServerProvider {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub provider: Provider,
    pub max_tokens: u32,
    pub temperature: Option<f32>,
    /// Its models come from its own list.
    listed: bool,
    models: RwLock<Vec<ModelInfo>>,
}

impl ServerProvider {
    pub fn models(&self) -> Vec<ModelInfo> {
        self.models
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn model(&self, id: &str) -> Option<ModelInfo> {
        self.models().into_iter().find(|m| m.id == id)
    }

    /// Asks a listed provider for its models again.
    pub async fn refresh(&self) {
        if !self.listed {
            return;
        }
        match self.provider.models().await {
            Ok(list) => {
                let models = list
                    .into_iter()
                    .map(|m| ModelInfo {
                        id: m.id,
                        name: m.name,
                        used_for: m.used_for,
                        manual: false,
                    })
                    .collect();
                *self
                    .models
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = models;
            }
            Err(error) => {
                tracing::warn!(provider = self.id, %error, "listing a server provider's models");
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct Catalog {
    providers: Vec<Arc<ServerProvider>>,
    chat: Option<ModelRef>,
    summaries: Option<ModelRef>,
    transcription: Option<ModelRef>,
}

fn models_of(config: &AiModelsConfig) -> (bool, Vec<ModelInfo>) {
    match config {
        AiModelsConfig::Word(_) => (true, Vec::new()),
        AiModelsConfig::Named(list) => (
            false,
            list.iter()
                .map(|m| match m {
                    AiModelConfig::Id(id) => ModelInfo {
                        id: id.trim().to_owned(),
                        name: None,
                        used_for: Use::guess(id),
                        manual: false,
                    },
                    AiModelConfig::Full { id, name, used_for } => ModelInfo {
                        id: id.trim().to_owned(),
                        name: name.clone(),
                        used_for: used_for.unwrap_or_else(|| Use::guess(id)),
                        manual: false,
                    },
                })
                .collect(),
        ),
    }
}

fn server_ref(choice: Option<&String>) -> Option<ModelRef> {
    let (provider, model) = choice?.split_once('/')?;
    Some(ModelRef {
        place: Place::Server,
        provider: provider.to_owned(),
        model: model.to_owned(),
    })
}

impl Catalog {
    pub fn from_config(config: &Config) -> Self {
        let mut providers = Vec::new();
        let http = match net::owner_client() {
            Ok(h) => h,
            Err(error) => {
                tracing::error!(%error, "can't make an HTTP client; the server offers no AI");
                return Self::default();
            }
        };
        let key = |k: &Option<crate::config::Secret>| {
            k.as_ref()
                .map(|k| zeroize::Zeroizing::new(k.expose().to_owned()))
        };
        if let Some(c) = &config.ask.chat {
            match Provider::new(
                http.clone(),
                c.provider,
                c.base_url.as_ref(),
                key(&c.api_key),
            ) {
                Ok(provider) => providers.push(Arc::new(ServerProvider {
                    id: ASK_CHAT_ID.to_owned(),
                    name: config
                        .public_url
                        .host_str()
                        .unwrap_or("This server")
                        .to_owned(),
                    kind: c.provider,
                    provider,
                    max_tokens: c.max_tokens,
                    temperature: c.temperature,
                    listed: false,
                    models: RwLock::new(vec![ModelInfo {
                        id: c.model.clone(),
                        name: c.name.clone(),
                        used_for: Use::Chat,
                        manual: false,
                    }]),
                })),
                Err(error) => tracing::error!(%error, "[ask.chat] can't be used"),
            }
        }
        for (id, p) in &config.ai.providers {
            match Provider::new(http.clone(), p.kind, p.base_url.as_ref(), key(&p.api_key)) {
                Ok(provider) => {
                    let (listed, models) = models_of(&p.models);
                    providers.push(Arc::new(ServerProvider {
                        id: id.clone(),
                        name: p.name.clone().unwrap_or_else(|| p.kind.label().to_owned()),
                        kind: p.kind,
                        provider,
                        max_tokens: p.max_tokens,
                        temperature: p.temperature,
                        listed,
                        models: RwLock::new(models),
                    }));
                }
                Err(error) => {
                    tracing::error!(provider = id, %error, "[ai.providers] can't be used")
                }
            }
        }
        let defaults = &config.ai.defaults;
        let mut chat = server_ref(defaults.chat.as_ref());
        if chat.is_none()
            && let Some(c) = &config.ask.chat
        {
            chat = Some(ModelRef {
                place: Place::Server,
                provider: ASK_CHAT_ID.to_owned(),
                model: c.model.clone(),
            });
        }
        Self {
            providers,
            chat,
            summaries: server_ref(defaults.summaries.as_ref()),
            transcription: server_ref(defaults.transcription.as_ref()),
        }
    }

    pub fn providers(&self) -> &[Arc<ServerProvider>] {
        &self.providers
    }

    pub fn provider(&self, id: &str) -> Option<&Arc<ServerProvider>> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Whether the server offers this model.
    pub fn offers(&self, r: &ModelRef) -> bool {
        r.place == Place::Server
            && self
                .provider(&r.provider)
                .is_some_and(|p| p.model(&r.model).is_some())
    }

    /// The server's default for a feature: as configured, or else the first model that does it.
    pub fn default_for(&self, feature: Feature) -> Option<ModelRef> {
        let configured = match feature {
            Feature::Chat => self.chat.clone(),
            Feature::Summaries => self.summaries.clone().or_else(|| self.chat.clone()),
            Feature::Transcription => self.transcription.clone(),
        };
        if let Some(c) = configured.filter(|c| self.offers(c)) {
            return Some(c);
        }
        let wanted = match feature {
            Feature::Chat | Feature::Summaries => Use::Chat,
            Feature::Transcription => Use::Transcription,
        };
        self.providers.iter().find_map(|p| {
            p.models()
                .into_iter()
                .find(|m| m.used_for == wanted)
                .map(|m| ModelRef {
                    place: Place::Server,
                    provider: p.id.clone(),
                    model: m.id,
                })
        })
    }

    /// Lists listed providers' models now, then every hour.
    pub fn spawn_refresher(self: &Arc<Self>) -> tokio::task::JoinHandle<()> {
        let catalog = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                for p in &catalog.providers {
                    p.refresh().await;
                }
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        })
    }
}
