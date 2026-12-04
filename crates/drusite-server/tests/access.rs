// SPDX-License-Identifier: AGPL-3.0-or-later

//! Private pages and pages shared with some people, end to end: real cores syncing through a
//! real server and PostgreSQL. A page moved to someone's Private reaches nobody else (not by
//! sync, not by search), and comes to a member it's shared with as a page shared with them.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use drusite_core::api::{Command, Edit, Response};
use drusite_core::trees::{Section, TreeAccess};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::{PageId, UserId, WorkspaceId};
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use serde_json::{Value, json};
use url::Url;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

async fn account(state: &AppState, email: &str) -> UserId {
    let id = UserId::new();
    sqlx::query("INSERT INTO users (id, email, email_verified) VALUES ($1, $2, true)")
        .bind(id.as_uuid())
        .bind(email)
        .execute(state.db().pool())
        .await
        .unwrap();
    id
}

struct Device {
    core: Arc<Mutex<Core>>,
    key: SoftwareKey,
    access: String,
    task: Option<tokio::task::JoinHandle<()>>,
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
            task: None,
            _dir: dir,
        }
    }

    fn connect(&mut self, server: &Url, join: Option<WorkspaceId>) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
        let core = Arc::clone(&self.core);
        let server = server.clone();
        let key = self.key.clone();
        let access = self.access.clone();
        // Reconnecting when the connection ends, as the account supervisor does: on a busy CI
        // runner a first connection can drop, and one try left the device unsynced for good.
        self.task = Some(tokio::spawn(async move {
            loop {
                let ended = drusite_core::sync::net::run(
                    Arc::clone(&core),
                    &server,
                    &access,
                    &key,
                    join,
                    now(),
                )
                .await;
                if let Err(e) = ended {
                    eprintln!("test device: the connection ended ({e}); reconnecting");
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }));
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

    fn pages(&self) -> Vec<(String, Section)> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        let mut out: Vec<(String, Section)> =
            pages.into_iter().map(|p| (p.title, p.section)).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn has_doc(&self, page: PageId) -> bool {
        self.core
            .lock()
            .unwrap()
            .handle(Command::OpenPage { page })
            .is_ok()
    }

    async fn api(
        &self,
        server: &Url,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let url = server.join(path).unwrap();
        let proof =
            drusite_core::auth::proof(&self.key, method, &url, Some(&self.access), now()).unwrap();
        let mut request = reqwest::Client::new()
            .request(method.parse().unwrap(), url)
            .header("authorization", format!("DPoP {}", self.access))
            .header("dpop", proof);
        if let Some(b) = body {
            request = request.json(&b);
        }
        let response = request.send().await.unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap_or(Value::Null))
    }

    /// What the account supervisor does on every connection: fetch the trees, keep those.
    async fn refresh_trees(&self, server: &Url, ws: WorkspaceId) {
        let (status, list) = self
            .api(
                server,
                "GET",
                &format!("api/v1/workspaces/{ws}/trees"),
                None,
            )
            .await;
        assert_eq!(status, 200, "{list}");
        let trees: Vec<TreeAccess> = serde_json::from_value(list).unwrap();
        self.core.lock().unwrap().set_trees(&trees).unwrap();
    }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

async fn eventually_async<F: std::future::Future<Output = bool>>(
    what: &str,
    mut check: impl FnMut() -> F,
) {
    for _ in 0..200 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_page_reaches_nobody_else_until_it_is_shared() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let team = mac.page("Team", "for everyone");
    let salary = mac.page("Salary review", "pinkfloyd budget");
    mac.connect(&server.url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    eventually_async("ada's pages are on the server", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM documents WHERE workspace_id = $1 AND kind = 'page'",
        )
        .bind(ws.as_uuid())
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap()
            == 2
    })
    .await;
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
    )
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .execute(server.db.admin.pool())
    .await
    .unwrap();

    // Bob joins and has both.
    let mut phone = Device::new(&server.state, bob).await;
    phone.connect(&server.url, Some(ws));
    eventually("bob has both pages", || {
        phone.pages().len() == 2 && phone.has_doc(salary)
    })
    .await;

    // Ada makes "Salary review" private.
    let base = format!("api/v1/workspaces/{ws}");
    let (status, access) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/pages/{salary}/move"),
            Some(json!({"to": "private"})),
        )
        .await;
    assert_eq!(status, 200, "{access}");
    assert_eq!(access["private"], true);
    let tree: WorkspaceId = serde_json::from_value(access["tree"].clone()).unwrap();

    // Ada's devices keep it, as Private.
    mac.connect(&server.url, None);
    mac.refresh_trees(&server.url, ws).await;
    eventually("ada sees it in Private", || {
        mac.pages()
            .contains(&("Salary review".to_owned(), Section::Private))
    })
    .await;

    // Bob's don't: not its title, not its text, not by search.
    phone.connect(&server.url, None);
    phone.refresh_trees(&server.url, ws).await;
    eventually("bob loses it", || {
        phone.pages() == vec![("Team".to_owned(), Section::Workspace)]
    })
    .await;
    phone.refresh_trees(&server.url, ws).await;
    assert!(!phone.has_doc(salary), "bob's copy of the page is gone");
    let (_, trees) = phone
        .api(&server.url, "GET", &format!("{base}/trees"), None)
        .await;
    assert_eq!(trees, json!([]));
    let (status, _) = phone
        .api(
            &server.url,
            "GET",
            &format!("{base}/pages/{salary}/access"),
            None,
        )
        .await;
    assert_eq!(status, 404);
    let rows: i64 = {
        let mut tx = server.state.db().as_user(bob).await.unwrap();
        let n = sqlx::query_scalar("SELECT count(*) FROM document_updates WHERE doc_id = $1")
            .bind(salary.as_uuid())
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        n
    };
    assert_eq!(rows, 0, "row-level security hides its log from bob");
    let hits: i64 = {
        let mut tx = server.state.db().as_user(bob).await.unwrap();
        let n = sqlx::query_scalar("SELECT count(*) FROM search_blocks WHERE page_id = $1")
            .bind(salary.as_uuid())
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        n
    };
    assert_eq!(hits, 0, "and its words in search");

    // Ada shares it with Bob, who can view it: it comes back, as shared.
    let (status, access) = mac
        .api(
            &server.url,
            "PATCH",
            &format!("{base}/pages/{salary}/access/{}", bob.as_uuid()),
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(status, 200, "{access}");
    assert_eq!(access["people"].as_array().unwrap().len(), 2);
    phone.connect(&server.url, None);
    phone.refresh_trees(&server.url, ws).await;
    eventually("bob has it again, shared", || {
        phone
            .pages()
            .contains(&("Salary review".to_owned(), Section::Shared))
            && phone.has_doc(salary)
    })
    .await;
    assert_eq!(phone.core.lock().unwrap().tree_of(salary), Some(tree));

    // Back to the workspace: everyone's again.
    let (status, _) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/pages/{salary}/move"),
            Some(json!({"to": "workspace"})),
        )
        .await;
    assert_eq!(status, 200);
    phone.connect(&server.url, None);
    phone.refresh_trees(&server.url, ws).await;
    eventually("bob has it in the workspace", || {
        phone
            .pages()
            .contains(&("Salary review".to_owned(), Section::Workspace))
    })
    .await;
    let _ = team;
}
