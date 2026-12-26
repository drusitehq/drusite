// SPDX-License-Identifier: AGPL-3.0-or-later

//! Speech to text: one piece of audio in, its words out, with timestamps (and speakers) where
//! the model gives them.
//!
//! - OpenAI, Mistral and OpenAI-compatible servers (Speaches/faster-whisper, vLLM, LocalAI, a
//!   gateway in front of them): `POST /audio/transcriptions`, a multipart form. Whisper models
//!   give segments with timestamps (`verbose_json`); `gpt-4o-transcribe` and its kin only plain
//!   text (`json`), and a diarizing model gives speakers (`diarized_json`). A server that refuses
//!   one format is asked again for plain text.
//! - Google Gemini: `generateContent` with the audio inline and an instruction to transcribe,
//!   one line per turn as `[mm:ss] Speaker N: …`.
//! - Anthropic and OpenRouter take no audio here.
//!
//! Long recordings are cut into parts first (`drusite-audio`); this takes one part at a time.

use std::time::Duration;

use base64::Engine as _;
use reqwest::Method;
use serde_json::{Value, json};

use crate::error::AiError;
use crate::provider::{Kind, Provider};

/// The longest one part may take to transcribe.
const TRANSCRIBE_TIMEOUT: Duration = Duration::from_secs(600);

/// The biggest part each kind takes, in bytes: OpenAI's limit is 25 MB; Gemini's inline audio
/// counts against a 20 MB request, after base64.
pub const fn max_part_bytes(kind: Kind) -> usize {
    match kind {
        Kind::Google => 14 * 1024 * 1024,
        _ => 24 * 1024 * 1024,
    }
}

/// Whether a kind of provider can transcribe.
pub const fn transcribes(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::OpenAi | Kind::Mistral | Kind::OpenAiCompatible | Kind::Google
    )
}

/// One piece of audio to transcribe.
#[derive(Clone)]
pub struct TranscribeRequest {
    pub model: String,
    pub audio: Vec<u8>,
    /// With its extension (`part-3.wav`): servers tell the format by it.
    pub file_name: String,
    pub mime: String,
    /// ISO-639-1 (`en`), or none to let the model tell.
    pub language: Option<String>,
    /// Earlier words, so names and spellings carry over from the part before.
    pub prompt: Option<String>,
}

impl std::fmt::Debug for TranscribeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TranscribeRequest")
            .field("model", &self.model)
            .field("bytes", &self.audio.len())
            .field("file_name", &self.file_name)
            .finish_non_exhaustive()
    }
}

/// A stretch of speech, in seconds from the start of the audio sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub speaker: Option<String>,
}

/// What was said.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transcript {
    pub text: String,
    /// Empty when the model gives only text.
    pub segments: Vec<Segment>,
    pub language: Option<String>,
}

/// The response formats to ask for, best first.
fn formats(model: &str) -> &'static [&'static str] {
    let m = model.to_ascii_lowercase();
    if m.contains("diarize") {
        &["diarized_json", "json"]
    } else if m.contains("gpt-4o") || m.contains("voxtral") {
        &["json"]
    } else {
        &["verbose_json", "json"]
    }
}

/// A multipart form, built by hand: a few text fields and one file.
fn multipart(fields: &[(&str, &str)], file: (&str, &str, &[u8])) -> (String, Vec<u8>) {
    let boundary = format!(
        "drusite-{:016x}",
        u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
                % u128::from(u64::MAX)
        )
        .unwrap_or(0)
    );
    let mut body = Vec::with_capacity(file.2.len() + 1024);
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let (file_name, mime, bytes) = file;
    let safe: String = file_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{safe}\"\r\nContent-Type: {mime}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn seconds(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// Reads any of the OpenAI-style answers: plain, verbose (segments) or diarized (speakers).
fn openai_transcript(v: &Value) -> Transcript {
    let segments: Vec<Segment> = v["segments"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|s| {
                    let text = s["text"].as_str()?.trim().to_owned();
                    (!text.is_empty()).then(|| Segment {
                        start: seconds(&s["start"]),
                        end: seconds(&s["end"]),
                        speaker: s["speaker"].as_str().map(str::to_owned),
                        text,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let text = v["text"].as_str().map(str::trim).unwrap_or("").to_owned();
    Transcript {
        text: if text.is_empty() {
            join(&segments)
        } else {
            text
        },
        segments,
        language: v["language"].as_str().map(str::to_owned),
    }
}

fn join(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads Gemini's `[mm:ss] Speaker N: words` lines.
fn gemini_transcript(text: &str) -> Transcript {
    let mut segments: Vec<Segment> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(rest) = line.strip_prefix('[') else {
            if let Some(last) = segments.last_mut() {
                last.text.push(' ');
                last.text.push_str(line);
            } else {
                segments.push(Segment {
                    start: 0.0,
                    end: 0.0,
                    text: line.to_owned(),
                    speaker: None,
                });
            }
            continue;
        };
        let Some((stamp, words)) = rest.split_once(']') else {
            continue;
        };
        let mut secs = 0.0;
        for part in stamp.split(':') {
            secs = secs * 60.0 + part.trim().parse::<f64>().unwrap_or(0.0);
        }
        let words = words.trim();
        let (speaker, words) = match words.split_once(':') {
            Some((who, said)) if who.len() <= 40 && !who.contains('.') => {
                (Some(who.trim().to_owned()), said.trim())
            }
            _ => (None, words),
        };
        if let Some(last) = segments.last_mut()
            && last.end <= 0.0
        {
            last.end = secs;
        }
        segments.push(Segment {
            start: secs,
            end: 0.0,
            text: words.to_owned(),
            speaker,
        });
    }
    if let Some(last) = segments.last_mut()
        && last.end <= 0.0
    {
        last.end = last.start;
    }
    Transcript {
        text: join(&segments),
        segments,
        language: None,
    }
}

const GEMINI_INSTRUCTION: &str = "Transcribe this audio exactly, in the language spoken. One \
     line per turn, as `[mm:ss] Speaker N: words`, where mm:ss is when the turn starts and N \
     tells the voices apart. Only the transcript: no summary, no notes, nothing made up. If no one \
     speaks, answer with nothing.";

impl Provider {
    /// Transcribes one piece of audio.
    pub async fn transcribe(&self, request: &TranscribeRequest) -> Result<Transcript, AiError> {
        if request.model.trim().is_empty() {
            return Err(AiError::Invalid("pick a transcription model".to_owned()));
        }
        if request.audio.len() > max_part_bytes(self.kind()) {
            return Err(AiError::Invalid(format!(
                "this part is {} MB; {} takes up to {} MB at a time",
                request.audio.len() / (1024 * 1024),
                self.kind().label(),
                max_part_bytes(self.kind()) / (1024 * 1024),
            )));
        }
        match self.kind() {
            Kind::Anthropic | Kind::OpenRouter => Err(AiError::Unsupported(format!(
                "{} can't transcribe audio. Choose a transcription model from another provider.",
                self.kind().label()
            ))),
            Kind::Google => self.transcribe_google(request).await,
            Kind::OpenAi | Kind::Mistral | Kind::OpenAiCompatible => {
                self.transcribe_openai(request).await
            }
        }
    }

    async fn transcribe_openai(&self, r: &TranscribeRequest) -> Result<Transcript, AiError> {
        let url = self.url("audio/transcriptions")?;
        let mut last = None;
        for format in formats(&r.model) {
            let mut fields: Vec<(&str, &str)> =
                vec![("model", r.model.as_str()), ("response_format", format)];
            if let Some(l) = r.language.as_deref() {
                fields.push(("language", l));
            }
            if let Some(p) = r.prompt.as_deref()
                && !format.starts_with("diarized")
            {
                fields.push(("prompt", p));
            }
            if *format == "verbose_json" {
                fields.push(("timestamp_granularities[]", "segment"));
            }
            if *format == "diarized_json" {
                fields.push(("chunking_strategy", "auto"));
            }
            let (content_type, body) =
                multipart(&fields, (&r.file_name, &r.mime, r.audio.as_slice()));
            let request = self
                .request(Method::POST, url.clone())
                .header("Content-Type", content_type)
                .body(body)
                .timeout(TRANSCRIBE_TIMEOUT);
            let sent = self.send(request).await;
            match sent {
                Ok(response) => {
                    let text = crate::provider::body(response).await?;
                    return match serde_json::from_str::<Value>(&text) {
                        Ok(v) => Ok(openai_transcript(&v)),
                        // Some servers answer `json` with the bare text.
                        Err(_) => Ok(Transcript {
                            text: text.trim().to_owned(),
                            ..Transcript::default()
                        }),
                    };
                }
                // A server that doesn't do this format: try the next one.
                Err(AiError::Refused {
                    status: 400 | 422,
                    message,
                }) if message.to_ascii_lowercase().contains("format")
                    || message.to_ascii_lowercase().contains("granularit") =>
                {
                    last = Some(AiError::Refused {
                        status: 400,
                        message,
                    });
                }
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap_or_else(|| AiError::Malformed("no format worked".to_owned())))
    }

    async fn transcribe_google(&self, r: &TranscribeRequest) -> Result<Transcript, AiError> {
        let model = r.model.strip_prefix("models/").unwrap_or(&r.model);
        let url = self.url(&format!("models/{model}:generateContent"))?;
        let mut instruction = GEMINI_INSTRUCTION.to_owned();
        if let Some(l) = r.language.as_deref() {
            instruction.push_str(&format!(" The language is {l}."));
        }
        if let Some(p) = r.prompt.as_deref() {
            instruction.push_str(&format!(" The recording continues from: “{p}”"));
        }
        let body = json!({
            "contents": [{ "role": "user", "parts": [
                { "inline_data": { "mime_type": r.mime, "data": base64::engine::general_purpose::STANDARD.encode(&r.audio) } },
                { "text": instruction },
            ]}],
            "generationConfig": { "temperature": 0 },
        });
        let request = self
            .request(Method::POST, url)
            .json(&body)
            .timeout(TRANSCRIBE_TIMEOUT);
        let response = self.send(request).await?;
        let v: Value = serde_json::from_str(&crate::provider::body(response).await?)
            .map_err(|_| AiError::Malformed("the transcript isn't JSON".to_owned()))?;
        let text: String = v["candidates"][0]["content"]["parts"]
            .as_array()
            .map(|parts| parts.iter().filter_map(|p| p["text"].as_str()).collect())
            .unwrap_or_default();
        Ok(gemini_transcript(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_answers_of_each_shape() {
        let plain = openai_transcript(&json!({ "text": " Hello there. " }));
        assert_eq!(plain.text, "Hello there.");
        assert!(plain.segments.is_empty());
        let verbose = openai_transcript(&json!({
            "text": "Hi. Bye.",
            "language": "english",
            "segments": [
                { "start": 0.0, "end": 1.5, "text": " Hi." },
                { "start": 1.5, "end": 2.0, "text": " " },
                { "start": 2.0, "end": 3.0, "text": " Bye." },
            ],
        }));
        assert_eq!(verbose.segments.len(), 2);
        assert_eq!(verbose.segments[1].start, 2.0);
        let diarized = openai_transcript(&json!({
            "segments": [
                { "start": 0.0, "end": 1.0, "text": "Ready?", "speaker": "A" },
                { "start": 1.0, "end": 2.0, "text": "Yes.", "speaker": "B" },
            ],
        }));
        assert_eq!(diarized.text, "Ready? Yes.");
        assert_eq!(diarized.segments[1].speaker.as_deref(), Some("B"));
    }

    #[test]
    fn gemini_lines_become_segments() {
        let t = gemini_transcript(
            "[00:00] Speaker 1: Shall we start?\n[00:04] Speaker 2: Yes, the budget first.\nand then hiring.\n[01:02:03] Speaker 1: Done.",
        );
        assert_eq!(t.segments.len(), 3);
        assert_eq!(t.segments[0].end, 4.0);
        assert_eq!(
            t.segments[1].text,
            "Yes, the budget first. and then hiring."
        );
        assert_eq!(t.segments[2].start, 3723.0);
        assert_eq!(t.segments[2].speaker.as_deref(), Some("Speaker 1"));
    }

    #[test]
    fn forms_carry_fields_and_the_file() {
        let (ct, body) = multipart(
            &[("model", "whisper-1")],
            ("part 1.wav", "audio/wav", b"RIFF"),
        );
        let boundary = ct.split("boundary=").nth(1).unwrap_or_default();
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-1\r\n"));
        assert!(text.contains("filename=\"part1.wav\""));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
        assert_eq!(formats("gpt-4o-transcribe"), ["json"]);
        assert_eq!(formats("whisper-large-v3"), ["verbose_json", "json"]);
    }
}
