// SPDX-License-Identifier: AGPL-3.0-or-later

//! The AI on the server, for Settings › AI: the server's own providers and models, the
//! account's own providers (their keys are kept on the server and never come back), and the
//! model each feature starts with.

use serde::Deserialize;

use super::Supervisor;
use super::ask::Failure;
use crate::api::{
    AccountAi, AiCheckStep, AiChoices, AiKind, AiModel, AiProvider, AiTask, AiUse, ServerAiProvider,
};

/// A kind as the server names it (`openai-compatible`), and back.
pub fn kind_from_server(name: &str) -> Option<AiKind> {
    Some(match name {
        "anthropic" => AiKind::Anthropic,
        "openai" => AiKind::OpenAi,
        "google" => AiKind::Google,
        "mistral" => AiKind::Mistral,
        "openrouter" => AiKind::OpenRouter,
        "openai-compatible" => AiKind::OpenAiCompatible,
        _ => return None,
    })
}

pub const fn kind_to_server(kind: AiKind) -> &'static str {
    match kind {
        AiKind::Anthropic => "anthropic",
        AiKind::OpenAi => "openai",
        AiKind::Google => "google",
        AiKind::Mistral => "mistral",
        AiKind::OpenRouter => "openrouter",
        AiKind::OpenAiCompatible => "openai-compatible",
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireModel {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "AiUse::chat")]
    used_for: AiUse,
    #[serde(default)]
    manual: bool,
}

impl From<WireModel> for AiModel {
    fn from(m: WireModel) -> Self {
        Self {
            embeddings: m.used_for == AiUse::Embeddings,
            id: m.id,
            name: m.name,
            used_for: m.used_for,
            manual: m.manual,
        }
    }
}

fn wire(m: &AiModel) -> serde_json::Value {
    serde_json::json!({ "id": m.id, "name": m.name, "usedFor": m.used_for, "manual": m.manual })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireServerProvider {
    id: String,
    name: String,
    kind: String,
    models: Vec<WireModel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireAccountProvider {
    id: String,
    kind: String,
    name: String,
    base_url: Option<String>,
    key_hint: Option<String>,
    models: Vec<WireModel>,
}

impl WireAccountProvider {
    fn view(self) -> Option<AiProvider> {
        Some(AiProvider {
            id: self.id,
            kind: kind_from_server(&self.kind)?,
            name: self.name,
            base_url: self.base_url,
            key_hint: self.key_hint,
            models: self.models.into_iter().map(Into::into).collect(),
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct WireChoices {
    chat: Option<String>,
    summaries: Option<String>,
    transcription: Option<String>,
}

impl From<WireChoices> for AiChoices {
    fn from(c: WireChoices) -> Self {
        Self {
            chat: c.chat,
            summaries: c.summaries,
            transcription: c.transcription,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireOverview {
    server: Vec<WireServerProvider>,
    account: Vec<WireAccountProvider>,
    accounts_enabled: bool,
    accounts_private: bool,
    choices: WireChoices,
    server_defaults: WireChoices,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSaved {
    provider: WireAccountProvider,
    key_dropped: bool,
}

#[derive(Deserialize)]
struct WireListed {
    models: Vec<WireModel>,
}

#[derive(Deserialize)]
struct WireSteps {
    steps: Vec<WireStep>,
}

#[derive(Deserialize)]
struct WireStep {
    what: String,
    ok: bool,
    detail: String,
    millis: u64,
}

fn failed(f: Failure) -> String {
    f.message
}

impl Supervisor {
    /// The server's AI as this account sees it. Signed out or unreachable, it says so.
    pub async fn account_ai(&self) -> AccountAi {
        if self.status().server.is_none() {
            return AccountAi {
                message: Some("Sign in to a Drusite server to use its AI.".to_owned()),
                ..AccountAi::default()
            };
        }
        match self.call::<WireOverview>("GET", "api/v1/ai", None).await {
            Ok(o) => AccountAi {
                signed_in: true,
                message: None,
                server: o
                    .server
                    .into_iter()
                    .filter_map(|p| {
                        Some(ServerAiProvider {
                            kind: kind_from_server(&p.kind)?,
                            id: p.id,
                            name: p.name,
                            models: p.models.into_iter().map(Into::into).collect(),
                        })
                    })
                    .collect(),
                account: o
                    .account
                    .into_iter()
                    .filter_map(WireAccountProvider::view)
                    .collect(),
                accounts_enabled: o.accounts_enabled,
                accounts_private: o.accounts_private,
                choices: o.choices.into(),
                server_defaults: o.server_defaults.into(),
            },
            Err(f) if matches!(f.code.as_deref(), Some("404" | "not_found")) => AccountAi {
                signed_in: true,
                message: Some(
                    "This server is older than models you can choose; it needs updating."
                        .to_owned(),
                ),
                ..AccountAi::default()
            },
            Err(f) => AccountAi {
                signed_in: true,
                message: Some(f.message),
                ..AccountAi::default()
            },
        }
    }

    pub async fn save_account_ai_provider(
        &self,
        id: Option<&str>,
        kind: AiKind,
        name: &str,
        base_url: Option<&str>,
        api_key: Option<&str>,
    ) -> Result<(AiProvider, bool), String> {
        let body = serde_json::json!({
            "kind": kind_to_server(kind),
            "name": name,
            "baseUrl": base_url,
            "apiKey": api_key,
        });
        let saved: WireSaved = match id {
            Some(id) => {
                self.call("PATCH", &format!("api/v1/ai/providers/{id}"), Some(body))
                    .await
            }
            None => self.call("POST", "api/v1/ai/providers", Some(body)).await,
        }
        .map_err(failed)?;
        let provider = saved.provider.view().ok_or_else(|| {
            "the server answered with a kind of provider this app doesn't know".to_owned()
        })?;
        Ok((provider, saved.key_dropped))
    }

    pub async fn delete_account_ai_provider(&self, id: &str) -> Result<(), String> {
        let _: serde_json::Value = self
            .call("DELETE", &format!("api/v1/ai/providers/{id}"), None)
            .await
            .map_err(failed)?;
        Ok(())
    }

    pub async fn account_ai_models(&self, provider: &str) -> Result<Vec<AiModel>, String> {
        let listed: WireListed = self
            .call(
                "GET",
                &format!("api/v1/ai/providers/{provider}/models"),
                None,
            )
            .await
            .map_err(failed)?;
        Ok(listed.models.into_iter().map(Into::into).collect())
    }

    pub async fn set_account_ai_models(
        &self,
        provider: &str,
        models: &[AiModel],
    ) -> Result<(), String> {
        let body = serde_json::Value::Array(models.iter().map(wire).collect());
        let _: serde_json::Value = self
            .call(
                "PUT",
                &format!("api/v1/ai/providers/{provider}/models"),
                Some(body),
            )
            .await
            .map_err(failed)?;
        Ok(())
    }

    pub async fn test_account_ai_provider(
        &self,
        provider: &str,
        chat_model: Option<&str>,
        embedding_model: Option<&str>,
    ) -> Result<Vec<AiCheckStep>, String> {
        let steps: WireSteps = self
            .call(
                "POST",
                &format!("api/v1/ai/providers/{provider}/test"),
                Some(serde_json::json!({ "chatModel": chat_model, "embeddingModel": embedding_model })),
            )
            .await
            .map_err(failed)?;
        Ok(steps
            .steps
            .into_iter()
            .map(|s| AiCheckStep {
                what: s.what,
                ok: s.ok,
                detail: s.detail,
                millis: u32::try_from(s.millis).unwrap_or(u32::MAX),
            })
            .collect())
    }

    /// Starts transcribing a meeting on the server, with a server or account model.
    #[allow(clippy::too_many_arguments)]
    pub async fn transcribe_meeting(
        &self,
        page: drusite_model::PageId,
        blob: &str,
        name: &str,
        mime: &str,
        transcription: &str,
        summaries: &str,
        language: Option<&str>,
    ) -> Result<(), String> {
        let path = self.ws_path(&format!("meetings/{page}/transcribe"))?;
        let _: serde_json::Value = self
            .call(
                "POST",
                &path,
                Some(serde_json::json!({
                    "blob": blob, "name": name, "mime": mime,
                    "transcription": transcription, "summaries": summaries, "language": language,
                })),
            )
            .await
            .map_err(failed)?;
        Ok(())
    }

    pub async fn stop_meeting(&self, page: drusite_model::PageId) -> Result<(), String> {
        let path = self.ws_path(&format!("meetings/{page}/transcribe"))?;
        let _: serde_json::Value = self.call("DELETE", &path, None).await.map_err(failed)?;
        Ok(())
    }

    pub async fn set_ai_choice(&self, task: AiTask, model: Option<&str>) -> Result<(), String> {
        let _: serde_json::Value = self
            .call(
                "PUT",
                &format!("api/v1/ai/choices/{}", task.name()),
                Some(serde_json::json!({ "model": model })),
            )
            .await
            .map_err(failed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for kind in [
            AiKind::Anthropic,
            AiKind::OpenAi,
            AiKind::Google,
            AiKind::Mistral,
            AiKind::OpenRouter,
            AiKind::OpenAiCompatible,
        ] {
            assert_eq!(kind_from_server(kind_to_server(kind)), Some(kind));
        }
    }
}
