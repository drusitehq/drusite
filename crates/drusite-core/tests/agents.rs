// SPDX-License-Identifier: AGPL-3.0-or-later

//! The local MCP endpoint: an agent on this computer with a token from the app reads and
//! writes a page; the change shows in the app and can be undone; nothing else gets in.

#![cfg(feature = "mcp")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use drusite_core::api::{
    AgentAccess, AgentActivityQuery, AgentCall, AgentCursor, AgentSource, Command, Edit, Response,
};
use drusite_core::{Core, StoreKey};
use drusite_model::PageId;
use serde_json::{Value, json};

struct Fixture {
    core: Arc<Mutex<Core>>,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        Self {
            core: Arc::new(Mutex::new(core)),
            _dir: dir,
        }
    }

    /// A page of what agents changed here: its calls, where the next starts, and the agents.
    fn activity(
        &self,
        query: AgentActivityQuery,
    ) -> (Vec<AgentCall>, Option<AgentCursor>, Vec<String>) {
        let Response::AgentActivity {
            calls,
            next,
            agents,
            ..
        } = self.handle(Command::AgentActivity { query })
        else {
            panic!("not a page of agent calls")
        };
        (calls, next, agents)
    }

    fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    fn page(&self, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = self.handle(Command::CreatePage {
            parent: None,
            title: title.into(),
            placed: false,
        }) else {
            panic!()
        };
        let Response::Opened { view } = self.handle(Command::OpenPage { page: page.id }) else {
            panic!()
        };
        self.handle(Command::Edit {
            page: page.id,
            edits: vec![Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: text.into(),
            }],
        });
        self.handle(Command::ClosePage { page: page.id });
        page.id
    }

    fn texts(&self, page: PageId) -> Vec<String> {
        let Response::Opened { view } = self.handle(Command::OpenPage { page }) else {
            panic!()
        };
        self.handle(Command::ClosePage { page });
        view.blocks.iter().map(drusite_model::Block::text).collect()
    }

    fn token(&self, name: &str, write: bool) -> String {
        let Response::AgentToken { token, .. } = self.handle(Command::CreateAgentToken {
            name: name.into(),
            access: AgentAccess {
                write,
                journal: false,
            },
        }) else {
            panic!()
        };
        token
    }
}

/// One JSON-RPC call; returns the status and the body.
async fn post(url: &str, token: Option<&str>, origin: Option<&str>, body: Value) -> (u16, Value) {
    let url = url.to_owned();
    let token = token.map(str::to_owned);
    let origin = origin.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        let mut request = agent
            .post(&url)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18");
        if let Some(t) = &token {
            request = request.header("authorization", &format!("Bearer {t}"));
        }
        if let Some(o) = &origin {
            request = request.header("origin", o);
        }
        let mut response = request.send_json(&body).unwrap();
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        (status, body)
    })
    .await
    .unwrap()
}

async fn tool(url: &str, token: &str, name: &str, arguments: Value) -> (String, bool) {
    let (status, body) = post(
        url,
        Some(token),
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": arguments } }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    (
        result["content"][0]["text"].as_str().unwrap().to_owned(),
        result["isError"].as_bool().unwrap_or(false),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_here_reads_writes_and_is_undone() {
    let f = Fixture::new();
    let page = f.page("Inbox", "first");
    let writer = f.token("Claude Code", true);
    let reader = f.token("Reader", false);
    let server = drusite_core::agents::local::serve(Arc::clone(&f.core), 0, "test")
        .await
        .unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", server.port);

    let init = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": { "name": "t", "version": "1" } } });
    // No token, a wrong one, or a web page: nothing.
    assert_eq!(post(&url, None, None, init.clone()).await.0, 401);
    assert_eq!(
        post(&url, Some("drusite_local_nope"), None, init.clone())
            .await
            .0,
        401
    );
    let (status, _) = post(
        &url,
        Some(&writer),
        Some("https://evil.example"),
        init.clone(),
    )
    .await;
    assert_eq!(status, 403);

    let (status, body) = post(&url, Some(&writer), None, init).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["serverInfo"]["name"], "drusite");

    let (md, err) = tool(
        &url,
        &reader,
        "read_page",
        json!({ "page": page.to_string() }),
    )
    .await;
    assert!(!err && md.contains("drusite-title: Inbox"), "{md}");
    let (said, err) = tool(
        &url,
        &reader,
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "nope" }),
    )
    .await;
    assert!(err && said.contains("may only read"), "{said}");

    let (said, err) = tool(
        &url,
        &writer,
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "second" }),
    )
    .await;
    assert!(!err, "{said}");
    assert_eq!(f.texts(page), ["first", "second"]);

    let Response::Agents { tokens, .. } = f.handle(Command::Agents) else {
        panic!()
    };
    assert_eq!(tokens.len(), 2);
    assert!(tokens.iter().all(|t| t.last_used_at.is_some()));
    let activity = f.activity(AgentActivityQuery::default()).0;
    assert_eq!(activity.len(), 1);
    assert_eq!(activity[0].agent, "Claude Code");
    assert_eq!(activity[0].summary, "Added a block to “Inbox”");
    assert_eq!(activity[0].pages, [page]);

    f.handle(Command::UndoAgentCall {
        id: activity[0].id.clone(),
        source: AgentSource::Device,
    });
    assert_eq!(f.texts(page), ["first"]);
    let activity = f.activity(AgentActivityQuery::default()).0;
    assert!(activity[0].undone_at.is_some());

    // What agents changed, a page at a time (DRU-23): newest first, each call once, searched
    // and filtered.
    for word in ["third", "fourth", "fifth"] {
        let (said, err) = tool(
            &url,
            &writer,
            "append_to_page",
            json!({ "page": page.to_string(), "markdown": word }),
        )
        .await;
        assert!(!err, "{said}");
    }
    let page_of = |after| AgentActivityQuery {
        limit: Some(3),
        after,
        ..Default::default()
    };
    let (first, next, agents) = f.activity(page_of(None));
    assert_eq!(first.len(), 3);
    assert_eq!(agents, ["Claude Code"]);
    assert!(
        first
            .windows(2)
            .all(|w| (w[0].at, &w[0].id) > (w[1].at, &w[1].id))
    );
    let (second, next, _) = f.activity(page_of(next));
    assert_eq!(second.len(), 1);
    assert!(next.is_none());
    assert_eq!(second[0].id, activity[0].id);
    let undone = f
        .activity(AgentActivityQuery {
            undone: Some(true),
            ..Default::default()
        })
        .0;
    assert_eq!(undone.len(), 1);
    let none = f
        .activity(AgentActivityQuery {
            search: Some("inbox journal".into()),
            ..Default::default()
        })
        .0;
    assert!(none.is_empty());
    let all = f
        .activity(AgentActivityQuery {
            search: Some("INBOX added".into()),
            agent: Some("Claude Code".into()),
            ..Default::default()
        })
        .0;
    assert_eq!(all.len(), 4);

    // A disconnected agent is out at once.
    let Response::Agents { tokens, .. } = f.handle(Command::Agents) else {
        panic!()
    };
    let id = tokens
        .iter()
        .find(|t| t.name == "Claude Code")
        .unwrap()
        .id
        .clone();
    f.handle(Command::RevokeAgentToken { id });
    let (status, _) = post(
        &url,
        Some(&writer),
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
    assert_eq!(status, 401);
    drop(server);
}

/// A picture on a page reaches an agent on this computer as an image it can see, over the local
/// endpoint, as `read_page` names it; one on another page isn't given out for this one.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_here_sees_a_picture_on_a_page() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    let f = Fixture::new();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 2, 0, 0, 0, 2]);
    let Response::Attachment { kind } = f.handle(Command::AddAttachment {
        name: "screenshot.png".into(),
        mime: "image/png".into(),
        data: STANDARD.encode(&png),
    }) else {
        panic!()
    };
    let drusite_model::BlockKind::Attachment { blob, .. } = kind.clone() else {
        panic!()
    };
    let page = f.page("Bug report", "It shifts when scrolled.");
    let other = f.page("Elsewhere", "Nothing here.");
    f.handle(Command::OpenPage { page });
    f.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    f.handle(Command::ClosePage { page });
    let reader = f.token("Reader", false);
    let server = drusite_core::agents::local::serve(Arc::clone(&f.core), 0, "test")
        .await
        .unwrap();
    let url = format!("http://127.0.0.1:{}/mcp", server.port);

    let (md, err) = tool(
        &url,
        &reader,
        "read_page",
        json!({ "page": page.to_string() }),
    )
    .await;
    let link = format!("drusite:file/{blob}");
    assert!(!err && md.contains(&link), "{md}");

    let (status, body) = post(
        &url,
        Some(&reader),
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "read_file",
                            "arguments": { "file": link, "page": page.to_string() } } }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    assert_ne!(result["isError"], true, "{result}");
    let image = result["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "image")
        .unwrap_or_else(|| panic!("no image in {result}"));
    assert_eq!(image["mimeType"], "image/png");
    assert_eq!(
        STANDARD.decode(image["data"].as_str().unwrap()).unwrap(),
        png
    );

    let (said, err) = tool(
        &url,
        &reader,
        "read_file",
        json!({ "file": format!("drusite:file/{blob}"), "page": other.to_string() }),
    )
    .await;
    assert!(err, "{said}");
}
