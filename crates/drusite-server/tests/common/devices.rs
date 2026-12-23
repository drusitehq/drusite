// SPDX-License-Identifier: AGPL-3.0-or-later

//! Devices for tests: each runs the apps' own supervisor over real connections. [`Front`] is an
//! address whose server can be swapped or gone, as a rebuilt one takes the old one's name.

#![allow(dead_code, unreachable_pub, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use drusite_core::account::Supervisor;
use drusite_core::api::{AccountStatus, Command, Edit, Event, Response, SyncPhase};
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

use crate::common::browser::{Browser, location};

pub const WAIT: Duration = Duration::from_secs(30);
pub const ADA: &str = "ada@example.com";
pub const BOB: &str = "bob@example.com";

/// Waits until `$ok`, looking again and again; what `$say` tells is why it gave up.
macro_rules! eventually {
    ($ok:expr, $($say:tt)*) => {{
        let deadline = tokio::time::Instant::now() + $crate::devices::WAIT;
        while !$ok {
            assert!(tokio::time::Instant::now() < deadline, $($say)*);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }};
}
pub(crate) use eventually;

/// One device running the app's supervisor.
pub struct Device {
    pub core: Arc<Mutex<Core>>,
    pub key: SoftwareKey,
    pub store_key: StoreKey,
    pub supervisor: Supervisor,
    pub status: watch::Receiver<AccountStatus>,
    pub dir: tempfile::TempDir,
    pub events: Arc<Mutex<Vec<Event>>>,
}

pub fn start(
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

/// Keeps what a core tells the UI.
fn listen(events: &Arc<Mutex<Vec<Event>>>) -> Box<dyn Fn(Event) + Send> {
    let events = Arc::clone(events);
    Box::new(move |e| events.lock().unwrap().push(e))
}

impl Device {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store_key = StoreKey::generate().unwrap();
        let events = Arc::default();
        let core = Arc::new(Mutex::new(
            Core::open(dir.path(), &store_key, listen(&events)).unwrap(),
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
            events,
        }
    }

    /// Quits the app and opens it again.
    pub fn restart(&mut self) {
        self.supervisor.stop();
        let core = Arc::new(Mutex::new(
            Core::open(self.dir.path(), &self.store_key, listen(&self.events)).unwrap(),
        ));
        let (supervisor, status) = start(&core, &self.key);
        self.core = core;
        self.supervisor = supervisor;
        self.status = status;
    }

    pub fn phase(&self) -> SyncPhase {
        self.status.borrow().phase
    }

    /// Waits for `phase`, prodding the connection as coming to the foreground does.
    pub async fn until(&self, phase: SyncPhase) -> AccountStatus {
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
    pub fn unsent(&self) -> usize {
        self.core.lock().unwrap().unsent().unwrap()
    }

    /// Connected, and the server has everything that's here.
    pub async fn synced(&self) {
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
    pub async fn sign_in(&self, server: &Url, email: &str, new: bool) {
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

    pub fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    pub fn page(&self, parent: Option<PageId>, title: &str, text: &str) -> PageId {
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

    pub fn type_text(&self, page: PageId, text: &str) {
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

    pub fn text(&self, page: PageId) -> Option<String> {
        let mut core = self.core.lock().unwrap();
        let Ok(Response::Opened { view }) = core.handle(Command::OpenPage { page }) else {
            return None;
        };
        core.handle(Command::ClosePage { page }).unwrap();
        let texts: Vec<String> = view.blocks.iter().map(drusite_model::Block::text).collect();
        Some(texts.join("|"))
    }

    /// Whether this device has anything of `page`, listed or not.
    pub fn holds(&self, page: PageId) -> bool {
        let id = page.to_string();
        let core = self.core.lock().unwrap();
        core.sync_status().unwrap().iter().any(|d| d.doc == id)
    }

    /// Every page's title and text; a page whose text isn't here yet says so.
    pub fn all(&self) -> BTreeMap<String, String> {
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
    pub async fn same_as(&self, other: &Self) {
        eventually!(
            self.all() == other.all(),
            "{:?}\nisn't\n{:?}",
            self.all(),
            other.all()
        );
    }

    pub fn attach(&self, page: PageId, bytes: &[u8]) -> String {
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
    pub async fn file(&self, blob: &str) -> Vec<u8> {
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

    pub fn ws(&self) -> WorkspaceId {
        self.core.lock().unwrap().workspace_id()
    }

    pub fn new_workspace(&self, name: &str, encrypted: bool) -> WorkspaceId {
        self.handle(Command::CreateWorkspace {
            name: name.into(),
            icon: String::new(),
            encrypted,
        });
        self.ws()
    }

    pub fn workspaces(&self) -> Vec<WorkspaceInfo> {
        self.core.lock().unwrap().list_workspaces().unwrap()
    }

    pub async fn api(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        self.supervisor
            .api(method, path, body.map(|b| b.to_string()).as_deref())
            .await
    }

    /// Moves a page to the person's private pages, and waits until this device has it there.
    pub async fn make_private(&self, page: PageId) {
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
pub struct Front {
    pub url: Url,
    pub to: watch::Sender<Option<SocketAddr>>,
}
impl Front {
    pub async fn new() -> Self {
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
    pub fn point(&self, s: Option<&Url>) {
        self.to
            .send_replace(s.map(|u| SocketAddr::from(([127, 0, 0, 1], u.port().unwrap()))));
    }
    /// A new server with no data at this address. None without a test database.
    pub async fn fresh(&self, more: &[(&str, &str)]) -> Option<crate::common::Server> {
        let mut o = password_server();
        o.push(("DRUSITE__PUBLIC_URL", self.url.as_str()));
        o.extend_from_slice(more);
        let s = crate::common::serve(&o).await?;
        self.point(Some(&s.url));
        Some(s)
    }
}

pub fn password_server() -> Vec<(&'static str, &'static str)> {
    vec![
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
    ]
}

pub async fn count(s: &crate::common::Server, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(s.db.admin.pool())
        .await
        .unwrap()
}

/// Makes `email` a member of `ws`.
pub async fn add_member(s: &crate::common::Server, ws: WorkspaceId, email: &str, role: &str) {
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
