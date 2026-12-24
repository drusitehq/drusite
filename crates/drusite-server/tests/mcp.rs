// SPDX-License-Identifier: AGPL-3.0-or-later

//! Agents end to end: an MCP client with a Client ID Metadata Document signs in, the person
//! chooses what it may do, it reads and writes a page over MCP, a device sees the change, and
//! the person undoes it from the app.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Json, Router, routing::get, routing::post};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::browser::{Browser, location};
use drusite_core::api::{Command, Edit, Response};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::{PageId, UserId};
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

/// The agent's metadata document, served where its client ID says.
async fn agent_client(name: &str) -> (String, String) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let id = format!("{base}/oauth/client.json");
    let redirect = "http://localhost:41999/callback".to_owned();
    let doc = json!({
        "client_id": id,
        "client_name": name,
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "token_endpoint_auth_method": "none",
    });
    tokio::spawn(async move {
        let app = Router::new().route(
            "/oauth/client.json",
            get(move || {
                let doc = doc.clone();
                async move { Json(doc) }
            }),
        );
        axum::serve(listener, app).await.unwrap();
    });
    (id, redirect)
}

struct Device {
    core: Arc<Mutex<Core>>,
    key: SoftwareKey,
    access: String,
    _dir: tempfile::TempDir,
}

impl Device {
    async fn new(state: &AppState, user: UserId) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let key = SoftwareKey::generate().unwrap();
        let mut tx = state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: "read write".to_owned(),
                dpop_jkt: Some(&key.jwk().thumbprint()),
                method: Method::Password,
                device_name: "test",
                resource: None,
                access: None,
                client_name: "",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Self {
            core: Arc::new(Mutex::new(core)),
            key,
            access: tokens.access_token,
            _dir: dir,
        }
    }

    fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    fn connect(&self, server: &Url) {
        let core = Arc::clone(&self.core);
        let server = server.clone();
        let key = self.key.clone();
        let access = self.access.clone();
        tokio::spawn(async move {
            drusite_core::sync::net::run(core, &server, &access, &key, None, now()).await
        });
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

    fn kinds(&self, page: PageId) -> Vec<drusite_model::BlockKind> {
        let Response::Opened { view } = self.handle(Command::OpenPage { page }) else {
            panic!()
        };
        self.handle(Command::ClosePage { page });
        view.blocks.into_iter().map(|b| b.kind).collect()
    }

    fn workspace(&self) -> uuid::Uuid {
        *self.core.lock().unwrap().workspace_id().as_uuid()
    }

    /// A request to the server as the app, with a DPoP proof.
    async fn call(&self, server: &Url, method: &str, path: &str) -> (StatusCode, Value) {
        let url = server.join(path).unwrap();
        let proof =
            drusite_core::auth::proof(&self.key, method, &url, Some(&self.access), now()).unwrap();
        let response = reqwest::Client::new()
            .request(method.parse().unwrap(), url)
            .header("authorization", format!("DPoP {}", self.access))
            .header("dpop", proof)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }
}

/// An MCP client over plain HTTP.
struct Mcp {
    url: Url,
    token: String,
    http: reqwest::Client,
}

impl Mcp {
    async fn post(&self, body: &Value) -> reqwest::Response {
        self.http
            .post(self.url.clone())
            .header("authorization", format!("Bearer {}", self.token))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(body)
            .send()
            .await
            .unwrap()
    }

    async fn rpc(&self, method: &str, params: Value) -> Value {
        let response = self
            .post(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .await;
        let status = response.status();
        let text = response.text().await.unwrap();
        assert_eq!(status, StatusCode::OK, "{method}: {text}");
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(value.get("error").is_none(), "{method}: {value}");
        value["result"].clone()
    }

    async fn initialize(&self) -> Value {
        let result = self
            .rpc(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test-agent", "version": "1" },
                }),
            )
            .await;
        let response = self
            .post(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        assert!(response.status().is_success(), "{}", response.status());
        result
    }

    /// Calls a tool; returns its text and whether it was an error.
    async fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        let result = self
            .rpc(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"].as_bool().unwrap_or(false),
        )
    }
}

fn pkce() -> (String, String) {
    let verifier = URL_SAFE_NO_PAD.encode([7u8; 40]);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

/// Runs the agent's OAuth flow in `browser` (signed in), answering the consent page with
/// `answer`. Returns the token response, or the error the callback got.
async fn connect_agent(
    server: &Url,
    browser: &mut Browser,
    client_id: &str,
    redirect: &str,
    answer: &[(&str, &str)],
) -> Result<Value, String> {
    let (verifier, challenge) = pkce();
    let mut authorize = server.join("oauth/authorize").unwrap();
    authorize
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("scope", "read write")
        .append_pair("state", "xyz")
        .append_pair("resource", server.join("mcp").unwrap().as_str());
    let response = browser.get(&authorize).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let consent = location(&response, server);
    assert_eq!(consent.path(), "/oauth/consent", "{consent}");
    let page = browser.get(&consent).await;
    assert_eq!(page.status(), StatusCode::OK);
    let html = page.text().await.unwrap();
    assert!(html.contains("Connect Test Agent (127.0.0.1)?"), "{html}");
    let request = consent
        .query_pairs()
        .find(|(k, _)| k == "request")
        .unwrap()
        .1
        .into_owned();
    // The workspace checkbox's value, as the page lists it.
    let ws = html
        .split("name=\"workspace\" value=\"")
        .nth(1)
        .map(|rest| rest.split('"').next().unwrap().to_owned());
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("request", &request);
    if let Some(ws) = &ws {
        form.append_pair("workspace", ws);
    }
    for (k, v) in answer {
        form.append_pair(k, v);
    }
    let response = browser
        .http
        .post(server.join("oauth/consent").unwrap())
        .header("cookie", browser.cookie_header())
        .header("origin", server.origin().ascii_serialization())
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form.finish())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let callback = location(&response, server);
    assert!(callback.as_str().starts_with(redirect), "{callback}");
    let pairs: std::collections::HashMap<_, _> = callback.query_pairs().into_owned().collect();
    assert_eq!(pairs["state"], "xyz");
    if let Some(error) = pairs.get("error") {
        return Err(error.clone());
    }
    let response = reqwest::Client::new()
        .post(server.join("oauth/token").unwrap())
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &pairs["code"]),
            ("redirect_uri", redirect),
            ("code_verifier", &verifier),
            ("client_id", client_id),
            ("resource", server.join("mcp").unwrap().as_str()),
        ])
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body: Value = response.json().await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(body)
}

async fn until<F: Fn() -> bool>(what: &str, check: F) {
    for _ in 0..150 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{what} never happened");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_connects_reads_writes_and_the_person_undoes_it() {
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
        ("DRUSITE__AGENTS__ALLOW_INSECURE_CLIENT_IDS", "true"),
    ])
    .await
    else {
        return;
    };
    let base = server.url.clone();
    let mcp_url = base.join("mcp").unwrap();

    // Without a token, the endpoint says where to sign in (RFC 9728).
    let response = reqwest::Client::new()
        .post(mcp_url.clone())
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let challenge = response.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(
        challenge.contains("/.well-known/oauth-protected-resource/mcp"),
        "{challenge}"
    );
    let metadata: Value = reqwest::get(
        base.join(".well-known/oauth-protected-resource/mcp")
            .unwrap(),
    )
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(metadata["resource"], mcp_url.as_str());
    assert_eq!(
        metadata["authorization_servers"][0],
        base.as_str().trim_end_matches('/')
    );
    let as_meta: Value = reqwest::get(base.join(".well-known/oauth-authorization-server").unwrap())
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(as_meta["client_id_metadata_document_supported"], true);

    // The person signs up in the browser; their Mac syncs a page.
    let mut browser = Browser::new(&base);
    let (status, body) = browser
        .post(
            "/api/v1/auth/password/signup",
            json!({ "email": "ada@example.com", "password": "correct horse battery",
                    "name": "Ada" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let user: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("ada@example.com")
        .fetch_one(server.state.db().pool())
        .await
        .unwrap();
    let mac = Device::new(&server.state, UserId::from_uuid(user)).await;
    let page = mac.page("Groceries", "bread");
    mac.connect(&base);
    let ws = mac.workspace();
    let pool = server.state.db().pool().clone();
    for _ in 0..100 {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE id = $1")
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
        if n == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // A read-only connection can read and can't write.
    let (client_id, redirect) = agent_client("Test Agent").await;
    let tokens = connect_agent(
        &base,
        &mut browser,
        &client_id,
        &redirect,
        &[("access", "read"), ("decision", "allow")],
    )
    .await
    .unwrap();
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["scope"], "read");
    let reader = Mcp {
        url: mcp_url.clone(),
        token: tokens["access_token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    let info = reader.initialize().await;
    assert_eq!(info["serverInfo"]["name"], "drusite");
    let tools = reader.rpc("tools/list", json!({})).await;
    let names: Vec<&str> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"read_page") && names.contains(&"append_to_page"),
        "{names:?}"
    );
    let (md, err) = reader
        .tool("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(!err, "{md}");
    assert!(
        md.contains("drusite-title: Groceries") && md.contains("bread ^"),
        "{md}"
    );
    let (said, err) = reader
        .tool(
            "append_to_page",
            json!({ "page": page.to_string(), "markdown": "milk" }),
        )
        .await;
    assert!(err && said.contains("may only read"), "{said}");

    // Saying no sends the agent away with nothing.
    let denied = connect_agent(
        &base,
        &mut browser,
        &client_id,
        &redirect,
        &[("access", "write"), ("decision", "deny")],
    )
    .await;
    assert_eq!(denied.unwrap_err(), "access_denied");

    // A writer adds to the page; the Mac sees it.
    let tokens = connect_agent(
        &base,
        &mut browser,
        &client_id,
        &redirect,
        &[("access", "write"), ("decision", "allow")],
    )
    .await
    .unwrap();
    assert_eq!(tokens["scope"], "read write");
    let writer = Mcp {
        url: mcp_url.clone(),
        token: tokens["access_token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    writer.initialize().await;
    let (said, err) = writer
        .tool(
            "append_to_page",
            json!({ "page": page.to_string(), "markdown": "- milk\n- eggs" }),
        )
        .await;
    assert!(!err, "{said}");
    assert_eq!(said, "Added 2 blocks to “Groceries”.");
    until("the Mac getting the agent's edit", || {
        mac.texts(page) == ["bread", "milk", "eggs"]
    })
    .await;

    // A page the agent makes reaches the Mac's tree too.
    let (said, err) = writer
        .tool(
            "create_page",
            json!({ "title": "Recipes", "markdown": "Soup" }),
        )
        .await;
    assert!(!err, "{said}");

    // The app lists what the agent did, newest first, and undoes the append.
    let (status, list) = mac
        .call(
            &base,
            "GET",
            &format!("api/v1/workspaces/{ws}/agent-activity"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let items = list.as_array().unwrap();
    assert_eq!(items.len(), 2, "{list}");
    assert_eq!(items[0]["summary"], "Created “Recipes”");
    assert_eq!(items[1]["summary"], "Added 2 blocks to “Groceries”");
    assert_eq!(items[1]["agent"], "Test Agent (127.0.0.1)");
    let id = items[1]["id"].as_str().unwrap();
    let (status, body) = mac
        .call(
            &base,
            "POST",
            &format!("api/v1/workspaces/{ws}/agent-activity/{id}/undo"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    until("the Mac getting the undo", || mac.texts(page) == ["bread"]).await;
    let (_, list) = mac
        .call(
            &base,
            "GET",
            &format!("api/v1/workspaces/{ws}/agent-activity"),
        )
        .await;
    assert!(list[1]["undoneAt"].is_number(), "{list}");

    // A page at a time (DRU-23): newest first, the next page after the last call shown, with the
    // agents there are on the first, and filters by words, agent, time and whether it's undone.
    let page_of = |query: &str| format!("api/v1/workspaces/{ws}/agent-activity/page?{query}");
    let (status, first) = mac.call(&base, "GET", &page_of("limit=1")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["items"].as_array().unwrap().len(), 1, "{first}");
    assert_eq!(first["items"][0]["summary"], "Created “Recipes”");
    assert_eq!(first["agents"], json!(["Test Agent (127.0.0.1)"]));
    let next = &first["next"];
    assert_eq!(next["at"], first["items"][0]["at"], "{first}");
    let (_, second) = mac
        .call(
            &base,
            "GET",
            &page_of(&format!(
                "limit=1&before={}&beforeId={}",
                next["at"],
                next["id"].as_str().unwrap()
            )),
        )
        .await;
    assert_eq!(
        second["items"][0]["summary"],
        "Added 2 blocks to “Groceries”"
    );
    assert!(
        second["next"].is_null() && second.get("agents").is_none(),
        "{second}"
    );
    let summaries = |page: &serde_json::Value| -> Vec<String> {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["summary"].as_str().unwrap().to_owned())
            .collect()
    };
    for (query, expected) in [
        (
            "q=GROCERIES%20blocks",
            vec!["Added 2 blocks to “Groceries”"],
        ),
        ("q=groceries%20recipes", vec![]),
        ("undone=true", vec!["Added 2 blocks to “Groceries”"]),
        ("undone=false", vec!["Created “Recipes”"]),
        ("agent=Someone%20else", vec![]),
        (
            "agent=Test%20Agent%20(127.0.0.1)",
            vec!["Created “Recipes”", "Added 2 blocks to “Groceries”"],
        ),
        ("since=4102444800000", vec![]),
        (
            "until=4102444800000&since=0",
            vec!["Created “Recipes”", "Added 2 blocks to “Groceries”"],
        ),
    ] {
        let (status, page) = mac.call(&base, "GET", &page_of(query)).await;
        assert_eq!(status, StatusCode::OK, "{query}: {page}");
        assert_eq!(summaries(&page), expected, "{query}");
        assert!(page["next"].is_null(), "{query}: {page}");
    }

    // Publishing to the web is off for an agent unless its person allowed it.
    let (said, err) = writer
        .tool(
            "publish_page",
            json!({ "page": page.to_string(), "publish": true }),
        )
        .await;
    assert!(err && said.contains("weren't allowed to publish"), "{said}");
    let tokens = connect_agent(
        &base,
        &mut browser,
        &client_id,
        &redirect,
        &[
            ("access", "write"),
            ("publish", "on"),
            ("decision", "allow"),
        ],
    )
    .await
    .unwrap();
    let publisher = Mcp {
        url: mcp_url.clone(),
        token: tokens["access_token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    publisher.initialize().await;
    let (said, err) = publisher
        .tool(
            "publish_page",
            json!({ "page": page.to_string(), "publish": true }),
        )
        .await;
    assert!(!err, "{said}");
    let link = said
        .split_whitespace()
        .find(|w| w.starts_with("http"))
        .unwrap()
        .to_owned();
    let read = reqwest::get(&link).await.unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    assert!(read.text().await.unwrap().contains("Groceries"));
    let (said, err) = publisher
        .tool(
            "publish_page",
            json!({ "page": page.to_string(), "publish": false }),
        )
        .await;
    assert!(!err && said.contains("no longer published"), "{said}");
    assert_eq!(
        reqwest::get(&link).await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let (_, list) = mac
        .call(
            &base,
            "GET",
            &format!("api/v1/workspaces/{ws}/agent-activity"),
        )
        .await;
    assert_eq!(list[0]["summary"], "Took a page off the web", "{list}");
    assert_eq!(list[1]["summary"], "Published a page to the web", "{list}");

    // A subpage the agent makes is under its parent, and adds nothing to the parent's text, as
    // one made in the app does.
    let (said, err) = writer
        .tool(
            "create_page",
            json!({ "title": "Shopping list", "parent": page.to_string() }),
        )
        .await;
    assert!(!err, "{said}");
    let sub: PageId = said
        .rsplit("page ")
        .next()
        .unwrap()
        .trim_end_matches(").")
        .parse()
        .unwrap();
    let (md, err) = writer
        .tool("read_page", json!({ "page": sub.to_string() }))
        .await;
    assert!(!err && md.contains("Shopping list"), "{md}");
    let (md, err) = writer
        .tool("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(!err, "{md}");
    assert!(!md.contains(&format!("drusite:page/{sub}")), "{md}");
    assert!(
        !mac.kinds(page)
            .contains(&drusite_model::BlockKind::Page { page: sub })
    );

    // Tokens stay where they belong: the agent's can't use the app's API, and the app's can't
    // use MCP.
    let response = reqwest::Client::new()
        .get(base.join("api/v1/me").unwrap())
        .header("authorization", format!("Bearer {}", writer.token))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let app_as_agent = Mcp {
        url: mcp_url,
        token: mac.access.clone(),
        http: reqwest::Client::new(),
    };
    let response = app_as_agent
        .post(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_from_the_account_page_works_until_disconnected() {
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
    ])
    .await
    else {
        return;
    };
    let base = server.url.clone();
    let mut browser = Browser::new(&base);
    let (status, _) = browser
        .post(
            "/api/v1/auth/password/signup",
            json!({ "email": "ops@example.com", "password": "correct horse battery" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = browser
        .post(
            "/api/v1/account/agent-tokens",
            json!({ "name": "Scout", "write": true, "days": 400 }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "longer than allowed: {body}"
    );
    let (status, made) = browser
        .post(
            "/api/v1/account/agent-tokens",
            json!({ "name": "Scout", "write": true, "days": 30 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["mcpUrl"], base.join("mcp").unwrap().as_str());
    let agent = Mcp {
        url: base.join("mcp").unwrap(),
        token: made["token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    agent.initialize().await;
    let (text, err) = agent.tool("list_workspaces", json!({})).await;
    assert!(!err, "{text}");

    let response = browser
        .get(&base.join("api/v1/account/devices").unwrap())
        .await;
    let list: Value = response.json().await.unwrap();
    let scout = list
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["agent"] == true)
        .unwrap();
    assert_eq!(scout["name"], "Scout");
    assert_eq!(scout["access"]["write"], true);
    assert_eq!(scout["access"]["journal"], false);

    let status = browser
        .delete(&format!(
            "/api/v1/account/devices/{}",
            scout["id"].as_str().unwrap()
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    let response = agent
        .post(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

impl Device {
    /// A request with a JSON body, as the app.
    async fn send(
        &self,
        server: &Url,
        method: &str,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let url = server.join(path).unwrap();
        let proof =
            drusite_core::auth::proof(&self.key, method, &url, Some(&self.access), now()).unwrap();
        let response = reqwest::Client::new()
            .request(method.parse().unwrap(), url)
            .header("authorization", format!("DPoP {}", self.access))
            .header("dpop", proof)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap_or(Value::Null))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_made_in_the_app_has_permissions_changed_later_may_trash_pages_and_rotates() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let base = server.url.clone();
    let user = UserId::new();
    sqlx::query("INSERT INTO users (id, email, email_verified) VALUES ($1, $2, true)")
        .bind(user.as_uuid())
        .bind("kim@example.com")
        .execute(server.state.db().pool())
        .await
        .unwrap();
    let mac = Device::new(&server.state, user).await;
    let page = mac.page("Old notes", "keep these");
    mac.connect(&base);
    let ws = mac.workspace();
    let pool = server.state.db().pool().clone();
    for _ in 0..100 {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE id = $1")
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
        if n == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // The app makes a token for a standard workspace: only its hash goes to the server.
    let Response::AgentTokenMade { token, body } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    }) else {
        panic!()
    };
    let mut body: Value = serde_json::from_str(&body).unwrap();
    assert!(
        body.get("certificate").is_none(),
        "a standard workspace needs no key: {body}"
    );
    let id = body["id"].as_str().unwrap().to_owned();
    body["name"] = json!("Tidy bot");
    body["days"] = json!(7);
    body["write"] = json!(true);
    body["workspaces"] = json!([ws]);
    let (status, made) = mac.send(&base, "POST", "api/v1/agent-tokens", body).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let agent = Mcp {
        url: base.join("mcp").unwrap(),
        token: token.0.clone(),
        http: reqwest::Client::new(),
    };
    agent.initialize().await;

    // Trashing needs its own permission, checked by the server on the call.
    let (text, err) = agent
        .tool("delete_page", json!({ "page": page.to_string() }))
        .await;
    assert!(err && text.contains("allowed"), "{text}");
    let (status, access) = mac
        .send(
            &base,
            "PATCH",
            &format!("api/v1/agent-tokens/{id}"),
            json!({ "write": true, "delete": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{access}");
    assert_eq!(access["delete"], true);
    let (text, err) = agent
        .tool("delete_page", json!({ "page": page.to_string() }))
        .await;
    assert!(!err, "{text}");
    let (text, _) = agent.tool("list_pages", json!({})).await;
    assert!(!text.contains("Old notes"), "{text}");

    // Settings → Agents lists it; the person undoes the trash from What agents changed.
    let (_, list) = mac.call(&base, "GET", "api/v1/agent-tokens").await;
    assert_eq!(list[0]["name"], "Tidy bot");
    assert_eq!(list[0]["access"]["delete"], true);
    let (_, activity) = mac
        .call(
            &base,
            "GET",
            &format!("api/v1/workspaces/{ws}/agent-activity"),
        )
        .await;
    let call = activity[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(activity[0]["tool"], "delete_page");
    let (status, _) = mac
        .call(
            &base,
            "POST",
            &format!("api/v1/workspaces/{ws}/agent-activity/{call}/undo"),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (text, _) = agent.tool("list_pages", json!({})).await;
    assert!(text.contains("Old notes"), "{text}");

    // Read only again: edits and trashing stop at once.
    mac.send(
        &base,
        "PATCH",
        &format!("api/v1/agent-tokens/{id}"),
        json!({ "write": false, "delete": true }),
    )
    .await;
    let (text, err) = agent
        .tool("delete_page", json!({ "page": page.to_string() }))
        .await;
    assert!(err, "{text}");

    // Rotated: a new secret for the same entry, with its name and permissions. The old one is
    // refused at once; the new one works.
    let Response::AgentTokenMade {
        token: fresh,
        body: rotation,
    } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    })
    else {
        panic!()
    };
    let rotation: Value = serde_json::from_str(&rotation).unwrap();
    let new_id = rotation["id"].as_str().unwrap().to_owned();
    let (status, rotated) = mac
        .send(
            &base,
            "POST",
            &format!("api/v1/agent-tokens/{id}/rotate"),
            rotation,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["id"], new_id.as_str());
    assert_eq!(rotated["mcpUrl"], made["mcpUrl"]);
    assert_eq!(
        rotated["expiresAt"], made["expiresAt"],
        "it runs out when it did"
    );
    let response = agent
        .post(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let agent = Mcp {
        url: base.join("mcp").unwrap(),
        token: fresh.0.clone(),
        http: reqwest::Client::new(),
    };
    agent.initialize().await;
    let (text, err) = agent.tool("list_pages", json!({})).await;
    assert!(!err && text.contains("Old notes"), "{text}");
    let (text, err) = agent
        .tool("delete_page", json!({ "page": page.to_string() }))
        .await;
    assert!(err, "still read only: {text}");
    let (_, list) = mac.call(&base, "GET", "api/v1/agent-tokens").await;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list[0]["id"], new_id.as_str());
    assert_eq!(list[0]["name"], "Tidy bot");
    assert_eq!(list[0]["access"]["write"], false);
    // The old entry can't be rotated again, nor can one that isn't the person's.
    let (status, _) = mac
        .send(
            &base,
            "POST",
            &format!("api/v1/agent-tokens/{id}/rotate"),
            json!({ "id": uuid::Uuid::new_v4(), "tokenHash": "AAAA" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let id = new_id;

    // Revoked: refused at once.
    let (status, _) = mac
        .call(&base, "DELETE", &format!("api/v1/agent-tokens/{id}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    let response = agent
        .post(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// An agent in the server's own network (a container beside it, say) reaches `/mcp` by a name
/// other than `public_url`'s. That's refused, against DNS rebinding, unless `[agents] mcp_hosts`
/// names it.
#[tokio::test(flavor = "multi_thread")]
async fn another_host_name_for_mcp_is_refused_unless_configured() {
    for (hosts, allowed) in [(None, false), (Some(r#"["drusite:8080"]"#), true)] {
        let mut overrides = vec![
            ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
            ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
        ];
        if let Some(h) = hosts {
            overrides.push(("DRUSITE__AGENTS__MCP_HOSTS", h));
        }
        let Some(server) = common::serve(&overrides).await else {
            return;
        };
        let base = server.url.clone();
        let mut browser = Browser::new(&base);
        let (status, _) = browser
            .post(
                "/api/v1/auth/password/signup",
                json!({ "email": "ops@example.com", "password": "correct horse battery" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, made) = browser
            .post(
                "/api/v1/account/agent-tokens",
                json!({ "name": "Beside it", "days": 1 }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{made}");
        let response = reqwest::Client::new()
            .post(base.join("mcp").unwrap())
            .header("host", "drusite:8080")
            .header(
                "authorization",
                format!("Bearer {}", made["token"].as_str().unwrap()),
            )
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "beside", "version": "1" },
                },
            }))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        if allowed {
            assert_eq!(status, StatusCode::OK, "{text}");
        } else {
            assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
        }
    }
}

/// A picture on a page reaches an agent as an image it can see (`read_file`), from the server's
/// store of the workspace's files; a file that isn't on the page it names isn't given out.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_sees_a_picture_on_a_page() {
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
    ])
    .await
    else {
        return;
    };
    let base = server.url.clone();
    let mut browser = Browser::new(&base);
    let (status, _) = browser
        .post(
            "/api/v1/auth/password/signup",
            json!({ "email": "lin@example.com", "password": "correct horse battery" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let user: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("lin@example.com")
        .fetch_one(server.state.db().pool())
        .await
        .unwrap();

    // The person's Mac puts a picture on a page, and syncs it.
    let mac = Device::new(&server.state, UserId::from_uuid(user)).await;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1]);
    let Response::Attachment { kind } = mac.handle(Command::AddAttachment {
        name: "screenshot.png".into(),
        mime: "image/png".into(),
        data: base64::engine::general_purpose::STANDARD.encode(&png),
    }) else {
        panic!()
    };
    let drusite_model::BlockKind::Attachment { blob, .. } = kind.clone() else {
        panic!()
    };
    let page = mac.page("Bug report", "It shifts when scrolled.");
    let other = mac.page("Elsewhere", "Nothing here.");
    mac.handle(Command::OpenPage { page });
    mac.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    mac.handle(Command::ClosePage { page });
    mac.connect(&base);
    let pool = server.state.db().pool().clone();
    let admin = server.db.admin.pool().clone();
    for _ in 0..150 {
        let pages: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE id = ANY($1)")
            .bind([*page.as_uuid(), *other.as_uuid()].to_vec())
            .fetch_one(&pool)
            .await
            .unwrap();
        let files: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
            .fetch_one(&admin)
            .await
            .unwrap();
        if pages == 2 && files == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let (status, made) = browser
        .post(
            "/api/v1/account/agent-tokens",
            json!({ "name": "Looker", "write": false, "days": 30 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let agent = Mcp {
        url: base.join("mcp").unwrap(),
        token: made["token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    agent.initialize().await;

    // read_page names it; read_file shows it.
    let link = format!("drusite:file/{blob}");
    let mut md = String::new();
    for _ in 0..50 {
        md = agent
            .tool("read_page", json!({ "page": page.to_string() }))
            .await
            .0;
        if md.contains(&link) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(md.contains(&link), "{md}");
    let result = agent
        .rpc(
            "tools/call",
            json!({ "name": "read_file", "arguments": { "file": link, "page": page.to_string() } }),
        )
        .await;
    assert_ne!(result["isError"], true, "{result}");
    let image = result["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "image")
        .unwrap_or_else(|| panic!("no image in {result}"));
    assert_eq!(image["mimeType"], "image/png");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(image["data"].as_str().unwrap())
            .unwrap(),
        png
    );

    // Named on a page it isn't on, it isn't given out.
    let (text, err) = agent
        .tool(
            "read_file",
            json!({ "file": format!("drusite:file/{blob}"), "page": other.to_string() }),
        )
        .await;
    assert!(err, "{text}");
}

/// Tags narrow what an agent's search finds, by words and by meaning, on the server itself: here
/// every text means the same, so without the tag both pages match.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_searches_by_tag() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let embeddings = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let embed = |Json(body): Json<Value>| async move {
            let n = body["input"].as_array().unwrap().len();
            let data: Vec<Value> = (0..n)
                .map(|i| json!({ "index": i, "embedding": [1.0, 0.0, 0.0] }))
                .collect();
            Json(json!({ "data": data }))
        };
        axum::serve(listener, Router::new().route("/v1/embeddings", post(embed)))
            .await
            .unwrap();
    });
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
        ("DRUSITE__SEARCH__EMBEDDINGS__BASE_URL", embeddings.as_str()),
        ("DRUSITE__SEARCH__EMBEDDINGS__MODEL", "fake"),
    ])
    .await
    else {
        return;
    };
    drusite_server::search::spawn_indexer(server.state.clone());
    let base = server.url.clone();
    let mut browser = Browser::new(&base);
    let (status, _) = browser
        .post(
            "/api/v1/auth/password/signup",
            json!({ "email": "tess@example.com", "password": "correct horse battery" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let user: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind("tess@example.com")
        .fetch_one(server.state.db().pool())
        .await
        .unwrap();
    let mac = Device::new(&server.state, UserId::from_uuid(user)).await;
    let bread = mac.page("Bread", "Flour and water");
    let soup = mac.page("Soup", "Water and leeks");
    mac.handle(Command::SetPageTag {
        page: bread,
        tag: "Baking".into(),
        on: true,
    });
    mac.connect(&base);
    // A token is for the workspaces there are when it's made.
    let pool = server.state.db().pool().clone();
    for _ in 0..150 {
        let pages: i64 = sqlx::query_scalar("SELECT count(*) FROM documents WHERE id = ANY($1)")
            .bind([*bread.as_uuid(), *soup.as_uuid()].to_vec())
            .fetch_one(&pool)
            .await
            .unwrap();
        if pages == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (status, made) = browser
        .post(
            "/api/v1/account/agent-tokens",
            json!({ "name": "Tagger", "write": true, "days": 30 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let agent = Mcp {
        url: base.join("mcp").unwrap(),
        token: made["token"].as_str().unwrap().to_owned(),
        http: reqwest::Client::new(),
    };
    agent.initialize().await;

    // By a word on both pages, and by one on neither, which only meaning finds.
    for query in ["water", "zeppelin"] {
        let mut all = String::new();
        for _ in 0..100 {
            all = agent.tool("search", json!({ "query": query })).await.0;
            if all.contains("Bread") && all.contains("Soup") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert!(all.contains("Bread") && all.contains("Soup"), "{all}");
        let (found, failed) = agent
            .tool("search", json!({ "query": query, "tags": ["baking"] }))
            .await;
        assert!(!failed && found.contains("Bread"), "{query}: {found}");
        assert!(!found.contains("Soup"), "{query}: {found}");
    }

    // Tagged by the agent, it's there on the Mac.
    let (said, failed) = agent
        .tool(
            "set_page_tags",
            json!({ "page": soup.to_string(), "tags": ["baking", "winter"] }),
        )
        .await;
    assert!(!failed, "{said}");
    let list = agent.tool("list_tags", json!({})).await.0;
    assert_eq!(list, "- Baking (2 pages)\n- winter (1 page)\n");
    until("the agent's tags on the Mac", || {
        let Response::Pages { pages } = mac.handle(Command::ListPages) else {
            panic!()
        };
        let page = pages.iter().find(|p| p.id == soup).unwrap();
        page.tags
            .iter()
            .map(|t| t.name.as_str())
            .eq(["Baking", "winter"])
    })
    .await;
}
