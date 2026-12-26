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

/// Sharing a page with a group (DRU-16): a local group and a directory group (pushed by SCIM).
/// Whoever is in the group has the page, joining later gives it, leaving takes it away; a direct
/// share stays when the group goes; deleting a group takes only what it gave; a group of 1,000
/// is quick to share with and to take off.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_shared_with_a_group_follows_the_group() {
    use base64::Engine as _;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", "http://127.0.0.1:9/"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__SCIM", "true"),
        ("DRUSITE__AUTH__OIDC__IDP__LINK_BY_VERIFIED_EMAIL", "true"),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let carol = account(&server.state, "carol@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    mac.page("Team", "for everyone");
    let design = mac.page("Design doc", "the new logo");
    mac.connect(url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    eventually_async("ada's pages are on the server", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM documents WHERE workspace_id = $1 AND kind = 'page'",
        )
        .bind(ws.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap()
            == 2
    })
    .await;
    for who in [bob, carol] {
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
        )
        .bind(ws.as_uuid())
        .bind(who.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    }
    let phone = Device::new(&server.state, bob).await;
    let tablet = Device::new(&server.state, carol).await;
    let base = format!("api/v1/workspaces/{ws}");
    let (status, access) = mac
        .api(
            url,
            "POST",
            &format!("{base}/pages/{design}/move"),
            Some(json!({"to": "private"})),
        )
        .await;
    assert_eq!(status, 200, "{access}");
    let tree = access["tree"].as_str().unwrap().to_owned();
    let trees_path = format!("{base}/trees");

    // A local group, "Design", with Bob: the page is his, as the group gives it.
    let (status, made) = mac
        .api(
            url,
            "POST",
            &format!("{base}/share-groups"),
            Some(json!({"name": "Design"})),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let group = made["id"].as_str().unwrap().to_owned();
    let (status, _) = phone
        .api(
            url,
            "POST",
            &format!("{base}/share-groups"),
            Some(json!({"name": "Mine"})),
        )
        .await;
    assert_eq!(status, 403, "only owners make groups");
    let members = format!("{base}/share-groups/{group}/members");
    assert_eq!(
        mac.api(url, "PUT", &format!("{members}/{bob}"), None)
            .await
            .0,
        200
    );
    let (status, shared) = mac
        .api(
            url,
            "PUT",
            &format!("{base}/pages/{design}/access/groups"),
            Some(json!({"id": group, "role": "viewer"})),
        )
        .await;
    assert_eq!(status, 200, "{shared}");
    assert_eq!(
        role_in(&phone, url, &trees_path, &tree).await.as_deref(),
        Some("viewer")
    );
    assert_eq!(role_in(&tablet, url, &trees_path, &tree).await, None);
    let (_, access) = mac
        .api(url, "GET", &format!("{base}/pages/{design}/access"), None)
        .await;
    assert_eq!(access["groups"][0]["name"], "Design", "{access}");
    assert_eq!(access["groups"][0]["members"], 1);
    let bob_row = access["people"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["user"] == json!(bob.as_uuid()))
        .unwrap();
    assert_eq!(
        (bob_row["direct"].clone(), bob_row["through"][0].clone()),
        (json!(false), json!("Design"))
    );

    // Carol joins the group later: she has it too. Renaming the group changes nothing.
    assert_eq!(
        mac.api(url, "PUT", &format!("{members}/{carol}"), None)
            .await
            .0,
        200
    );
    assert_eq!(
        role_in(&tablet, url, &trees_path, &tree).await.as_deref(),
        Some("viewer")
    );
    assert_eq!(
        mac.api(
            url,
            "PATCH",
            &format!("{base}/share-groups/{group}"),
            Some(json!({"name": "Brand"}))
        )
        .await
        .0,
        200
    );
    assert_eq!(
        role_in(&tablet, url, &trees_path, &tree).await.as_deref(),
        Some("viewer")
    );
    // Someone the group gives it to can't be taken off by name: the group decides.
    let (status, error) = mac
        .api(
            url,
            "DELETE",
            &format!("{base}/pages/{design}/access/{carol}"),
            None,
        )
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (400, json!("shared_through_group"))
    );

    // Bob leaves the group: he loses the page.
    assert_eq!(
        mac.api(url, "DELETE", &format!("{members}/{bob}"), None)
            .await
            .0,
        200
    );
    assert_eq!(role_in(&phone, url, &trees_path, &tree).await, None);
    assert_eq!(
        phone
            .api(url, "GET", &format!("{base}/pages/{design}/access"), None)
            .await
            .0,
        404
    );

    // Carol also has it directly, as an editor: deleting the group leaves her that.
    let (status, _) = mac
        .api(
            url,
            "PATCH",
            &format!("{base}/pages/{design}/access/{carol}"),
            Some(json!({"role": "editor"})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        role_in(&tablet, url, &trees_path, &tree).await.as_deref(),
        Some("editor")
    );

    // Carol now has it both ways. Taking away her direct share leaves the group's; an editor of
    // this page can't share it with a group from another workspace (where she owns one).
    let (status, _) = mac
        .api(
            url,
            "DELETE",
            &format!("{base}/pages/{design}/access/{carol}"),
            None,
        )
        .await;
    assert_eq!(status, 200, "her direct share goes");
    assert_eq!(
        role_in(&tablet, url, &trees_path, &tree).await.as_deref(),
        Some("viewer"),
        "the group still gives it"
    );
    let (status, _) = mac
        .api(
            url,
            "PATCH",
            &format!("{base}/pages/{design}/access/{carol}"),
            Some(json!({"role": "editor"})),
        )
        .await;
    assert_eq!(status, 200);
    let other = uuid::Uuid::now_v7();
    sqlx::query("INSERT INTO workspaces (id, created_by) VALUES ($1, $2)")
        .bind(other)
        .bind(carol.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    )
    .bind(other)
    .bind(carol.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let (status, theirs) = tablet
        .api(
            url,
            "POST",
            &format!("api/v1/workspaces/{other}/share-groups"),
            Some(json!({"name": "Mine"})),
        )
        .await;
    assert_eq!(status, 200, "{theirs}");
    let (status, _) = tablet
        .api(
            url,
            "PUT",
            &format!("api/v1/workspaces/{other}/pages/{design}/access/groups"),
            Some(json!({"id": theirs["id"], "role": "editor"})),
        )
        .await;
    assert_eq!(status, 404, "a page of another workspace");
    let (status, _) = tablet
        .api(
            url,
            "PATCH",
            &format!("api/v1/workspaces/{other}/pages/{design}/access/{bob}"),
            Some(json!({"role": "editor"})),
        )
        .await;
    assert_eq!(status, 404, "nor with a person through another workspace");
    // A row an older server writes (no direct role) is a direct share, not the group's.
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role)
         VALUES ($1::uuid, $2, $3, 'viewer')",
    )
    .bind(&tree)
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let direct: Option<String> = sqlx::query_scalar(
        "SELECT direct_role FROM page_access WHERE tree_id = $1::uuid AND user_id = $2",
    )
    .bind(&tree)
    .bind(bob.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(direct.as_deref(), Some("viewer"));
    sqlx::query("DELETE FROM page_access WHERE tree_id = $1::uuid AND user_id = $2")
        .bind(&tree)
        .bind(bob.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        mac.api(url, "DELETE", &format!("{base}/share-groups/{group}"), None)
            .await
            .0,
        200
    );
    assert_eq!(
        role_in(&tablet, url, &trees_path, &tree).await.as_deref(),
        Some("editor")
    );
    assert_eq!(
        role_in(&mac, url, &trees_path, &tree).await.as_deref(),
        Some("editor")
    );

    // A directory group, pushed by SCIM: Bob is in "eng", which edits the page.
    let token = format!(
        "drsc_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([9u8; 32])
    );
    sqlx::query(
        "INSERT INTO scim_tokens (id, provider, token_hash) VALUES (gen_random_uuid(), 'idp', $1)",
    )
    .bind(&blake3::hash(token.as_bytes()).as_bytes()[..])
    .execute(&pool)
    .await
    .unwrap();
    let http = reqwest::Client::new();
    let scim = |method: &str, path: &str, body: Value| {
        let r = http
            .request(
                method.parse().unwrap(),
                url.join(&format!("scim/v2/idp/{path}")).unwrap(),
            )
            .bearer_auth(&token)
            .json(&body);
        async move {
            let r = r.send().await.unwrap();
            (
                r.status().as_u16(),
                r.json::<Value>().await.unwrap_or(Value::Null),
            )
        }
    };
    let (status, bob_scim) = scim(
        "POST",
        "Users",
        json!({ "userName": "bob@example.com",
                "emails": [{ "value": "bob@example.com", "primary": true }] }),
    )
    .await;
    assert_eq!(status, 201, "{bob_scim}");
    let (_, eng) = scim(
        "POST",
        "Groups",
        json!({ "displayName": "eng", "members": [{ "value": bob_scim["id"] }] }),
    )
    .await;
    let eng_id = eng["id"].as_str().unwrap().to_owned();
    drusite_server::groups::run_pending(&server.state)
        .await
        .unwrap();
    let (status, offered) = mac
        .api(url, "GET", &format!("{base}/share-groups"), None)
        .await;
    assert_eq!(status, 200);
    assert!(offered.as_array().unwrap().is_empty() || offered.is_array());
    let (status, shared) = mac
        .api(
            url,
            "PUT",
            &format!("{base}/pages/{design}/access/groups"),
            Some(json!({"provider": "idp", "group": eng_id, "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{shared}");
    assert_eq!(
        role_in(&phone, url, &trees_path, &tree).await.as_deref(),
        Some("editor")
    );
    // Taken out of "eng" at the provider: the page goes with it.
    let (status, _) = scim(
        "PATCH",
        &format!("Groups/{eng_id}"),
        json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                "Operations": [{ "op": "remove",
                                 "path": format!("members[value eq \"{}\"]", bob_scim["id"].as_str().unwrap()) }] }),
    )
    .await;
    assert_eq!(status, 200);
    drusite_server::groups::run_pending(&server.state)
        .await
        .unwrap();
    assert_eq!(role_in(&phone, url, &trees_path, &tree).await, None);

    // A local group of 1,000 members: shared with and taken off quickly, each a row to check.
    let (_, made) = mac
        .api(
            url,
            "POST",
            &format!("{base}/share-groups"),
            Some(json!({"name": "Everyone else"})),
        )
        .await;
    let big = made["id"].as_str().unwrap().to_owned();
    sqlx::query(
        "WITH people AS (
             INSERT INTO users (id, email, email_verified)
             SELECT gen_random_uuid(), 'p' || n || '@example.com', true FROM generate_series(1, 1000) n
             RETURNING id)
         , joined AS (
             INSERT INTO workspace_members (workspace_id, user_id, role)
             SELECT $1, id, 'viewer' FROM people RETURNING user_id)
         INSERT INTO share_group_members (group_id, user_id) SELECT $2, user_id FROM joined",
    )
    .bind(ws.as_uuid())
    .bind(uuid::Uuid::parse_str(&big).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let started = std::time::Instant::now();
    let (status, _) = mac
        .api(
            url,
            "PUT",
            &format!("{base}/pages/{design}/access/groups"),
            Some(json!({"id": big, "role": "viewer"})),
        )
        .await;
    assert_eq!(status, 200);
    let rows = || async {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM page_access WHERE tree_id = $1::uuid")
            .bind(&tree)
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    assert!(rows().await >= 1000);
    let (status, _) = mac
        .api(
            url,
            "DELETE",
            &format!("{base}/pages/{design}/access/groups/{big}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    assert!(rows().await < 10, "only what it gave went");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}

/// `device`'s role in `tree`, as `GET …/trees` lists it.
async fn role_in(device: &Device, url: &Url, path: &str, tree: &str) -> Option<String> {
    let (_, trees) = device.api(url, "GET", path, None).await;
    trees
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(tree))
        .map(|t| t["role"].as_str().unwrap().to_owned())
}

/// Who has `tree`, sorted.
async fn holders(pool: &sqlx::PgPool, tree: &str) -> Vec<uuid::Uuid> {
    let mut who: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM page_access WHERE tree_id = $1::uuid AND user_id IS NOT NULL",
    )
    .bind(tree)
    .fetch_all(pool)
    .await
    .unwrap();
    who.sort_unstable();
    who
}

#[tokio::test(flavor = "multi_thread")]
async fn sharing_with_a_group_while_people_leave_gives_the_page_to_exactly_who_should_have_it() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let url = &server.url;
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let design = mac.page("Design doc", "the new logo");
    mac.connect(url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    eventually_async("the page on the server", || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM documents WHERE workspace_id = $1 AND kind = 'page'",
        )
        .bind(ws.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap()
            == 1
    })
    .await;
    let mut people = Vec::new();
    for i in 0..12 {
        let who = account(&server.state, &format!("p{i}@example.com")).await;
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
        )
        .bind(ws.as_uuid())
        .bind(who.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
        people.push(*who.as_uuid());
    }
    let base = format!("api/v1/workspaces/{ws}");
    let (status, moved) = mac
        .api(
            url,
            "POST",
            &format!("{base}/pages/{design}/move"),
            Some(json!({"to": "private"})),
        )
        .await;
    assert_eq!(status, 200, "{moved}");
    let tree = moved["tree"].as_str().unwrap().to_owned();
    let (_, made) = mac
        .api(
            url,
            "POST",
            &format!("{base}/share-groups"),
            Some(json!({"name": "Crowd"})),
        )
        .await;
    let group = made["id"].as_str().unwrap().to_owned();
    for p in &people {
        let (status, _) = mac
            .api(
                url,
                "PUT",
                &format!("{base}/share-groups/{group}/members/{p}"),
                None,
            )
            .await;
        assert_eq!(status, 200);
    }
    let share = format!("{base}/pages/{design}/access/groups");
    let mut left_workspace = Vec::new();
    let mut left_group = Vec::new();
    for round in 0..3 {
        // At once: the page shared with the group, two people removed from the workspace, two
        // taken out of the group.
        let gone = &people[round * 4..round * 4 + 2];
        let out = &people[round * 4 + 2..round * 4 + 4];
        let shared = mac.api(
            url,
            "PUT",
            &share,
            Some(json!({"id": group, "role": "editor"})),
        );
        let gone_paths: Vec<String> = gone.iter().map(|p| format!("{base}/members/{p}")).collect();
        let out_paths: Vec<String> = out
            .iter()
            .map(|p| format!("{base}/share-groups/{group}/members/{p}"))
            .collect();
        let removed = futures_util::future::join_all(
            gone_paths.iter().map(|p| mac.api(url, "DELETE", p, None)),
        );
        let taken = futures_util::future::join_all(
            out_paths.iter().map(|p| mac.api(url, "DELETE", p, None)),
        );
        let ((s, body), removed, taken) = tokio::join!(shared, removed, taken);
        assert_eq!(s, 200, "round {round}: {body}");
        for (s, body) in removed.iter().chain(&taken) {
            assert_eq!(*s, 200, "round {round}: {body}");
        }
        left_workspace.extend_from_slice(gone);
        left_group.extend_from_slice(out);
        let mut want: Vec<uuid::Uuid> = people
            .iter()
            .filter(|p| !left_workspace.contains(p) && !left_group.contains(p))
            .copied()
            .chain([*ada.as_uuid()])
            .collect();
        want.sort_unstable();
        assert_eq!(
            holders(&pool, &tree).await,
            want,
            "round {round}: who has the page"
        );

        // Taken off the page again: Ada alone.
        let (s, _) = mac
            .api(url, "DELETE", &format!("{share}/{group}"), None)
            .await;
        assert_eq!(s, 200);
        assert_eq!(
            holders(&pool, &tree).await,
            vec![*ada.as_uuid()],
            "round {round}: unshared"
        );
    }
}

/// Waits until the server has `page`.
async fn on_server(pool: &sqlx::PgPool, page: PageId) {
    eventually_async("the page on the server", || async {
        sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
            .bind(page.as_uuid())
            .fetch_one(pool)
            .await
            .unwrap()
    })
    .await;
}

async fn add_member(pool: &sqlx::PgPool, ws: WorkspaceId, user: UserId, role: &str) {
    sqlx::query("INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(ws.as_uuid())
        .bind(user.as_uuid())
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
}

/// The tree a page's document is listed in, as the database has it.
async fn listed_in(pool: &sqlx::PgPool, page: PageId) -> Option<uuid::Uuid> {
    sqlx::query_scalar("SELECT tree_id FROM documents WHERE id = $1")
        .bind(page.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Lists `page` under `parent` in `ws`'s own document and pushes that as `user`, as a changed app
/// could.
async fn list_under(state: &AppState, user: UserId, ws: WorkspaceId, page: PageId, parent: PageId) {
    use drusite_server::sync::store;
    let mut tx = state.db().as_system().await.unwrap();
    let opened = store::load(state, &mut tx, *page.as_uuid())
        .await
        .unwrap()
        .unwrap();
    let listed = drusite_crdt::Page::load_all(&opened.parts()).unwrap();
    let main = store::load(state, &mut tx, *ws.as_uuid())
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    let mut doc = drusite_crdt::Workspace::load_all(&main.parts()).unwrap();
    let before = doc.version();
    doc.place_page(
        &listed,
        Some(parent),
        "Notes",
        drusite_model::PageKind::Page,
        &[],
    )
    .unwrap();
    store::append(
        state,
        user,
        store::Writer::app(uuid::Uuid::now_v7()),
        *ws.as_uuid(),
        *ws.as_uuid(),
        &doc.export_updates(&before).unwrap(),
        uuid::Uuid::now_v7(),
    )
    .await
    .unwrap();
}

/// A page moves with the pages under it, and only those: one that an editor's change to the
/// workspace's list puts there, but is someone's private page or another workspace's, stays where
/// it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_takes_only_pages_that_are_with_the_page() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let url = &server.url;
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let salary = mac.page("Salary review", "pinkfloyd budget");
    let decoy = mac.page("Decoy", "nothing here");
    let plain = mac.page("Plain", "for everyone");
    mac.connect(url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    for page in [salary, decoy, plain] {
        on_server(&pool, page).await;
    }
    add_member(&pool, ws, bob, "editor").await;
    // Bob's own workspace, with a page.
    let mut phone = Device::new(&server.state, bob).await;
    let elsewhere = phone.page("Elsewhere", "bob's own");
    phone.connect(url, None);
    on_server(&pool, elsewhere).await;

    let base = format!("api/v1/workspaces/{ws}");
    let private = Some(json!({"to": "private"}));
    let (status, moved) = mac
        .api(
            url,
            "POST",
            &format!("{base}/pages/{salary}/move"),
            private.clone(),
        )
        .await;
    assert_eq!(status, 200, "{moved}");
    let tree: uuid::Uuid = moved["tree"].as_str().unwrap().parse().unwrap();

    // Bob lists Ada's private page under one of the workspace's, and moves that to his Private.
    list_under(&server.state, bob, ws, salary, decoy).await;
    let (status, body) = phone
        .api(
            url,
            "POST",
            &format!("{base}/pages/{decoy}/move"),
            private.clone(),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(listed_in(&pool, salary).await, Some(tree), "still Ada's");
    assert_eq!(listed_in(&pool, decoy).await, None, "nothing moved");
    assert_eq!(
        holders(&pool, &tree.to_string()).await,
        vec![*ada.as_uuid()]
    );

    // The same with a page of another workspace.
    list_under(&server.state, bob, ws, elsewhere, plain).await;
    let (status, body) = mac
        .api(
            url,
            "POST",
            &format!("{base}/pages/{plain}/move"),
            private.clone(),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(listed_in(&pool, elsewhere).await, None);
}

/// A role in one workspace says nothing about another's pages: every route that takes a workspace
/// and a page finds only that workspace's.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_found_only_in_its_own_workspace() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let url = &server.url;
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let eve = account(&server.state, "eve@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let plan = mac.page("Plan", "with a guest");
    mac.connect(url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    on_server(&pool, plan).await;
    let mut other = Device::new(&server.state, eve).await;
    let own = other.page("Eve's", "her own");
    other.connect(url, None);
    let hers = other.core.lock().unwrap().workspace_id();
    on_server(&pool, own).await;

    // Shared with a guest: a tree every member has, as an editor.
    let (status, body) = mac
        .api(
            url,
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["guest@other.test"], "role": "viewer", "page": plan})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let tree = listed_in(&pool, plan).await.unwrap();
    let rows = || async {
        sqlx::query_as::<_, (uuid::Uuid, Option<uuid::Uuid>, String)>(
            "SELECT workspace_id, user_id, role FROM page_access WHERE tree_id = $1
             ORDER BY user_id NULLS FIRST",
        )
        .bind(tree)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = rows().await;
    assert_eq!(before.len(), 2);
    let told: i64 = sqlx::query_scalar("SELECT access_version FROM users WHERE id = $1")
        .bind(ada.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();

    let base = format!("api/v1/workspaces/{hers}/pages");
    for page in [plan.to_string(), tree.to_string()] {
        for (method, path, body) in [
            ("GET", "access".to_owned(), None),
            (
                "PATCH",
                "access".to_owned(),
                Some(json!({"everyone": null})),
            ),
            (
                "PATCH",
                "access".to_owned(),
                Some(json!({"everyone": "editor"})),
            ),
            (
                "PATCH",
                format!("access/{}", eve.as_uuid()),
                Some(json!({"role": "editor"})),
            ),
            ("DELETE", format!("access/{}", eve.as_uuid()), None),
            ("DELETE", format!("access/{}", ada.as_uuid()), None),
            ("POST", "move".to_owned(), Some(json!({"to": "private"}))),
            (
                "PUT",
                "access/groups".to_owned(),
                Some(json!({"id": uuid::Uuid::now_v7(), "role": "editor"})),
            ),
            (
                "DELETE",
                format!("access/groups/{}", uuid::Uuid::now_v7()),
                None,
            ),
        ] {
            let (status, answer) = other
                .api(url, method, &format!("{base}/{page}/{path}"), body)
                .await;
            assert_eq!(status, 404, "{method} {path}: {answer}");
        }
    }
    assert_eq!(rows().await, before, "nothing about who has it changed");
    let now: i64 = sqlx::query_scalar("SELECT access_version FROM users WHERE id = $1")
        .bind(ada.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(now, told, "and nobody's connection started over");
}

/// A workspace of Ada's with a page moved to her Private, and Bob, an editor of the workspace.
struct Private {
    server: common::Server,
    ada: UserId,
    bob: UserId,
    mac: Device,
    phone: Device,
    ws: WorkspaceId,
    page: PageId,
    tree: uuid::Uuid,
}

async fn private_page(more: &[(&str, &str)]) -> Option<Private> {
    let mut config = vec![("DRUSITE__AUTH__PASSWORD__ENABLED", "true")];
    config.extend_from_slice(more);
    let server = common::serve(&config).await?;
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let mut mac = Device::new(&server.state, ada).await;
    let page = mac.page("Salary review", "pinkfloyd budget");
    mac.connect(&server.url, None);
    let ws = mac.core.lock().unwrap().workspace_id();
    on_server(&pool, page).await;
    add_member(&pool, ws, bob, "editor").await;
    let phone = Device::new(&server.state, bob).await;
    let (status, moved) = mac
        .api(
            &server.url,
            "POST",
            &format!("api/v1/workspaces/{ws}/pages/{page}/move"),
            Some(json!({"to": "private"})),
        )
        .await;
    assert_eq!(status, 200, "{moved}");
    let tree = moved["tree"].as_str().unwrap().parse().unwrap();
    Some(Private {
        server,
        ada,
        bob,
        mac,
        phone,
        ws,
        page,
        tree,
    })
}

async fn access_version(pool: &sqlx::PgPool, user: UserId) -> i64 {
    sqlx::query_scalar("SELECT access_version FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Subscribes `user` to `doc`, as their app does on connecting.
async fn subscribe(
    state: &AppState,
    user: UserId,
    doc: uuid::Uuid,
    ws: WorkspaceId,
    kind: drusite_proto::DocKind,
    tree: Option<uuid::Uuid>,
) -> Result<drusite_server::sync::store::Opened, drusite_server::sync::store::DocError> {
    use drusite_server::sync::store;
    store::open(
        state,
        user,
        store::Writer::SERVER,
        doc,
        *ws.as_uuid(),
        kind,
        &[],
        uuid::Uuid::now_v7(),
        tree,
    )
    .await
}

/// A page someone can't see answers as one that isn't there: subscribing waits for it, and says
/// nothing about who wrote in it; giving it up changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_page_says_and_changes_nothing() {
    use drusite_server::sync::store;
    let Some(p) = private_page(&[]).await else {
        return;
    };
    let state = &p.server.state;
    let pool = p.server.db.admin.pool().clone();
    let page = *p.page.as_uuid();
    let opened = subscribe(state, p.bob, page, p.ws, drusite_proto::DocKind::Page, None)
        .await
        .unwrap();
    assert!(!opened.created && opened.version.is_empty() && opened.head == 0);
    assert!(!store::visible(state, p.bob, page).await.unwrap());
    assert!(store::visible(state, p.ada, page).await.unwrap());
    let writers = |user: UserId| async move {
        let mut tx = state.db().as_user(user).await.unwrap();
        let who = store::peers_after(&mut tx, page, 0).await.unwrap();
        tx.commit().await.unwrap();
        who.len()
    };
    assert_eq!(writers(p.bob).await, 0, "not who wrote in it");
    assert!(writers(p.ada).await > 0, "Ada's history has them");

    let before = access_version(&pool, p.ada).await;
    let (status, _) = p
        .phone
        .api(
            &p.server.url,
            "DELETE",
            &format!(
                "api/v1/workspaces/{}/pages/{}/access/{}",
                p.ws,
                p.page,
                p.bob.as_uuid()
            ),
            None,
        )
        .await;
    assert_eq!(status, 404);
    assert_eq!(access_version(&pool, p.ada).await, before);
}

/// A workspace its owner deleted is nobody's, its private and shared pages too, for members and
/// guests alike; restoring it brings them back.
#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_workspace_keeps_its_shared_pages_to_itself_until_restored() {
    use drusite_proto::DocKind;
    use drusite_server::sync::store::DocError;
    let Some(p) = private_page(&[]).await else {
        return;
    };
    let (state, url) = (&p.server.state, &p.server.url);
    let pool = p.server.db.admin.pool().clone();
    // Gus, a guest, has the page as well as Bob.
    let gus = account(state, "gus@other.test").await;
    let visitor = Device::new(state, gus).await;
    sqlx::query("INSERT INTO workspace_guests (workspace_id, user_id) VALUES ($1, $2)")
        .bind(p.ws.as_uuid())
        .bind(gus.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    let base = format!("api/v1/workspaces/{}", p.ws);
    for who in [p.bob, gus] {
        let (status, body) = p
            .mac
            .api(
                url,
                "PATCH",
                &format!("{base}/pages/{}/access/{}", p.page, who.as_uuid()),
                Some(json!({"role": "editor"})),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }
    let sees = |user: UserId| async move {
        let mut tx = state.db().as_user(user).await.unwrap();
        let (role, docs): (Option<String>, i64) = sqlx::query_as(
            "SELECT drusite_tree_role($1), (SELECT count(*) FROM documents WHERE id = ANY($2))",
        )
        .bind(p.tree)
        .bind(vec![p.tree, *p.page.as_uuid()])
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        (role, docs)
    };
    let trees = format!("{base}/trees");
    for (who, device) in [(p.bob, &p.phone), (gus, &visitor)] {
        assert_eq!(sees(who).await, (Some("editor".to_owned()), 2));
        assert_eq!(device.api(url, "GET", &trees, None).await.0, 200);
    }
    let told = access_version(&pool, gus).await;

    assert_eq!(p.mac.api(url, "DELETE", &base, None).await.0, 200);
    assert!(access_version(&pool, gus).await > told, "guests hear too");
    for (who, device) in [(p.bob, &p.phone), (gus, &visitor)] {
        assert_eq!(sees(who).await, (None, 0));
        assert_eq!(device.api(url, "GET", &trees, None).await.0, 404);
        let (status, _) = device
            .api(url, "GET", &format!("{base}/pages/{}/access", p.page), None)
            .await;
        assert_eq!(status, 404);
        for (doc, kind) in [(p.tree, DocKind::Tree), (*p.page.as_uuid(), DocKind::Page)] {
            let refused = subscribe(state, who, doc, p.ws, kind, Some(p.tree)).await;
            assert!(matches!(refused, Err(DocError::Forbidden)), "{refused:?}");
        }
    }

    let (status, _) = p
        .mac
        .api(url, "POST", &format!("{base}/restore"), None)
        .await;
    assert_eq!(status, 200);
    for (who, device) in [(p.bob, &p.phone), (gus, &visitor)] {
        assert_eq!(sees(who).await, (Some("editor".to_owned()), 2));
        assert_eq!(device.api(url, "GET", &trees, None).await.0, 200);
        let back = subscribe(state, who, p.tree, p.ws, DocKind::Tree, None).await;
        assert!(back.unwrap().writable);
    }
}

/// With guests off, a page goes to members only, however it's shared; and nobody is given one by
/// their ID who isn't in the workspace at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_goes_to_an_outsider_only_as_a_guest() {
    let Some(p) = private_page(&[]).await else {
        return;
    };
    let url = &p.server.url;
    let pool = p.server.db.admin.pool().clone();
    let gus = account(&p.server.state, "gus@other.test").await;
    let base = format!("api/v1/workspaces/{}", p.ws);
    let give = |who: UserId, role: &'static str| {
        let path = format!("{base}/pages/{}/access/{}", p.page, who.as_uuid());
        let mac = &p.mac;
        async move {
            let (status, body) = mac
                .api(url, "PATCH", &path, Some(json!({ "role": role })))
                .await;
            (status, body["error"].clone())
        }
    };
    let (status, _) = give(gus, "editor").await;
    assert_eq!(status, 400, "a stranger is invited, not added");
    sqlx::query("INSERT INTO workspace_guests (workspace_id, user_id) VALUES ($1, $2)")
        .bind(p.ws.as_uuid())
        .bind(gus.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(give(gus, "editor").await.0, 200, "a guest already");

    let (status, _) = p
        .mac
        .api(
            url,
            "PATCH",
            &format!("{base}/settings"),
            Some(json!({"allowGuests": false})),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(give(gus, "viewer").await.0, 200, "less than they had");
    assert_eq!(give(gus, "editor").await.0, 403, "not more");
    assert_eq!(give(p.bob, "editor").await.0, 200, "a member");
}

/// What someone may do is read again once a request has its locks: one that was waiting when they
/// lost the page, or the workspace, does nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_that_waited_goes_by_what_is_true_now() {
    let Some(p) = private_page(&[]).await else {
        return;
    };
    let url = &p.server.url;
    let pool = p.server.db.admin.pool().clone();
    let base = format!("api/v1/workspaces/{}", p.ws);
    let access = format!("{base}/pages/{}/access", p.page);
    let carol = account(&p.server.state, "carol@example.com").await;
    add_member(&pool, p.ws, carol, "editor").await;
    let (status, made) = p
        .mac
        .api(
            url,
            "POST",
            &format!("{base}/share-groups"),
            Some(json!({"name": "Design"})),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let group = made["id"].as_str().unwrap().to_owned();
    let bobs = format!("{access}/{}", p.bob.as_uuid());
    let (status, _) = p
        .mac
        .api(url, "PATCH", &bobs, Some(json!({"role": "editor"})))
        .await;
    assert_eq!(status, 200);

    // Bob loses the page while his requests wait for its tree.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('drusite tree ' || $1::text, 0))")
        .bind(p.tree)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("DELETE FROM page_access WHERE tree_id = $1 AND user_id = $2")
        .bind(p.tree)
        .bind(p.bob.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let taken_away = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    };
    let carols = format!("{access}/{}", carol.as_uuid());
    let groups = format!("{access}/groups");
    let ((by_name, _), (by_group, _), ()) = tokio::join!(
        p.phone
            .api(url, "PATCH", &carols, Some(json!({"role": "editor"}))),
        p.phone.api(
            url,
            "PUT",
            &groups,
            Some(json!({"id": group, "role": "editor"}))
        ),
        taken_away,
    );
    assert_eq!((by_name, by_group), (403, 403));
    assert_eq!(
        holders(&pool, &p.tree.to_string()).await,
        vec![*p.ada.as_uuid()]
    );

    // Carol is removed from the workspace while Ada adds her to a group.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
        .bind(p.ws.as_uuid())
        .bind(carol.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let removed = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    };
    let into = format!("{base}/share-groups/{group}/members/{}", carol.as_uuid());
    let ((status, body), ()) = tokio::join!(p.mac.api(url, "PUT", &into, None), removed);
    assert_eq!(status, 400, "{body}");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM share_group_members")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// Someone taken out of a provider's group while a page is first shared with it doesn't keep the
/// page: the share waits for their groups to be applied, or their groups for the share.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_share_with_a_directory_group_reads_who_is_in_it_now() {
    let Some(p) = private_page(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", "http://127.0.0.1:9/"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__SCIM", "true"),
    ])
    .await
    else {
        return;
    };
    let pool = p.server.db.admin.pool().clone();
    sqlx::query(
        "INSERT INTO oidc_identities (provider, subject, user_id, email, groups)
         VALUES ('idp', 'bob', $1, 'bob@example.com', '{design}')",
    )
    .bind(p.bob.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    // Bob's groups are being applied: he has just left the group.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT pg_advisory_xact_lock_shared(hashtextextended('drusite directory shares', 0))",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE oidc_identities SET groups = '{}' WHERE user_id = $1")
        .bind(p.bob.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    let applied = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    };
    let path = format!("api/v1/workspaces/{}/pages/{}/access/groups", p.ws, p.page);
    let ((status, body), ()) = tokio::join!(
        p.mac.api(
            &p.server.url,
            "PUT",
            &path,
            Some(json!({"provider": "idp", "group": "design", "role": "editor"})),
        ),
        applied,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        holders(&pool, &p.tree.to_string()).await,
        vec![*p.ada.as_uuid()]
    );
}

/// The groups a provider's tokens named count for nothing once it deactivates the account; and
/// when it starts pushing a group, whoever it leaves out loses what the group gave.
#[tokio::test(flavor = "multi_thread")]
async fn groups_from_tokens_end_with_the_account_and_with_the_first_push() {
    use drusite_server::groups;
    let Some(p) = private_page(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", "http://127.0.0.1:9/"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__SCIM", "true"),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
    ])
    .await
    else {
        return;
    };
    let (state, url) = (&p.server.state, &p.server.url);
    let pool = p.server.db.admin.pool().clone();
    let carol = account(state, "carol@example.com").await;
    for (user, name, group) in [
        (p.ada, "ada", "admins"),
        (p.bob, "bob", "design"),
        (carol, "carol", "design"),
    ] {
        sqlx::query(
            "INSERT INTO oidc_identities (provider, subject, user_id, email, groups)
             VALUES ('idp', $2, $1, $2 || '@example.com', ARRAY[$3])",
        )
        .bind(user.as_uuid())
        .bind(name)
        .bind(group)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Carol is in the workspace through the group alone (mapped before SCIM was turned on); both
    // have the page through it.
    let base = format!("api/v1/workspaces/{}", p.ws);
    sqlx::query(
        "INSERT INTO group_mappings (id, workspace_id, provider, group_name, role, created_by)
         VALUES ($1, $2, 'idp', 'design', 'viewer', $3)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(p.ws.as_uuid())
    .bind(p.ada.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    groups::run_mappings(state).await.unwrap();
    let is_member = |user: UserId| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE user_id = $1 AND workspace_id = $2)",
            )
            .bind(user.as_uuid())
            .bind(p.ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    eventually_async("carol is in", || is_member(carol)).await;
    let (status, body) = p
        .mac
        .api(
            url,
            "PUT",
            &format!("{base}/pages/{}/access/groups", p.page),
            Some(json!({"provider": "idp", "group": "design", "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let tree = p.tree.to_string();
    let mut all = vec![*p.ada.as_uuid(), *p.bob.as_uuid(), *carol.as_uuid()];
    all.sort_unstable();
    assert_eq!(holders(&pool, &tree).await, all);

    // Deactivated at the provider, which pushes accounts and no group.
    sqlx::query(
        "INSERT INTO scim_users (provider, id, user_name, email, active, user_id)
         VALUES ('idp', $1, 'carol', 'carol@example.com', false, $2)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(carol.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    groups::apply_user(state, *carol.as_uuid()).await.unwrap();
    assert!(!is_member(carol).await, "nothing her groups gave is left");
    let mut left = vec![*p.ada.as_uuid(), *p.bob.as_uuid()];
    left.sort_unstable();
    assert_eq!(holders(&pool, &tree).await, left);

    // The mapping goes, so only the page's share concerns Bob; then the group is pushed empty.
    sqlx::query("DELETE FROM group_mappings")
        .execute(&pool)
        .await
        .unwrap();
    let (status, made) = p
        .mac
        .api(
            url,
            "POST",
            "api/v1/admin/scim/idp/tokens",
            Some(json!({"name": "Test IdP"})),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let pushed = reqwest::Client::new()
        .post(url.join("scim/v2/idp/Groups").unwrap())
        .bearer_auth(made["token"].as_str().unwrap())
        .header("content-type", "application/scim+json")
        .body(json!({"displayName": "design", "members": []}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(pushed.status(), 201);
    eventually_async("bob loses the page", || async {
        holders(&pool, &tree).await == vec![*p.ada.as_uuid()]
    })
    .await;
}
