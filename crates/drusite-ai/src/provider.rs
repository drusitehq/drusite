// SPDX-License-Identifier: AGPL-3.0-or-later

//! A provider: one vendor account or one self-hosted endpoint, and how to talk to it.

use std::time::Duration;

use reqwest::{Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::error::AiError;

/// How long a call that isn't a streamed chat may take.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Which API a provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Anthropic,
    #[serde(rename = "openai")]
    OpenAi,
    Google,
    Mistral,
    #[serde(rename = "openrouter")]
    OpenRouter,
    /// Any server speaking the OpenAI-compatible API: LiteLLM, Ollama, vLLM, SGLang, LM Studio,
    /// llama.cpp and others.
    #[serde(rename = "openai-compatible")]
    OpenAiCompatible,
}

impl Kind {
    pub const ALL: [Self; 6] = [
        Self::Anthropic,
        Self::OpenAi,
        Self::Google,
        Self::Mistral,
        Self::OpenRouter,
        Self::OpenAiCompatible,
    ];

    /// The name people know it by.
    pub fn label(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::Google => "Google Gemini",
            Self::Mistral => "Mistral",
            Self::OpenRouter => "OpenRouter",
            Self::OpenAiCompatible => "OpenAI-compatible",
        }
    }

    /// The API's address, for vendors; a custom endpoint has to be given one.
    pub fn default_base(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("https://api.anthropic.com/v1"),
            Self::OpenAi => Some("https://api.openai.com/v1"),
            Self::Google => Some("https://generativelanguage.googleapis.com/v1beta"),
            Self::Mistral => Some("https://api.mistral.ai/v1"),
            Self::OpenRouter => Some("https://openrouter.ai/api/v1"),
            Self::OpenAiCompatible => None,
        }
    }

    /// Vendors need a key; a self-hosted endpoint may not.
    pub fn needs_key(self) -> bool {
        self != Self::OpenAiCompatible
    }

    /// Whether it makes embeddings. Anthropic has no embeddings API.
    pub fn embeds(self) -> bool {
        self != Self::Anthropic
    }

    /// Which wire format its chats use.
    pub(crate) fn dialect(self) -> Dialect {
        match self {
            Self::Anthropic => Dialect::Anthropic,
            Self::Google => Dialect::Google,
            Self::OpenAi | Self::Mistral | Self::OpenRouter | Self::OpenAiCompatible => {
                Dialect::OpenAi
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dialect {
    OpenAi,
    Anthropic,
    Google,
}

/// What a model is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Use {
    Chat,
    Embeddings,
    Transcription,
    /// Images, speech, moderation and the like: listed, but not offered for anything here.
    Other,
}

impl Use {
    /// A guess from a model's ID, for providers that don't say. Names guess wrong sometimes,
    /// so people can change it.
    pub fn guess(id: &str) -> Self {
        let id = id.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| id.contains(w));
        if looks_like_embeddings(&id) {
            Self::Embeddings
        } else if has(&[
            "whisper",
            "transcribe",
            "-stt",
            "stt-",
            "speech-to-text",
            "parakeet",
            "canary-",
        ]) {
            Self::Transcription
        } else if has(&[
            "tts",
            "dall-e",
            "gpt-image",
            "imagen",
            "moderation",
            "realtime",
            "rerank",
            "-image",
            "veo-",
            "sora",
            "babbage",
            "davinci-00",
        ]) {
            Self::Other
        } else {
            Self::Chat
        }
    }
}

/// A model a provider offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// What requests name it by.
    pub id: String,
    /// A friendlier name, when the provider gives one.
    pub name: Option<String>,
    /// Whether it looks like an embedding model. Google says so; for the others it's a guess
    /// from the name.
    pub embeddings: bool,
    /// What it's for, as far as the provider says or its name suggests.
    pub used_for: Use,
}

/// One configured provider.
#[derive(Clone)]
pub struct Provider {
    pub(crate) http: reqwest::Client,
    kind: Kind,
    base: Url,
    key: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provider")
            .field("kind", &self.kind)
            .field("base", &self.base.as_str())
            .field("key", &self.key.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

impl Provider {
    /// `base` overrides the vendor's address (a proxy, a regional endpoint); a custom endpoint
    /// must have one, such as `http://localhost:11434/v1`.
    pub fn new(
        http: reqwest::Client,
        kind: Kind,
        base: Option<&Url>,
        key: Option<Zeroizing<String>>,
    ) -> Result<Self, AiError> {
        let base = match (base, kind.default_base()) {
            (Some(b), _) => b.clone(),
            (None, Some(d)) => Url::parse(d).map_err(|e| AiError::Invalid(e.to_string()))?,
            (None, None) => {
                return Err(AiError::Invalid(
                    "an OpenAI-compatible endpoint needs its address, such as http://localhost:11434/v1"
                        .to_owned(),
                ));
            }
        };
        if !matches!(base.scheme(), "http" | "https") {
            return Err(AiError::Invalid(
                "the address has to start with http:// or https://".to_owned(),
            ));
        }
        let key = key.filter(|k| !k.trim().is_empty());
        if kind.needs_key() && key.is_none() {
            return Err(AiError::Invalid(format!(
                "{} needs an API key",
                kind.label()
            )));
        }
        Ok(Self {
            http,
            kind,
            base,
            key,
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn base(&self) -> &Url {
        &self.base
    }

    /// The same provider one `/v1` deeper, when its address doesn't end in one: most
    /// OpenAI-compatible servers answer there.
    pub fn v1_variant(&self) -> Option<Self> {
        let path = self.base.path().trim_end_matches('/');
        if path.ends_with("/v1") || path.ends_with("/v1beta") {
            return None;
        }
        let mut base = self.base.clone();
        base.set_path(&format!("{path}/v1"));
        Some(Self {
            http: self.http.clone(),
            kind: self.kind,
            base,
            key: self.key.clone(),
        })
    }

    /// `path` under the base address.
    pub(crate) fn url(&self, path: &str) -> Result<Url, AiError> {
        let mut base = self.base.clone();
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        base.join(path).map_err(|e| AiError::Invalid(e.to_string()))
    }

    /// A request with the provider's way of sending the key.
    pub(crate) fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let mut request = self.http.request(method, url);
        let key = self.key.as_ref().map(|k| k.trim().to_owned());
        match self.kind {
            Kind::Anthropic => {
                request = request.header("anthropic-version", "2023-06-01");
                if let Some(k) = key {
                    request = request.header("x-api-key", k);
                }
            }
            Kind::Google => {
                if let Some(k) = key {
                    request = request.header("x-goog-api-key", k);
                }
            }
            Kind::OpenRouter => {
                // OpenRouter lists apps by this name; nothing about the person is sent.
                request = request.header("X-Title", "Drusite");
                if let Some(k) = key {
                    request = request.bearer_auth(k);
                }
            }
            Kind::OpenAi | Kind::Mistral | Kind::OpenAiCompatible => {
                if let Some(k) = key {
                    request = request.bearer_auth(k);
                }
            }
        }
        request
    }

    /// Sends `request`; the answer's body on success, the provider's reason otherwise.
    pub(crate) async fn send(&self, request: RequestBuilder) -> Result<reqwest::Response, AiError> {
        let response = request.send().await.map_err(|e| AiError::network(&e))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        // The reason is at the start of it, if anywhere.
        let (body, _) = read(response, 64 << 10).await.unwrap_or_default();
        Err(AiError::from_status(status.as_u16(), &body))
    }

    pub(crate) async fn json(&self, request: RequestBuilder) -> Result<serde_json::Value, AiError> {
        let response = self.send(request.timeout(CALL_TIMEOUT)).await?;
        let text = body(response).await?;
        serde_json::from_str(&text).map_err(|_| {
            AiError::Malformed(format!(
                "expected JSON, got “{}”",
                text.chars().take(80).collect::<String>()
            ))
        })
    }

    /// The models it offers, sorted by ID.
    pub async fn models(&self) -> Result<Vec<Model>, AiError> {
        let mut models = match self.kind {
            Kind::Anthropic => {
                let mut url = self.url("models")?;
                url.query_pairs_mut().append_pair("limit", "1000");
                let v = self.json(self.request(Method::GET, url)).await?;
                list(&v["data"], "data")?
                    .iter()
                    .filter_map(|m| {
                        Some(Model {
                            id: m["id"].as_str()?.to_owned(),
                            name: m["display_name"].as_str().map(str::to_owned),
                            embeddings: false,
                            used_for: Use::Chat,
                        })
                    })
                    .collect()
            }
            Kind::Google => self.google_models().await?,
            Kind::OpenAi | Kind::Mistral | Kind::OpenRouter | Kind::OpenAiCompatible => {
                let v = self
                    .json(self.request(Method::GET, self.url("models")?))
                    .await?;
                list(&v["data"], "data")?
                    .iter()
                    .filter_map(|m| {
                        let id = m["id"].as_str()?.to_owned();
                        let used_for = Use::guess(&id);
                        Some(Model {
                            embeddings: used_for == Use::Embeddings,
                            name: m["name"].as_str().map(str::to_owned),
                            used_for,
                            id,
                        })
                    })
                    .collect()
            }
        };
        models.sort_by(|a: &Model, b| a.id.cmp(&b.id));
        models.dedup_by(|a, b| a.id == b.id);
        Ok(models)
    }

    async fn google_models(&self) -> Result<Vec<Model>, AiError> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        // A few pages at most; Google lists fewer than a hundred models.
        for _ in 0..5 {
            let mut url = self.url("models")?;
            url.query_pairs_mut().append_pair("pageSize", "1000");
            if let Some(p) = &page {
                url.query_pairs_mut().append_pair("pageToken", p);
            }
            let v = self.json(self.request(Method::GET, url)).await?;
            for m in list(&v["models"], "models")? {
                let Some(name) = m["name"].as_str() else {
                    continue;
                };
                let methods: Vec<&str> = m["supportedGenerationMethods"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
                    .unwrap_or_default();
                let embeddings = methods.iter().any(|x| x.contains("mbed"));
                if !embeddings && !methods.contains(&"generateContent") && !methods.is_empty() {
                    continue;
                }
                let id = name.strip_prefix("models/").unwrap_or(name).to_owned();
                let used_for = if embeddings {
                    Use::Embeddings
                } else {
                    match Use::guess(&id) {
                        // Gemini's own models take audio in generateContent; the name decides
                        // nothing else here.
                        Use::Embeddings | Use::Transcription => Use::Chat,
                        other => other,
                    }
                };
                out.push(Model {
                    id,
                    name: m["displayName"].as_str().map(str::to_owned),
                    embeddings,
                    used_for,
                });
            }
            match v["nextPageToken"].as_str() {
                Some(t) if !t.is_empty() => page = Some(t.to_owned()),
                _ => break,
            }
        }
        Ok(out)
    }
}

/// The most an answer that isn't streamed may hold, in bytes: more than the largest batch of
/// embeddings.
const MAX_BODY: usize = 64 << 20;

/// The start of an answer's body, up to `most` bytes, and whether that's all of it.
async fn read(mut response: reqwest::Response, most: usize) -> Result<(String, bool), AiError> {
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| AiError::network(&e))? {
        let room = most - out.len();
        out.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if chunk.len() > room {
            return Ok((String::from_utf8_lossy(&out).into_owned(), false));
        }
    }
    Ok((String::from_utf8_lossy(&out).into_owned(), true))
}

/// An answer's whole body.
pub(crate) async fn body(response: reqwest::Response) -> Result<String, AiError> {
    match read(response, MAX_BODY).await? {
        (text, true) => Ok(text),
        _ => Err(AiError::Malformed("the answer is far too long".to_owned())),
    }
}

fn list<'a>(v: &'a serde_json::Value, field: &str) -> Result<&'a Vec<serde_json::Value>, AiError> {
    v.as_array()
        .ok_or_else(|| AiError::Malformed(format!("no “{field}” list of models")))
}

pub(crate) fn looks_like_embeddings(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id.contains("embed") || id.contains("bge-") || id.contains("e5-") || id.contains("minilm")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendors_have_addresses_and_custom_endpoints_need_one() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::new();
        let p = Provider::new(
            http.clone(),
            Kind::Mistral,
            None,
            Some(Zeroizing::new("k".into())),
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            p.url("chat/completions").map(|u| u.to_string()),
            Ok("https://api.mistral.ai/v1/chat/completions".to_owned())
        );
        assert!(matches!(
            Provider::new(http.clone(), Kind::OpenAiCompatible, None, None),
            Err(AiError::Invalid(_))
        ));
        assert!(matches!(
            Provider::new(
                http.clone(),
                Kind::OpenAi,
                None,
                Some(Zeroizing::new(" ".into()))
            ),
            Err(AiError::Invalid(_))
        ));
        let local = Url::parse("http://localhost:11434/v1/").unwrap_or_else(|e| panic!("{e}"));
        let p = Provider::new(http, Kind::OpenAiCompatible, Some(&local), None)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            p.url("models").map(|u| u.to_string()),
            Ok("http://localhost:11434/v1/models".to_owned())
        );
        assert_eq!(
            serde_json::to_string(&Kind::OpenAiCompatible).ok(),
            Some("\"openai-compatible\"".to_owned())
        );
    }

    #[test]
    fn uses_are_guessed_from_names() {
        for (id, want) in [
            ("gpt-5", Use::Chat),
            ("claude-sonnet-5-5", Use::Chat),
            ("text-embedding-3-small", Use::Embeddings),
            ("qwen3-embedding-4b", Use::Embeddings),
            ("BAAI/bge-m3", Use::Embeddings),
            ("whisper-1", Use::Transcription),
            ("Systran/faster-whisper-large-v3", Use::Transcription),
            ("gpt-4o-transcribe", Use::Transcription),
            ("gpt-4o-mini-transcribe-diarize", Use::Transcription),
            ("tts-1-hd", Use::Other),
            ("dall-e-3", Use::Other),
            ("omni-moderation-latest", Use::Other),
            ("gemini/gemini-3.5-flash", Use::Chat),
            ("llama3.2:3b", Use::Chat),
        ] {
            assert_eq!(Use::guess(id), want, "{id}");
        }
    }
}
