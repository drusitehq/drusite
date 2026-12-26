// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meeting jobs beside each other: someone's own provider may take as long as it likes, and nobody
//! else's meeting waits for it; and each job is one node's at a time.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use common::Server;
use common::people::{Person, hash};
use drusite_crdt::meeting as layout;
use drusite_model::{PageId, WorkspaceId};
use drusite_server::meetings::{Limits, spawn_worker_with};
use serde_json::{Value, json};

/// What the fake providers were asked, in order: the prompt, or "audio".
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn times(&self, what: &str) -> usize {
        self.all().iter().filter(|a| a.contains(what)).count()
    }

    fn add(&self, what: &str) {
        self.0.lock().unwrap().push(what.to_owned());
    }
}

async fn chat(State(asked): State<Asked>, Json(body): Json<Value>) -> impl IntoResponse {
    let text = body["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_owned();
    asked.add(&text);
    let summary = json!({ "summary": ["They talked it through."] }).to_string();
    let events = [
        json!({"choices": [{"delta": {"content": summary}}]}),
        json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
    ];
    let mut out: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    out.push_str("data: [DONE]\n\n");
    ([("content-type", "text/event-stream")], out)
}

/// Notes when whoever asked has hung up.
struct HungUp(Asked);

impl Drop for HungUp {
    fn drop(&mut self) {
        self.0.add("hung up");
    }
}

/// Takes the request, and never answers.
async fn stall(State(asked): State<Asked>, body: axum::body::Bytes) -> String {
    asked.add(&format!("stalled {}", String::from_utf8_lossy(&body)));
    let _waiting = HungUp(asked);
    std::future::pending().await
}

async fn transcribe(State(asked): State<Asked>) -> Json<Value> {
    asked.add("audio");
    Json(json!({ "text": "Hello.", "segments": [] }))
}

struct World {
    server: Server,
    asked: Asked,
    base: String,
    ws: WorkspaceId,
    owner: Person,
}

/// A server with a provider of its own.
fn settings(v1: &str) -> [(&str, &str); 5] {
    [
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AI__ACCOUNTS__REACH", "any"),
        ("DRUSITE__AI__PROVIDERS__LAB__KIND", "openai-compatible"),
        ("DRUSITE__AI__PROVIDERS__LAB__BASE_URL", v1),
        ("DRUSITE__AI__PROVIDERS__LAB__MODELS", r#"["writer"]"#),
    ]
}

async fn world() -> Option<World> {
    let asked = Asked::default();
    let app = Router::new()
        .route("/v1/chat/completions", post(chat))
        .route("/v1/audio/transcriptions", post(transcribe))
        .route("/stall/v1/chat/completions", post(stall))
        .route("/stall/v1/audio/transcriptions", post(stall))
        .with_state(asked.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let server = common::serve(&settings(&format!("{base}/v1"))).await?;
    let owner = Person::new(&server, "owner@example.com").await;
    let ws = owner.workspace().await;
    Some(World {
        server,
        asked,
        base,
        ws,
        owner,
    })
}

impl World {
    async fn person(&self, name: &str) -> Person {
        let p = Person::new(&self.server, &format!("{name}@example.com")).await;
        p.join(&self.server, self.ws, "editor").await;
        p
    }

    /// A provider of their own, answering or not; how its models are named.
    async fn provider(&self, person: &Person, stalls: bool) -> String {
        let at = if stalls { "/stall/v1" } else { "/v1" };
        let body = json!({ "kind": "openai-compatible", "baseUrl": format!("{}{at}", self.base) });
        let (status, saved) = person.json("POST", "api/v1/ai/providers", body).await;
        assert_eq!(status, 201, "{saved}");
        let id = saved["provider"]["id"].as_str().unwrap().to_owned();
        let models = json!([
            { "id": "writer", "usedFor": "chat", "manual": true },
            { "id": "whisper", "usedFor": "transcription", "manual": true },
        ]);
        let path = format!("api/v1/ai/providers/{id}/models");
        let (status, body) = person.json("PUT", &path, models).await;
        assert_eq!(status, 204, "{body}");
        format!("account:{id}")
    }

    /// Asks for a summary of a meeting where `said` was said; its page.
    async fn summarize(&self, person: &Person, model: &str, said: &str) -> PageId {
        let page = person.page(self.ws, "Meeting", &[]).await;
        let said = layout::Content {
            transcript: vec![layout::Line {
                at: None,
                speaker: None,
                text: said.to_owned(),
            }],
            ..layout::Content::default()
        };
        person
            .edit(self.ws, page, |p| layout::fill(p, &said).unwrap())
            .await;
        let path = format!("api/v1/workspaces/{}/meetings/{page}/summarize", self.ws);
        let body = json!({ "summaries": format!("{model}/writer") });
        let (status, body) = person.json("POST", &path, body).await;
        assert_eq!(status, 202, "{body}");
        page
    }

    /// Asks for a recording to be transcribed; its page.
    async fn transcribe(&self, person: &Person, model: &str) -> PageId {
        let audio = spoken(3);
        let blob = hash(&audio);
        let page = person.page(self.ws, "Meeting", &[&blob]).await;
        assert!(person.put(self.ws, &audio).await < 300);
        let path = format!("api/v1/workspaces/{}/meetings/{page}/transcribe", self.ws);
        let body = json!({
            "blob": blob, "name": "a.wav", "mime": "audio/wav",
            "transcription": format!("{model}/whisper"),
        });
        let (status, body) = person.json("POST", &path, body).await;
        assert_eq!(status, 202, "{body}");
        page
    }

    async fn state_of(&self, page: PageId) -> String {
        sqlx::query_scalar("SELECT state FROM meeting_jobs WHERE page_id = $1")
            .bind(page.as_uuid())
            .fetch_one(self.server.db.admin.pool())
            .await
            .unwrap()
    }

    async fn until(&self, page: PageId, state: &str) {
        for _ in 0..200 {
            if self.state_of(page).await == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it's {}, not {state}", self.state_of(page).await);
    }

    async fn asked_for(&self, what: &str, times: usize) {
        for _ in 0..200 {
            if self.asked.times(what) == times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "{what} wasn't asked for {times} times: {:?}",
            self.asked.all()
        );
    }
}

/// A WAV: a tone for `secs`.
fn spoken(secs: u32) -> Vec<u8> {
    let rate = 16_000u32;
    let data: Vec<u8> = (0..rate * secs)
        .flat_map(|i| {
            let v = (f64::from(i) / f64::from(rate) * 300.0 * std::f64::consts::TAU).sin();
            #[allow(clippy::cast_possible_truncation)]
            ((v * 8000.0) as i16).to_le_bytes()
        })
        .collect();
    let len = u32::try_from(data.len()).unwrap();
    let mut out = b"RIFF".to_vec();
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    out.extend(data);
    out
}

/// Two people's own providers never answer. Others' meetings go on: on the server's provider, and on
/// providers of their own. Someone has one job running at a time, so their other ones wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_provider_that_never_answers_holds_up_only_its_owner() {
    let Some(w) = world().await else { return };
    let limits = Limits {
        server: 1,
        own_recordings: 2,
        own_summaries: 3,
        ..Limits::default()
    };
    let worker = spawn_worker_with(w.server.state.clone(), limits);
    let mut stuck = Vec::new();
    for name in ["mallory", "trudy"] {
        let p = w.person(name).await;
        let own = w.provider(&p, true).await;
        let first = w.summarize(&p, &own, &format!("{name} one")).await;
        w.asked_for(&format!("{name} one"), 1).await;
        let second = w.summarize(&p, &own, &format!("{name} two")).await;
        // Not even one the server's provider would do.
        let third = w
            .summarize(&p, "server:lab", &format!("{name} three"))
            .await;
        stuck.push((first, [second, third]));
    }
    let bob = w.person("bob").await;
    let own = w.provider(&bob, false).await;
    let on_servers = w.summarize(&w.owner, "server:lab", "the owner's").await;
    let on_own = w.summarize(&bob, &own, "bob's").await;
    w.until(on_servers, "done").await;
    w.until(on_own, "done").await;
    let recording = w.transcribe(&bob, &own).await;
    w.until(recording, "done").await;
    for (first, others) in stuck {
        assert_eq!(w.state_of(first).await, "running");
        for page in others {
            assert_eq!(w.state_of(page).await, "queued");
        }
    }
    assert_eq!(w.asked.times("stalled"), 2);
    worker.stop().await;
}

/// Recordings are in memory while they're transcribed, so only a few of people's own providers are at
/// it at once. One that takes long makes room for those waiting, and has another turn after.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_transcription_makes_room_for_others() {
    let Some(w) = world().await else { return };
    let limits = Limits {
        own_recordings: 1,
        turn: Duration::from_secs(1),
        ..Limits::default()
    };
    let mallory = w.person("mallory").await;
    let bob = w.person("bob").await;
    let theirs = w.provider(&mallory, true).await;
    let own = w.provider(&bob, false).await;
    let worker = spawn_worker_with(w.server.state.clone(), limits);
    let stalled = w.transcribe(&mallory, &theirs).await;
    w.asked_for("stalled", 1).await;
    // With nobody waiting, it goes on past its turn.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(w.asked.times("stalled"), 1);
    let page = w.transcribe(&bob, &own).await;
    w.until(page, "done").await;
    w.until(stalled, "running").await;
    w.asked_for("stalled", 2).await;
    let turns: i32 = sqlx::query_scalar("SELECT turns FROM meeting_jobs WHERE page_id = $1")
        .bind(stalled.as_uuid())
        .fetch_one(w.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(turns, 1);
    worker.stop().await;
}

/// Whoever had the fewest jobs done lately goes first, then whoever asked first.
#[tokio::test(flavor = "multi_thread")]
async fn those_who_had_the_least_lately_go_first() {
    let Some(w) = world().await else { return };
    let busy = w.person("busy").await;
    let quiet = w.person("quiet").await;
    let other = w.person("other").await;
    let mut pages = vec![w.summarize(&busy, "server:lab", "busy before").await];
    let limits = Limits {
        server: 1,
        ..Limits::default()
    };
    let worker = spawn_worker_with(w.server.state.clone(), limits);
    w.until(pages[0], "done").await;
    worker.stop().await;
    for (person, notes) in [
        (&busy, "busy again"),
        (&quiet, "quiet first"),
        (&quiet, "quiet second"),
        (&other, "other"),
    ] {
        pages.push(w.summarize(person, "server:lab", notes).await);
    }
    let worker = spawn_worker_with(w.server.state.clone(), limits);
    for page in pages {
        w.until(page, "done").await;
    }
    worker.stop().await;
    let order: Vec<&str> = [
        "busy before",
        "quiet first",
        "other",
        "busy again",
        "quiet second",
    ]
    .into();
    let asked = w.asked.all();
    assert_eq!(asked.len(), order.len());
    for (asked, expected) in asked.iter().zip(order) {
        assert!(asked.contains(expected), "{expected}, not {asked}");
    }
}

/// Two servers share the jobs: each is run once, and nobody has two running at a time. One that
/// takes longer than its lock is held on to; one another node has taken is let go.
#[tokio::test(flavor = "multi_thread")]
async fn two_servers_never_run_one_job_twice() {
    let Some(w) = world().await else { return };
    let v1 = format!("{}/v1", w.base);
    let (_, second) = w.server.second_node_with(&settings(&v1)).await;
    let limits = Limits {
        lock: Duration::from_secs(2),
        ..Limits::default()
    };
    let slow = w.person("slow").await;
    let own = w.provider(&slow, true).await;
    let long = w.summarize(&slow, &own, "the long one").await;
    let mut pages = Vec::new();
    for i in 0..4 {
        let p = w.person(&format!("p{i}")).await;
        for j in 0..2 {
            pages.push(
                w.summarize(&p, "server:lab", &format!("job {i}-{j}."))
                    .await,
            );
        }
    }
    let workers = [
        spawn_worker_with(w.server.state.clone(), limits),
        spawn_worker_with(second, limits),
    ];
    for page in pages {
        w.until(page, "done").await;
    }
    for i in 0..4 {
        for j in 0..2 {
            assert_eq!(w.asked.times(&format!("job {i}-{j}.")), 1);
        }
    }
    // Several locks later it's still with the one that took it.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(w.state_of(long).await, "running");
    assert_eq!(w.asked.times("the long one"), 1);

    // As if the node had been cut off, and another had taken it.
    let other = uuid::Uuid::now_v7();
    sqlx::query(
        "UPDATE meeting_jobs SET runner = $2, locked_until = now() + interval '1 hour'
         WHERE page_id = $1",
    )
    .bind(long.as_uuid())
    .bind(other)
    .execute(w.server.db.admin.pool())
    .await
    .unwrap();
    w.asked_for("hung up", 1).await;
    for worker in workers {
        worker.stop().await;
    }
    let (state, runner): (String, uuid::Uuid) =
        sqlx::query_as("SELECT state, runner FROM meeting_jobs WHERE page_id = $1")
            .bind(long.as_uuid())
            .fetch_one(w.server.db.admin.pool())
            .await
            .unwrap();
    assert_eq!((state.as_str(), runner), ("running", other));
}

/// A server that stops lets its jobs go, so another goes on with them at once; one that crashes
/// holds them until their locks run out.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_stops_lets_its_jobs_go() {
    let Some(w) = world().await else { return };
    let own = w.provider(&w.owner, true).await;
    let page = w.summarize(&w.owner, &own, "left behind").await;
    let limits = Limits {
        lock: Duration::from_secs(4),
        ..Limits::default()
    };
    let worker = spawn_worker_with(w.server.state.clone(), limits);
    w.asked_for("left behind", 1).await;
    worker.stop().await;
    assert_eq!(w.state_of(page).await, "queued");

    let worker = spawn_worker_with(w.server.state.clone(), limits);
    w.asked_for("left behind", 2).await;
    worker.abort();
    let next = spawn_worker_with(w.server.state.clone(), limits);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(w.asked.times("left behind"), 2, "still locked");
    w.asked_for("left behind", 3).await;
    next.stop().await;
}
