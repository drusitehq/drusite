// SPDX-License-Identifier: AGPL-3.0-or-later

//! Analytics against a real server: views counted per day, viewers only for those who allow it,
//! late views from an offline device, the public link's count, and who made and edited a page.

#![allow(clippy::unwrap_used, clippy::too_many_lines, dead_code)]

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
        Self::with_scope(state, user, "read write").await
    }

    async fn with_scope(state: &AppState, user: UserId, scope: &str) -> Self {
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
                scope: scope.to_owned(),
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
        self.task = Some(tokio::spawn(async move {
            let _ = drusite_core::sync::net::run(core, &server, &access, &key, join, now()).await;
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
        self.core
            .lock()
            .unwrap()
            .set_trees(&trees, Some(&[]))
            .unwrap();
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
async fn views_are_counted_and_view_history_is_up_to_each_person() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let plan = mac.page("Plan", "words");
    mac.connect(&server.url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    eventually_async("the page is on the server", || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
            .bind(plan.as_uuid())
            .fetch_one(server.db.admin.pool())
            .await
            .unwrap()
    })
    .await;
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'viewer')",
    )
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .execute(server.db.admin.pool())
    .await
    .unwrap();
    let phone = Device::new(&server.state, bob).await;
    let base = format!("api/v1/workspaces/{ws}");
    let now = time::OffsetDateTime::now_utc().unix_timestamp() * 1000;

    // Ada alone, before Bob looks: her own views.
    let (status, _) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/views"),
            Some(json!({"views": [{"page": plan, "at": now}]})),
        )
        .await;
    assert_eq!(status, 200);
    // Bob views twice, once from a device that was offline for 10 days: that one isn't counted.
    let (_, counted) = phone
        .api(
            &server.url,
            "POST",
            &format!("{base}/views"),
            Some(json!({"views": [
                {"page": plan, "at": now},
                {"page": plan, "at": now - 10 * 86_400_000},
            ]})),
        )
        .await;
    assert_eq!(counted["counted"], 1);
    drusite_server::analytics::public_view(&server.state, *ws.as_uuid(), *plan.as_uuid()).await;

    let (status, a) = mac
        .api(
            &server.url,
            "GET",
            &format!("{base}/pages/{plan}/analytics?days=28"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{a}");
    assert_eq!(a["total"], 2);
    assert_eq!(a["publicTotal"], 1);
    assert_eq!(a["onlyYou"], false);
    let viewers: Vec<String> = a["viewers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["email"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        viewers.contains(&"bob@example.com".to_owned())
            && viewers.contains(&"ada@example.com".to_owned())
    );
    assert_eq!(a["createdBy"]["you"], true);
    assert_eq!(a["editedBy"][0]["you"], true);

    // A viewer doesn't see who viewed.
    let (_, b) = phone
        .api(
            &server.url,
            "GET",
            &format!("{base}/pages/{plan}/analytics"),
            None,
        )
        .await;
    assert!(b["viewers"].is_null());

    // Bob stops showing his view history: his rows go at once; the count stays.
    let (status, _) = phone
        .api(
            &server.url,
            "PUT",
            &format!("{base}/view-history"),
            Some(json!({"show": false})),
        )
        .await;
    assert_eq!(status, 200);
    let (_, a) = mac
        .api(
            &server.url,
            "GET",
            &format!("{base}/pages/{plan}/analytics"),
            None,
        )
        .await;
    assert_eq!(a["viewers"].as_array().unwrap().len(), 1);
    assert_eq!(a["total"], 2);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM page_viewers WHERE user_id = $1")
        .bind(bob.as_uuid())
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(rows, 0);

    // The feed of updates names Ada's edit.
    let (_, feed) = mac
        .api(&server.url, "GET", &format!("{base}/updates"), None)
        .await;
    assert_eq!(feed[0]["page"], plan.to_string());
    assert_eq!(feed[0]["who"]["you"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_view_counts_only_in_the_pages_own_workspace() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let admin = server.db.admin.pool();
    let ada = account(&server.state, "ada@example.com").await;
    let (ours, theirs, page) = (
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
    );
    for ws in [ours, theirs] {
        sqlx::query("INSERT INTO workspaces (id, created_by) VALUES ($1, $2)")
            .bind(ws)
            .bind(ada.as_uuid())
            .execute(admin)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO documents (id, workspace_id, kind) VALUES ($1, $2, 'page')")
        .bind(page)
        .bind(ours)
        .execute(admin)
        .await
        .unwrap();
    // A published copy of another workspace may name any page.
    drusite_server::analytics::public_view(&server.state, theirs, page).await;
    let counted = async || {
        sqlx::query_as::<_, (uuid::Uuid, i32)>("SELECT workspace_id, public FROM page_view_days")
            .fetch_all(admin)
            .await
            .unwrap()
    };
    assert_eq!(counted().await, []);
    drusite_server::analytics::public_view(&server.state, ours, page).await;
    drusite_server::analytics::public_view(&server.state, theirs, page).await;
    assert_eq!(counted().await, [(ours, 1)]);

    // A read-only sign-in looks at the view history setting, and can't change it.
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(ours)
    .bind(ada.as_uuid())
    .execute(admin)
    .await
    .unwrap();
    let reading = Device::with_scope(&server.state, ada, "read").await;
    let path = format!("api/v1/workspaces/{ours}/view-history");
    for show in [false, true] {
        let (status, body) = reading
            .api(&server.url, "PUT", &path, Some(json!({ "show": show })))
            .await;
        assert_eq!((status, &body["error"]), (403, &json!("read_only")));
    }
    let (status, body) = reading.api(&server.url, "GET", &path, None).await;
    assert_eq!((status, &body["show"]), (200, &json!(true)));
}
