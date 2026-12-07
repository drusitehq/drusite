// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meetings on a device: the meetings database made with the first meeting, a meeting's tabs,
//! its recording, and a meeting transcribed and summarised with models kept on this device,
//! against a fake self-hosted server (Whisper for the audio, a chat model for the summary).

#![cfg(feature = "ai")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::routing::post;
use base64::Engine as _;
use drusite_core::api::{AiKind, AiModel, AiUse, Command, Response};
use drusite_core::{Core, StoreKey};
use drusite_model::database::{DateTime, Value};
use drusite_model::{BlockKind, Day, MeetingPart};

use serde_json::{Value as Json, json};

async fn fake() -> String {
    async fn transcribe(body: axum::body::Bytes) -> axum::Json<Json> {
        let wav = body.windows(4).position(|w| w == b"RIFF").unwrap();
        let secs = (body.len() - wav - 44) as f64 / 32_000.0;
        let segments: Vec<Json> = (0..)
            .map(|i| f64::from(i) * 4.0)
            .take_while(|&t| t < secs - 0.5)
            .map(|t| json!({ "start": t, "end": t + 4.0, "text": format!(" At {t} seconds, Priya said the launch moves.") }))
            .collect();
        axum::Json(json!({ "text": "", "segments": segments }))
    }
    async fn chat() -> ([(&'static str, &'static str); 1], String) {
        let summary = json!({
            "title": "Launch planning",
            "summary": ["The launch moves to May."],
            "decisions": ["Move the launch"],
            "actions": ["Priya: tell the press"],
            "attendees": ["Priya"],
        });
        let event = json!({"choices": [{"delta": {"content": summary.to_string()}, "finish_reason": "stop"}]});
        (
            [("content-type", "text/event-stream")],
            format!("data: {event}\n\ndata: [DONE]\n\n"),
        )
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/v1/audio/transcriptions", post(transcribe))
        .route("/v1/chat/completions", post(chat));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

fn wav(secs: u32) -> Vec<u8> {
    let rate = 16_000u32;
    let samples: Vec<i16> = (0..rate * secs)
        .map(|i| ((f64::from(i) / 16_000.0 * 220.0 * std::f64::consts::TAU).sin() * 9000.0) as i16)
        .collect();
    let data = (samples.len() * 2) as u32;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    for s in samples {
        out.extend(s.to_le_bytes());
    }
    out
}

fn model(id: &str, used_for: AiUse) -> AiModel {
    AiModel {
        id: id.into(),
        name: None,
        embeddings: false,
        used_for,
        manual: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_meeting_is_transcribed_on_this_device() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let base = fake().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(Mutex::new(
        Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap(),
    ));
    let (page, provider) = {
        let mut c = core.lock().unwrap();
        let Response::MeetingStarted { page } = c
            .handle(Command::StartMeeting {
                title: "Meeting, 28 Nov 2026, 14:05".into(),
                at: DateTime {
                    day: "2026-11-28".parse::<Day>().unwrap(),
                    minutes: Some(14 * 60 + 5),
                },
            })
            .unwrap()
        else {
            panic!()
        };
        // Made with the first meeting, and remembered.
        let db = page.parent.unwrap();
        assert_eq!(c.handle(Command::Settings).ok().map(|r| matches!(r, Response::Settings { settings } if settings.meetings_parent == Some(db))), Some(true));
        let Response::AiProviderSaved { provider } = c
            .handle(Command::SaveAiProvider {
                id: None,
                kind: AiKind::OpenAiCompatible,
                name: "Local".into(),
                base_url: Some(base.clone()),
                api_key: None,
            })
            .unwrap()
        else {
            panic!()
        };
        c.handle(Command::SetAiModels {
            provider: provider.id.clone(),
            models: vec![
                model("whisper-small", AiUse::Transcription),
                model("llama3.2:3b", AiUse::Chat),
            ],
        })
        .unwrap();
        (page, provider)
    };

    // The recording goes to the top of the Transcript tab.
    let audio = wav(10);
    let kind = {
        let mut c = core.lock().unwrap();
        let Response::Attachment { kind } = c
            .handle(Command::AttachMeetingAudio {
                page: page.id,
                name: "meeting.wav".into(),
                mime: "audio/wav".into(),
                data: base64::engine::general_purpose::STANDARD.encode(&audio),
            })
            .unwrap()
        else {
            panic!()
        };
        kind
    };
    let BlockKind::Attachment { blob, .. } = kind else {
        panic!()
    };

    drusite_core::ai::transcribe_meeting(
        Arc::clone(&core),
        page.id,
        blob,
        "meeting.wav".into(),
        "audio/wav".into(),
        format!("device:{}/whisper-small", provider.id),
        None,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();
    let clock = drusite_core::database::Clock {
        now: DateTime {
            day: "2026-11-28".parse::<Day>().unwrap(),
            minutes: Some(15 * 60),
        },
        utc_offset: 0,
    };
    let cells = |c: &mut Core| {
        let Response::RowCells {
            row: Some(cells), ..
        } = c
            .handle(Command::RowCells {
                row: page.id,
                clock,
            })
            .unwrap()
        else {
            panic!()
        };
        cells
    };
    let cell = |cells: &drusite_core::database::RowView, id: &str| {
        cells
            .cells
            .iter()
            .find(|c| c.property == id)
            .and_then(|c| c.value.clone())
    };

    // Transcribed: no summary until it's asked for.
    {
        let mut c = core.lock().unwrap();
        assert!(
            c.meeting_transcript(page.id)
                .unwrap()
                .contains("Priya said the launch moves")
        );
        let row = cells(&mut c);
        assert_eq!(
            cell(&row, "status"),
            Some(Value::Status("transcribed".into()))
        );
        assert_eq!(cell(&row, "duration"), Some(Value::Number(10.0)));
        let Response::Opened { view } = c.handle(Command::OpenPage { page: page.id }).unwrap()
        else {
            panic!()
        };
        assert!(
            !view.blocks.iter().any(|b| b
                .spans
                .iter()
                .any(|s| s.text.contains("launch moves to May"))),
            "summarised without being asked"
        );
        c.handle(Command::ClosePage { page: page.id }).unwrap();
    }
    drusite_core::ai::summarize_meeting(
        Arc::clone(&core),
        page.id,
        format!("device:{}/llama3.2:3b", provider.id),
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .unwrap();

    let mut c = core.lock().unwrap();
    let Response::Opened { view } = c.handle(Command::OpenPage { page: page.id }).unwrap() else {
        panic!()
    };
    let shown: Vec<(String, String)> = view
        .blocks
        .iter()
        .map(|b| {
            let kind = match &b.kind {
                BlockKind::MeetingSection { part } => format!("tab:{}", part.name()),
                k => k.name().to_owned(),
            };
            (kind, b.spans.iter().map(|s| s.text.as_str()).collect())
        })
        .collect();
    let has = |k: &str, t: &str| shown.iter().any(|(kk, tt)| kk == k && tt == t);
    assert!(has("tab:summary", ""), "{shown:?}");
    assert!(has("paragraph", "The launch moves to May."), "{shown:?}");
    assert!(has("todo", "Priya: tell the press"), "{shown:?}");
    assert!(shown.iter().any(|(k, _)| k == "attachment"), "{shown:?}");
    assert!(
        has(
            "paragraph",
            "00:04 At 4 seconds, Priya said the launch moves."
        ),
        "{shown:?}"
    );
    assert!(shown.iter().filter(|(k, _)| k.starts_with("tab:")).count() == 3);
    let _ = MeetingPart::Notes;
    // The row: the suggested title, who was there, how long, and done.
    let Response::Pages { pages } = c.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let row = pages.iter().find(|p| p.id == page.id).unwrap();
    assert_eq!(row.title, "Launch planning");
    let row = cells(&mut c);
    match cell(&row, "attendees") {
        Some(Value::People(p)) => assert_eq!(p[0].name, "Priya"),
        other => panic!("{other:?}"),
    }
    assert_eq!(cell(&row, "duration"), Some(Value::Number(10.0)));
    assert_eq!(cell(&row, "status"), Some(Value::Status("done".into())));
}

/// A recording the app's recorder wrote is attached by its path, not sent over as base64: the
/// same attachment, read straight from the file.
#[test]
fn a_recording_is_attached_from_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut core =
        Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
    let Response::MeetingStarted { page } = core
        .handle(Command::StartMeeting {
            title: "Meeting, 28 Nov 2026, 14:05".into(),
            at: DateTime {
                day: "2026-11-28".parse::<Day>().unwrap(),
                minutes: Some(14 * 60 + 5),
            },
        })
        .unwrap()
    else {
        panic!()
    };
    let audio = wav(2);
    let file = dir.path().join("meeting-1.flac");
    std::fs::write(&file, &audio).unwrap();
    let Response::Attachment { kind } = core
        .handle(Command::AttachMeetingRecording {
            page: page.id,
            path: file.to_string_lossy().into_owned(),
            name: "meeting-2026-11-28-14-05.flac".into(),
            mime: "audio/flac".into(),
        })
        .unwrap()
    else {
        panic!()
    };
    let BlockKind::Attachment {
        blob, size, mime, ..
    } = kind
    else {
        panic!()
    };
    assert_eq!(size as usize, audio.len());
    assert_eq!(mime, "audio/flac");
    let Response::AttachmentData { data } = core.handle(Command::ReadAttachment { blob }).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .unwrap(),
        audio
    );

    // A file that isn't there is said plainly, and nothing is added.
    let missing = core.handle(Command::AttachMeetingRecording {
        page: page.id,
        path: dir.path().join("gone.flac").to_string_lossy().into_owned(),
        name: "gone.flac".into(),
        mime: "audio/flac".into(),
    });
    assert!(missing.unwrap_err().message.contains("couldn't be read"));
}

#[test]
fn a_calendar_events_note_is_made_once_with_its_details() {
    let dir = tempfile::tempdir().unwrap();
    let mut core =
        Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
    let day = Day::new(2026, 12, 2).unwrap();
    let event = drusite_core::api::CalendarEvent {
        id: "cal-1:g1".into(),
        title: "Roadmap review".into(),
        start: DateTime {
            day,
            minutes: Some(18 * 60),
        },
        end: Some(DateTime {
            day,
            minutes: Some(19 * 60),
        }),
        attendees: vec!["Ada Lovelace".into(), "grace@example.com".into()],
        people: vec![
            drusite_core::api::EventPerson {
                name: Some("Ada Lovelace".into()),
                email: Some("ada@example.com".into()),
            },
            drusite_core::api::EventPerson {
                name: None,
                email: Some("grace@example.com".into()),
            },
        ],
        meeting_url: Some("https://meet.example.com/xyz".into()),
        link: Some("https://calendar.example.com/event/1".into()),
    };
    let Response::MeetingStarted { page } = core
        .handle(Command::OpenEventNote {
            event: event.clone(),
        })
        .unwrap()
    else {
        panic!("no meeting");
    };
    assert_eq!(page.title, "Roadmap review");
    let db = page.parent.unwrap();
    let Response::RowCells { row, .. } = core
        .handle(Command::RowCells {
            row: page.id,
            clock: drusite_core::database::Clock::utc(),
        })
        .unwrap()
    else {
        panic!("no cells");
    };
    let row = row.unwrap();
    let text = |id: &str| {
        row.cells
            .iter()
            .find(|c| c.property == id)
            .map(|c| c.text.clone())
            .unwrap_or_default()
    };
    assert_eq!(text("event"), "https://calendar.example.com/event/1");
    assert_eq!(text("call"), "https://meet.example.com/xyz");
    assert_eq!(text("attendees"), "Ada Lovelace, grace@example.com");
    match row
        .cells
        .iter()
        .find(|c| c.property == "attendees")
        .and_then(|c| c.value.clone())
    {
        Some(Value::People(p)) => {
            assert_eq!(p[0].email.as_deref(), Some("ada@example.com"));
            assert_eq!(p[1].name, "grace@example.com");
        }
        other => panic!("{other:?}"),
    }
    assert!(
        text("date").contains("6:00 PM") || text("date").contains("18:00"),
        "{}",
        text("date")
    );
    // Its tabs, as any meeting's.
    let Response::Opened { view } = core.handle(Command::OpenPage { page: page.id }).unwrap()
    else {
        panic!("not opened");
    };
    assert!(view.blocks.iter().any(|b| matches!(
        b.kind,
        BlockKind::MeetingSection {
            part: MeetingPart::Notes
        }
    )));

    // The event again: the same page, not another.
    let Response::MeetingStarted { page: again } =
        core.handle(Command::OpenEventNote { event }).unwrap()
    else {
        panic!("no meeting");
    };
    assert_eq!(again.id, page.id);
    let Response::Database { schema } = core.handle(Command::Database { database: db }).unwrap()
    else {
        panic!("no database");
    };
    assert_eq!(schema.property("event").unwrap().name, "Event");
}
