// SPDX-License-Identifier: AGPL-3.0-or-later

//! What devices do when their server loses its data (DRU-30): wiped, set up again somewhere else,
//! or restored from an older backup. The devices are the backup then, so everything on any of them
//! has to reach the new server, and nothing on them may be deleted because it doesn't know it.
//!
//! Each device runs the apps' own supervisor over real connections; `Front` is an address whose
//! server can be swapped, as a rebuilt one takes the old one's name.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::browser::{Browser, location};
use drusite_core::account::Supervisor;
use drusite_core::api::{AccountStatus, Command, Edit, Response, SyncPhase};
use drusite_core::auth::APP_REDIRECT;
use drusite_core::trees::Section;
use drusite_core::workspaces::WorkspaceInfo;
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::{BlockKind, PageId, WorkspaceId};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::sync::watch;
use url::Url;

const WAIT: Duration = Duration::from_secs(30);
const ADA: &str = "ada@example.com";
const BOB: &str = "bob@example.com";

/// Waits until `$ok`, looking again and again; what `$say` tells is why it gave up.
macro_rules! eventually {
    ($ok:expr, $($say:tt)*) => {{
        let deadline = tokio::time::Instant::now() + WAIT;
        while !$ok {
            assert!(tokio::time::Instant::now() < deadline, $($say)*);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }};
}

/// One device running the app's supervisor.
struct Device {
    core: Arc<Mutex<Core>>,
    key: SoftwareKey,
    store_key: StoreKey,
    supervisor: Supervisor,
    status: watch::Receiver<AccountStatus>,
    dir: tempfile::TempDir,
}

fn start(
    core: &Arc<Mutex<Core>>,
    key: &SoftwareKey,
) -> (Supervisor, watch::Receiver<AccountStatus>) {
    let (tx, rx) = watch::channel(AccountStatus::signed_out(None));
    let supervisor = Supervisor::start(
        &tokio::runtime::Handle::current(),
        Arc::clone(core),
        Arc::new(key.clone()),
        "Test phone",
        move |s| {
            let _ = tx.send(s.clone());
        },
    );
    (supervisor, rx)
}

impl Device {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store_key = StoreKey::generate().unwrap();
        let core = Arc::new(Mutex::new(
            Core::open(dir.path(), &store_key, Box::new(|_| {})).unwrap(),
        ));
        let key = SoftwareKey::generate().unwrap();
        let (supervisor, status) = start(&core, &key);
        Self {
            core,
            key,
            store_key,
            supervisor,
            status,
            dir,
        }
    }

    /// Quits the app and opens it again.
    fn restart(&mut self) {
        self.supervisor.stop();
        let core = Arc::new(Mutex::new(
            Core::open(self.dir.path(), &self.store_key, Box::new(|_| {})).unwrap(),
        ));
        let (supervisor, status) = start(&core, &self.key);
        self.core = core;
        self.supervisor = supervisor;
        self.status = status;
    }

    fn phase(&self) -> SyncPhase {
        self.status.borrow().phase
    }

    /// Waits for `phase`, prodding the connection as coming to the foreground does.
    async fn until(&self, phase: SyncPhase) -> AccountStatus {
        let mut looks = 0;
        eventually!(
            {
                looks += 1;
                if looks % 40 == 0 {
                    self.supervisor.kick();
                }
                self.phase() == phase
            },
            "waited for {phase:?}, still {:?}",
            *self.status.borrow()
        );
        self.status.borrow().clone()
    }

    /// How many documents and files the server doesn't have.
    fn unsent(&self) -> usize {
        self.core.lock().unwrap().unsent().unwrap()
    }

    /// Connected, and the server has everything that's here.
    async fn synced(&self) {
        self.until(SyncPhase::Online).await;
        eventually!(
            self.phase() == SyncPhase::Online && self.unsent() == 0,
            "{} not sent, {:?}, {:?}",
            self.unsent(),
            *self.status.borrow(),
            self.workspaces()
        );
    }

    /// Signs in through the browser: signing up as `email` when `new`, else logging in.
    async fn sign_in(&self, server: &Url, email: &str, new: bool) {
        let url = self
            .supervisor
            .begin_sign_in(server.as_str(), APP_REDIRECT)
            .await
            .unwrap();
        let mut browser = Browser::new(server);
        let response = browser.get(&url).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let login = location(&response, server);
        let request = login
            .query_pairs()
            .find(|(k, _)| k == "request")
            .unwrap()
            .1
            .into_owned();
        let path = if new {
            "/api/v1/auth/password/signup"
        } else {
            "/api/v1/auth/password/login"
        };
        let (status, step) = browser
            .post(
                path,
                json!({ "email": email, "password": "correct horse battery", "name": "Ada",
                        "request": request }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{step}");
        assert_eq!(step["status"], "signed_in", "{step}");
        let next = server.join(step["next"].as_str().unwrap()).unwrap();
        let response = browser.get(&next).await;
        let callback = location(&response, server);
        assert!(callback.as_str().starts_with(APP_REDIRECT), "{callback}");
        self.supervisor.finish_sign_in(&callback).await.unwrap();
    }

    fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    fn page(&self, parent: Option<PageId>, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = self.handle(Command::CreatePage {
            parent,
            title: title.into(),
            placed: false,
        }) else {
            panic!()
        };
        if !text.is_empty() {
            self.type_text(page.id, text);
        }
        page.id
    }

    fn type_text(&self, page: PageId, text: &str) {
        let Response::Opened { view } = self.handle(Command::OpenPage { page }) else {
            panic!()
        };
        let b = view.blocks.last().unwrap();
        self.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: b.id,
                pos: u32::try_from(b.text().encode_utf16().count()).unwrap(),
                text: text.into(),
            }],
        });
        self.handle(Command::ClosePage { page });
    }

    fn text(&self, page: PageId) -> Option<String> {
        let mut core = self.core.lock().unwrap();
        let Ok(Response::Opened { view }) = core.handle(Command::OpenPage { page }) else {
            return None;
        };
        core.handle(Command::ClosePage { page }).unwrap();
        let texts: Vec<String> = view.blocks.iter().map(drusite_model::Block::text).collect();
        Some(texts.join("|"))
    }

    /// Whether this device has anything of `page`, listed or not.
    fn holds(&self, page: PageId) -> bool {
        let id = page.to_string();
        let core = self.core.lock().unwrap();
        core.sync_status().unwrap().iter().any(|d| d.doc == id)
    }

    /// Every page's title and text; a page whose text isn't here yet says so.
    fn all(&self) -> BTreeMap<String, String> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        pages
            .into_iter()
            .map(|p| {
                let text = self.text(p.id).unwrap_or_else(|| "<not here>".into());
                (p.title, text)
            })
            .collect()
    }

    /// Waits until this device shows exactly what `other` does.
    async fn same_as(&self, other: &Self) {
        eventually!(
            self.all() == other.all(),
            "{:?}\nisn't\n{:?}",
            self.all(),
            other.all()
        );
    }

    fn attach(&self, page: PageId, bytes: &[u8]) -> String {
        let Response::Attachment { kind } = self.handle(Command::AddAttachment {
            name: "pic.png".into(),
            mime: "image/png".into(),
            data: STANDARD.encode(bytes),
        }) else {
            panic!()
        };
        let BlockKind::Attachment { blob, .. } = kind.clone() else {
            panic!()
        };
        self.handle(Command::OpenPage { page });
        self.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertBlock { after: None, kind }],
        });
        self.handle(Command::ClosePage { page });
        blob
    }

    /// An attachment, fetched from the server if it isn't here.
    async fn file(&self, blob: &str) -> Vec<u8> {
        let read = || {
            let read = Command::ReadAttachment { blob: blob.into() };
            match self.core.lock().unwrap().handle(read) {
                Ok(Response::AttachmentData { data }) => Some(STANDARD.decode(data).unwrap()),
                _ => None,
            }
        };
        eventually!(read().is_some(), "the file {blob} didn't come");
        read().unwrap()
    }

    fn ws(&self) -> WorkspaceId {
        self.core.lock().unwrap().workspace_id()
    }

    fn new_workspace(&self, name: &str, encrypted: bool) -> WorkspaceId {
        self.handle(Command::CreateWorkspace {
            name: name.into(),
            icon: String::new(),
            encrypted,
        });
        self.ws()
    }

    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        self.core.lock().unwrap().list_workspaces().unwrap()
    }

    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
        self.supervisor
            .api(method, path, body.map(|b| b.to_string()).as_deref())
            .await
    }

    /// Moves a page to the person's private pages, and waits until this device has it there.
    async fn make_private(&self, page: PageId) {
        self.api(
            "POST",
            &format!("ws/pages/{page}/move"),
            Some(json!({"to": "private"})),
        )
        .await
        .unwrap();
        eventually!(
            {
                let Response::Pages { pages } = self.handle(Command::ListPages) else {
                    panic!()
                };
                pages
                    .iter()
                    .any(|p| p.id == page && p.section == Section::Private)
            },
            "the page isn't private here yet"
        );
        self.synced().await;
    }
}

/// One address, whose server can be swapped (or gone): connections die with the old one.
struct Front {
    url: Url,
    to: watch::Sender<Option<SocketAddr>>,
}
impl Front {
    async fn new() -> Self {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!(
            "http://localhost:{}/",
            l.local_addr().unwrap().port()
        ))
        .unwrap();
        let (to, rx) = watch::channel(None::<SocketAddr>);
        tokio::spawn(async move {
            loop {
                let Ok((mut c, _)) = l.accept().await else {
                    continue;
                };
                let mut rx = rx.clone();
                tokio::spawn(async move {
                    let Some(addr) = *rx.borrow_and_update() else {
                        return;
                    };
                    let Ok(mut s) = tokio::net::TcpStream::connect(addr).await else {
                        return;
                    };
                    tokio::select! { _ = tokio::io::copy_bidirectional(&mut c, &mut s) => {}, _ = rx.changed() => {} }
                });
            }
        });
        Self { url, to }
    }
    fn point(&self, s: Option<&Url>) {
        self.to
            .send_replace(s.map(|u| SocketAddr::from(([127, 0, 0, 1], u.port().unwrap()))));
    }
    /// A new server with no data at this address. None without a test database.
    async fn fresh(&self, more: &[(&str, &str)]) -> Option<common::Server> {
        let mut o = password_server();
        o.push(("DRUSITE__PUBLIC_URL", self.url.as_str()));
        o.extend_from_slice(more);
        let s = common::serve(&o).await?;
        self.point(Some(&s.url));
        Some(s)
    }
}

fn password_server() -> Vec<(&'static str, &'static str)> {
    vec![
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
    ]
}

async fn count(s: &common::Server, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap()
}

/// Makes `email` a member of `ws`.
async fn add_member(s: &common::Server, ws: WorkspaceId, email: &str, role: &str) {
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role)
         SELECT $1, id, $3 FROM users WHERE email = $2",
    )
    .bind(ws.as_uuid())
    .bind(email)
    .bind(role)
    .execute(s.db.admin.pool())
    .await
    .unwrap();
}

/// A second server on a copy of `s`'s database as it is now: a backup.
async fn backup(s: &common::Server) -> String {
    let db: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    let copy = format!("{db}_bak");
    let url = std::env::var("DRUSITE_TEST_DATABASE_URL").unwrap();
    let root = sqlx::PgPool::connect(&url).await.unwrap();
    for q in [
        format!("ALTER DATABASE {db} ALLOW_CONNECTIONS false"),
        format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname='{db}'"),
        format!("CREATE DATABASE {copy} TEMPLATE {db} OWNER drusite_test"),
        format!("ALTER DATABASE {db} ALLOW_CONNECTIONS true"),
    ] {
        for _ in 0..20 {
            if sqlx::query(sqlx::AssertSqlSafe(q.clone()))
                .execute(&root)
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    // The server listens for changes again: what's announced before that reaches nobody.
    let listening = "SELECT count(*) FROM pg_stat_activity WHERE query LIKE 'LISTEN %'
                     AND datname = current_database()";
    eventually!(count(s, listening).await > 0, "the server isn't listening");
    s.db.app_url.replace(&db, &copy)
}
async fn restore(f: &Front, s: &common::Server, url: &str) -> drusite_server::app::AppState {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let keys = s._keys.path().join("master-keys");
    let mut o = password_server();
    o.push(("DRUSITE__PUBLIC_URL", f.url.as_str()));
    o.push(("DRUSITE__KEYS__PATH", keys.to_str().unwrap()));
    let (config, dir) = common::config(url, &o);
    std::mem::forget(dir);
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(url)
        .await
        .unwrap();
    let (state, _) = common::state(config, drusite_server::db::Db::from_pool(pool));
    let app = drusite_server::app::router(state.clone());
    drusite_server::sync::Hub::spawn_workers(&state);
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    f.point(Some(
        &Url::parse(&format!("http://localhost:{port}/")).unwrap(),
    ));
    state
}

async fn e2ee_setup(d: &Device) {
    let keys = d
        .api("GET", "api/v1/account/keys?since=0", None)
        .await
        .unwrap();
    let Response::E2eeSetUp { body, .. } = d.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().into(),
        device: keys["thisDevice"].as_str().unwrap().into(),
        reset_from: None,
    }) else {
        panic!()
    };
    d.api(
        "POST",
        "api/v1/account/keys",
        Some(serde_json::from_str(&body).unwrap()),
    )
    .await
    .unwrap();
    let keys = d
        .api("GET", "api/v1/account/keys?since=0", None)
        .await
        .unwrap()
        .to_string();
    d.handle(Command::E2eeSync { keys });
}
async fn readable(s: &common::Server, title: &str) -> bool {
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM workspaces")
        .fetch_all(s.db.admin.pool())
        .await
        .unwrap();
    for ws in ids {
        let mut tx = s.state.db().as_system().await.unwrap();
        if let Ok(Some(o)) = drusite_server::sync::store::load(&s.state, &mut tx, ws).await
            && let Ok(w) = drusite_crdt::Workspace::load_all(&o.parts())
            && w.pages().unwrap().iter().any(|p| p.title == title)
        {
            return true;
        }
    }
    false
}

/// Every kind of thing a device keeps goes up to a new server at another address, from a device
/// that was signed out of the old one, and a new device gets it all.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_server_gets_everything_from_one_device() {
    let old = Front::new().await;
    let Some(_s1) = old.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    let a = mac.page(None, "Alpha", "alpha text");
    let b = mac.page(Some(a), "Beta child", "beta text");
    mac.page(Some(b), "Gamma grandchild", "gamma text");
    let blob = mac.attach(a, &vec![7; 300_000]);
    let t = mac.page(None, "Trashed", "trash text");
    mac.handle(Command::DeletePage { page: t });
    mac.handle(Command::CreateDatabase {
        parent: None,
        title: "Tasks".into(),
        inline: false,
        template: drusite_core::database::Template::Tasks,
        placed: false,
    });
    mac.handle(Command::OpenJournalDay {
        date: "2026-12-20".parse().unwrap(),
    });
    mac.handle(Command::CreateCanvas {
        parent: None,
        title: "Board".into(),
        placed: false,
    });
    mac.sign_in(&old.url, ADA, true).await;
    mac.synced().await;

    old.point(None);
    mac.supervisor.sign_out().await.unwrap();
    mac.type_text(a, " and signed out");
    mac.page(None, "Made signed out", "x");
    assert!(mac.unsent() > 0);
    let before = mac.all();

    let new = Front::new().await;
    let Some(_s2) = new.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&new.url, "other@example.org", true).await;
    mac.synced().await;
    assert_eq!(mac.all(), before);

    let phone = Device::new();
    phone.sign_in(&new.url, "other@example.org", false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 300_000);
    assert_eq!(phone.handle(Command::Trash), mac.handle(Command::Trash));
    let versions = |d: &Device| {
        let Response::History { history } = d.handle(Command::PageHistory { page: a, window: 0 })
        else {
            panic!()
        };
        history.versions.len()
    };
    assert_eq!(versions(&phone), versions(&mac));
}

/// Two devices, each with something the other never saw, meet again on a new server, whichever
/// signs in first and whether or not it has the old one's address; and go on in step.
async fn two_devices(same_address: bool, phone_first: bool) {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let a = mac.page(None, "Shared", "base");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    phone.synced().await;

    // The Mac is off. The phone goes on, with the server and then without.
    mac.supervisor.stop();
    phone.type_text(a, " phone");
    phone.page(None, "Phone page", "from the phone");
    phone.synced().await;
    f.point(None);
    phone.page(None, "Phone page, never synced", "too");

    let other = Front::new().await;
    let at = if same_address { &f } else { &other };
    let Some(_s2) = at.fresh(&[]).await else {
        return;
    };
    mac.restart();
    mac.page(None, "Mac page, never synced", "from the Mac");
    for d in [&mac, &phone] {
        if same_address {
            // It says why; an app just started is signed out, without a word, until it has tried.
            eventually!(
                d.status
                    .borrow()
                    .message
                    .as_deref()
                    .is_some_and(|m| m.contains("no longer accepts this device's sign-in")),
                "{:?}",
                *d.status.borrow()
            );
        } else {
            d.supervisor.sign_out().await.unwrap();
        }
    }
    let (first, second) = if phone_first {
        (&phone, &mac)
    } else {
        (&mac, &phone)
    };
    first.sign_in(&at.url, ADA, true).await;
    first.synced().await;
    second.sign_in(&at.url, ADA, false).await;
    second.synced().await;
    let want = [
        "Mac page, never synced",
        "Phone page",
        "Phone page, never synced",
        "Shared",
    ];
    eventually!(
        mac.all().keys().eq(want) && mac.all() == phone.all(),
        "{:?} and {:?}",
        mac.all(),
        phone.all()
    );
    assert_eq!(mac.text(a).unwrap(), "base phone");

    mac.type_text(a, " again");
    phone.same_as(&mac).await;
    phone.type_text(a, " and back");
    mac.same_as(&phone).await;
    let third = Device::new();
    third.sign_in(&at.url, ADA, false).await;
    third.same_as(&mac).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_the_same_address_older_first() {
    two_devices(true, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_the_same_address_newer_first() {
    two_devices(true, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_a_new_address_older_first() {
    two_devices(false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_at_a_new_address_newer_first() {
    two_devices(false, true).await;
}

/// Signed in with an account that isn't in the workspace, which someone else brought back first (or
/// which was never lost): the device keeps its copy, says so, and goes on when it's let in.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_isnt_in_the_workspace_costs_no_notes() {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    mac.page(None, "Alpha", "a");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    f.point(None);
    phone.page(None, "Never synced", "precious");
    let Some(s2) = f.fresh(&[]).await else {
        return;
    };
    for d in [&mac, &phone] {
        d.until(SyncPhase::SignedOut).await;
    }
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let before = phone.all();
    phone.sign_in(&f.url, BOB, true).await;
    let status = phone.until(SyncPhase::Failed).await;
    assert_eq!(
        status.message.as_deref(),
        Some(drusite_core::sync::NOT_YOURS)
    );
    assert_eq!(phone.all(), before);

    add_member(&s2, mac.ws(), BOB, "editor").await;
    phone.supervisor.kick();
    phone.synced().await;
    mac.same_as(&phone).await;
    assert!(mac.all().contains_key("Never synced"));
}

/// Someone taken out of a workspace, or whose workspace was deleted, still loses their copy: that
/// the server knows about.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_removed_still_loses_their_copy() {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let own = bob.ws();
    let open = async |ws: WorkspaceId| {
        eventually!(
            bob.workspaces().iter().any(|w| w.id == ws),
            "{:?}",
            bob.workspaces()
        );
        bob.handle(Command::SwitchWorkspace { workspace: ws });
        eventually!(
            bob.ws() == ws && bob.all().contains_key("Team page"),
            "{:?}",
            bob.all()
        );
        bob.synced().await;
    };
    let gone = async |ws: WorkspaceId| {
        bob.supervisor.kick();
        eventually!(
            bob.workspaces().iter().all(|w| w.id != ws),
            "{:?}",
            bob.workspaces()
        );
    };

    // Removed.
    let ws = ada.ws();
    add_member(&s, ws, BOB, "editor").await;
    bob.supervisor.kick();
    open(ws).await;
    let bobs: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(BOB)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    ada.api("DELETE", &format!("ws/members/{bobs}"), None)
        .await
        .unwrap();
    gone(ws).await;
    assert_ne!(bob.ws(), ws);

    // Deleted for good while Bob was away: not lost, so his device doesn't bring it back.
    add_member(&s, ws, BOB, "editor").await;
    bob.supervisor.kick();
    open(ws).await;
    f.point(None);
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
        .bind(ws.as_uuid())
        .execute(s.db.admin.pool())
        .await
        .unwrap();
    f.point(Some(&s.url));
    gone(ws).await;
    assert!(bob.workspaces().iter().any(|w| w.id == own));
    assert_eq!(
        count(&s, "SELECT count(*) FROM workspaces").await,
        1,
        "only Bob's own is left"
    );
}

/// Whoever signs in first brings a workspace back as its owner. Its old owner, second, isn't in it
/// and keeps their copy.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_to_come_back_owns_the_workspace() {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let ws = ada.ws();
    add_member(&s1, ws, BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ws),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace { workspace: ws });
    eventually!(bob.all() == ada.all(), "{:?}", bob.all());
    f.point(None);
    ada.page(None, "Ada offline", "never synced");
    let Some(s2) = f.fresh(&[]).await else {
        return;
    };
    for d in [&ada, &bob] {
        d.until(SyncPhase::SignedOut).await;
    }
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let members: Vec<(String, String)> = sqlx::query_as(
        "SELECT u.email, m.role FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1",
    )
    .bind(ws.as_uuid())
    .fetch_all(s2.db.admin.pool())
    .await
    .unwrap();
    assert_eq!(members, [(BOB.to_owned(), "owner".to_owned())]);

    let before = ada.all();
    ada.sign_in(&f.url, ADA, true).await;
    ada.until(SyncPhase::Failed).await;
    assert_eq!(ada.all(), before);
}

/// Every workspace on the device goes up, not only the open one, each with its own files, and is
/// in the account's list without another connection.
#[tokio::test(flavor = "multi_thread")]
async fn every_workspace_goes_up_with_its_own_files() {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    let mut files = Vec::new();
    let mut add = |ws: WorkspaceId, n: u8| {
        let page = mac.page(None, &format!("Page {n}"), "text");
        files.push((
            ws.to_string(),
            mac.attach(page, &vec![n; 1000 + usize::from(n)]),
        ));
    };
    let personal = mac.ws();
    add(personal, 1);
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    add(mac.new_workspace("Work", false), 2);
    add(mac.new_workspace("Family", false), 3);
    mac.synced().await;
    mac.handle(Command::SwitchWorkspace {
        workspace: personal,
    });
    f.point(None);
    mac.supervisor.sign_out().await.unwrap();

    let g = Front::new().await;
    let Some(s2) = g.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&g.url, ADA, true).await;
    mac.synced().await;
    assert_eq!(mac.ws(), personal);
    let mut there: Vec<(String, i64)> =
        sqlx::query_as("SELECT workspace_id::text, size FROM attachments")
            .fetch_all(s2.db.admin.pool())
            .await
            .unwrap();
    there.sort();
    let mut want: Vec<(String, i64)> = files
        .iter()
        .zip([1001, 1002, 1003])
        .map(|((ws, _), size)| (ws.clone(), size))
        .collect();
    want.sort();
    assert_eq!(there, want);
    let mine = mac.workspaces();
    assert_eq!(mine.len(), 3, "{mine:?}");
    assert!(
        mine.iter().all(|w| w.role.as_deref() == Some("owner")),
        "{mine:?}"
    );

    let phone = Device::new();
    phone.sign_in(&g.url, ADA, false).await;
    phone.synced().await;
    for (ws, blob) in &files {
        phone.handle(Command::SwitchWorkspace {
            workspace: ws.parse().unwrap(),
        });
        phone.file(blob).await;
    }
}

/// An end-to-end encrypted workspace never goes up readable. It waits, and says why, until the
/// account has keys on the new server, then goes up sealed.
async fn encrypted(same_address: bool, new_workspaces: &str) {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let mac = Device::new();
    mac.sign_in(&f.url, ADA, true).await;
    mac.until(SyncPhase::Online).await;
    e2ee_setup(&mac).await;
    // A server that only has encrypted workspaces doesn't take one that isn't.
    let plain = new_workspaces != "encrypted";
    if plain {
        mac.page(None, "Not a secret", "plain");
        mac.synced().await;
    }
    let ws = mac.new_workspace("Secrets", true);
    let page = mac.page(None, "Rhubarb plans", "marmalade");
    mac.synced().await;
    let sealed = "SELECT count(*) FROM documents WHERE encrypted";
    assert_eq!(count(&s1, sealed).await, 2);

    f.point(None);
    let g = Front::new().await;
    let at = if same_address { &f } else { &g };
    let more = [("DRUSITE__E2EE__NEW_WORKSPACES", new_workspaces)];
    let Some(s2) = at.fresh(&more).await else {
        return;
    };
    if same_address {
        mac.until(SyncPhase::SignedOut).await;
    } else {
        mac.supervisor.sign_out().await.unwrap();
    }
    mac.sign_in(&at.url, ADA, true).await;
    eventually!(
        mac.status.borrow().message.as_deref() == Some(drusite_core::sync::NO_KEYS),
        "{:?}",
        *mac.status.borrow()
    );
    // The other one doesn't wait for it.
    if plain {
        eventually!(
            readable(&s2, "Not a secret").await,
            "the other workspace didn't go up"
        );
    }
    let there = count(&s2, "SELECT count(*) FROM workspaces").await;
    assert_eq!(there, i64::from(plain));
    assert!(!readable(&s2, "Rhubarb plans").await);
    assert_eq!(mac.text(page).unwrap(), "marmalade");
    assert!(mac.workspaces().iter().any(|w| w.id == ws && w.encrypted));

    e2ee_setup(&mac).await;
    mac.synced().await;
    assert_eq!(mac.status.borrow().message, None);
    assert_eq!(count(&s2, sealed).await, 2);
    assert!(!readable(&s2, "Rhubarb plans").await);
    assert_eq!(mac.text(page).unwrap(), "marmalade");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_at_a_new_address() {
    encrypted(false, "ask").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_at_the_same_address() {
    encrypted(true, "ask").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_waits_for_keys_on_an_encrypted_only_server() {
    encrypted(false, "encrypted").await;
}

/// Private pages come back private, their Markdown files stay, and nothing is lost over later
/// connections and restarts.
async fn private_pages(same_address: bool) {
    let f = Front::new().await;
    let Some(_s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let diary = mac.page(None, "Diary", "private text");
    mac.page(Some(diary), "Diary child", "child text");
    mac.page(None, "Public page", "pub");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    mac.make_private(diary).await;
    let folder = tempfile::tempdir().unwrap();
    mac.core
        .lock()
        .unwrap()
        .set_bridge_folder(Some(folder.path()))
        .unwrap();
    let before = mac.all();
    assert_eq!(before.len(), 3);

    f.point(None);
    let g = Front::new().await;
    let at = if same_address { &f } else { &g };
    let Some(s2) = at.fresh(&[]).await else {
        return;
    };
    if same_address {
        mac.until(SyncPhase::SignedOut).await;
    } else {
        mac.supervisor.sign_out().await.unwrap();
    }
    mac.sign_in(&at.url, ADA, true).await;
    mac.synced().await;
    for _ in 0..2 {
        mac.restart();
        mac.synced().await;
        assert_eq!(mac.all(), before);
    }
    assert_eq!(
        count(&s2, "SELECT count(*) FROM documents WHERE kind = 'tree'").await,
        1
    );
    let round = mac.core.lock().unwrap().bridge_sync().unwrap();
    assert_eq!(round.trashed, 0);
    assert!(folder.path().join("Diary/Diary child.md").is_file());

    let phone = Device::new();
    phone.sign_in(&at.url, ADA, false).await;
    phone.same_as(&mac).await;
    // Still nobody else's.
    let bob = Device::new();
    bob.sign_in(&at.url, BOB, true).await;
    bob.synced().await;
    add_member(&s2, mac.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == mac.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: mac.ws(),
    });
    eventually!(bob.all().contains_key("Public page"), "{:?}", bob.all());
    bob.synced().await;
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());
}

#[tokio::test(flavor = "multi_thread")]
async fn private_pages_come_back_at_a_new_address() {
    private_pages(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn private_pages_come_back_at_the_same_address() {
    private_pages(true).await;
}

/// The server is restored from a backup: what was made, changed or made private since is still on
/// a device, and goes up again.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_backup_gets_what_came_after_it() {
    let f = Front::new().await;
    let Some(s1) = f.fresh(&[]).await else {
        return;
    };
    let mut mac = Device::new();
    let a = mac.page(None, "Alpha", "a");
    mac.sign_in(&f.url, ADA, true).await;
    mac.synced().await;
    let copy = backup(&s1).await;
    mac.until(SyncPhase::Online).await;
    mac.type_text(a, " after");
    let made = mac.page(None, "Made after", "new");
    let blob = mac.attach(made, &[5; 5000]);
    let private = mac.page(None, "Private after", "p");
    mac.synced().await;
    mac.make_private(private).await;
    let before = mac.all();

    let restored = restore(&f, &s1, &copy).await;
    mac.supervisor.kick();
    // Its sign-in was refreshed since the backup, so the restored server may not know it.
    eventually!(
        {
            if mac.phase() != SyncPhase::Online {
                mac.supervisor.kick();
            }
            matches!(mac.phase(), SyncPhase::Online | SyncPhase::SignedOut)
        },
        "{:?}",
        *mac.status.borrow()
    );
    if mac.phase() == SyncPhase::SignedOut {
        mac.sign_in(&f.url, ADA, false).await;
    }
    eventually!(
        {
            let mut tx = restored.db().as_system().await.unwrap();
            let files: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
            files == 1
        },
        "the file didn't go up again"
    );
    mac.synced().await;
    assert_eq!(mac.all(), before);

    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 5000);
    mac.restart();
    mac.type_text(a, " again");
    mac.synced().await;
    phone.same_as(&mac).await;
    assert_eq!(mac.text(a).unwrap(), "a after again");
}

/// A connection that keeps breaking, and an app that quits, in the middle of sending everything
/// to a new server: it all gets there.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_cut_off_again_and_again_finishes() {
    let f = Front::new().await;
    let mut mac = Device::new();
    for i in 0..150 {
        mac.page(None, &format!("Page {i:03}"), &"lorem ipsum ".repeat(40));
    }
    let big = mac.page(None, "Big file", "");
    let blob = mac.attach(big, &vec![9; 4_000_000]);
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    mac.sign_in(&f.url, ADA, true).await;
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        f.point(None);
        tokio::time::sleep(Duration::from_millis(100)).await;
        f.point(Some(&s.url));
        mac.supervisor.kick();
    }
    mac.restart();
    mac.synced().await;
    let phone = Device::new();
    phone.sign_in(&f.url, ADA, false).await;
    phone.same_as(&mac).await;
    assert_eq!(phone.file(&blob).await.len(), 4_000_000);
}

/// Ends the connection `s` listens for changes on, and keeps it from listening again while `f` runs:
/// PostgreSQL restarted, as this server sees it. What's announced meanwhile is lost to it.
async fn while_not_listening(s: &common::Server, listener: i32, f: impl Future<Output = ()>) {
    let pool = s.state.db().pool();
    let mut held = Vec::new();
    while let Some(c) = pool.try_acquire() {
        held.push(c);
    }
    // First in line for the place the listener leaves.
    let last = tokio::spawn({
        let pool = pool.clone();
        async move { pool.acquire().await.unwrap() }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    sqlx::query("SELECT pg_terminate_backend($1)")
        .bind(listener)
        .execute(s.db.admin.pool())
        .await
        .unwrap();
    held.push(last.await.unwrap());
    f.await;
    drop(held);
}

/// The database connections servers listen on.
async fn listeners(s: &common::Server) -> Vec<i32> {
    sqlx::query_scalar(
        "SELECT pid FROM pg_stat_activity WHERE query LIKE 'LISTEN %' AND datname = current_database()",
    )
    .fetch_all(s.db.admin.pool())
    .await
    .unwrap()
}

/// What changed while a server couldn't hear of it (PostgreSQL restarted) reaches its devices once it
/// listens again, without connecting again by hand: new writing, and a page made private. Those whose
/// access didn't change stay connected.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_missed_while_the_database_was_away() {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    eventually!(listeners(&s).await.len() == 1, "the server isn't listening");
    let first = listeners(&s).await[0];
    // Another node of the same deployment, with its own connections to the database: Ada's.
    let g = Front::new().await;
    restore(&g, &s, &s.db.app_url).await;
    eventually!(
        listeners(&s).await.len() == 2,
        "the other node isn't listening"
    );
    let adas = *listeners(&s).await.iter().find(|p| **p != first).unwrap();

    let ada = Device::new();
    let plan = ada.page(None, "Plan", "one");
    ada.page(None, "Team page", "t");
    ada.sign_in(&g.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    add_member(&s, ada.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ada.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: ada.ws(),
    });
    bob.synced().await;
    bob.same_as(&ada).await;
    let phases = Arc::new(Mutex::new(Vec::new()));
    tokio::spawn({
        let (mut status, phases) = (bob.status.clone(), Arc::clone(&phases));
        async move {
            while status.changed().await.is_ok() {
                phases.lock().unwrap().push(status.borrow().phase);
            }
        }
    });

    // New writing: Bob's device gets it, on the connection it has.
    while_not_listening(&s, first, async {
        ada.type_text(plan, " two");
        ada.synced().await;
    })
    .await;
    bob.same_as(&ada).await;
    assert!(
        phases
            .lock()
            .unwrap()
            .iter()
            .all(|p| *p == SyncPhase::Online),
        "connected again for nothing: {phases:?}"
    );

    // A page made private.
    eventually!(
        listeners(&s).await.len() == 2,
        "the server isn't listening again"
    );
    let first = *listeners(&s).await.iter().find(|p| **p != adas).unwrap();
    while_not_listening(&s, first, async {
        ada.make_private(plan).await;
        assert!(bob.all().contains_key("Plan"));
    })
    .await;
    eventually!(!bob.holds(plan), "Bob's device kept the page");
    bob.synced().await;
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());

    // Bob taken out: no document says so, only the notice that's lost.
    eventually!(
        listeners(&s).await.len() == 2,
        "the server isn't listening again"
    );
    let first = *listeners(&s).await.iter().find(|p| **p != adas).unwrap();
    let bobs: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(BOB)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap();
    while_not_listening(&s, first, async {
        ada.api("DELETE", &format!("ws/members/{bobs}"), None)
            .await
            .unwrap();
        assert!(bob.workspaces().iter().any(|w| w.id == ada.ws()));
    })
    .await;
    eventually!(
        bob.workspaces().iter().all(|w| w.id != ada.ws()),
        "{:?}",
        bob.workspaces()
    );
}

/// A device that was away while a page it had was made private keeps nothing of it once it's back.
/// `another_open`: Bob wrote in it before that, and has his own workspace open when he's back.
async fn made_private_while_away(another_open: bool) {
    let f = Front::new().await;
    let Some(s) = f.fresh(&[]).await else {
        return;
    };
    let ada = Device::new();
    let plan = ada.page(None, "Plan", "one");
    ada.page(None, "Team page", "t");
    ada.sign_in(&f.url, ADA, true).await;
    ada.synced().await;
    let bob = Device::new();
    bob.page(None, "Bob's page", "b");
    bob.sign_in(&f.url, BOB, true).await;
    bob.synced().await;
    let own = bob.ws();
    add_member(&s, ada.ws(), BOB, "editor").await;
    bob.supervisor.kick();
    eventually!(
        bob.workspaces().iter().any(|w| w.id == ada.ws()),
        "{:?}",
        bob.workspaces()
    );
    bob.handle(Command::SwitchWorkspace {
        workspace: ada.ws(),
    });
    bob.synced().await;
    bob.same_as(&ada).await;

    bob.supervisor.stop();
    if another_open {
        bob.type_text(plan, " more");
        bob.handle(Command::SwitchWorkspace { workspace: own });
    }
    ada.make_private(plan).await;
    let (supervisor, status) = start(&bob.core, &bob.key);
    if another_open {
        eventually!(status.borrow().phase == SyncPhase::Online, "not online");
        // His edit is offered, and refused.
        tokio::time::sleep(Duration::from_secs(1)).await;
        bob.handle(Command::SwitchWorkspace {
            workspace: ada.ws(),
        });
        supervisor.kick();
    }
    eventually!(
        status.borrow().phase == SyncPhase::Online && !bob.holds(plan),
        "Bob's device kept the page: {:?}",
        bob.all()
    );
    eventually!(bob.unsent() == 0, "{} not sent", bob.unsent());
    assert_eq!(bob.all().len(), 1, "{:?}", bob.all());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_made_private_while_away_leaves_nothing() {
    made_private_while_away(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_made_private_while_away_leaves_nothing_in_a_workspace_that_isnt_open() {
    made_private_while_away(true).await;
}
