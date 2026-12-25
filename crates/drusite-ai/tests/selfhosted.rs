// SPDX-License-Identifier: AGPL-3.0-or-later

//! The self-hosted path for real, not a fake: a Whisper server (Speaches, faster-whisper) and a
//! chat model (Ollama), both through the OpenAI-compatible connector. A spoken clip (made with a
//! text-to-speech tool when the job runs, never a real recording) is listed, checked,
//! transcribed and summarised as a meeting would be.
//!
//! Skipped unless these are set (CI's `self-hosted AI` job sets them):
//! `DRUSITE_TEST_WHISPER_URL` and `_MODEL`, `DRUSITE_TEST_CHAT_URL` and `_MODEL`, and
//! `DRUSITE_TEST_SPEECH` (a WAV saying "We agreed the launch moves to May. Priya will tell the
//! press by Friday.").

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use drusite_ai::meeting::{self, Recording};
use drusite_ai::{ChatEvent, ChatRequest, Kind, Message, Provider, check};
use futures_util::StreamExt;
use url::Url;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn provider(url: &str) -> Provider {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Provider::new(
        reqwest::Client::new(),
        Kind::OpenAiCompatible,
        Some(&Url::parse(url).unwrap()),
        None,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spoken_meeting_through_self_hosted_models() {
    let (Some(whisper_url), Some(whisper_model), Some(chat_url), Some(chat_model), Some(speech)) = (
        env("DRUSITE_TEST_WHISPER_URL"),
        env("DRUSITE_TEST_WHISPER_MODEL"),
        env("DRUSITE_TEST_CHAT_URL"),
        env("DRUSITE_TEST_CHAT_MODEL"),
        env("DRUSITE_TEST_SPEECH"),
    ) else {
        eprintln!("self-hosted models not set up; skipped");
        return;
    };
    let whisper = provider(&whisper_url);
    let chat = provider(&chat_url);

    // Listing: each server's own models, and what they're for.
    let listed = whisper.models().await.unwrap();
    assert!(listed.iter().any(|m| m.id == whisper_model), "{listed:?}");
    let listed = chat.models().await.unwrap();
    assert!(listed.iter().any(|m| m.id == chat_model), "{listed:?}");

    // Test connection, as Settings runs it.
    let steps = check(&chat, Some(&chat_model), None).await;
    assert!(steps.iter().all(|s| s.ok), "{steps:?}");

    // A chat streams.
    let mut stream = chat
        .chat(&ChatRequest {
            model: chat_model.clone(),
            system: None,
            messages: vec![Message::user("Reply with one word: hello")],
            max_tokens: 64,
            temperature: Some(0.0),
        })
        .await
        .unwrap();
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        if let ChatEvent::Text(t) = event.unwrap() {
            text.push_str(&t);
        }
    }
    assert!(!text.trim().is_empty());

    // The meeting: transcribed in parts, then summarised.
    let audio = std::fs::read(&speech).unwrap();
    let mut parts = Vec::new();
    let transcribed = meeting::transcribe(
        &whisper,
        &whisper_model,
        Recording {
            audio,
            extension: Some("wav".into()),
            mime: "audio/wav".into(),
            language: Some("en".into()),
        },
        &BTreeMap::new(),
        &mut |index, _, lines| parts.push((index, lines.len())),
    )
    .await
    .unwrap();
    assert!(!transcribed.silent);
    let said = meeting::as_text(&transcribed.lines).to_lowercase();
    assert!(said.contains("launch") && said.contains("friday"), "{said}");
    assert_eq!(parts.len(), 1);
    assert!(transcribed.lines[0].at.is_some());

    // A model this small now and then fills in the actions alone, or copies them from the prompt:
    // each answer has to be read, and one of three has to have a summary in it.
    let mut summaries = Vec::new();
    for _ in 0..3 {
        let summary = meeting::summarise(&chat, &chat_model, 256, &said, "", None)
            .await
            .unwrap();
        let written = !summary.paragraphs.is_empty();
        summaries.push(summary);
        if written {
            return;
        }
    }
    panic!("no summary in three answers: {summaries:?}");
}
