// SPDX-License-Identifier: AGPL-3.0-or-later

//! Transcription against fakes of each API: the multipart form an OpenAI-compatible server
//! gets (model, format, language, the previous part's words, the file), a server that refuses
//! timestamps and is asked again for plain text, Gemini's inline audio, and the providers that
//! take no audio.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use drusite_ai::{AiError, Kind, Provider, TranscribeRequest};
use serde_json::{Value, json};
use url::Url;
use zeroize::Zeroizing;

#[derive(Default)]
struct Seen(Mutex<Vec<(String, String, Vec<u8>)>>);

/// Answers like a Whisper server that, when `strict`, has no timestamps (as some do).
async fn handler(State((seen, strict)): State<(Arc<Seen>, bool)>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let ct = request
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = axum::body::to_bytes(request.into_body(), 64 << 20)
        .await
        .unwrap()
        .to_vec();
    seen.0
        .lock()
        .unwrap()
        .push((path.clone(), ct, body.clone()));
    let text = String::from_utf8_lossy(&body);
    if path.ends_with(":generateContent") {
        return axum::Json(json!({ "candidates": [{ "content": { "parts": [
            { "text": "[00:00] Speaker 1: Shall we start?\n[00:03] Speaker 2: Yes." }
        ]}}]}))
        .into_response();
    }
    if strict && text.contains("verbose_json") {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            axum::Json(
                json!({ "error": { "message": "response_format verbose_json is not supported" } }),
            ),
        )
            .into_response();
    }
    if text.contains("verbose_json") {
        return axum::Json(json!({
            "text": "Shall we start? Yes.",
            "language": "en",
            "segments": [
                { "start": 0.0, "end": 2.5, "text": " Shall we start?" },
                { "start": 3.0, "end": 3.6, "text": " Yes." },
            ],
        }))
        .into_response();
    }
    axum::Json(json!({ "text": "Shall we start? Yes." })).into_response()
}

async fn serve(strict: bool) -> (Url, Arc<Seen>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let seen = Arc::new(Seen::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/v1", listener.local_addr().unwrap())).unwrap();
    let app = Router::new()
        .fallback(handler)
        .with_state((Arc::clone(&seen), strict));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, seen)
}

fn provider(kind: Kind, base: &Url) -> Provider {
    Provider::new(
        reqwest::Client::new(),
        kind,
        Some(base),
        Some(Zeroizing::new("sk-test".to_owned())),
    )
    .unwrap()
}

fn part(model: &str) -> TranscribeRequest {
    TranscribeRequest {
        model: model.to_owned(),
        audio: b"RIFF....WAVEfmt fake audio".to_vec(),
        file_name: "part-2.wav".to_owned(),
        mime: "audio/wav".to_owned(),
        language: Some("en".to_owned()),
        prompt: Some("the end of the part before".to_owned()),
    }
}

#[tokio::test]
async fn whisper_servers_give_segments_and_get_the_whole_form() {
    let (base, seen) = serve(false).await;
    let t = provider(Kind::OpenAiCompatible, &base)
        .transcribe(&part("Systran/faster-whisper-small"))
        .await
        .unwrap();
    assert_eq!(t.segments.len(), 2);
    assert_eq!(t.segments[1].start, 3.0);
    assert_eq!(t.language.as_deref(), Some("en"));
    let (path, ct, body) = seen.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(path, "/v1/audio/transcriptions");
    assert!(ct.starts_with("multipart/form-data; boundary="));
    let body = String::from_utf8_lossy(&body);
    for want in [
        "name=\"model\"\r\n\r\nSystran/faster-whisper-small",
        "name=\"language\"\r\n\r\nen",
        "name=\"prompt\"\r\n\r\nthe end of the part before",
        "filename=\"part-2.wav\"\r\nContent-Type: audio/wav",
        "RIFF....WAVEfmt fake audio",
    ] {
        assert!(body.contains(want), "{want} not in {body}");
    }
}

#[tokio::test]
async fn a_server_without_timestamps_is_asked_for_plain_text() {
    let (base, seen) = serve(true).await;
    let t = provider(Kind::OpenAiCompatible, &base)
        .transcribe(&part("whisper-1"))
        .await
        .unwrap();
    assert_eq!(t.text, "Shall we start? Yes.");
    assert!(t.segments.is_empty());
    assert_eq!(seen.0.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn gemini_takes_the_audio_inline() {
    let (base, seen) = serve(false).await;
    let t = provider(Kind::Google, &base)
        .transcribe(&TranscribeRequest {
            mime: "audio/flac".into(),
            ..part("gemini-x")
        })
        .await
        .unwrap();
    assert_eq!(t.segments.len(), 2);
    assert_eq!(t.segments[1].speaker.as_deref(), Some("Speaker 2"));
    let (path, _, body) = seen.0.lock().unwrap().last().cloned().unwrap();
    assert_eq!(path, "/v1/models/gemini-x:generateContent");
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        v["contents"][0]["parts"][0]["inline_data"]["mime_type"],
        "audio/flac"
    );
}

#[tokio::test]
async fn providers_without_audio_say_so() {
    let (base, _) = serve(false).await;
    for kind in [Kind::Anthropic, Kind::OpenRouter] {
        let e = provider(kind, &base)
            .transcribe(&part("any"))
            .await
            .unwrap_err();
        assert!(
            matches!(&e, AiError::Unsupported(m) if m.contains("can't transcribe audio")),
            "{e}"
        );
    }
}
