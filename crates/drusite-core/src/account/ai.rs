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

    /// Starts transcribing a meeting's recording on the server, with a server or account model;
    /// with `summaries`, summarising it after (as apps before 0.7.4 did).
    #[allow(clippy::too_many_arguments)]
    pub async fn transcribe_meeting(
        &self,
        page: drusite_model::PageId,
        blob: &str,
        name: &str,
        mime: &str,
        transcription: &str,
        summaries: Option<&str>,
        language: Option<&str>,
    ) -> Result<(), String> {
        let ws = self.open_workspace()?;
        let path = format!("api/v1/workspaces/{ws}/meetings/{page}/transcribe");
        let mut body = serde_json::json!({
            "blob": blob, "name": name, "mime": mime,
            "transcription": transcription, "summaries": summaries, "language": language,
        });
        // An end-to-end encrypted workspace: the server can't read the recording or the page,
        // so, with the owner's opt-in, this device sends what the job needs (docs/phase11.md §6).
        let sealed = {
            let mut core = self
                .inner
                .core
                .lock()
                .map_err(|_| "the core crashed".to_owned())?;
            core.still_open(ws).map_err(|e| e.message)?;
            if core.asks_here() {
                if !core.server_ai_here() {
                    return Err(
                        "This workspace is end-to-end encrypted, so meeting notes are made \
                                by models on this device. Choose them in the meeting, or ask an \
                                owner to let your server's AI read pages when asked."
                            .to_owned(),
                    );
                }
                let audio = core
                    .attachment(blob)
                    .map_err(|e| e.message)?
                    .ok_or_else(|| "The recording isn't on this device.".to_owned())?;
                let notes = core.meeting_notes(page).map_err(|e| e.message)?;
                let instructions = core.settings().map_err(|e| e.message)?.meeting_instructions;
                core.set_meeting_status(page, Some("Uploading…"))
                    .map_err(|e| e.message)?;
                Some((audio, notes, instructions))
            } else {
                None
            }
        };
        let encrypted = sealed.is_some();
        if let Some((audio, notes, instructions)) = sealed {
            let recording = self.put_recording(ws, page, audio).await?;
            // The recording took a while to go up.
            self.inner
                .core
                .lock()
                .map_err(|_| "the core crashed".to_owned())?
                .server_ai_still_on(ws)
                .map_err(|e| e.message)?;
            body["recording"] = serde_json::json!(recording);
            body["notes"] = serde_json::json!(notes);
            body["instructions"] = serde_json::json!(instructions);
        }
        let taken: serde_json::Value =
            self.call("POST", &path, Some(body)).await.map_err(failed)?;
        if encrypted {
            self.meeting_asked(ws, &taken, page, Some(blob), summaries.is_some())?;
        }
        Ok(())
    }

    /// Keeps which job the server gave a meeting of an encrypted workspace, for
    /// [`Self::collect_meetings`].
    fn meeting_asked(
        &self,
        ws: drusite_model::WorkspaceId,
        taken: &serde_json::Value,
        page: drusite_model::PageId,
        blob: Option<&str>,
        summary: bool,
    ) -> Result<(), String> {
        let job = taken["job"]
            .as_str()
            .and_then(|j| j.parse().ok())
            .ok_or_else(|| "The server didn't say which job it made of this meeting.".to_owned())?;
        self.inner
            .core
            .lock()
            .map_err(|_| "the core crashed".to_owned())?
            .meeting_asked(ws, job, page, blob, summary)
            .map_err(|e| e.message)
    }

    /// Starts summarising a meeting on the server from its transcript and notes, with a server
    /// or account chat model.
    pub async fn summarize_meeting(
        &self,
        page: drusite_model::PageId,
        summaries: &str,
    ) -> Result<(), String> {
        let ws = self.open_workspace()?;
        let path = format!("api/v1/workspaces/{ws}/meetings/{page}/summarize");
        let mut body = serde_json::json!({ "summaries": summaries });
        let sealed = {
            let core = self
                .inner
                .core
                .lock()
                .map_err(|_| "the core crashed".to_owned())?;
            core.still_open(ws).map_err(|e| e.message)?;
            let transcript = core.meeting_transcript(page).map_err(|e| e.message)?;
            let notes = core.meeting_notes(page).map_err(|e| e.message)?;
            if transcript.trim().is_empty() && notes.trim().is_empty() {
                return Err(crate::ai::NOTHING_TO_SUMMARIZE.to_owned());
            }
            if core.asks_here() {
                if !core.server_ai_here() {
                    return Err(
                        "This workspace is end-to-end encrypted, so summaries are made by \
                         models on this device. Choose one in the meeting, or ask an owner to \
                         let your server's AI read pages when asked."
                            .to_owned(),
                    );
                }
                let instructions = core.settings().map_err(|e| e.message)?.meeting_instructions;
                Some((transcript, notes, instructions))
            } else {
                None
            }
        };
        let encrypted = sealed.is_some();
        if let Some((transcript, notes, instructions)) = sealed {
            body["transcript"] = serde_json::json!(transcript);
            body["notes"] = serde_json::json!(notes);
            body["instructions"] = serde_json::json!(instructions);
        }
        let taken: serde_json::Value =
            self.call("POST", &path, Some(body)).await.map_err(failed)?;
        if encrypted {
            self.meeting_asked(ws, &taken, page, None, true)?;
        }
        Ok(())
    }

    /// Sends a meeting's readable recording for one job in an encrypted workspace.
    async fn put_recording(
        &self,
        ws: drusite_model::WorkspaceId,
        page: drusite_model::PageId,
        audio: Vec<u8>,
    ) -> Result<String, String> {
        let path = format!("api/v1/workspaces/{ws}/meetings/{page}/recording");
        let (server, token) = self.access(None).await.map_err(|e| e.to_string())?;
        let url = server.join(&path).map_err(|e| e.to_string())?;
        let proof = super::auth::proof(&*self.inner.key, "PUT", &url, Some(&token), super::now())
            .map_err(|e| e.to_string())?;
        let authorization = format!("DPoP {token}");
        let agent = super::agent();
        let answer: serde_json::Value = super::blocking(move || {
            let request = http::Request::builder()
                .method("PUT")
                .uri(url.as_str())
                .header("Authorization", &authorization)
                .header("DPoP", &proof)
                .header("Content-Type", "application/octet-stream")
                .body(audio)
                .map_err(|e| super::HttpError::Network(e.to_string()))?;
            super::read(agent.run(request))
        })
        .await
        .map_err(|e| super::AccountError::from(e).to_string())?;
        answer["recording"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "the server didn't take the recording".to_owned())
    }

    /// Meeting notes the server made in an encrypted workspace (with the opt-in): where each job
    /// is up to goes into its meeting's Status, and what a finished one made, sealed to this
    /// account, goes into its page. Only jobs this device asked for: the rest are another
    /// device's, or nobody's. The app calls it now and then.
    pub async fn collect_meetings(&self) -> Result<usize, String> {
        use base64::Engine as _;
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
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Sealed {
            job: uuid::Uuid,
            page: drusite_model::PageId,
            state: String,
            error: Option<String>,
            progress: Option<String>,
            result_version: Option<u32>,
            result_key: Option<String>,
            result: Option<String>,
        }
        let jobs: Vec<Sealed> = self
            .call("GET", &format!("api/v1/workspaces/{ws}/meetings"), None)
            .await
            .map_err(failed)?;
        let b64 = |s: &Option<String>| {
            s.as_deref()
                .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
        };
        let mut written = 0;
        // One that can't be written doesn't keep the others waiting.
        let mut trouble = None;
        for j in jobs {
            let done = {
                let mut core = self
                    .inner
                    .core
                    .lock()
                    .map_err(|_| "the core crashed".to_owned())?;
                if core.still_open(ws).is_err() {
                    break;
                }
                match (
                    j.state.as_str(),
                    j.result_version,
                    b64(&j.result_key),
                    b64(&j.result),
                ) {
                    (_, Some(v), Some(key), Some(sealed)) => {
                        let arrived = core.sealed_meeting_arrived(j.page, j.job, v, &key, &sealed);
                        written += usize::from(matches!(arrived, Ok(true)));
                        arrived
                    }
                    ("failed", ..) => {
                        let why = j
                            .error
                            .or(j.progress)
                            .unwrap_or_else(|| "Failed".to_owned());
                        core.sealed_meeting_status(j.page, j.job, &why)
                    }
                    ("cancelled", ..) => core.asked_for_meeting(j.page, j.job),
                    _ => match &j.progress {
                        Some(p) => core.sealed_meeting_status(j.page, j.job, p).map(|_| false),
                        None => Ok(false),
                    },
                }
            };
            match done {
                Ok(true) => {
                    let path = format!("api/v1/workspaces/{ws}/meetings/{}/result", j.page);
                    let _: serde_json::Value =
                        self.call("DELETE", &path, None).await.map_err(failed)?;
                    self.inner
                        .core
                        .lock()
                        .map_err(|_| "the core crashed".to_owned())?
                        .meeting_over(ws, j.job)
                        .map_err(|e| e.message)?;
                }
                Ok(false) => {}
                Err(e) => trouble = Some(e.message),
            }
        }
        match trouble {
            Some(e) => Err(e),
            None => Ok(written),
        }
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
