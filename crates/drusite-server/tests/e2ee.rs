// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encryption, the account half (docs/phase11.md §3), against a real server: setting
//! up, approving a second device by comparing codes, recovering on a third with the words, a new
//! recovery key, and removing a device (new keys every remaining device adopts).

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};

use std::time::Duration;

use drusite_core::api::{Command, E2eeStatus, Edit, Response, SecretText};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::UserId;
use drusite_model::{PageId, WorkspaceId};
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
    server: Url,
    task: Option<tokio::task::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl Device {
    async fn new(server: &common::Server, user: UserId, name: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core =
            Core::open(dir.path(), &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap();
        let key = SoftwareKey::generate().unwrap();
        let state = &server.state;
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
                device_name: name,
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
            server: server.url.clone(),
            task: None,
            _dir: dir,
        }
    }

    fn connect(&mut self, join: Option<WorkspaceId>) {
        let core = Arc::clone(&self.core);
        let server = self.server.clone();
        let key = self.key.clone();
        let access = self.access.clone();
        // As the apps' supervisor does: reconnect when the server ends the connection (it does
        // when someone's access or keys change, so devices look again).
        self.task = Some(tokio::spawn(async move {
            loop {
                // Joining until the workspace is here, as the supervisor works it out each time.
                let here = core.lock().unwrap().workspace_id();
                let joining = join.filter(|w| *w != here);
                // As the supervisor does before each connection: the trees this person can reach
                // now (once the workspace is here; a guest's or a new one's are listed later).
                if joining.is_none() {
                    let url = server
                        .join(&format!("api/v1/workspaces/{here}/trees"))
                        .unwrap();
                    let proof =
                        drusite_core::auth::proof(&key, "GET", &url, Some(&access), now()).unwrap();
                    if let Ok(r) = reqwest::Client::new()
                        .get(url)
                        .header("authorization", format!("DPoP {access}"))
                        .header("dpop", proof)
                        .send()
                        .await
                        && r.status().is_success()
                        && let Ok(trees) = r.json::<Vec<drusite_core::trees::TreeAccess>>().await
                    {
                        let _ = core.lock().unwrap().set_trees(&trees, Some(&[]));
                    }
                }
                let _ = drusite_core::sync::net::run(
                    Arc::clone(&core),
                    &server,
                    &access,
                    &key,
                    joining,
                    now(),
                )
                .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }));
    }

    fn disconnect(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }

    fn workspace(&self) -> WorkspaceId {
        self.core.lock().unwrap().workspace_id()
    }

    fn create_page(&self, title: &str) -> PageId {
        match self.handle(Command::CreatePage {
            parent: None,
            title: title.to_owned(),
            placed: false,
        }) {
            Response::PageCreated { page } => page.id,
            other => panic!("{other:?}"),
        }
    }

    fn type_text(&self, page: PageId, text: &str) {
        let Response::Opened { view } = self.handle(Command::OpenPage { page }) else {
            panic!()
        };
        let block = &view.blocks[0];
        let pos = u32::try_from(block.text().encode_utf16().count()).unwrap();
        self.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: block.id,
                pos,
                text: text.to_owned(),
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
        Some(
            view.blocks
                .iter()
                .map(drusite_model::Block::text)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    fn quarantined(&self) -> u64 {
        self.core.lock().unwrap().quarantined()
    }

    async fn api(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let url = self.server.join(path).unwrap();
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

    /// A call that must succeed.
    async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.api(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    fn handle(&self, command: Command) -> Response {
        self.core.lock().unwrap().handle(command).unwrap()
    }

    fn body(&self, command: Command) -> Value {
        match self.handle(command) {
            Response::E2eeBody { body } => serde_json::from_str(&body).unwrap(),
            other => panic!("not a body: {other:?}"),
        }
    }

    async fn keys(&self) -> Value {
        self.ok("GET", "api/v1/account/keys?since=0", None).await
    }

    async fn sync(&self) -> (E2eeStatus, Option<String>) {
        let keys = self.keys().await.to_string();
        match self.handle(Command::E2eeSync { keys }) {
            Response::E2ee {
                status,
                safety_code,
            } => (status, safety_code),
            other => panic!("not a status: {other:?}"),
        }
    }
}

/// Approves `new` from `old`, comparing the codes as a person would.
async fn approve(old: &Device, new: &Device) {
    let request = new.body(Command::E2eeRequestApproval);
    let asked = new
        .ok("POST", "api/v1/account/approvals", Some(request))
        .await;
    let id = asked["id"].as_str().unwrap().to_owned();

    // The old device sees it, and answers.
    let list = old.ok("GET", "api/v1/account/approvals", None).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let answer = old.body(Command::E2eeAnswer {
        approval: list[0].to_string(),
    });
    old.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/answer"),
        Some(answer),
    )
    .await;

    // The new device reveals, and shows its code.
    let account_signing = new.keys().await["keys"]["signingPublic"]
        .as_str()
        .unwrap()
        .to_owned();
    let seen = new
        .ok("GET", &format!("api/v1/account/approvals/{id}"), None)
        .await;
    let Response::E2eeCode {
        code: new_code,
        body: Some(reveal),
    } = new.handle(Command::E2eeReveal {
        approval: seen.to_string(),
        account_signing,
    })
    else {
        panic!("no code");
    };
    new.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/reveal"),
        Some(serde_json::from_str(&reveal).unwrap()),
    )
    .await;

    // The old device shows the same code, and approves.
    let seen = old
        .ok("GET", &format!("api/v1/account/approvals/{id}"), None)
        .await;
    let Response::E2eeCode { code: old_code, .. } = old.handle(Command::E2eeApproverCode {
        approval: seen.to_string(),
    }) else {
        panic!("no code");
    };
    assert_eq!(old_code, new_code);
    assert_eq!(old_code.len(), 6);
    // The person says so on both.
    new.handle(Command::E2eeConfirmCode { code: new_code });
    let yes = old.body(Command::E2eeApprove {
        approval: seen.to_string(),
    });
    old.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/approve"),
        Some(yes),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn set_up_approve_recover_and_remove_a_device() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mac = Device::new(&server, sam, "Mac").await;

    // Nothing yet.
    let keys = mac.keys().await;
    assert!(keys["keys"].is_null());
    assert_eq!(mac.sync().await.0, E2eeStatus::NotSetUp);

    // Set up on the Mac.
    let Response::E2eeSetUp { body, words } = mac.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().to_owned(),
        device: keys["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: None,
    }) else {
        panic!("no setup");
    };
    let words = words.0.clone();
    assert_eq!(words.split(' ').count(), 24);
    let body: Value = serde_json::from_str(&body).unwrap();
    mac.ok("POST", "api/v1/account/keys", Some(body.clone()))
        .await;
    let (status, mac_code) = mac.sync().await;
    assert_eq!(status, E2eeStatus::Ready { version: 1 });
    let mac_code = mac_code.unwrap();

    // Setting up twice is refused.
    let (status, v) = mac.api("POST", "api/v1/account/keys", Some(body)).await;
    assert_eq!((status, v["error"].as_str()), (400, Some("keys_exist")));

    // The phone is approved from the Mac, and has the same keys.
    let phone = Device::new(&server, sam, "Phone").await;
    assert_eq!(phone.sync().await.0, E2eeStatus::NeedsDevice);
    approve(&mac, &phone).await;
    let (status, phone_code) = phone.sync().await;
    assert_eq!(status, E2eeStatus::Ready { version: 1 });
    assert_eq!(phone_code.unwrap(), mac_code);

    // A reveal that doesn't match the commitment ends the request.
    let tablet = Device::new(&server, sam, "Tablet").await;
    let request = tablet.body(Command::E2eeRequestApproval);
    let asked = tablet
        .ok("POST", "api/v1/account/approvals", Some(request))
        .await;
    let id = asked["id"].as_str().unwrap();
    let answer = mac.body(Command::E2eeAnswer {
        approval: asked.to_string(),
    });
    mac.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/answer"),
        Some(answer),
    )
    .await;
    let wrong = json!({ "nonce": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" });
    let (status, v) = tablet
        .api(
            "POST",
            &format!("api/v1/account/approvals/{id}/reveal"),
            Some(wrong),
        )
        .await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_reveal")));
    // And a device can't approve itself, or approve without the keys.
    let (status, _) = tablet
        .api(
            "POST",
            &format!("api/v1/account/approvals/{id}/approve"),
            Some(json!({ "certificate": "AA", "rootWrapped": "AA" })),
        )
        .await;
    assert_ne!(status, 200);

    // Recovering on a laptop with the words.
    let laptop = Device::new(&server, sam, "Laptop").await;
    let keys = laptop.keys().await.to_string();
    let bad = laptop.core.lock().unwrap().handle(Command::E2eeRecover {
        words: SecretText("abandon ".repeat(24)),
        keys: keys.clone(),
    });
    assert!(bad.is_err());
    let registration = laptop.body(Command::E2eeRecover {
        words: SecretText(words.clone()),
        keys,
    });
    laptop
        .ok("POST", "api/v1/account/devices/keys", Some(registration))
        .await;
    assert_eq!(laptop.sync().await.0, E2eeStatus::Ready { version: 1 });

    // A new recovery key: the old words stop working.
    let Response::E2eeSetUp {
        body,
        words: new_words,
    } = mac.handle(Command::E2eeNewRecoveryKey)
    else {
        panic!("no recovery key");
    };
    let new_words = new_words.0.clone();
    mac.ok(
        "POST",
        "api/v1/account/keys/recovery",
        Some(serde_json::from_str(&body).unwrap()),
    )
    .await;
    let other = Device::new(&server, sam, "Other").await;
    let keys = other.keys().await.to_string();
    assert!(
        other
            .core
            .lock()
            .unwrap()
            .handle(Command::E2eeRecover {
                words: SecretText(words.clone()),
                keys: keys.clone(),
            })
            .is_err()
    );
    let registration = other.body(Command::E2eeRecover {
        words: SecretText(new_words.clone()),
        keys,
    });
    other
        .ok("POST", "api/v1/account/devices/keys", Some(registration))
        .await;

    // The phone is lost: new keys, signed by the old ones, for every device but the phone.
    let phone_id = phone.keys().await["thisDevice"]
        .as_str()
        .unwrap()
        .to_owned();
    let keys = mac.keys().await.to_string();
    let rotate = mac.body(Command::E2eeRotate {
        keys,
        remove: vec![phone_id.clone()],
    });
    assert_eq!(rotate["devices"].as_array().unwrap().len(), 3);
    mac.ok("POST", "api/v1/account/keys", Some(rotate.clone()))
        .await;
    assert_eq!(mac.sync().await.0, E2eeStatus::Ready { version: 2 });
    assert_eq!(laptop.sync().await.0, E2eeStatus::Ready { version: 2 });
    assert_eq!(other.sync().await.0, E2eeStatus::Ready { version: 2 });
    assert_eq!(phone.sync().await.0, E2eeStatus::Removed);
    // The same rotation twice is refused (it isn't the next version any more).
    let (status, v) = mac.api("POST", "api/v1/account/keys", Some(rotate)).await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_version")));

    // The recovery key still works after the rotation.
    let late = Device::new(&server, sam, "Late").await;
    let registration = late.body(Command::E2eeRecover {
        words: SecretText(new_words),
        keys: late.keys().await.to_string(),
    });
    late.ok("POST", "api/v1/account/devices/keys", Some(registration))
        .await;
    assert_eq!(late.sync().await.0, E2eeStatus::Ready { version: 2 });

    // The phone, removed, can't take part in approvals.
    let (_, list) = phone.api("GET", "api/v1/account/approvals", None).await;
    assert_eq!(list, json!([]));

    // And is signed out from the Mac. A device can't sign itself out this way, nor can one
    // without the keys sign another out.
    let mac_id = mac.keys().await["thisDevice"].as_str().unwrap().to_owned();
    let (status, _) = mac
        .api(
            "POST",
            &format!("api/v1/account/devices/{mac_id}/sign-out"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 400);
    let (status, _) = phone
        .api(
            "POST",
            &format!("api/v1/account/devices/{mac_id}/sign-out"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 403);
    mac.ok(
        "POST",
        &format!("api/v1/account/devices/{phone_id}/sign-out"),
        Some(json!({})),
    )
    .await;
    let (status, _) = phone.api("GET", "api/v1/account/keys", None).await;
    assert_eq!(status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rotation_not_signed_by_the_old_keys_is_refused() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mac = Device::new(&server, sam, "Mac").await;
    let keys = mac.keys().await;
    let Response::E2eeSetUp { body, .. } = mac.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().to_owned(),
        device: keys["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: None,
    }) else {
        panic!("no setup");
    };
    mac.ok(
        "POST",
        "api/v1/account/keys",
        Some(serde_json::from_str(&body).unwrap()),
    )
    .await;
    mac.sync().await;

    // Another account's keys, passed off as Sam's next version.
    let eve = account(&server.state, "eve@example.com").await;
    let evil = Device::new(&server, eve, "Eve").await;
    let ek = evil.keys().await;
    let Response::E2eeSetUp { body, .. } = evil.handle(Command::E2eeSetUp {
        user: ek["user"].as_str().unwrap().to_owned(),
        device: ek["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: None,
    }) else {
        panic!("no setup");
    };
    let mut forged: Value = serde_json::from_str(&body).unwrap();
    forged["kind"] = json!("rotate");
    forged["version"] = json!(2);
    forged["keyChange"] = json!("AQE");
    let (status, _) = mac.api("POST", "api/v1/account/keys", Some(forged)).await;
    assert_eq!(status, 400);
    assert_eq!(mac.sync().await.0, E2eeStatus::Ready { version: 1 });
}

/// Waits until `check` holds, for up to fifteen seconds.
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    for _ in 0..300 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Like [`eventually`], for checks that ask the database.
async fn eventually_db<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..300 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Sets up encryption on `device`, its account's first.
async fn set_up(device: &Device) -> String {
    let keys = device.keys().await;
    let Response::E2eeSetUp { body, words } = device.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().to_owned(),
        device: keys["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: None,
    }) else {
        panic!("no setup");
    };
    device
        .ok(
            "POST",
            "api/v1/account/keys",
            Some(serde_json::from_str(&body).unwrap()),
        )
        .await;
    assert_eq!(device.sync().await.0, E2eeStatus::Ready { version: 1 });
    words.0.clone()
}

/// Every stored byte of a workspace's documents: what the server's operator could read.
async fn stored_bytes(server: &common::Server, ws: WorkspaceId) -> Vec<Vec<u8>> {
    let pool = server.db.admin.pool();
    let mut out: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT data FROM document_updates WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_all(pool)
            .await
            .unwrap();
    out.extend(
        sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT data FROM document_snapshots WHERE workspace_id = $1",
        )
        .bind(ws.as_uuid())
        .fetch_all(pool)
        .await
        .unwrap(),
    );
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_workspace_syncs_and_the_server_reads_none_of_it() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    let words = set_up(&mac).await;

    // A new encrypted workspace, with a page in it.
    mac.handle(Command::CreateWorkspace {
        name: "Secrets".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Rhubarb plans");
    mac.type_text(page, "the password is marmalade");
    mac.connect(None);

    let pool = server.db.admin.pool().clone();
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;
    let (encryption, server_keys, wraps): (String, i64, i64) = sqlx::query_as(
        "SELECT w.encryption,
                (SELECT count(*) FROM workspace_keys k WHERE k.workspace_id = w.id),
                (SELECT count(*) FROM e2ee_container_keys c WHERE c.workspace_id = w.id)
         FROM workspaces w WHERE w.id = $1",
    )
    .bind(ws.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (encryption.as_str(), server_keys, wraps),
        ("encrypted", 0, 1)
    );

    // What the server holds says nothing: not the text, not the title, not the name.
    let stored = stored_bytes(&server, ws).await;
    assert!(stored.len() >= 2);
    for bytes in &stored {
        for secret in [&b"marmalade"[..], b"Rhubarb", b"Secrets"] {
            assert!(
                !contains(bytes, secret),
                "the server can read {:?}",
                String::from_utf8_lossy(secret)
            );
        }
    }
    // Nor can its own features.
    let mut tx = server.state.db().as_system().await.unwrap();
    assert!(
        drusite_server::sync::store::load(&server.state, &mut tx, *page.as_uuid())
            .await
            .unwrap()
            .is_none()
    );
    tx.commit().await.unwrap();
    // A protocol 1 app is told to update.
    let old = drusite_server::sync::store::open(
        &server.state,
        sam,
        drusite_server::sync::store::Writer::app(uuid::Uuid::now_v7()),
        *ws.as_uuid(),
        *ws.as_uuid(),
        drusite_proto::DocKind::Workspace,
        &[],
        uuid::Uuid::now_v7(),
        None,
    )
    .await;
    assert!(matches!(
        old,
        Err(drusite_server::sync::store::DocError::NeedsUpdate)
    ));

    // The phone is approved and joins: it gets the key with the entries, and reads the page.
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 1 });
    phone.connect(Some(ws));
    eventually("the page on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("marmalade"))
    })
    .await;

    // Edits go both ways.
    phone.type_text(page, " and jam");
    eventually("the phone's edit on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("and jam"))
    })
    .await;
    assert_eq!(mac.quarantined() + phone.quarantined(), 0);

    // An entry changed on the server is caught: a device that joins later doesn't apply it.
    mac.type_text(page, " plus toast");
    eventually("the toast on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("toast"))
    })
    .await;
    sqlx::query(
        "UPDATE document_updates SET data = overlay(data placing '\\x00'::bytea from 200 for 1)
         WHERE doc_id = $1 AND seq = (SELECT max(seq) FROM document_updates WHERE doc_id = $1)",
    )
    .bind(page.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let mut laptop = Device::new(&server, sam, "Laptop").await;
    let registration = laptop.body(Command::E2eeRecover {
        words: SecretText(words),
        keys: laptop.keys().await.to_string(),
    });
    laptop
        .ok("POST", "api/v1/account/devices/keys", Some(registration))
        .await;
    laptop.sync().await;
    laptop.connect(Some(ws));
    eventually("the page on the laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("and jam"))
    })
    .await;
    eventually("the changed entry quarantined", || {
        laptop.quarantined() == 1
    })
    .await;
    assert!(!laptop.text(page).unwrap().contains("toast"));

    mac.disconnect();
    phone.disconnect();
    laptop.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_compacts_an_encrypted_page_and_a_bad_snapshot_is_undone() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Secrets".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Long");
    mac.connect(None);
    let pool = server.db.admin.pool().clone();
    // Separate pushes, so the log has a few updates.
    for word in ["one", " two", " three"] {
        let before: i64 =
            sqlx::query_scalar("SELECT coalesce(max(head_seq), 0) FROM documents WHERE id = $1")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap();
        mac.type_text(page, word);
        eventually_db("the push", || {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT coalesce(max(head_seq), 0) FROM documents WHERE id = $1",
                )
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
                    > before
            }
        })
        .await;
    }
    // As if the log had grown long: the next push is asked to compact.
    sqlx::query("UPDATE documents SET snapshot_seq = head_seq - 499 WHERE id = $1")
        .bind(page.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    mac.type_text(page, " four");
    eventually_db("the Mac's snapshot", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM document_snapshots WHERE doc_id = $1 AND made_by IS NOT NULL)",
            )
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;
    let replaced: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM document_updates WHERE doc_id = $1 AND replaced_at IS NOT NULL",
    )
    .bind(page.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        replaced >= 3,
        "the snapshot replaces the log (kept 14 days)"
    );
    for bytes in stored_bytes(&server, ws).await {
        assert!(!contains(&bytes, b"three"));
    }

    // A new device gets the page from the snapshot, history included.
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("the page on the phone", || {
        phone
            .text(page)
            .is_some_and(|t| t.contains("one two three four"))
    })
    .await;
    assert_eq!(phone.quarantined(), 0);

    // A device that reports the snapshot puts the replaced log back.
    let through: i64 =
        sqlx::query_scalar("SELECT through_seq FROM document_snapshots WHERE doc_id = $1")
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    let mut tx = server.state.db().as_system().await.unwrap();
    assert!(
        drusite_server::sync::sealed::bad_snapshot(&mut tx, *page.as_uuid(), through)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let (snapshots, replaced): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_snapshots WHERE doc_id = $1),
                (SELECT count(*) FROM document_updates WHERE doc_id = $1 AND replaced_at IS NOT NULL)",
    )
    .bind(page.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((snapshots, replaced), (0, 0));
    mac.disconnect();
    phone.disconnect();
}

async fn head_of(pool: &sqlx::PgPool, doc: uuid::Uuid) -> i64 {
    sqlx::query_scalar("SELECT coalesce(max(head_seq), 0) FROM documents WHERE id = $1")
        .bind(doc)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Types on the Mac and waits for the server to log it.
async fn type_and_push(mac: &Device, pool: &sqlx::PgPool, page: PageId, text: &str) {
    let before = head_of(pool, *page.as_uuid()).await;
    mac.type_text(page, text);
    eventually_db("the push", || {
        let pool = pool.clone();
        async move { head_of(&pool, *page.as_uuid()).await > before }
    })
    .await;
}

/// 0.3.0 could lose an encrypted document's base: a device reported a good snapshot as bad (it
/// counted changes logged after the snapshot), and the server took the snapshot away though the
/// log it replaced had already been deleted. Now the device checks only what the snapshot
/// replaced, the server keeps a snapshot whose log is gone, and a document left without its base
/// is made whole again by the next device that holds it.
#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_whose_log_is_gone_stays_and_a_lost_base_heals() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Secrets".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Long");
    mac.connect(None);
    let pool = server.db.admin.pool().clone();
    let doc = *page.as_uuid();
    for word in ["one", " two", " three"] {
        type_and_push(&mac, &pool, page, word).await;
    }
    // The log has grown long: the next push is asked to compact.
    sqlx::query("UPDATE documents SET snapshot_seq = head_seq - 499 WHERE id = $1")
        .bind(doc)
        .execute(&pool)
        .await
        .unwrap();
    mac.type_text(page, " four");
    eventually_db("the Mac's snapshot", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM document_snapshots WHERE doc_id = $1 AND made_by IS NOT NULL)",
            )
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;
    let through: i64 =
        sqlx::query_scalar("SELECT through_seq FROM document_snapshots WHERE doc_id = $1")
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap();

    // The log goes on past the snapshot. Reconnecting, the Mac is told of the snapshot again
    // and checks it: what came after it isn't missing from it.
    type_and_push(&mac, &pool, page, " five").await;
    mac.disconnect();
    mac.connect(None);
    type_and_push(&mac, &pool, page, " six").await;
    let (snapshot_seq, bad): (i64, Option<uuid::Uuid>) =
        sqlx::query_as("SELECT snapshot_seq, bad_compactor FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(snapshot_seq, through, "the snapshot wasn't reported");
    assert_eq!(bad, None);

    // The replaced log is deleted (as after 14 days). A report now must not take the
    // snapshot away: it's the only copy of the page's start.
    sqlx::query("DELETE FROM document_updates WHERE doc_id = $1 AND replaced_at IS NOT NULL")
        .bind(doc)
        .execute(&pool)
        .await
        .unwrap();
    let mut tx = server.state.db().as_system().await.unwrap();
    assert!(
        !drusite_server::sync::sealed::bad_snapshot(&mut tx, doc, through)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let kept: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_snapshots WHERE doc_id = $1 AND through_seq = $2),
                (SELECT snapshot_seq FROM documents WHERE id = $1)",
    )
    .bind(doc)
    .bind(through)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, (1, through));

    // What 0.3.0 did instead: the snapshot is gone, the log starts after it, and the snapshot's
    // maker is marked. No device could load the page from the server now.
    mac.disconnect();
    sqlx::query(
        "UPDATE documents SET snapshot_seq = 0,
             bad_compactor = (SELECT made_by FROM document_snapshots WHERE doc_id = $1)
         WHERE id = $1",
    )
    .bind(doc)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM document_snapshots WHERE doc_id = $1")
        .bind(doc)
        .execute(&pool)
        .await
        .unwrap();
    let first: i64 = sqlx::query_scalar("SELECT min(seq) FROM document_updates WHERE doc_id = $1")
        .bind(doc)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(first > 1);

    // The Mac holds all of it. Connecting, it's asked for a snapshot, and its answer puts the
    // base back, though it was the one marked.
    mac.connect(None);
    eventually_db("the healing snapshot", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM document_snapshots WHERE doc_id = $1)",
            )
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;
    let (snapshot_seq, bad, compacting): (i64, Option<uuid::Uuid>, bool) = sqlx::query_as(
        "SELECT snapshot_seq, bad_compactor, compacting_until IS NOT NULL FROM documents WHERE id = $1",
    )
    .bind(doc)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(snapshot_seq > through);
    assert_eq!((bad, compacting), (None, false));

    // A new device gets all of it from the server.
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("the whole page on the phone", || {
        phone
            .text(page)
            .is_some_and(|t| t.contains("one two three four five six"))
    })
    .await;
    assert_eq!(phone.quarantined(), 0);
    // And a whole document isn't asked for again.
    let mut tx = server.state.db().as_system().await.unwrap();
    assert!(
        !drusite_server::sync::sealed::ask_for_missing_base(&mut tx, doc)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();
    mac.disconnect();
    phone.disconnect();
}

/// A browser signed in as `user`, for the join page.
async fn browser(state: &AppState, user: UserId) -> String {
    let cookie = drusite_server::auth::session::start(state, user, 0, Method::Password)
        .await
        .unwrap();
    cookie
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

async fn join(server: &Url, cookie: &str, link: &str) -> u16 {
    let token = link.rsplit('/').next().unwrap();
    let url = server.join(&format!("api/v1/join/{token}")).unwrap();
    let response = reqwest::Client::new()
        .post(url)
        .header("cookie", cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    response.status().as_u16()
}

async fn safety_code(device: &Device) -> String {
    match device.handle(Command::E2eeLocal) {
        Response::E2ee { safety_code, .. } => safety_code.unwrap(),
        other => panic!("{other:?}"),
    }
}

/// What `device` knows of someone's keys.
fn person(device: &Device, user: UserId) -> drusite_core::api::KeyedPerson {
    let Response::E2eePeople { people } = device.handle(Command::E2eePeople) else {
        panic!()
    };
    people
        .into_iter()
        .find(|p| p.user == user.to_string())
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_gets_the_key_from_a_device_and_removing_them_replaces_it() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;

    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "launch on friday");
    mac.connect(None);
    eventually_db("the workspace on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;

    // Sam invites Alex; Alex joins. Sam's Mac, online, wraps the key to Alex by itself.
    let (status, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["alex@example.com"], "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{invited}");
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    let cookie = browser(&server.state, alex).await;
    assert_eq!(join(&server.url, &cookie, &link).await, 200);
    eventually_db("Alex's wrap", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM e2ee_container_keys WHERE container = $1 AND user_id = $2)",
            )
            .bind(ws.as_uuid())
            .bind(alex.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;

    // Alex's laptop opens the workspace and reads it; their edits reach Sam, whose Mac checks
    // the laptop's certificate against Alex's account key.
    laptop.connect(Some(ws));
    eventually("the page on Alex's laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("friday"))
    })
    .await;
    laptop.type_text(page, " at noon");
    eventually("Alex's edit on Sam's Mac", || {
        mac.text(page).is_some_and(|t| t.contains("noon"))
    })
    .await;
    assert_eq!(mac.quarantined() + laptop.quarantined(), 0);

    // Both write in the same day of the journal while neither hears of the other: one entry with
    // both texts, though each device made and sealed the page.
    let write = |d: &Device, date: &str, text: &str| {
        let Response::JournalDay { page, .. } = d.handle(Command::OpenJournalDay {
            date: date.parse().unwrap(),
        }) else {
            panic!()
        };
        d.type_text(page.id, text);
        page.id
    };
    let first = write(&mac, "2026-12-19", "the day before");
    eventually("the journal on Alex's laptop", || {
        laptop.text(first).as_deref() == Some("the day before")
    })
    .await;
    mac.disconnect();
    laptop.disconnect();
    let day = write(&mac, "2026-12-20", "rain, says Sam");
    assert_eq!(write(&laptop, "2026-12-20", "sun, says Alex"), day);
    mac.connect(None);
    laptop.connect(None);
    eventually("the day with both texts on both", || {
        [&mac, &laptop].iter().all(|d| {
            d.text(day)
                .is_some_and(|t| t.contains("rain, says Sam") && t.contains("sun, says Alex"))
        }) && mac.text(day) == laptop.text(day)
    })
    .await;
    assert_eq!(mac.quarantined() + laptop.quarantined(), 0);

    // And both answer the same line. Each is told who wrote what, one chooses, and it's settled for
    // both: all of it sealed, as it's in the page.
    let asked = |d: &Device| {
        let Response::Clashes { clashes, .. } = d.handle(Command::PageClashes { page: first })
        else {
            panic!()
        };
        clashes
    };
    mac.disconnect();
    laptop.disconnect();
    mac.type_text(first, " was long");
    laptop.type_text(first, " was short");
    mac.connect(None);
    laptop.connect(None);
    eventually("the question on both", || {
        asked(&mac).len() == 1 && asked(&laptop).len() == 1 && mac.text(first) == laptop.text(first)
    })
    .await;
    let clash = asked(&mac).remove(0);
    let reads = |a: &drusite_core::api::ClashAnswer| -> String {
        a.spans.iter().map(|s| s.text.as_str()).collect()
    };
    let by = |text: &str| {
        let a = clash.answers.iter().find(|a| reads(a) == text).unwrap();
        (a.id.clone(), a.author.clone().unwrap().you)
    };
    assert!(by("the day before was long").1, "Sam's own");
    let (alexs, you) = by("the day before was short");
    assert!(!you, "Alex's");
    mac.handle(Command::SettleClash {
        page: first,
        clash: clash.id.clone(),
        keep: Some(alexs),
    });
    eventually("settled on both", || {
        asked(&laptop).is_empty()
            && laptop.text(first).as_deref() == Some("the day before was short")
    })
    .await;
    assert_eq!(mac.quarantined() + laptop.quarantined(), 0);

    // Each knows the other's safety code, and it's the one the other's own device shows.
    let Response::E2eePeople { people } = mac.handle(Command::E2eePeople) else {
        panic!()
    };
    let alex_on_mac = people.iter().find(|p| p.user == alex.to_string()).unwrap();
    assert_eq!(alex_on_mac.safety_code, safety_code(&laptop).await);
    assert!(!alex_on_mac.changed);

    // Sam removes Alex: the key is replaced, for Sam only.
    let (status, _) = mac
        .api(
            "DELETE",
            &format!("api/v1/workspaces/{ws}/members/{alex}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    eventually_db("epoch 2", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM e2ee_container_epochs WHERE container = $1 AND epoch = 2",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
                == 1
        }
    })
    .await;
    let wrapped_to: Vec<uuid::Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM e2ee_container_keys WHERE container = $1 AND epoch = 2",
    )
    .bind(ws.as_uuid())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(wrapped_to, vec![*sam.as_uuid()]);

    // Sam keeps writing, under the new key.
    mac.type_text(page, " sharp");
    eventually_db("an entry at epoch 2", || {
        let pool = pool.clone();
        async move {
            let rows: Vec<Vec<u8>> = sqlx::query_scalar(
                "SELECT data FROM document_updates WHERE doc_id = $1 ORDER BY seq DESC LIMIT 1",
            )
            .bind(page.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
            rows.first().and_then(|d| {
                drusite_e2ee::entry::ParsedEntry::parse(d)
                    .ok()
                    .map(|e| e.header.epoch)
            }) == Some(2)
        }
    })
    .await;
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("all of it, both epochs, on Sam's phone", || {
        phone
            .text(page)
            .is_some_and(|t| t.contains("friday at noon sharp"))
    })
    .await;
    mac.disconnect();
    laptop.disconnect();
    phone.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn someone_who_lost_everything_starts_over_and_is_given_access_again() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;
    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "launch on friday");
    mac.connect(None);
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;
    let (_, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["alex@example.com"], "role": "editor"})),
        )
        .await;
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    let cookie = browser(&server.state, alex).await;
    assert_eq!(join(&server.url, &cookie, &link).await, 200);
    laptop.connect(Some(ws));
    eventually("the page on Alex's laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("friday"))
    })
    .await;
    laptop.disconnect();
    let old_code = safety_code(&laptop).await;

    // Alex loses the laptop and the recovery key, and starts over on a new phone.
    let phone = Device::new(&server, alex, "Phone").await;
    let keys = phone.keys().await;
    assert_eq!(keys["keys"]["version"], 1);
    let Response::E2eeSetUp { body, words } = phone.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().to_owned(),
        device: keys["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: Some(1),
    }) else {
        panic!("no reset");
    };
    assert_eq!(words.0.split_whitespace().count(), 24);
    phone
        .ok(
            "POST",
            "api/v1/account/keys",
            Some(serde_json::from_str(&body).unwrap()),
        )
        .await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 2 });
    assert_ne!(safety_code(&phone).await, old_code);

    // Sam's Mac sees the new keys weren't signed by the old ones, and shares nothing with them
    // until Sam accepts them.
    eventually_db("the workspace's key due to rotate", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT bool_or(rotation_due) FROM e2ee_container_epochs WHERE container = $1",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap_or(false)
        }
    })
    .await;
    let changed = || {
        let Response::E2eePeople { people } = mac.handle(Command::E2eePeople) else {
            panic!()
        };
        people
            .iter()
            .any(|p| p.user == alex.to_string() && p.changed)
    };
    eventually("Alex's safety code changed, on Sam's Mac", changed).await;
    // Not with another code than the one shown: the server could swap the keys in between.
    let code = person(&mac, alex).safety_code;
    let wrong = mac.core.lock().unwrap().handle(Command::E2eeTrust {
        user: alex.to_string(),
        verified: true,
        code: "00000 00000 00000 00000 00000 00000".into(),
    });
    assert!(wrong.is_err() && person(&mac, alex).changed);
    assert_eq!(code, safety_code(&phone).await);
    mac.handle(Command::E2eeTrust {
        user: alex.to_string(),
        verified: false,
        code,
    });
    // The next connection does the key work it held back.
    mac.disconnect();
    mac.connect(None);
    eventually_db("the new key wrapped to Alex's new keys", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (SELECT 1 FROM e2ee_container_keys k
                                JOIN e2ee_container_epochs e USING (container, epoch)
                                WHERE k.container = $1 AND k.user_id = $2 AND e.epoch > 1)",
            )
            .bind(ws.as_uuid())
            .bind(alex.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;

    // Alex's phone has the whole workspace again, what was written before included.
    let mut phone = phone;
    phone.connect(Some(ws));
    eventually("the page on Alex's new phone", || {
        phone.text(page).is_some_and(|t| t.contains("friday"))
    })
    .await;
    assert_eq!(mac.quarantined() + phone.quarantined(), 0);
    mac.disconnect();
    phone.disconnect();
}

impl Device {
    /// What the account supervisor does on every connection: fetch the trees, keep those.
    async fn refresh_trees(&self, ws: WorkspaceId) {
        let list = self
            .ok("GET", &format!("api/v1/workspaces/{ws}/trees"), None)
            .await;
        let trees: Vec<drusite_core::trees::TreeAccess> = serde_json::from_value(list).unwrap();
        self.core
            .lock()
            .unwrap()
            .set_trees(&trees, Some(&[]))
            .unwrap();
    }

    fn titles(&self) -> Vec<String> {
        let Response::Pages { pages } = self.handle(Command::ListPages) else {
            panic!()
        };
        pages.into_iter().map(|p| p.title).collect()
    }

    /// Moves a page as the apps do in an encrypted workspace: the device makes it, the server
    /// applies it.
    async fn move_page(
        &self,
        ws: WorkspaceId,
        page: PageId,
        to: drusite_core::trees::MoveTarget,
    ) -> (u16, Value) {
        let body = self.body(Command::E2eeMovePage {
            page,
            to,
            everyone: Some("editor".into()),
        });
        self.api(
            "POST",
            &format!("api/v1/workspaces/{ws}/pages/{page}/move-sealed"),
            Some(body),
        )
        .await
    }
}

/// The containers a document's stored entries are sealed under.
async fn containers_of(pool: &sqlx::PgPool, doc: PageId) -> Vec<uuid::Uuid> {
    let mut rows: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT data FROM document_updates WHERE doc_id = $1")
            .bind(doc.as_uuid())
            .fetch_all(pool)
            .await
            .unwrap();
    rows.extend(
        sqlx::query_scalar::<_, Vec<u8>>("SELECT data FROM document_snapshots WHERE doc_id = $1")
            .bind(doc.as_uuid())
            .fetch_all(pool)
            .await
            .unwrap(),
    );
    let mut out: Vec<uuid::Uuid> = rows
        .iter()
        .map(|d| {
            uuid::Uuid::from_bytes(
                drusite_e2ee::entry::ParsedEntry::parse(d)
                    .unwrap()
                    .header
                    .container,
            )
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn private_and_shared_pages_in_an_encrypted_workspace() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let gus = account(&server.state, "gus@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;
    let tablet = Device::new(&server, gus, "Tablet").await;
    set_up(&tablet).await;

    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let secret = mac.create_page("Secret plan");
    mac.type_text(secret, "surprise party");
    let shared = mac.create_page("Guest list");
    mac.type_text(shared, "bring cake");
    mac.connect(None);
    eventually_db("both pages on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE id = ANY($1)")
                .bind(vec![*secret.as_uuid(), *shared.as_uuid()])
                .fetch_one(&pool)
                .await
                .unwrap()
                == 2
        }
    })
    .await;
    // Alex joins, and gets the workspace's key from Sam's Mac.
    let (_, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["alex@example.com"], "role": "editor"})),
        )
        .await;
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    assert_eq!(
        join(&server.url, &browser(&server.state, alex).await, &link).await,
        200
    );
    laptop.connect(Some(ws));
    eventually("both pages on Alex's laptop", || {
        laptop.text(secret).is_some_and(|t| t.contains("party"))
            && laptop.text(shared).is_some_and(|t| t.contains("cake"))
    })
    .await;

    // An invitation to the secret page that nobody used yet.
    sqlx::query(
        "INSERT INTO workspace_invites (id, workspace_id, email, role, page_id, token_hash, expires_at)
         VALUES ($1, $2, 'zed@example.com', 'editor', $3, '\\x00', now() + interval '7 days')",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(ws.as_uuid())
    .bind(secret.as_uuid())
    .execute(&pool)
    .await
    .unwrap();

    // Sam moves the secret page to Private: the device makes the move, the server applies it.
    let (status, moved) = mac
        .move_page(ws, secret, drusite_core::trees::MoveTarget::Private)
        .await;
    assert_eq!(status, 200, "{moved}");
    let tree = uuid::Uuid::parse_str(moved["tree"].as_str().unwrap()).unwrap();
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_invites WHERE page_id = $1 AND revoked_at IS NULL",
    )
    .bind(secret.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(open, 0, "the invitation ended with the move");
    // On the server, the page is now only under the private tree's key: its old log is gone.
    assert_eq!(containers_of(&pool, secret).await, vec![tree]);
    let wraps: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT user_id FROM e2ee_container_keys WHERE container = $1")
            .bind(tree)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(wraps, vec![*sam.as_uuid()]);

    // Sam's devices keep it, in Private; Alex's loses it.
    mac.refresh_trees(ws).await;
    eventually("the page in Sam's Private", || {
        mac.titles().contains(&"Secret plan".to_owned())
            && mac.text(secret).is_some_and(|t| t.contains("party"))
    })
    .await;
    laptop.refresh_trees(ws).await;
    eventually("the page gone from Alex's laptop", || {
        !laptop.titles().contains(&"Secret plan".to_owned())
    })
    .await;
    // Sam keeps writing in it, under the tree's key.
    mac.type_text(secret, " on saturday");
    eventually_db("an edit sealed under the tree's key", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM document_updates WHERE doc_id = $1")
                .bind(secret.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
                > 0
        }
    })
    .await;
    assert_eq!(containers_of(&pool, secret).await, vec![tree]);

    // The guest list goes to a tree every member has, and is shared with Gus, a guest. Sam's Mac
    // gives both of them the tree's key.
    let (status, moved) = mac
        .move_page(ws, shared, drusite_core::trees::MoveTarget::Shared)
        .await;
    assert_eq!(status, 200, "{moved}");
    let shared_tree = uuid::Uuid::parse_str(moved["tree"].as_str().unwrap()).unwrap();
    let (status, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["gus@example.com"], "role": "editor", "page": shared.to_string()})),
        )
        .await;
    assert_eq!(status, 200, "{invited}");
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    assert_eq!(
        join(&server.url, &browser(&server.state, gus).await, &link).await,
        200
    );
    eventually_db("the shared tree's key for Alex and Gus", || {
        let pool = pool.clone();
        async move {
            let mut who: Vec<uuid::Uuid> =
                sqlx::query_scalar("SELECT user_id FROM e2ee_container_keys WHERE container = $1")
                    .bind(shared_tree)
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            who.sort_unstable();
            let mut want = vec![*sam.as_uuid(), *alex.as_uuid(), *gus.as_uuid()];
            want.sort_unstable();
            who == want
        }
    })
    .await;
    laptop.refresh_trees(ws).await;
    eventually("the guest list on Alex's laptop, from its tree", || {
        laptop.text(shared).is_some_and(|t| t.contains("cake"))
    })
    .await;
    assert_eq!(mac.quarantined() + laptop.quarantined(), 0);
    let _ = &tablet;

    // Taking Gus off the page replaces the tree's key, for Sam and Alex only.
    let (status, _) = mac
        .api(
            "DELETE",
            &format!("api/v1/workspaces/{ws}/pages/{shared}/access/{gus}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    eventually_db("the shared tree at epoch 2, without Gus", || {
        let pool = pool.clone();
        async move {
            let mut who: Vec<uuid::Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM e2ee_container_keys WHERE container = $1 AND epoch = 2",
            )
            .bind(shared_tree)
            .fetch_all(&pool)
            .await
            .unwrap();
            who.sort_unstable();
            let mut want = vec![*sam.as_uuid(), *alex.as_uuid()];
            want.sort_unstable();
            who == want
        }
    })
    .await;
    mac.disconnect();
    laptop.disconnect();
}

/// A file's bytes on a device, once it has come from the server.
async fn read_file(device: &Device, blob: &str) -> Vec<u8> {
    use base64::Engine as _;
    for _ in 0..300 {
        let got = device.core.lock().unwrap().handle(Command::ReadAttachment {
            blob: blob.to_owned(),
        });
        if let Ok(Response::AttachmentData { data }) = got {
            return base64::engine::general_purpose::STANDARD
                .decode(data)
                .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the file {blob} never came");
}

/// The attachment blocks of a page on a device.
fn attachments_of(device: &Device, page: PageId) -> Vec<drusite_model::BlockKind> {
    let Response::Opened { view } = device.handle(Command::OpenPage { page }) else {
        panic!()
    };
    device.handle(Command::ClosePage { page });
    view.blocks
        .into_iter()
        .map(|b| b.kind)
        .filter(|k| matches!(k, drusite_model::BlockKind::Attachment { .. }))
        .collect()
}

/// Puts an attachment block on a page; its file.
fn put_block(device: &Device, page: PageId, kind: drusite_model::BlockKind) -> String {
    let drusite_model::BlockKind::Attachment { blob, .. } = kind.clone() else {
        panic!()
    };
    device.handle(Command::OpenPage { page });
    device.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    device.handle(Command::ClosePage { page });
    blob
}

#[tokio::test(flavor = "multi_thread")]
async fn files_in_an_encrypted_workspace_are_sealed_with_keys_of_their_own() {
    use base64::Engine as _;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Photos".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();

    // A file added in the app: sealed at once, its key in the block.
    let photo = b"PNG pretend photo of the secret beach".to_vec();
    let Response::Attachment { kind } = mac.handle(Command::AddAttachment {
        name: "beach.png".into(),
        mime: "image/png".into(),
        data: base64::engine::general_purpose::STANDARD.encode(&photo),
    }) else {
        panic!()
    };
    let drusite_model::BlockKind::Attachment {
        blob: photo_blob,
        sealed: Some(_),
        ..
    } = kind.clone()
    else {
        panic!("not sealed: {kind:?}")
    };
    let page = mac.create_page("Album");
    mac.handle(Command::OpenPage { page });
    mac.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    mac.handle(Command::ClosePage { page });

    // A file brought in by an import comes without a key; it gets one before it goes up.
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Trip.md"), "Notes\n\n![](map.png)\n").unwrap();
    let map = b"PNG pretend map of the hidden cove".to_vec();
    std::fs::write(folder.path().join("map.png"), &map).unwrap();
    mac.handle(Command::ImportFolder {
        folder: folder.path().to_string_lossy().into_owned(),
    });
    mac.connect(None);

    eventually_db("both files on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM attachments WHERE workspace_id = $1 AND key_version = 0",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
                == 2
        }
    })
    .await;
    // What the server stores is sealed: neither file can be read from it.
    let addresses: Vec<String> =
        sqlx::query_scalar("SELECT address FROM attachments WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    for a in addresses {
        let id = drusite_server::storage::BlobId::parse(&a).unwrap();
        let stored = server.state.blobs().get_sealed(ws, &id).await.unwrap();
        assert!(!contains(&stored, b"secret beach") && !contains(&stored, b"hidden cove"));
        assert_ne!(a, photo_blob);
    }

    // Another device gets both, opened with the keys in their blocks.
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("the album on the phone", || phone.text(page).is_some()).await;
    assert_eq!(read_file(&phone, &photo_blob).await, photo);
    let trip = {
        let mut found = None;
        eventually("the imported note on the phone", || {
            let Response::Pages { pages } = phone.handle(Command::ListPages) else {
                panic!()
            };
            found = pages.into_iter().find(|p| p.title == "Trip").map(|p| p.id);
            found.is_some_and(|t| !attachments_of(&phone, t).is_empty())
        })
        .await;
        found.unwrap()
    };
    let blocks = attachments_of(&phone, trip);
    let [
        drusite_model::BlockKind::Attachment {
            blob: map_blob,
            sealed: Some(_),
            ..
        },
    ] = blocks.as_slice()
    else {
        panic!("the imported file has no key in its block")
    };
    assert_eq!(read_file(&phone, map_blob).await, map);
    mac.disconnect();
    phone.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_published_page_of_an_encrypted_workspace_is_read_from_its_copy() {
    use base64::Engine as _;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Garden".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Tomato notes");
    mac.type_text(page, "Water the seedlings at dawn");
    let picture = b"\x89PNG synthetic seedling picture".to_vec();
    let Response::Attachment { kind } = mac.handle(Command::AddAttachment {
        name: "seedling.png".into(),
        mime: "image/png".into(),
        data: base64::engine::general_purpose::STANDARD.encode(&picture),
    }) else {
        panic!()
    };
    mac.handle(Command::OpenPage { page });
    mac.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    mac.handle(Command::ClosePage { page });
    let unpublished = mac.create_page("Seed budget");
    mac.type_text(unpublished, "Nothing of this goes out");
    mac.connect(None);
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT head_seq FROM documents WHERE id = $1")
                .bind(page.as_uuid())
                .fetch_optional(&pool)
                .await
                .unwrap()
                .is_some_and(|h| h > 0)
        }
    })
    .await;

    // Publishing: the server keeps the link; the device keeps the share state and sends the copy.
    let share = mac
        .ok(
            "PUT",
            &format!("api/v1/workspaces/{ws}/pages/{page}/share"),
            Some(json!({})),
        )
        .await;
    assert_eq!(share["published"], true);
    let url = share["url"].as_str().unwrap().to_owned();
    let mut info = share.clone();
    info["available"] = json!(true);
    info["message"] = Value::Null;
    let info: drusite_core::api::ShareInfo = serde_json::from_value(info).unwrap();
    mac.core
        .lock()
        .unwrap()
        .mirror_share(
            page,
            &info,
            drusite_core::published::ShareAsked::Publish {
                include_subpages: None,
            },
        )
        .unwrap();
    assert_eq!(
        mac.core.lock().unwrap().local_share(page).unwrap().url,
        Some(url.clone())
    );

    let client = reqwest::Client::new();
    let mut body = String::new();
    for _ in 0..300 {
        let r = client.get(&url).send().await.unwrap();
        if r.status() == 200 {
            body = r.text().await.unwrap();
            if body.contains("Water the seedlings at dawn") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(body.contains("Tomato notes"), "{body}");
    assert!(body.contains("Water the seedlings at dawn"), "{body}");
    assert!(!body.contains("Seed budget") && !body.contains("Nothing of this goes out"));
    let img = body
        .replace("src=\"", "href=\"")
        .split("href=\"")
        .skip(1)
        .map(|s| s.split('"').next().unwrap().replace("&amp;", "&"))
        .find(|h| h.contains("/file/"))
        .unwrap_or_else(|| panic!("no image: {body}"));
    let base = server.url.as_str().trim_end_matches('/');
    let file = client.get(format!("{base}{img}")).send().await.unwrap();
    assert_eq!(file.status(), 200);
    assert_eq!(file.headers()["content-type"], "image/png");
    assert_eq!(file.bytes().await.unwrap().as_ref(), picture.as_slice());

    // Only the published page is readable on the server; the rest stays sealed.
    let copies: Vec<String> =
        sqlx::query_scalar("SELECT copy::text FROM published_copies WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(copies.len(), 1);
    assert!(!copies[0].contains("Nothing of this goes out"));
    for stored in stored_bytes(&server, ws).await {
        assert!(!contains(&stored, b"Nothing of this goes out"));
    }

    // Unpublishing: the link is dead and the copy and its file are gone.
    mac.ok(
        "DELETE",
        &format!("api/v1/workspaces/{ws}/pages/{page}/share"),
        None,
    )
    .await;
    assert_eq!(client.get(&url).send().await.unwrap().status(), 404);
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM published_copies WHERE workspace_id = $1)
              + (SELECT count(*) FROM published_files WHERE workspace_id = $1)",
    )
    .bind(ws.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    let objects = server.state.blobs().every_object().await.unwrap();
    assert!(!objects.iter().any(|o| contains(o, &picture)));
    mac.disconnect();
}

/// A fake self-hosted model: vectors that tell roofs from taxes, and an answer citing [1].
async fn fake_models() -> String {
    use axum::routing::post;
    async fn chat() -> ([(&'static str, &'static str); 1], &'static str) {
        (
            [("content-type", "text/event-stream")],
            "data: {\"choices\":[{\"delta\":{\"content\":\"The roofer comes on Tuesday [1].\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        )
    }
    async fn embed(axum::Json(body): axum::Json<Value>) -> axum::Json<Value> {
        let data: Vec<Value> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let t = t.as_str().unwrap().to_lowercase();
                let roof = if t.contains("roof") || t.contains("shingle") {
                    1.0
                } else {
                    0.0
                };
                let tax = if t.contains("tax") { 1.0 } else { 0.0 };
                json!({"index": i, "embedding": [roof, tax, 0.05]})
            })
            .collect();
        axum::Json(json!({ "data": data }))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    async fn transcribe(body: axum::body::Bytes) -> axum::Json<Value> {
        let wav = body.windows(4).position(|w| w == b"RIFF").unwrap();
        let secs = (body.len() - wav - 44) as f64 / 2.0 / 16_000.0;
        let segments: Vec<Value> = (0..)
            .map(|i| f64::from(i) * 5.0)
            .take_while(|&t| t < secs - 0.5)
            .enumerate()
            .map(|(i, t)| json!({ "start": t, "end": t + 5.0, "text": format!(" Line {} about the budget.", i + 1) }))
            .collect();
        axum::Json(json!({ "text": "…", "segments": segments }))
    }
    async fn models() -> axum::Json<Value> {
        axum::Json(
            json!({ "object": "list", "data": [{ "id": "fake-whisper-1", "object": "model" }] }),
        )
    }
    let app = axum::Router::new()
        .route("/v1/chat/completions", post(chat))
        .route("/v1/embeddings", post(embed))
        .route("/v1/audio/transcriptions", post(transcribe))
        .route("/v1/models", axum::routing::get(models));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

impl Device {
    /// A model on this device for chat and embeddings, as Settings → AI saves them.
    fn use_models(&self, base: &str) {
        let Response::AiProviderSaved { provider } = self.handle(Command::SaveAiProvider {
            id: None,
            kind: drusite_core::api::AiKind::OpenAiCompatible,
            name: "Box".into(),
            base_url: Some(base.to_owned()),
            api_key: None,
        }) else {
            panic!()
        };
        for (feature, model) in [
            (drusite_core::api::AiFeature::Chat, "qwen3"),
            (drusite_core::api::AiFeature::Embeddings, "nomic-embed-text"),
        ] {
            self.handle(Command::SetAiFeature {
                feature,
                choice: Some(drusite_core::api::AiChoice {
                    provider: provider.id.clone(),
                    model: model.into(),
                }),
            });
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_runs_on_the_device_and_chats_stay_sealed() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "House".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let roof = mac.create_page("Repairs");
    mac.type_text(
        roof,
        "Shingles blew off in the storm; the roofer comes on Tuesday",
    );
    let taxes = mac.create_page("Paperwork");
    mac.type_text(taxes, "File the property tax form by April");
    let base = fake_models().await;
    mac.use_models(&base);

    // Vectors, made here in batches until there's nothing left to make.
    let mut made = 0;
    loop {
        let n = drusite_core::ai::make_vectors(&mac.core).await.unwrap();
        if n == 0 {
            break;
        }
        made += n;
    }
    assert!(made >= 4, "titles and blocks: {made}");
    assert_eq!(drusite_core::ai::make_vectors(&mac.core).await.unwrap(), 0);
    // A question with none of the note's words still finds it by meaning.
    let (name, vector) = drusite_core::ai::embed_question(&mac.core, "shingle fix date")
        .await
        .unwrap();
    let sources = mac
        .core
        .lock()
        .unwrap()
        .ask_retrieve("shingle fix date", None, Some((&name, &vector)))
        .unwrap();
    assert_eq!(sources[0].page, roof, "{sources:?}");
    assert!(sources.iter().all(|s| s.page != taxes), "{sources:?}");
    // By words alone, the telling word finds it too, and the prompt quotes it.
    let prompt = mac
        .core
        .lock()
        .unwrap()
        .ask_prompt("who is the roofer", &[], "2026-11-29", None, None, [7; 6])
        .unwrap();
    assert_eq!(prompt.sources[0].page, roof);
    assert!(
        prompt
            .messages
            .last()
            .unwrap()
            .text
            .contains("the roofer comes on Tuesday")
    );
    assert!(prompt.system.contains("note-070707070707"));

    // A chat kept in the account's own document, which syncs sealed.
    let asked = drusite_core::asking::user_message("Who is the roofer?", 1);
    let mut answer = drusite_core::asking::user_message("The roofer comes on Tuesday [1].", 2);
    answer.role = drusite_core::api::AskRole::Assistant;
    answer.sources = drusite_core::asking::numbered(&prompt.sources);
    let chat = drusite_core::asking::new_id();
    mac.core
        .lock()
        .unwrap()
        .local_chat_add(&chat, "Who is the roofer?", &[asked, answer])
        .unwrap();
    mac.connect(None);
    let doc = drusite_model::ask::account_document(*ws.as_uuid(), *ada.as_uuid());
    eventually_db("the account document on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM document_updates WHERE doc_id = $1")
                .bind(doc)
                .fetch_one(&pool)
                .await
                .unwrap()
                > 0
        }
    })
    .await;
    let (kind, tree, sealed_under): (String, Option<uuid::Uuid>, Vec<uuid::Uuid>) = (
        sqlx::query_scalar("SELECT kind FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap(),
        sqlx::query_scalar("SELECT tree_id FROM documents WHERE id = $1")
            .bind(doc)
            .fetch_one(&pool)
            .await
            .unwrap(),
        containers_of(&pool, PageId::from_uuid(doc)).await,
    );
    assert_eq!((kind.as_str(), tree), ("account", Some(doc)));
    assert_eq!(sealed_under, [doc], "its own key, not the workspace's");
    let holders: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT DISTINCT user_id FROM e2ee_container_keys WHERE container = $1")
            .bind(doc)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(holders, [*ada.as_uuid()]);
    for stored in stored_bytes(&server, ws).await {
        assert!(!contains(&stored, b"Who is the roofer") && !contains(&stored, b"Tuesday"));
    }
    assert!(
        !mac.titles().iter().any(|t| t.is_empty()),
        "not in the page tree"
    );

    // Another of Ada's devices has the chat; the device made the same first key.
    let mut phone = Device::new(&server, ada, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    let mut listed = Vec::new();
    eventually("the chat on the phone", || {
        listed = phone
            .core
            .lock()
            .unwrap()
            .local_conversations()
            .unwrap_or_default();
        !listed.is_empty()
    })
    .await;
    assert_eq!(listed[0].title, "Who is the roofer?");
    let c = phone
        .core
        .lock()
        .unwrap()
        .local_conversation(&chat)
        .unwrap();
    assert_eq!(c.messages.len(), 2);
    assert_eq!(c.messages[1].sources[0].page, roof);
    assert_eq!(phone.quarantined(), 0);
    mac.disconnect();
    phone.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_lets_the_server_read_pages_when_asked_and_it_keeps_nothing() {
    let models = fake_models().await;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__ASK__CHAT__BASE_URL", models.as_str()),
        ("DRUSITE__ASK__CHAT__MODEL", "qwen3"),
        ("DRUSITE__ASK__CHAT__NAME", "Server Qwen"),
        ("DRUSITE__SEARCH__EMBEDDINGS__BASE_URL", models.as_str()),
        ("DRUSITE__SEARCH__EMBEDDINGS__MODEL", "nomic-embed-text"),
    ])
    .await
    else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "House".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    // Ask works here from the start, before the server has listed the workspace.
    assert!(mac.core.lock().unwrap().server_ai_here());
    let roof = mac.create_page("Repairs");
    mac.type_text(roof, "Shingles blew off; the roofer comes on Tuesday");
    mac.connect(None);
    eventually_db("the workspace on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE workspace_id = $1")
                .bind(ws.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
                >= 2
        }
    })
    .await;
    let embed = format!("api/v1/workspaces/{ws}/embed");
    let texts = json!({ "texts": ["roof work", "tax forms"] });

    // On from the start, so Ask works here as in any workspace. An owner can turn it off, and
    // then nothing is read; only an owner can turn it back on.
    let listed = mac.ok("GET", "api/v1/workspaces", None).await;
    assert_eq!(listed[0]["serverAi"], true, "{listed}");
    mac.ok(
        "PUT",
        &format!("api/v1/workspaces/{ws}/server-ai"),
        Some(json!({ "enabled": false })),
    )
    .await;
    let listed = mac.ok("GET", "api/v1/workspaces", None).await;
    assert_eq!(listed[0]["serverAi"], false, "{listed}");
    let (status, v) = mac.api("POST", &embed, Some(texts.clone())).await;
    assert_ne!(status, 200, "{v}");
    assert!(v.to_string().contains("not_opted_in"), "{v}");
    let stranger = Device::new(
        &server,
        account(&server.state, "eve@example.com").await,
        "Eve",
    )
    .await;
    let (status, _) = stranger
        .api(
            "PUT",
            &format!("api/v1/workspaces/{ws}/server-ai"),
            Some(json!({ "enabled": true })),
        )
        .await;
    assert_eq!(status, 403);
    mac.ok(
        "PUT",
        &format!("api/v1/workspaces/{ws}/server-ai"),
        Some(json!({ "enabled": true })),
    )
    .await;
    let listed = mac.ok("GET", "api/v1/workspaces", None).await;
    assert_eq!(listed[0]["serverAi"], true, "{listed}");

    // Vectors of what the device sends, made and forgotten.
    let made = mac.ok("POST", &embed, Some(texts.clone())).await;
    assert_eq!(made["model"], "nomic-embed-text");
    assert_eq!(made["vectors"].as_array().unwrap().len(), 2);
    assert_eq!(made["vectors"][0][0], 1.0);

    // An answer to the prompt the device built, streamed and not kept.
    let prompt = mac
        .core
        .lock()
        .unwrap()
        .ask_prompt("who is the roofer", &[], "2026-11-29", None, None, [9; 6])
        .unwrap();
    let url = server
        .url
        .join(&format!("api/v1/workspaces/{ws}/ask/prompted"))
        .unwrap();
    let proof =
        drusite_core::auth::proof(&mac.key, "POST", &url, Some(&mac.access), now()).unwrap();
    let answer = reqwest::Client::new()
        .post(url)
        .header("authorization", format!("DPoP {}", mac.access))
        .header("dpop", proof)
        .json(&json!({
            "system": prompt.system,
            "messages": prompt.messages,
            "blocks": [[roof, prompt.sources[0].block]],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    let body = answer.text().await.unwrap();
    assert!(body.contains("The roofer comes on Tuesday"), "{body}");
    assert!(
        body.contains("event: done") && body.contains("Server Qwen"),
        "{body}"
    );
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ask_conversations WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, 0, "no chat on the server");
    let audited: Vec<(String, String)> = sqlx::query_as(
        "SELECT feature, blocks::text FROM ai_audit WHERE workspace_id = $1 ORDER BY at",
    )
    .bind(ws.as_uuid())
    .fetch_all(&pool)
    .await
    .unwrap();
    let features: Vec<&str> = audited.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(features, ["embed-e2ee", "ask-e2ee"]);
    assert!(audited.iter().all(|(_, b)| !b.contains("roofer")));

    // Page views are metadata: not counted in an encrypted workspace unless an owner says so.
    let analytics = format!("api/v1/workspaces/{ws}/analytics");
    assert_eq!(mac.ok("GET", &analytics, None).await["enabled"], false);
    let view = json!({ "views": [{ "page": roof, "at": now() * 1000 }] });
    let views = format!("api/v1/workspaces/{ws}/views");
    assert_eq!(
        mac.ok("POST", &views, Some(view.clone())).await["counted"],
        0
    );
    let (status, _) = stranger
        .api("PUT", &analytics, Some(json!({ "enabled": true })))
        .await;
    assert_ne!(status, 200);
    mac.ok("PUT", &analytics, Some(json!({ "enabled": true })))
        .await;
    assert_eq!(mac.ok("POST", &views, Some(view)).await["counted"], 1);

    // Off again: nothing more is read.
    mac.ok(
        "PUT",
        &format!("api/v1/workspaces/{ws}/server-ai"),
        Some(json!({ "enabled": false })),
    )
    .await;
    let (status, _) = mac.api("POST", &embed, Some(texts)).await;
    assert_ne!(status, 200);
    mac.disconnect();
}

/// A WAV: a tone, which the audio code takes for someone talking, for `secs`.
fn spoken(secs: u32) -> Vec<u8> {
    let rate = 16_000u32;
    let samples: Vec<i16> = (0..rate * secs)
        .map(|i| {
            ((f64::from(i) / f64::from(rate) * 300.0 * std::f64::consts::TAU).sin() * 8000.0) as i16
        })
        .collect();
    let data = u32::try_from(samples.len() * 2).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_makes_meeting_notes_sealed_to_the_account() {
    use base64::Engine as _;
    let models = fake_models().await;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__ASK__CHAT__BASE_URL", models.as_str()),
        ("DRUSITE__ASK__CHAT__MODEL", "qwen3"),
        ("DRUSITE__AI__PROVIDERS__LAB__BASE_URL", models.as_str()),
        (
            "DRUSITE__AI__PROVIDERS__LAB__MODELS",
            r#"["fake-whisper-1"]"#,
        ),
    ])
    .await
    else {
        return;
    };
    let _worker = drusite_server::meetings::spawn_worker(server.state.clone());
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Work".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Standup");
    mac.connect(None);
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE id = $1")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
                == 1
        }
    })
    .await;
    let base = format!("api/v1/workspaces/{ws}/meetings/{page}");
    let audio = spoken(12);
    let blob = blake3::hash(&audio).to_hex().to_string();
    let start = |recording: &str| {
        json!({
            "blob": blob, "name": "standup.wav", "mime": "audio/wav",
            "transcription": "server:lab/fake-whisper-1", "summaries": "server:ask/qwen3",
            "recording": recording, "notes": "Ask about the budget",
        })
    };

    // Not while an owner has turned the server's AI off.
    mac.ok(
        "PUT",
        &format!("api/v1/workspaces/{ws}/server-ai"),
        Some(json!({ "enabled": false })),
    )
    .await;
    let (status, v) = mac
        .api("POST", &format!("{base}/transcribe"), Some(start("x")))
        .await;
    assert_ne!(status, 202, "{v}");
    mac.ok(
        "PUT",
        &format!("api/v1/workspaces/{ws}/server-ai"),
        Some(json!({ "enabled": true })),
    )
    .await;

    // The readable recording, for this job; then the job.
    let url = server.url.join(&format!("{base}/recording")).unwrap();
    let proof = drusite_core::auth::proof(&mac.key, "PUT", &url, Some(&mac.access), now()).unwrap();
    let sent: Value = reqwest::Client::new()
        .put(url)
        .header("authorization", format!("DPoP {}", mac.access))
        .header("dpop", proof)
        .body(audio.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let recording = sent["recording"].as_str().unwrap().to_owned();
    let (status, v) = mac
        .api(
            "POST",
            &format!("{base}/transcribe"),
            Some(start(&recording)),
        )
        .await;
    assert_eq!(status, 202, "{v}");

    // It runs, and what it made waits, sealed to Ada's account key. Waits for the job to end,
    // not only for its result: the readable copy goes before then.
    let mut job = Value::Null;
    for _ in 0..150 {
        let list = mac
            .ok("GET", &format!("api/v1/workspaces/{ws}/meetings"), None)
            .await;
        if list[0]["state"] == "done" || list[0]["state"] == "failed" {
            job = list[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(job["state"], "done", "{job}");
    let b64 = |v: &Value| {
        base64::engine::general_purpose::STANDARD
            .decode(v.as_str().unwrap())
            .unwrap()
    };
    let (key, sealed) = (b64(&job["resultKey"]), b64(&job["result"]));
    assert!(!contains(&sealed, b"budget"), "sealed, not readable");
    // The recording and the notes it was sent are gone, and no parts were kept.
    let objects = server.state.blobs().every_object().await.unwrap();
    assert!(!objects.iter().any(|o| contains(o, &audio[..200])));
    let (notes, readable_left): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT notes, readable FROM meeting_jobs WHERE page_id = $1")
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((notes, readable_left), (None, None));
    let parts: i64 = sqlx::query_scalar("SELECT count(*) FROM meeting_parts WHERE page_id = $1")
        .bind(page.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(parts, 0);

    // Not for a job this device didn't ask for.
    let id: uuid::Uuid = job["job"].as_str().unwrap().parse().unwrap();
    let version = u32::try_from(job["resultVersion"].as_u64().unwrap()).unwrap();
    let arrived = |page| {
        mac.core
            .lock()
            .unwrap()
            .sealed_meeting_arrived(page, id, version, &key, &sealed)
            .unwrap()
    };
    assert!(!arrived(page), "not asked for here");
    let before = mac.text(page).unwrap();
    assert!(!before.contains("budget"), "{before}");
    mac.handle(Command::ClosePage { page });
    mac.core
        .lock()
        .unwrap()
        .meeting_asked(ws, id, page, Some(&blob), true)
        .unwrap();
    // Nor into another page than the one it was asked about.
    let other = mac.create_page("Diary");
    assert!(!arrived(other));

    // Ada's device opens it into the page, and the server forgets it.
    mac.core
        .lock()
        .unwrap()
        .sealed_meeting_arrived(
            page,
            job["job"].as_str().unwrap().parse().unwrap(),
            u32::try_from(job["resultVersion"].as_u64().unwrap()).unwrap(),
            &key,
            &sealed,
        )
        .unwrap();
    let text = mac.text(page).unwrap();
    assert!(text.contains("Line 1 about the budget."), "{text}");
    assert!(
        text.contains("The roofer comes on Tuesday"),
        "the summary: {text}"
    );
    mac.handle(Command::ClosePage { page });
    let _: Value = mac.ok("DELETE", &format!("{base}/result"), None).await;
    let list = mac
        .ok("GET", &format!("api/v1/workspaces/{ws}/meetings"), None)
        .await;
    assert_eq!(list, json!([]));
    let left: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT result FROM meeting_jobs WHERE page_id = $1")
            .bind(page.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(left.is_none());

    // Since 0.7.4, a summary is asked for on its own: the device sends what it read from the
    // page, and gets back a summary alone, sealed.
    let (status, v) = mac
        .api(
            "POST",
            &format!("{base}/summarize"),
            Some(json!({ "summaries": "server:ask/qwen3" })),
        )
        .await;
    assert_eq!(status, 400, "nothing sent to summarize: {v}");
    let (status, v) = mac
        .api(
            "POST",
            &format!("{base}/summarize"),
            Some(json!({
                "summaries": "server:ask/qwen3",
                "transcript": "Line 1 about the budget.", "notes": "Ask about the budget",
            })),
        )
        .await;
    assert_eq!(status, 202, "{v}");
    let mut job = Value::Null;
    for _ in 0..150 {
        let list = mac
            .ok("GET", &format!("api/v1/workspaces/{ws}/meetings"), None)
            .await;
        if list[0]["state"] == "done" || list[0]["state"] == "failed" {
            job = list[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(job["state"], "done", "{job}");
    let (key, sealed) = (b64(&job["resultKey"]), b64(&job["result"]));
    assert!(!contains(&sealed, b"budget"), "sealed, not readable");
    let kept: (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT notes, transcript FROM meeting_jobs WHERE page_id = $1 AND kind = 'summarize'",
    )
    .bind(page.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, (None, None), "what was sent is forgotten");
    mac.core
        .lock()
        .unwrap()
        .meeting_asked(
            ws,
            job["job"].as_str().unwrap().parse().unwrap(),
            page,
            None,
            true,
        )
        .unwrap();
    mac.core
        .lock()
        .unwrap()
        .sealed_meeting_arrived(
            page,
            job["job"].as_str().unwrap().parse().unwrap(),
            u32::try_from(job["resultVersion"].as_u64().unwrap()).unwrap(),
            &key,
            &sealed,
        )
        .unwrap();
    let text = mac.text(page).unwrap();
    assert_eq!(
        text.matches("The roofer comes on Tuesday").count(),
        1,
        "{text}"
    );
    assert!(
        text.contains("Line 1 about the budget."),
        "the transcript stays: {text}"
    );
    mac.handle(Command::ClosePage { page });
    mac.disconnect();
}

/// Turns encryption off for `device`'s open workspace, as its owner does.
async fn turn_off(device: &Device, ws: WorkspaceId) {
    let body = device.core.lock().unwrap().begin_decryption().unwrap();
    device
        .ok(
            "POST",
            &format!("api/v1/workspaces/{ws}/encryption"),
            Some(body),
        )
        .await;
}

/// Converts `device`'s open workspace as the app does in the background, batch after batch, until
/// the server says it's done.
async fn convert_until_done(device: &Device, ws: WorkspaceId) {
    for _ in 0..400 {
        let status = device
            .ok(
                "GET",
                &format!("api/v1/workspaces/{ws}/encryption?checks=files"),
                None,
            )
            .await;
        device
            .core
            .lock()
            .unwrap()
            .turned_off(status["proof"].as_str())
            .unwrap();
        let Some(to) = status["converting"].as_str() else {
            let encrypted = status["encryption"] == "encrypted";
            device
                .core
                .lock()
                .unwrap()
                .conversion_finished(encrypted)
                .unwrap();
            return;
        };
        device.core.lock().unwrap().conversion_started(to).unwrap();
        let mut placed = drusite_core::conversion::Placed::default();
        let questions = device.core.lock().unwrap().conversion_questions(20);
        for asked in questions.unwrap() {
            let path = format!("api/v1/workspaces/{ws}/encryption/files");
            let answer = device.ok("POST", &path, Some(asked.clone())).await;
            placed.take(&asked, &answer);
        }
        let batch = device
            .core
            .lock()
            .unwrap()
            .conversion_batch(20, Some(&placed))
            .unwrap();
        if let Some(batch) = batch {
            let (status, done) = device
                .api(
                    "POST",
                    &format!("api/v1/workspaces/{ws}/encryption/documents"),
                    Some(batch),
                )
                .await;
            assert_eq!(status, 200, "{done}");
            let ids: Vec<uuid::Uuid> = serde_json::from_value(done["done"].clone()).unwrap();
            let rekey: Vec<uuid::Uuid> = serde_json::from_value(done["rekey"].clone()).unwrap();
            device
                .core
                .lock()
                .unwrap()
                .conversion_done(&ids, &rekey)
                .unwrap();
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the conversion never finished");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_standard_workspace_is_encrypted_and_back_again() {
    use base64::Engine as _;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Work".into(),
        icon: String::new(),
        encrypted: false,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Budget");
    mac.type_text(page, "Rent is due on the first");
    let picture = b"PNG pretend chart of the budget".to_vec();
    let Response::Attachment { kind } = mac.handle(Command::AddAttachment {
        name: "chart.png".into(),
        mime: "image/png".into(),
        data: base64::engine::general_purpose::STANDARD.encode(&picture),
    }) else {
        panic!()
    };
    let drusite_model::BlockKind::Attachment {
        blob, sealed: None, ..
    } = kind.clone()
    else {
        panic!("a standard workspace's file isn't sealed: {kind:?}")
    };
    mac.handle(Command::OpenPage { page });
    mac.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertBlock { after: None, kind }],
    });
    mac.handle(Command::ClosePage { page });
    let other = mac.create_page("Plans");
    mac.type_text(other, "Holiday in June");
    let diary = mac.create_page("Diary");
    mac.type_text(diary, "Private thoughts");
    mac.connect(None);
    eventually_db("the standard workspace and its file on the server", || {
        let pool = pool.clone();
        async move {
            let docs: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM documents WHERE workspace_id = $1 AND head_seq > 0",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
            let files: i64 =
                sqlx::query_scalar("SELECT count(*) FROM attachments WHERE workspace_id = $1")
                    .bind(ws.as_uuid())
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            docs >= 4 && files == 1
        }
    })
    .await;
    // Her diary is private: a restricted tree, which her own device converts, with its own key.
    mac.ok(
        "POST",
        &format!("api/v1/workspaces/{ws}/pages/{diary}/move"),
        Some(json!({ "to": "private" })),
    )
    .await;
    mac.refresh_trees(ws).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    mac.refresh_trees(ws).await;

    // Ada turns encryption on, and her Mac converts it.
    let body = mac.core.lock().unwrap().begin_encryption().unwrap();
    mac.ok(
        "POST",
        &format!("api/v1/workspaces/{ws}/encryption"),
        Some(body),
    )
    .await;
    convert_until_done(&mac, ws).await;
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM documents WHERE workspace_id = $1 AND NOT encrypted",
    )
    .bind(ws.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    for stored in stored_bytes(&server, ws).await {
        assert!(!contains(&stored, b"Rent is due") && !contains(&stored, b"Holiday"));
        assert!(!contains(&stored, b"Private thoughts"));
    }
    let trees: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT e.container) FROM e2ee_container_epochs e
         JOIN documents d ON d.id = e.container AND d.kind = 'tree' WHERE e.workspace_id = $1",
    )
    .bind(ws.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(trees, 1, "the private tree has a key of its own");
    let files: Vec<i32> =
        sqlx::query_scalar("SELECT key_version FROM attachments WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(files, [0], "only the sealed copy of the file is left");
    let indexed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM search_blocks WHERE workspace_id = $1")
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(indexed, 0);
    // Editing goes on, sealed.
    mac.type_text(page, " of each month");

    // Another of Ada's devices reads all of it, the file too.
    let mut phone = Device::new(&server, ada, "Phone").await;
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("the workspace on the phone", || phone.workspace() == ws).await;
    phone.refresh_trees(ws).await;
    eventually("the diary on the phone", || {
        phone
            .text(diary)
            .is_some_and(|t| t.contains("Private thoughts"))
    })
    .await;
    eventually("the budget on the phone", || {
        phone
            .text(page)
            .is_some_and(|t| t.contains("Rent is due on the first") && t.contains("of each month"))
    })
    .await;
    assert_eq!(read_file(&phone, &blob).await, picture);
    assert_eq!(phone.quarantined(), 0);
    phone.disconnect();

    // And off again: readable to the server, its file too. An app from before 0.14 can't: the other
    // devices would have only the server's word for it.
    let (status, v) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/encryption"),
            Some(json!({ "to": "standard" })),
        )
        .await;
    assert_eq!((status, v["error"].as_str()), (400, Some("update_app")));
    // Nor does anything else that isn't what an app sends: it's refused whole, and changes nothing.
    for body in [
        json!({}),
        json!({ "to": "plain" }),
        json!({ "to": "standard", "proof": "not base64!" }),
        json!({ "to": "standard", "proof": [1, 2, 3] }),
        json!({ "to": "encrypted", "checksFiles": "yes" }),
        json!({ "to": "encrypted", "checksFiles": true, "keys": [{ "epoch": 1 }] }),
    ] {
        let (status, v) = mac
            .api(
                "POST",
                &format!("api/v1/workspaces/{ws}/encryption"),
                Some(body.clone()),
            )
            .await;
        assert_eq!(status, 422, "{body}: {v}");
    }
    let kept: (String, Option<String>) =
        sqlx::query_as("SELECT encryption, converting FROM workspaces WHERE id = $1")
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, ("encrypted".to_owned(), None));
    turn_off(&mac, ws).await;
    convert_until_done(&mac, ws).await;
    let encryption: String = sqlx::query_scalar("SELECT encryption FROM workspaces WHERE id = $1")
        .bind(ws.as_uuid())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(encryption, "standard");
    let text = {
        let mut tx = server.state.db().as_system().await.unwrap();
        let doc = drusite_server::sync::store::load(&server.state, &mut tx, *page.as_uuid())
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        drusite_crdt::Page::load_all(&doc.parts())
            .unwrap()
            .blocks()
            .unwrap()
            .iter()
            .map(drusite_model::Block::text)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert!(
        text.contains("Rent is due on the first") && text.contains("of each month"),
        "{text}"
    );
    eventually_db("the file kept the standard way again", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Vec<i32>>(
                "SELECT array_agg(key_version) FROM attachments WHERE workspace_id = $1",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap_or_default()
            .iter()
            .all(|v| *v > 0)
        }
    })
    .await;
    // A device that never had it gets it from the page, whose history has the key it had there.
    let mut tablet = Device::new(&server, ada, "Tablet").await;
    tablet.connect(Some(ws));
    eventually("the budget on the tablet", || tablet.text(page).is_some()).await;
    assert_eq!(read_file(&tablet, &blob).await, picture);
    mac.disconnect();
    tablet.disconnect();
}

/// Turning encryption on gives each file a key, in the pages it's on. Someone who can write in the
/// workspace names files they haven't got in pages of theirs, by their hashes: they get no key there,
/// and those who have the files lose nothing by it.
#[tokio::test(flavor = "multi_thread")]
async fn encrypting_gives_nobody_the_key_of_a_file_they_only_name() {
    use drusite_model::{BlockKind, CoverImage, PageCover, PageFile, PageIcon};
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;
    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: false,
    });
    let ws = mac.workspace();
    let attach = |device: &Device, page: PageId, bytes: &[u8]| {
        use base64::Engine as _;
        let Response::Attachment { kind } = device.handle(Command::AddAttachment {
            name: "a.png".into(),
            mime: "image/png".into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }) else {
            panic!()
        };
        put_block(device, page, kind)
    };
    let offer = mac.create_page("Offer");
    let open = mac.create_page("Open");
    let trap = mac.create_page("Trap");
    let secret = attach(&mac, offer, b"PNG what we offer");
    let shared = attach(&mac, open, b"PNG for everyone");
    let logo = attach(&mac, open, b"PNG the logo");
    let picture = |blob: &str| PageFile {
        blob: blob.to_owned(),
        mime: "image/png".into(),
        sealed: None,
    };
    mac.handle(Command::SetPageIcon {
        page: open,
        icon: Some(PageIcon::Image {
            file: picture(&logo),
        }),
    });
    mac.connect(None);
    eventually_db("everything on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT (SELECT count(*) FROM documents WHERE head_seq > 0) >= 4
                    AND (SELECT count(*) FROM attachments) = 3",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;
    // The offer is Sam's alone.
    let path = format!("api/v1/workspaces/{ws}/pages/{offer}/move");
    mac.ok("POST", &path, Some(json!({ "to": "private" })))
        .await;
    mac.refresh_trees(ws).await;
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
    )
    .bind(ws.as_uuid())
    .bind(alex.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    laptop.connect(Some(ws));
    eventually("the pages on Alex's laptop", || {
        laptop.workspace() == ws && laptop.text(trap).is_some() && laptop.text(open).is_some()
    })
    .await;
    assert!(laptop.text(offer).is_none());

    // Alex names the offer's picture every way there is, beside one that's really everyone's.
    let named = |blob: &str| BlockKind::Attachment {
        blob: blob.to_owned(),
        name: "a.png".into(),
        mime: "image/png".into(),
        size: 5,
        sealed: None,
    };
    put_block(&laptop, trap, named(&secret));
    put_block(&laptop, trap, named(&shared));
    put_block(&laptop, trap, named(&"0".repeat(64)));
    laptop.handle(Command::SetPageCover {
        page: trap,
        cover: Some(PageCover {
            image: CoverImage::Image {
                file: picture(&secret),
            },
            position: 50,
        }),
    });
    laptop.handle(Command::AddWorkspaceIcon {
        name: "mine".into(),
        file: picture(&secret),
    });
    let icons = |device: &Device| match device.handle(Command::WorkspaceIcons) {
        Response::WorkspaceIcons { icons } => icons,
        other => panic!("{other:?}"),
    };
    eventually("Alex's on Sam's Mac", || {
        attachments_of(&mac, trap).len() == 3 && icons(&mac).len() == 1
    })
    .await;

    // An app from before 0.14.1 would write a key wherever a file is named: it's asked to update,
    // and leaves converting to the others.
    let encryption = format!("api/v1/workspaces/{ws}/encryption");
    let mut body = mac.core.lock().unwrap().begin_encryption().unwrap();
    body.as_object_mut().unwrap().remove("checksFiles");
    let (status, v) = mac.api("POST", &encryption, Some(body)).await;
    assert_eq!((status, v["error"].as_str()), (400, Some("update_app")));
    mac.core.lock().unwrap().conversion_refused().unwrap();
    let body = mac.core.lock().unwrap().begin_encryption().unwrap();
    mac.ok("POST", &encryption, Some(body)).await;
    let (status, v) = mac.api("GET", &encryption, None).await;
    assert_eq!((status, v["error"].as_str()), (400, Some("update_app")));

    // Sam's Mac has every file, and converts it all.
    convert_until_done(&mac, ws).await;
    let keys = |device: &Device, page: PageId| -> Vec<(String, bool)> {
        attachments_of(device, page)
            .into_iter()
            .map(|k| match k {
                BlockKind::Attachment { blob, sealed, .. } => (blob, sealed.is_some()),
                _ => unreachable!(),
            })
            .collect()
    };
    let trapped = keys(&mac, trap);
    assert!(trapped.contains(&(secret.clone(), false)), "{trapped:?}");
    assert!(trapped.contains(&(shared.clone(), true)), "{trapped:?}");
    assert!(trapped.contains(&("0".repeat(64), false)), "{trapped:?}");
    assert_eq!(keys(&mac, offer), [(secret.clone(), true)]);
    assert!(keys(&mac, open).iter().all(|(_, key)| *key));
    assert!(icons(&mac)[0].file.sealed.is_none());
    let entry = |device: &Device, page: PageId| {
        let Response::Pages { pages } = device.handle(Command::ListPages) else {
            panic!()
        };
        pages.into_iter().find(|p| p.id == page).unwrap()
    };
    let Some(PageIcon::Image { file }) = entry(&mac, open).icon else {
        panic!()
    };
    assert!(file.sealed.is_some(), "the page's icon has its key");

    // Alex's laptop goes on, and has what it may have and no more.
    let status = laptop
        .ok("GET", &format!("{encryption}?checks=files"), None)
        .await;
    assert_eq!(status["encryption"], "encrypted");
    mac.type_text(open, "after: ");
    laptop.sync().await;
    eventually("what Sam writes after, on Alex's laptop", || {
        laptop.text(open).is_some_and(|t| t.contains("after"))
    })
    .await;
    for (blob, bytes) in [
        (&shared, &b"PNG for everyone"[..]),
        (&logo, b"PNG the logo"),
    ] {
        assert_eq!(read_file(&laptop, blob).await, bytes);
    }
    let asked = laptop.core.lock().unwrap().handle(Command::ReadAttachment {
        blob: secret.clone(),
    });
    assert!(asked.is_err());
    tokio::time::sleep(Duration::from_secs(1)).await;
    let held = laptop.core.lock().unwrap().attachment(&secret).unwrap();
    assert_eq!(held, None);
    // Nor is the key anywhere in what the laptop has.
    let Some(BlockKind::Attachment {
        sealed: Some(key), ..
    }) = attachments_of(&mac, offer).into_iter().next()
    else {
        panic!()
    };
    for page in [open, trap] {
        assert!(!format!("{:?}", attachments_of(&laptop, page)).contains(&key.key));
    }
    // Sam gives it to everyone after all, by adding it again.
    attach(&mac, open, b"PNG what we offer");
    eventually("the picture's block on Alex's laptop", || {
        keys(&laptop, open).contains(&(secret.clone(), true))
    })
    .await;
    assert_eq!(read_file(&laptop, &secret).await, b"PNG what we offer");
    mac.disconnect();
    laptop.disconnect();
}

/// Two people wrote in the same page, and the owner turns encryption off: the owner's device sends the
/// whole page back readable, the other's changes with it, and each change stays its writer's.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_two_people_wrote_in_is_readable_again() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;
    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "launch on friday");
    mac.connect(None);
    eventually_db("the workspace on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;
    let (status, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["alex@example.com"], "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{invited}");
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    let cookie = browser(&server.state, alex).await;
    assert_eq!(join(&server.url, &cookie, &link).await, 200);
    laptop.connect(Some(ws));
    eventually("the page on Alex's laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("friday"))
    })
    .await;
    laptop.type_text(page, " at noon");
    eventually("Alex's edit on Sam's Mac", || {
        mac.text(page).is_some_and(|t| t.contains("noon"))
    })
    .await;

    let writers = || async {
        sqlx::query_as::<_, (i64, uuid::Uuid)>(
            "SELECT peer, user_id FROM document_peers WHERE doc_id = $1 ORDER BY peer",
        )
        .bind(page.as_uuid())
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let before = writers().await;
    for who in [sam, alex] {
        assert!(before.iter().any(|(_, u)| u == who.as_uuid()), "{before:?}");
    }

    // Each adds a picture; and Alex names Sam's on another page, with a key that isn't its own.
    let attach = |device: &Device, page: PageId, bytes: &[u8]| {
        use base64::Engine as _;
        let Response::Attachment { kind } = device.handle(Command::AddAttachment {
            name: "a.png".into(),
            mime: "image/png".into(),
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }) else {
            panic!()
        };
        put_block(device, page, kind)
    };
    let sams = attach(&mac, page, b"PNG Sam's picture");
    let alexs = attach(&laptop, page, b"PNG Alex's picture");
    let trap = mac.create_page("Trap");
    eventually("the other page on Alex's laptop", || {
        laptop.text(trap).is_some()
    })
    .await;
    put_block(
        &laptop,
        trap,
        drusite_model::BlockKind::Attachment {
            blob: sams.clone(),
            name: "a.png".into(),
            mime: "image/png".into(),
            size: 5,
            sealed: Some(drusite_model::SealedFile {
                id: "0".repeat(64),
                key: "A".repeat(43),
            }),
        },
    );
    eventually("all of it on Sam's Mac", || {
        attachments_of(&mac, page).len() == 2 && attachments_of(&mac, trap).len() == 1
    })
    .await;
    read_file(&mac, &alexs).await;
    let before = writers().await;

    turn_off(&mac, ws).await;
    convert_until_done(&mac, ws).await;
    // (Sam's Mac wrote too, taking the pictures' keys off the page.)
    let after = writers().await;
    assert!(
        before.iter().all(|w| after.contains(w)),
        "each change is still its writer's: {after:?}"
    );
    // Whoever converted it, both pictures open for both, on the page where their keys were right.
    for blob in [&sams, &alexs] {
        for device in [&mac, &laptop] {
            let path = format!("api/v1/workspaces/{ws}/attachments/{blob}");
            let mut status = 0;
            for _ in 0..100 {
                status = device.api("GET", &path, None).await.0;
                if status == 200 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(status, 200);
        }
    }
    let proven: Vec<uuid::Uuid> =
        sqlx::query_scalar("SELECT doc_id FROM file_places WHERE workspace_id = $1 AND proven")
            .bind(ws.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(proven, [*page.as_uuid(); 2]);
    let text = {
        let mut tx = server.state.db().as_system().await.unwrap();
        let doc = drusite_server::sync::store::load(&server.state, &mut tx, *page.as_uuid())
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        drusite_crdt::Page::load_all(&doc.parts())
            .unwrap()
            .blocks()
            .unwrap()
            .iter()
            .map(drusite_model::Block::text)
            .collect::<String>()
    };
    assert!(text.contains("launch on friday at noon"), "{text}");

    // Both write on in it.
    convert_until_done(&laptop, ws).await;
    laptop.type_text(page, ", says Alex");
    eventually("Alex's next edit on Sam's Mac", || {
        mac.text(page).is_some_and(|t| t.contains("says Alex"))
    })
    .await;
    mac.type_text(page, " and Sam");
    eventually("Sam's on Alex's laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("and Sam"))
    })
    .await;
    mac.disconnect();
    laptop.disconnect();
}

/// A device that was away while an owner turned encryption off, and one that was away while it went
/// off and on again, go on: the server passes them the owner's proof, which they check with the key
/// they have.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_away_while_encryption_was_turned_off_catches_up() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let mut mac = Device::new(&server, ada, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Work".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Budget");
    mac.type_text(page, "Rent");
    mac.connect(None);
    let mut away = Vec::new();
    for name in ["Phone", "Tablet"] {
        let mut d = Device::new(&server, ada, name).await;
        approve(&mac, &d).await;
        d.sync().await;
        d.connect(Some(ws));
        eventually("the page on the other device", || {
            d.text(page).is_some_and(|t| t.contains("Rent"))
        })
        .await;
        d.disconnect();
        d.core.lock().unwrap().sync_stop();
        away.push(d);
    }
    let (mut tablet, mut phone) = (away.pop().unwrap(), away.pop().unwrap());

    turn_off(&mac, ws).await;
    convert_until_done(&mac, ws).await;
    mac.type_text(page, "Due: ");
    // The phone only syncs, as the browser does: it's never asked to convert anything.
    phone.type_text(page, "Phone: ");
    phone.connect(None);
    eventually("what was written since, on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("Due: "))
    })
    .await;
    eventually("the phone's, on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("Phone: "))
    })
    .await;
    phone.disconnect();

    // On again, with a new key, while the tablet is still away.
    let body = mac.core.lock().unwrap().begin_encryption().unwrap();
    mac.ok(
        "POST",
        &format!("api/v1/workspaces/{ws}/encryption"),
        Some(body),
    )
    .await;
    convert_until_done(&mac, ws).await;
    mac.type_text(page, "Sealed: ");
    tablet.connect(None);
    eventually("what was sealed with the new key, on the tablet", || {
        tablet.text(page).is_some_and(|t| t.contains("Sealed: "))
    })
    .await;
    phone.connect(None);
    eventually("and on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("Sealed: "))
    })
    .await;
    tablet.type_text(page, "Tablet: ");
    phone.type_text(page, "Again: ");
    eventually("theirs, on the Mac", || {
        mac.text(page)
            .is_some_and(|t| t.contains("Tablet: ") && t.contains("Again: "))
    })
    .await;
    for stored in stored_bytes(&server, ws).await {
        for word in [&b"Tablet"[..], b"Again", b"Sealed"] {
            assert!(!contains(&stored, word));
        }
    }
    for mut d in [mac, tablet, phone] {
        d.disconnect();
    }
}

// ---- Agent tokens that carry their key (docs/security/e2ee.md §6.9) ----------------------------

/// Everything any test in this binary logs, at every level, spans included: what an operator's
/// log collector would get.
fn captured_logs() -> &'static Arc<Mutex<Vec<u8>>> {
    static LOGS: std::sync::OnceLock<Arc<Mutex<Vec<u8>>>> = std::sync::OnceLock::new();
    LOGS.get_or_init(|| {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let writer = Arc::clone(&buffer);
        let make = move || Capture(Arc::clone(&writer));
        // Every level, through the server's own filter (as `RUST_LOG=trace` would be).
        let _ = tracing_subscriber::fmt()
            .with_env_filter(drusite_server::telemetry::keep_notes_out(
                tracing_subscriber::EnvFilter::new("trace"),
            ))
            .with_span_events(tracing_subscriber::fmt::format::FmtSpan::FULL)
            .with_ansi(false)
            .with_writer(make)
            .try_init();
        buffer
    })
}

struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// An MCP client over plain HTTP, with a bearer token.
struct Mcp {
    url: Url,
    token: String,
}

impl Mcp {
    async fn post(&self, body: &Value) -> reqwest::Response {
        reqwest::Client::new()
            .post(self.url.clone())
            .header("authorization", format!("Bearer {}", self.token))
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-06-18")
            .json(body)
            .send()
            .await
            .unwrap()
    }

    /// Calls a tool: its text, and whether it was an error. `None` when the token is refused.
    async fn try_tool(&self, name: &str, arguments: Value) -> Option<(String, bool)> {
        let r = self
            .post(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": name, "arguments": arguments },
            }))
            .await;
        if r.status() == 401 {
            return None;
        }
        assert_eq!(r.status(), 200);
        let v: Value = r.json().await.unwrap();
        assert!(v.get("error").is_none(), "{name}: {v}");
        Some((
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned(),
            v["result"]["isError"].as_bool().unwrap_or(false),
        ))
    }

    async fn tool(&self, name: &str, arguments: Value) -> (String, bool) {
        self.try_tool(name, arguments)
            .await
            .expect("the token was refused")
    }

    async fn ok(&self, name: &str, arguments: Value) -> String {
        let (text, error) = self.tool(name, arguments).await;
        if error {
            let logged = String::from_utf8_lossy(&captured_logs().lock().unwrap()).into_owned();
            for line in logged
                .lines()
                .filter(|l| l.contains("ERROR") || l.contains("WARN"))
            {
                eprintln!("{line}");
            }
        }
        assert!(!error, "{name}: {text}");
        text
    }
}

/// Every row of every table, as text (bytea as hex): what a database dump or backup holds.
async fn dump(pool: &sqlx::PgPool) -> String {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY tablename",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let mut out = String::new();
    for t in tables {
        let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT t::text FROM \"{t}\" t"
        )))
        .fetch_all(pool)
        .await
        .unwrap();
        for r in rows {
            out.push_str(&r);
            out.push('\n');
        }
    }
    out
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

async fn token_wraps(pool: &sqlx::PgPool, grant: uuid::Uuid) -> Vec<i32> {
    sqlx::query_scalar("SELECT epoch FROM e2ee_token_keys WHERE grant_id = $1 ORDER BY epoch")
        .bind(grant)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn epochs(pool: &sqlx::PgPool, ws: WorkspaceId) -> i32 {
    sqlx::query_scalar("SELECT max(epoch) FROM e2ee_container_epochs WHERE container = $1")
        .bind(ws.as_uuid())
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_token_uses_an_encrypted_workspace_through_the_servers_mcp() {
    let logs = captured_logs();
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;

    // Sam's encrypted workspace, with a page.
    mac.handle(Command::CreateWorkspace {
        name: "Garden".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Garden plans");
    mac.type_text(page, "plant the zucchini-7f3a");
    mac.connect(None);
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;

    // The Mac makes a token for it: the server gets the hash, the certificate and the wrap.
    let Response::AgentTokenMade { token, body } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    }) else {
        panic!("no token");
    };
    let token = token.0.clone();
    assert!(token.starts_with("dra_") && token.len() == 4 + 43);
    let mut body: Value = serde_json::from_str(&body).unwrap();
    assert!(body.get("token").is_none());
    let grant: uuid::Uuid = body["id"].as_str().unwrap().parse().unwrap();
    body["name"] = json!("Hermes");
    body["days"] = json!(30);
    body["write"] = json!(true);
    body["workspaces"] = json!([ws.to_string()]);
    let made = mac.ok("POST", "api/v1/agent-tokens", Some(body)).await;
    assert!(made["mcpUrl"].as_str().unwrap().ends_with("/mcp"));
    assert_eq!(token_wraps(&pool, grant).await, vec![1]);

    // Members see it can read the workspace, and whose it is.
    let members = mac
        .ok("GET", &format!("api/v1/workspaces/{ws}/members"), None)
        .await;
    assert_eq!(members["agentTokens"][0]["name"], "Hermes");
    assert_eq!(members["agentTokens"][0]["user"], sam.to_string());
    // Settings → Agents lists it.
    let agents = mac.ok("GET", "api/v1/agent-tokens", None).await;
    assert_eq!(agents[0]["kind"], "token");
    assert_eq!(agents[0]["encryptedWorkspaces"][0], ws.to_string());

    // The agent reads, searches, edits and makes a page, exactly as in a standard workspace.
    let mcp = Mcp {
        url: server.url.join("mcp").unwrap(),
        token: token.clone(),
    };
    let listed = mcp.ok("list_workspaces", json!({})).await;
    assert!(listed.contains(&ws.to_string()), "{listed}");
    assert!(!listed.contains("encrypted:"), "{listed}");
    let read = mcp
        .ok("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(read.contains("zucchini-7f3a"), "{read}");
    let found = mcp.ok("search", json!({ "query": "zucchini-7f3a" })).await;
    assert!(found.contains("Garden plans"), "{found}");
    // The same word many times over is one word; more different ones than a search takes are
    // refused.
    let found = mcp
        .ok(
            "search",
            json!({ "query": "zucchini-7f3a ".repeat(50_000) }),
        )
        .await;
    assert!(found.contains("Garden plans"), "{found}");
    let many: Vec<String> = (0..300).map(|n| format!("word{n}")).collect();
    let (said, failed) = mcp.tool("search", json!({ "query": many.join(" ") })).await;
    assert!(failed && said.contains("different words"), "{said}");
    mcp.ok(
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "harvest in august-91c2" }),
    )
    .await;
    // The Mac checks the token's signature and opens its edit: nothing quarantined.
    eventually("the agent's edit on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("august-91c2"))
    })
    .await;
    assert_eq!(mac.quarantined(), 0);
    let created = mcp
        .ok(
            "create_page",
            json!({ "title": "Seed list", "markdown": "tomatoes-55e1" }),
        )
        .await;
    let seeds: PageId = created
        .split("(page ")
        .nth(1)
        .unwrap()
        .trim_end_matches(").")
        .parse()
        .unwrap();
    eventually("the agent's page on the Mac", || {
        mac.text(seeds).is_some_and(|t| t.contains("tomatoes-55e1"))
    })
    .await;
    // Its entries are sealed and signed by the token, like a device's.
    let devices: Vec<Vec<u8>> =
        sqlx::query_scalar("SELECT data FROM document_updates WHERE doc_id = $1")
            .bind(seeds.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(devices.iter().all(|d| {
        drusite_e2ee::entry::ParsedEntry::parse(d)
            .unwrap()
            .header
            .device
            == *grant.as_bytes()
    }));

    // Permissions are checked on the server, on every call, and can change without a new token.
    let (said, refused) = mcp
        .tool("delete_page", json!({ "page": seeds.to_string() }))
        .await;
    assert!(refused && said.contains("allowed"), "{said}");
    mac.ok(
        "PATCH",
        &format!("api/v1/agent-tokens/{grant}"),
        Some(json!({ "write": true, "delete": true })),
    )
    .await;
    let trashed = mcp
        .ok("delete_page", json!({ "page": seeds.to_string() }))
        .await;
    assert!(trashed.contains("trash"), "{trashed}");
    let tree = mcp.ok("list_pages", json!({})).await;
    assert!(!tree.contains("Seed list"), "{tree}");
    mac.ok(
        "PATCH",
        &format!("api/v1/agent-tokens/{grant}"),
        Some(json!({ "write": false })),
    )
    .await;
    let (said, refused) = mcp
        .tool(
            "append_to_page",
            json!({ "page": page.to_string(), "markdown": "not allowed now" }),
        )
        .await;
    assert!(refused, "{said}");
    mac.ok(
        "PATCH",
        &format!("api/v1/agent-tokens/{grant}"),
        Some(json!({ "write": true, "delete": true })),
    )
    .await;

    // What agents changed: each summary sealed with the workspace's key, opened on the Mac, and
    // the trash undone there.
    let items = mac
        .ok(
            "GET",
            &format!("api/v1/workspaces/{ws}/agent-activity"),
            None,
        )
        .await;
    assert_eq!(items.as_array().unwrap().len(), 3, "{items}");
    assert!(items.as_array().unwrap().iter().all(|i| i["summary"] == ""));
    let Response::ServerAgentCalls { activity } = mac.handle(Command::OpenServerAgentCalls {
        items: items.to_string(),
    }) else {
        panic!()
    };
    let deleted = activity
        .iter()
        .find(|c| c.tool == "delete_page")
        .unwrap()
        .clone();
    assert_eq!(deleted.summary, "Moved “Seed list” to the trash");
    let (status, refused) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/agent-activity/{}/undo", deleted.id),
            None,
        )
        .await;
    assert_eq!(
        (status, refused["error"].as_str()),
        (400, Some("on_device"))
    );
    let item = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == deleted.id.as_str())
        .unwrap();
    // Only for the call they were sealed for, and only as they were sealed.
    let sealed = item["sealedEffects"].as_str().map(str::to_owned);
    assert!(sealed.is_some());
    let undo = |id: &str, sealed_effects: Option<String>| {
        mac.core
            .lock()
            .unwrap()
            .handle(Command::UndoSealedAgentCall {
                id: id.to_owned(),
                sealed_effects,
            })
    };
    assert!(undo(&deleted.id, None).is_err());
    let another = activity.iter().find(|c| c.id != deleted.id).unwrap();
    assert!(undo(&another.id, sealed.clone()).is_err());
    let others = items.as_array().unwrap().iter();
    let others = others.filter(|i| i["id"] != deleted.id.as_str());
    for other in others {
        let theirs = other["sealedEffects"].as_str().map(str::to_owned);
        assert!(undo(&deleted.id, theirs).is_err());
    }
    let summary = item["sealedSummary"].as_str().map(str::to_owned);
    assert!(undo(&deleted.id, summary).is_err());
    undo(&deleted.id, sealed).unwrap();
    mac.ok(
        "POST",
        &format!(
            "api/v1/workspaces/{ws}/agent-activity/{}/undone",
            deleted.id
        ),
        None,
    )
    .await;
    for _ in 0..100 {
        if mcp.ok("list_pages", json!({})).await.contains("Seed list") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(mcp.ok("list_pages", json!({})).await.contains("Seed list"));

    // It fails closed: a wrap that doesn't open gives an error, never anything readable.
    let saved: Vec<u8> =
        sqlx::query_scalar("SELECT wrapped FROM e2ee_token_keys WHERE grant_id = $1")
            .bind(grant)
            .fetch_one(&pool)
            .await
            .unwrap();
    sqlx::query(
        "UPDATE e2ee_token_keys SET wrapped = overlay(wrapped placing '\\x00'::bytea from 1200 for 1)
         WHERE grant_id = $1",
    )
    .bind(grant)
    .execute(&pool)
    .await
    .unwrap();
    let (said, failed) = mcp
        .tool("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(failed && !said.contains("zucchini"), "{said}");
    sqlx::query("UPDATE e2ee_token_keys SET wrapped = $2 WHERE grant_id = $1")
        .bind(grant)
        .bind(&saved)
        .execute(&pool)
        .await
        .unwrap();

    // A dump of the database alone opens no wrap: the token's hash derives other keys.
    let hash: Vec<u8> =
        sqlx::query_scalar("SELECT token_hash FROM access_tokens WHERE grant_id = $1")
            .bind(grant)
            .fetch_one(&pool)
            .await
            .unwrap();
    let from_hash = drusite_e2ee::token::TokenKeys::derive(&hash).unwrap();
    let context =
        drusite_e2ee::wrap::container_context(ws.as_uuid().as_bytes(), 1, grant.as_bytes(), 0);
    assert!(
        drusite_e2ee::wrap::unwrap_key(
            &from_hash.encryption,
            drusite_e2ee::wrap::WrapPurpose::ContainerToToken,
            &context,
            &saved
        )
        .is_err()
    );

    // A token for this workspace can't read another, even one named in its access: it holds no
    // key there. Sam's tablet makes a second encrypted workspace.
    let mut tablet = Device::new(&server, sam, "Tablet").await;
    approve(&mac, &tablet).await;
    tablet.sync().await;
    tablet.handle(Command::CreateWorkspace {
        name: "Other".into(),
        icon: String::new(),
        encrypted: true,
    });
    let other = tablet.workspace();
    let elsewhere = tablet.create_page("Elsewhere");
    tablet.type_text(elsewhere, "private-b1c2");
    tablet.connect(None);
    eventually_db("the other workspace's page", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(elsewhere.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;
    let (said, failed) = mcp
        .tool("read_page", json!({ "page": elsewhere.to_string() }))
        .await;
    assert!(failed && !said.contains("private-b1c2"), "{said}");
    sqlx::query(
        "UPDATE oauth_grants SET access = jsonb_set(access, '{workspaces}', access->'workspaces' || to_jsonb($2::text))
         WHERE id = $1",
    )
    .bind(grant)
    .bind(other.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let listed = mcp.ok("list_workspaces", json!({})).await;
    assert!(
        listed.contains(&format!("{other} (end-to-end encrypted:")),
        "{listed}"
    );
    let (said, failed) = mcp
        .tool("read_page", json!({ "page": elsewhere.to_string() }))
        .await;
    assert!(failed && !said.contains("private-b1c2"), "{said}");
    let (said, failed) = mcp
        .tool(
            "search",
            json!({ "query": "private-b1c2", "workspace": other.to_string() }),
        )
        .await;
    assert!(failed && !said.contains("private-b1c2"), "{said}");
    tablet.disconnect();

    // The workspace's key is replaced: the Mac wraps the new key to the live token too, and it
    // keeps working.
    sqlx::query("UPDATE e2ee_container_epochs SET rotation_due = true WHERE container = $1")
        .bind(ws.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    drusite_server::sync::keywork::nudge(&server.state, *ws.as_uuid()).await;
    eventually_db("epoch 2, with the token's wrap", || {
        let pool = pool.clone();
        async move { token_wraps(&pool, grant).await.contains(&2) }
    })
    .await;
    mcp.ok(
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "after the new key-3d4e" }),
    )
    .await;
    let newest: Vec<u8> = sqlx::query_scalar(
        "SELECT data FROM document_updates WHERE doc_id = $1 ORDER BY seq DESC LIMIT 1",
    )
    .bind(page.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        drusite_e2ee::entry::ParsedEntry::parse(&newest)
            .unwrap()
            .header
            .epoch,
        2
    );
    eventually("the edit under the new key on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("key-3d4e"))
    })
    .await;
    // Without its person's word on which workspaces it's for (a token made before 0.14.1), no device
    // gives it the next key, and the list says so. With it, it catches up.
    let scope: Vec<u8> =
        sqlx::query_scalar("SELECT scope FROM e2ee_token_certificates WHERE grant_id = $1")
            .bind(grant)
            .fetch_one(&pool)
            .await
            .unwrap();
    let set_scope = |scope: Option<Vec<u8>>| {
        sqlx::query("UPDATE e2ee_token_certificates SET scope = $2 WHERE grant_id = $1")
            .bind(grant)
            .bind(scope)
            .execute(&pool)
    };
    assert_eq!(
        mac.ok("GET", "api/v1/agent-tokens", None).await[0]["unsigned"],
        false
    );
    set_scope(None).await.unwrap();
    sqlx::query("UPDATE e2ee_container_epochs SET rotation_due = true WHERE container = $1")
        .bind(ws.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    drusite_server::sync::keywork::nudge(&server.state, *ws.as_uuid()).await;
    eventually_db("epoch 3", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<i32>>(
                "SELECT max(epoch) FROM e2ee_container_epochs WHERE container = $1",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
                == Some(3)
        }
    })
    .await;
    assert!(!token_wraps(&pool, grant).await.contains(&3));
    assert_eq!(
        mac.ok("GET", "api/v1/agent-tokens", None).await[0]["unsigned"],
        true
    );
    let (said, failed) = mcp
        .tool(
            "append_to_page",
            json!({ "page": page.to_string(), "markdown": "without the new key" }),
        )
        .await;
    assert!(failed && said.contains("rotate the token"), "{said}");
    set_scope(Some(scope)).await.unwrap();
    drusite_server::sync::keywork::nudge(&server.state, *ws.as_uuid()).await;
    eventually_db("the token's wrap of epoch 3", || {
        let pool = pool.clone();
        async move { token_wraps(&pool, grant).await.contains(&3) }
    })
    .await;
    assert_eq!(mac.quarantined(), 0);
    let read = mcp
        .ok("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(
        read.contains("zucchini-7f3a") && read.contains("key-3d4e"),
        "{read}"
    );

    // Rotated: the Mac makes new key pairs, a new certificate and a new wrap for the same entry.
    // The old secret is refused at once, its wraps go and the key is replaced; the new one reads
    // and writes, through the replacement too.
    let old = mcp;
    let old_grant = grant;
    let Response::AgentTokenMade {
        token: fresh,
        body: rotation,
    } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    })
    else {
        panic!("no token");
    };
    let rotation: Value = serde_json::from_str(&rotation).unwrap();
    let grant: uuid::Uuid = rotation["id"].as_str().unwrap().parse().unwrap();
    assert!(rotation["certificate"].is_string(), "{rotation}");
    let rotated = mac
        .ok(
            "POST",
            &format!("api/v1/agent-tokens/{old_grant}/rotate"),
            Some(rotation),
        )
        .await;
    assert_eq!(rotated["id"], grant.to_string());
    assert!(
        old.try_tool("read_page", json!({ "page": page.to_string() }))
            .await
            .is_none()
    );
    assert!(token_wraps(&pool, old_grant).await.is_empty());
    assert_eq!(token_wraps(&pool, grant).await, vec![3]);
    let agents = mac.ok("GET", "api/v1/agent-tokens", None).await;
    assert_eq!(agents.as_array().unwrap().len(), 1, "{agents}");
    assert_eq!(agents[0]["name"], "Hermes");
    assert_eq!(agents[0]["access"]["delete"], true);
    assert_eq!(agents[0]["encryptedWorkspaces"][0], ws.to_string());
    let mcp = Mcp {
        url: server.url.join("mcp").unwrap(),
        token: fresh.0.clone(),
    };
    let read = mcp
        .ok("read_page", json!({ "page": page.to_string() }))
        .await;
    assert!(read.contains("key-3d4e"), "{read}");
    eventually_db("epoch 4, with the new token's wrap", || {
        let pool = pool.clone();
        async move { token_wraps(&pool, grant).await.contains(&4) }
    })
    .await;
    assert!(token_wraps(&pool, old_grant).await.is_empty());
    mcp.ok(
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "rotated-6b1f" }),
    )
    .await;
    eventually("the rotated token's edit on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("rotated-6b1f"))
    })
    .await;
    assert_eq!(mac.quarantined(), 0);

    // Revoking it works at once: its wraps are gone, its next call is refused, and the key is
    // replaced without it.
    mac.ok("DELETE", &format!("api/v1/agent-tokens/{grant}"), None)
        .await;
    assert!(token_wraps(&pool, grant).await.is_empty());
    assert!(
        mcp.try_tool("read_page", json!({ "page": page.to_string() }))
            .await
            .is_none()
    );
    eventually_db("epoch 4", || {
        let pool = pool.clone();
        async move { epochs(&pool, ws).await == 4 }
    })
    .await;
    assert!(token_wraps(&pool, grant).await.is_empty());
    let members = mac
        .ok("GET", &format!("api/v1/workspaces/{ws}/members"), None)
        .await;
    assert_eq!(members["agentTokens"], json!([]));

    // Nothing readable was written anywhere: not the database, not the object store, not the
    // logs. (The token's name is the person's own label, and isn't from the notes.)
    let markers = [
        "zucchini-7f3a",
        "august-91c2",
        "tomatoes-55e1",
        "key-3d4e",
        "rotated-6b1f",
        "Garden plans",
        "Seed list",
        "private-b1c2",
    ];
    let everything = dump(&pool).await;
    for m in markers {
        assert!(!everything.contains(m), "the database holds {m:?}");
        assert!(
            !everything.contains(&hex(m)),
            "the database holds {m:?} as bytes"
        );
    }
    assert!(!everything.contains(&token), "the database holds the token");
    for object in server.state.blobs().every_object().await.unwrap() {
        for m in markers {
            assert!(
                !contains(&object, m.as_bytes()),
                "the object store holds {m:?}"
            );
        }
    }
    let logged = String::from_utf8_lossy(&logs.lock().unwrap()).into_owned();
    for m in markers {
        if let Some(line) = logged.lines().find(|l| l.contains(m)) {
            panic!("the logs hold {m:?}: {line}");
        }
    }
    assert!(!logged.contains(&token[4..]), "the logs hold the token");
    assert!(
        !everything.contains(&fresh.0),
        "the database holds the rotated token"
    );
    assert!(
        !logged.contains(&fresh.0[4..]),
        "the logs hold the rotated token"
    );
    mac.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encrypted_first_workspace_keeps_its_welcome_page_sealed() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let kim = account(&server.state, "kim@example.test").await;

    // A new install opens on the Welcome page, made on the device like any page.
    let mut mac = Device::new(&server, kim, "Mac").await;
    let Response::Pages { pages } = mac.handle(Command::Welcome) else {
        panic!()
    };
    assert_eq!(pages.len(), 1);
    let welcome = pages[0].id;
    let ws = mac.workspace();
    set_up(&mac).await;
    mac.connect(None);
    eventually_db("the Welcome page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(welcome.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;

    // Kim encrypts her first workspace: the Welcome page is sealed with the rest.
    let body = mac.core.lock().unwrap().begin_encryption().unwrap();
    mac.ok(
        "POST",
        &format!("api/v1/workspaces/{ws}/encryption"),
        Some(body),
    )
    .await;
    convert_until_done(&mac, ws).await;
    for stored in stored_bytes(&server, ws).await {
        assert!(!contains(&stored, b"Quick start") && !contains(&stored, b"Welcome to"));
    }

    // Her phone, a new install, made a Welcome page of its own; approved, it takes the
    // account's workspace instead and reads the Mac's, the only one.
    let mut phone = Device::new(&server, kim, "Phone").await;
    let Response::Pages { pages } = phone.handle(Command::Welcome) else {
        panic!()
    };
    assert_eq!(pages.len(), 1);
    assert_ne!(pages[0].id, welcome);
    approve(&mac, &phone).await;
    phone.sync().await;
    phone.connect(Some(ws));
    eventually("the Welcome page on the phone", || {
        phone.workspace() == ws
            && phone
                .text(welcome)
                .is_some_and(|t| t.contains("Quick start"))
    })
    .await;
    assert_eq!(phone.titles(), [drusite_core::welcome::TITLE]);
    let Response::Pages { pages } = phone.handle(Command::Welcome) else {
        panic!()
    };
    assert_eq!(pages.len(), 1);

    // Edits to it go both ways, sealed.
    phone.type_text(welcome, " Noted.");
    eventually("the phone's edit on the Mac", || {
        mac.text(welcome).is_some_and(|t| t.contains("Noted."))
    })
    .await;
    assert_eq!(mac.quarantined() + phone.quarantined(), 0);

    mac.disconnect();
    phone.disconnect();
}

/// The tools added in 1.3 (pages' places, looks and properties, parts of pages, a database's
/// schema and views, the trash, canvases) through a token in an encrypted workspace: the Mac
/// opens what the agent did, and the server never holds any of it readable.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_token_uses_every_kind_of_tool_in_an_encrypted_workspace() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Garden".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let plans = mac.create_page("Garden plans");
    mac.type_text(plans, "plant the zucchini-7f3a");
    let beds = mac.create_page("Beds");
    mac.connect(None);
    eventually_db("the pages on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE id = ANY($1)")
                .bind(vec![*plans.as_uuid(), *beds.as_uuid()])
                .fetch_one(&pool)
                .await
                .unwrap()
                == 2
        }
    })
    .await;
    let Response::AgentTokenMade { token, body } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    }) else {
        panic!("no token");
    };
    let mut body: Value = serde_json::from_str(&body).unwrap();
    body["name"] = json!("Hermes");
    body["days"] = json!(30);
    body["write"] = json!(true);
    body["delete"] = json!(true);
    body["workspaces"] = json!([ws.to_string()]);
    mac.ok("POST", "api/v1/agent-tokens", Some(body)).await;
    let mcp = Mcp {
        url: server.url.join("mcp").unwrap(),
        token: token.0.clone(),
    };
    let id_in = |said: &str| -> PageId {
        said.split("(page ")
            .nth(1)
            .unwrap()
            .split([')', ','])
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };

    // A page's look, place and one property.
    let p = plans.to_string();
    mcp.ok("set_page_icon", json!({ "page": p, "icon": "🌱" }))
        .await;
    mcp.ok(
        "set_page_cover",
        json!({ "page": p, "cover": "moss", "position": 30 }),
    )
    .await;
    mcp.ok(
        "set_page_description",
        json!({ "page": p, "description": "Where everything grows-d41e" }),
    )
    .await;
    mcp.ok("set_page_template", json!({ "page": p, "template": true }))
        .await;
    mcp.ok(
        "set_page_property",
        json!({ "page": p, "name": "Season", "value": "spring-0b77" }),
    )
    .await;
    mcp.ok(
        "set_page_tags",
        json!({ "page": p, "tags": ["Outdoors-77ab"] }),
    )
    .await;
    let found = mcp
        .ok("search", json!({ "query": "", "tags": ["outdoors-77ab"] }))
        .await;
    assert!(found.contains(&p), "{found}");
    let found = mcp
        .ok(
            "search",
            json!({ "query": "zucchini", "tags": ["nothing"] }),
        )
        .await;
    assert_eq!(found, "Nothing matches.");
    mcp.ok(
        "move_page",
        json!({ "page": p, "parent": beds.to_string() }),
    )
    .await;
    let read = mcp.ok("read_page", json!({ "page": p })).await;
    for want in [
        "drusite-icon: \"🌱\"",
        "drusite-cover: \"moss\"",
        "grows-d41e",
        "Season: spring-0b77",
        "  - Outdoors-77ab",
        "drusite-template: true",
    ] {
        assert!(read.contains(want), "{want}: {read}");
    }

    // Part of a page: a section under a heading, then a block after another.
    mcp.ok(
        "insert_blocks",
        json!({ "page": p, "after": "start", "markdown": "## Next steps\nold step\n## Later" }),
    )
    .await;
    mcp.ok(
        "replace_section",
        json!({ "page": p, "heading": "Next steps", "markdown": "- [ ] water the beds-5c1d" }),
    )
    .await;

    // A database with its properties, a view, a row, and the row to the trash and back.
    let db = id_in(
        &mcp.ok(
            "create_database",
            json!({ "title": "Harvest", "properties": [{ "name": "Crop", "type": "select", "options": ["Zucchini", "Beans"] }, { "name": "Kilos", "type": "number" }] }),
        )
        .await,
    );
    mcp.ok(
        "update_property",
        json!({ "database": db.to_string(), "property": "Crop", "add_options": ["Squash"] }),
    )
    .await;
    mcp.ok("add_view", json!({ "database": db.to_string(), "name": "Heavy", "layout": "table", "filter": { "conditions": [{ "property": "Kilos", "op": "greater", "value": "2" }] } }))
        .await;
    let row = id_in(&mcp.ok("add_row", json!({ "database": db.to_string(), "title": "First picking", "values": { "Crop": "Squash", "Kilos": "3" } })).await);
    let heavy = mcp
        .ok(
            "query_database",
            json!({ "database": db.to_string(), "view": "Heavy" }),
        )
        .await;
    assert!(
        heavy.contains("First picking") && heavy.contains("Kilos greater 2"),
        "{heavy}"
    );
    mcp.ok("delete_row", json!({ "row": row.to_string() }))
        .await;
    assert!(
        mcp.ok("list_trash", json!({}))
            .await
            .contains("First picking")
    );
    mcp.ok("restore_page", json!({ "page": row.to_string() }))
        .await;

    // A canvas, drawn on.
    let canvas = id_in(
        &mcp.ok(
            "create_page",
            json!({ "title": "Layout", "kind": "canvas" }),
        )
        .await,
    );
    mcp.ok("add_canvas_shapes", json!({ "canvas": canvas.to_string(), "shapes": [{ "kind": "note", "text": "compost-e9a0", "color": "green" }] }))
        .await;
    assert!(
        mcp.ok("read_canvas", json!({ "canvas": canvas.to_string() }))
            .await
            .contains("compost-e9a0")
    );

    // The Mac has all of it, opened with the workspace's key.
    eventually("the agent's edits on the Mac", || {
        let Response::Pages { pages } = mac.handle(Command::ListPages) else {
            return false;
        };
        let Some(info) = pages.iter().find(|x| x.id == plans) else {
            return false;
        };
        info.parent == Some(beds)
            && info.description == "Where everything grows-d41e"
            && matches!(&info.icon, Some(drusite_model::PageIcon::Emoji { emoji }) if emoji == "🌱")
            && info.cover.as_ref().is_some_and(|c| c.position == 30)
            && pages.iter().any(|x| x.id == row)
            && mac
                .text(plans)
                .is_some_and(|t| t.contains("water the beds-5c1d") && !t.contains("old step"))
    })
    .await;
    assert_eq!(mac.quarantined(), 0);

    // Nothing of it is readable on the server.
    let bytes: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT data FROM document_updates UNION ALL SELECT data FROM document_snapshots",
    )
    .fetch_all(&pool)
    .await
    .unwrap_or_default();
    assert!(!bytes.is_empty());
    for secret in [
        "grows-d41e",
        "spring-0b77",
        "water the beds-5c1d",
        "compost-e9a0",
        "First picking",
        "Squash",
    ] {
        assert!(
            !bytes
                .iter()
                .any(|b| b.windows(secret.len()).any(|w| w == secret.as_bytes())),
            "{secret} is readable on the server"
        );
    }
    mac.disconnect();
}

// ---- Earlier keys on devices approved after a rotation (0.7.2) ---------------------------------

impl Device {
    /// This device's ID (its sign-in grant).
    async fn id(&self) -> String {
        self.keys().await["thisDevice"].as_str().unwrap().to_owned()
    }

    /// Signs out and in again on the same install: the keys go (as signing out does), and the
    /// server sees a new sign-in.
    async fn sign_in_again(&mut self, server: &common::Server, user: UserId, name: &str) {
        self.disconnect();
        self.handle(Command::E2eeForget);
        let state = &server.state;
        let mut tx = state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: "read write".to_owned(),
                dpop_jkt: Some(&self.key.jwk().thumbprint()),
                method: Method::Password,
                device_name: name,
                resource: None,
                access: None,
                client_name: "",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        self.access = tokens.access_token;
    }
}

/// Removes `gone` from `from`'s keys: new account keys for every other device, then `gone` is
/// signed out. `as_before` leaves out the earlier keys, as a rotation before 0.7.2 did.
async fn remove(from: &Device, gone: &str, as_before: bool) {
    let keys = from.keys().await.to_string();
    let mut rotation = from.body(Command::E2eeRotate {
        keys,
        remove: vec![gone.to_owned()],
    });
    assert!(rotation["sealedEarlier"].is_string());
    if as_before {
        rotation.as_object_mut().unwrap().remove("sealedEarlier");
    }
    from.ok("POST", "api/v1/account/keys", Some(rotation)).await;
    from.ok(
        "POST",
        &format!("api/v1/account/devices/{gone}/sign-out"),
        Some(json!({})),
    )
    .await;
    assert!(matches!(from.sync().await.0, E2eeStatus::Ready { .. }));
}

/// Gives the server the earlier keys `device` holds, if it holds any it lacks. Whether it did.
async fn upload_earlier(device: &Device) -> bool {
    let keys = device.keys().await.to_string();
    let Response::E2eeUpload { body } = device.handle(Command::E2eeEarlierKeys { keys }) else {
        panic!("no upload");
    };
    let Some(body) = body else {
        return false;
    };
    device
        .ok(
            "POST",
            "api/v1/account/keys/earlier",
            Some(serde_json::from_str(&body).unwrap()),
        )
        .await;
    true
}

/// The production case of 0.7.2: a device approved after the account's keys were rotated (v1 to
/// v3) holds only v3. The old phone (signed out, never removed) and the agent token were certified
/// at v1 only, so before 0.7.2 the new device never trusted them: their entries were dropped, and
/// every later change that built on them waited forever. Now it trusts v1 once a device that
/// holds it shares the earlier keys, and what it held back opens by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_approved_after_rotations_reads_what_older_certificates_signed() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Notes".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "first-1d4e");
    mac.connect(None);

    // The old phone, at v1, writes.
    let mut old_phone = Device::new(&server, sam, "Old phone").await;
    approve(&mac, &old_phone).await;
    assert_eq!(old_phone.sync().await.0, E2eeStatus::Ready { version: 1 });
    old_phone.connect(Some(ws));
    eventually("the page on the old phone", || {
        old_phone
            .text(page)
            .is_some_and(|t| t.contains("first-1d4e"))
    })
    .await;
    old_phone.type_text(page, " phone-8b20");
    eventually("the old phone's edit on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("phone-8b20"))
    })
    .await;

    // An agent token, certified at v1, writes too.
    let Response::AgentTokenMade { token, body } = mac.handle(Command::MakeAgentToken {
        workspaces: vec![ws.to_string()],
    }) else {
        panic!("no token");
    };
    let token = token.0.clone();
    let mut body: Value = serde_json::from_str(&body).unwrap();
    let grant: uuid::Uuid = body["id"].as_str().unwrap().parse().unwrap();
    body["name"] = json!("Hermes");
    body["days"] = json!(30);
    body["write"] = json!(true);
    body["workspaces"] = json!([ws.to_string()]);
    mac.ok("POST", "api/v1/agent-tokens", Some(body)).await;
    let mcp = Mcp {
        url: server.url.join("mcp").unwrap(),
        token,
    };
    mcp.ok(
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "agent-3c77" }),
    )
    .await;
    eventually("the agent's edit on the Mac", || {
        mac.text(page).is_some_and(|t| t.contains("agent-3c77"))
    })
    .await;

    // The old phone signs out (without being removed): its certificate stays at v1.
    old_phone.disconnect();
    let old_id = old_phone.id().await;
    mac.ok(
        "POST",
        &format!("api/v1/account/devices/{old_id}/sign-out"),
        Some(json!({})),
    )
    .await;

    // Two removals rotate the keys to v3, as 0.7.1 did: without the earlier keys.
    for name in ["Laptop", "Other laptop"] {
        let extra = Device::new(&server, sam, name).await;
        approve(&mac, &extra).await;
        let before = epochs(&pool, ws).await;
        remove(&mac, &extra.id().await, true).await;
        // The Mac reconnects and replaces the workspace's key.
        eventually_db("the workspace's key replaced", || {
            let pool = pool.clone();
            async move { epochs(&pool, ws).await > before }
        })
        .await;
    }
    assert_eq!(mac.sync().await.0, E2eeStatus::Ready { version: 3 });
    // The agent token got every new key, though its certificate is v1's.
    let last = epochs(&pool, ws).await;
    eventually_db("the token's wraps", || {
        let pool = pool.clone();
        async move { token_wraps(&pool, grant).await.last() == Some(&last) }
    })
    .await;

    // The Mac writes on top of the old phone's and the agent's changes.
    mac.type_text(page, " after-5e91");

    // A new phone, approved at v3, and no earlier keys on the server yet (as in production).
    let mut phone = Device::new(&server, sam, "New phone").await;
    approve(&mac, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 3 });
    phone.connect(Some(ws));
    eventually("the page on the new phone", || {
        phone.text(page).is_some_and(|t| t.contains("first-1d4e"))
    })
    .await;
    // The old phone's and agent's entries are held back: not trusted yet, and nothing after them
    // applies (Loro keeps the Mac's later change waiting).
    tokio::time::sleep(Duration::from_millis(500)).await;
    let early = phone.text(page).unwrap();
    assert!(!early.contains("phone-8b20"), "{early}");
    assert!(!early.contains("after-5e91"), "{early}");

    // The Mac (0.7.2) shares the earlier keys; the phone takes them, and catches up by itself:
    // no reinstall, no new approval.
    assert!(upload_earlier(&mac).await);
    assert!(!upload_earlier(&mac).await, "nothing more to give");
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 3 });
    eventually("everything on the new phone", || {
        phone.text(page).is_some_and(|t| {
            t.contains("phone-8b20") && t.contains("agent-3c77") && t.contains("after-5e91")
        })
    })
    .await;

    // The agent writes after the rotations; the phone reads it.
    mcp.ok(
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "agent-again-0a6f" }),
    )
    .await;
    eventually("the agent's later edit on the phone", || {
        phone
            .text(page)
            .is_some_and(|t| t.contains("agent-again-0a6f"))
    })
    .await;

    // A rotation now carries the earlier keys: a device approved after it reads everything
    // straight away.
    let extra = Device::new(&server, sam, "Third laptop").await;
    approve(&mac, &extra).await;
    remove(&mac, &extra.id().await, false).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 4 });
    let mut tablet = Device::new(&server, sam, "Tablet").await;
    approve(&mac, &tablet).await;
    assert_eq!(tablet.sync().await.0, E2eeStatus::Ready { version: 4 });
    tablet.connect(Some(ws));
    eventually("everything on the tablet", || {
        tablet.text(page).is_some_and(|t| {
            t.contains("phone-8b20") && t.contains("agent-again-0a6f") && t.contains("after-5e91")
        })
    })
    .await;
    assert_eq!(
        phone.quarantined() + tablet.quarantined() + mac.quarantined(),
        0
    );

    mac.disconnect();
    phone.disconnect();
    tablet.disconnect();
}

/// Earlier keys never cross a reset: keys made from scratch don't vouch for the ones they replace.
#[tokio::test(flavor = "multi_thread")]
async fn earlier_keys_never_cross_a_reset() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    // Started over on a new device: v2, unsigned.
    let fresh = Device::new(&server, sam, "Fresh").await;
    let keys = fresh.keys().await;
    let Response::E2eeSetUp { body, .. } = fresh.handle(Command::E2eeSetUp {
        user: keys["user"].as_str().unwrap().to_owned(),
        device: keys["thisDevice"].as_str().unwrap().to_owned(),
        reset_from: Some(1),
    }) else {
        panic!("no reset");
    };
    let mut reset: Value = serde_json::from_str(&body).unwrap();
    // A reset carrying earlier keys is refused.
    reset["sealedEarlier"] = json!("AQEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    let (status, v) = fresh
        .api("POST", "api/v1/account/keys", Some(reset.clone()))
        .await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_earlier")));
    reset.as_object_mut().unwrap().remove("sealedEarlier");
    fresh.ok("POST", "api/v1/account/keys", Some(reset)).await;
    assert_eq!(fresh.sync().await.0, E2eeStatus::Ready { version: 2 });
    // The fresh device holds no earlier keys to give, and none would be taken for a reset.
    assert!(!upload_earlier(&fresh).await);
    let (status, v) = fresh
        .api(
            "POST",
            "api/v1/account/keys/earlier",
            Some(json!({
                "version": 2,
                "sealedEarlier": "AQEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            })),
        )
        .await;
    assert_eq!((status, v["error"].as_str()), (400, Some("bad_earlier")));
    // And the old Mac, which can't follow an unsigned step, doesn't adopt v2.
    assert_eq!(mac.sync().await.0, E2eeStatus::Removed);
}

/// Approving from a device that hasn't caught up with a rotation (the tablet, still at v1 while
/// the account is at v2): it doesn't take the request up, so another device can; once it
/// catches up it approves. Before 0.7.2 it took the request, then the server refused its v1
/// certificate (`bad_certificate`).
#[tokio::test(flavor = "multi_thread")]
async fn a_device_behind_a_rotation_doesnt_take_up_an_approval() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let tablet = Device::new(&server, sam, "Tablet").await;
    approve(&mac, &tablet).await;
    assert_eq!(tablet.sync().await.0, E2eeStatus::Ready { version: 1 });
    let extra = Device::new(&server, sam, "Laptop").await;
    approve(&mac, &extra).await;
    remove(&mac, &extra.id().await, false).await;

    // A new phone asks; the tablet (still at v1 here) sees the request but won't take it up.
    let phone = Device::new(&server, sam, "Phone").await;
    let request = phone.body(Command::E2eeRequestApproval);
    phone
        .ok("POST", "api/v1/account/approvals", Some(request))
        .await;
    let list = tablet.ok("GET", "api/v1/account/approvals", None).await;
    assert_eq!(list[0]["accountVersion"], 2);
    let refused = tablet.core.lock().unwrap().handle(Command::E2eeAnswer {
        approval: list[0].to_string(),
    });
    assert!(refused.is_err(), "{refused:?}");

    // Caught up, it approves, and the phone opens the keys.
    assert_eq!(tablet.sync().await.0, E2eeStatus::Ready { version: 2 });
    phone
        .ok(
            "POST",
            &format!(
                "api/v1/account/approvals/{}/deny",
                list[0]["id"].as_str().unwrap()
            ),
            Some(json!({})),
        )
        .await;
    approve(&tablet, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 2 });
}

/// Signing out and in again on a phone, then approving it from the Mac (the "damaged key" report):
/// the phone opens the keys, at any point of a rotation.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_signed_out_and_in_again_is_approved() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Notes".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "hello-77aa");
    mac.connect(None);
    let mut phone = Device::new(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 1 });
    phone.connect(Some(ws));
    eventually("the page on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("hello-77aa"))
    })
    .await;

    // Signed out and in again on the same install: asks, is approved, opens the keys.
    phone.sign_in_again(&server, sam, "Phone").await;
    assert_eq!(phone.sync().await.0, E2eeStatus::NeedsDevice);
    // Asking twice (a second tap) keeps only the second request, and the keys it waits with.
    let first = phone.body(Command::E2eeRequestApproval);
    phone
        .ok("POST", "api/v1/account/approvals", Some(first))
        .await;
    approve(&mac, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 1 });
    phone.connect(Some(ws));
    mac.type_text(page, " again-41bd");
    eventually("the Mac's edit on the phone", || {
        phone.text(page).is_some_and(|t| t.contains("again-41bd"))
    })
    .await;

    // Again, with the keys rotated between the approval and the phone's next look.
    phone.sign_in_again(&server, sam, "Phone").await;
    approve(&mac, &phone).await;
    let extra = Device::new(&server, sam, "Laptop").await;
    approve(&mac, &extra).await;
    remove(&mac, &extra.id().await, false).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 2 });
    mac.disconnect();
    phone.disconnect();
}

/// A request stays in every approving device's list (0.8.0): the Mac and the tablet both see the
/// phone's, with its platform, while the Mac checks it the tablet sees who is, and either can hand
/// it back. Before the phone revealed its nonce it just waits again; after, it ends as `restart`
/// (that nonce is out), and the phone asks again. Cancelling and rejecting say which it was, and
/// the phone's own request is there for it after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_stays_listed_on_every_approving_device_until_it_ends() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let sam = account(&server.state, "sam@example.com").await;
    let mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let tablet = Device::new(&server, sam, "Tablet").await;
    approve(&mac, &tablet).await;
    assert_eq!(tablet.sync().await.0, E2eeStatus::Ready { version: 1 });

    let phone = Device::new(&server, sam, "Phone").await;
    let mut request = phone.body(Command::E2eeRequestApproval);
    request["platform"] = json!("android");
    let asked = phone
        .ok("POST", "api/v1/account/approvals", Some(request))
        .await;
    let id = asked["id"].as_str().unwrap().to_owned();
    assert_eq!(asked["platform"], "android");
    // Thirty minutes to answer.
    let made = time::OffsetDateTime::parse(
        asked["createdAt"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let ends = time::OffsetDateTime::parse(
        asked["expiresAt"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert_eq!((ends - made).whole_minutes(), 30);

    // Both see it, and the phone doesn't list its own.
    for d in [&mac, &tablet] {
        let list = d.ok("GET", "api/v1/account/approvals?all=true", None).await;
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list[0]["deviceName"], "Phone");
        assert_eq!(list[0]["platform"], "android");
        assert!(list[0]["approver"].is_null());
    }
    let none = phone
        .ok("GET", "api/v1/account/approvals?all=true", None)
        .await;
    assert_eq!(none, json!([]));
    let mine = phone.ok("GET", "api/v1/account/approvals/mine", None).await;
    assert_eq!(mine["id"], id.as_str());
    assert_eq!(mine["state"], "waiting");

    // The Mac takes it up: the tablet still lists it, saying the Mac is checking it, and can read it.
    let answer = mac.body(Command::E2eeAnswer {
        approval: asked.to_string(),
    });
    mac.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/answer"),
        Some(answer),
    )
    .await;
    let list = tablet
        .ok("GET", "api/v1/account/approvals?all=true", None)
        .await;
    assert_eq!(list[0]["state"], "answered");
    assert_eq!(list[0]["approverName"], "Mac");
    // The list as apps before 0.8.0 ask for it: only what waits for this device.
    let old = tablet.ok("GET", "api/v1/account/approvals", None).await;
    assert_eq!(old, json!([]));
    tablet
        .ok("GET", &format!("api/v1/account/approvals/{id}"), None)
        .await;
    // The phone can't hand anything back: it has no keys.
    let (status, _) = phone
        .api(
            "POST",
            &format!("api/v1/account/approvals/{id}/release"),
            None,
        )
        .await;
    assert_eq!(status, 403);

    // Handed back before the phone revealed: it waits again, and the tablet approves it.
    let back = tablet
        .ok(
            "POST",
            &format!("api/v1/account/approvals/{id}/release"),
            None,
        )
        .await;
    assert_eq!(back["state"], "waiting");
    assert!(back["approver"].is_null());
    assert!(back["approverNonce"].is_null());
    let answer = tablet.body(Command::E2eeAnswer {
        approval: back.to_string(),
    });
    tablet
        .ok(
            "POST",
            &format!("api/v1/account/approvals/{id}/answer"),
            Some(answer),
        )
        .await;
    // The phone reveals: now a hand-back ends it, for the phone to ask again.
    let account_signing = phone.keys().await["keys"]["signingPublic"]
        .as_str()
        .unwrap()
        .to_owned();
    let seen = phone
        .ok("GET", &format!("api/v1/account/approvals/{id}"), None)
        .await;
    let Response::E2eeCode {
        body: Some(reveal), ..
    } = phone.handle(Command::E2eeReveal {
        approval: seen.to_string(),
        account_signing,
    })
    else {
        panic!("no code");
    };
    phone
        .ok(
            "POST",
            &format!("api/v1/account/approvals/{id}/reveal"),
            Some(serde_json::from_str(&reveal).unwrap()),
        )
        .await;
    let ended = mac
        .ok(
            "POST",
            &format!("api/v1/account/approvals/{id}/release"),
            None,
        )
        .await;
    assert_eq!(ended["state"], "denied");
    assert_eq!(ended["reason"], "restart");
    let mine = phone.ok("GET", "api/v1/account/approvals/mine", None).await;
    assert_eq!(mine["reason"], "restart");
    let list = mac
        .ok("GET", "api/v1/account/approvals?all=true", None)
        .await;
    assert_eq!(list, json!([]));

    // It asks again; the phone cancels: "cancelled". Again; the Mac rejects: "rejected".
    let again = phone.body(Command::E2eeRequestApproval);
    let asked = phone
        .ok("POST", "api/v1/account/approvals", Some(again))
        .await;
    let id = asked["id"].as_str().unwrap();
    assert_eq!(asked["platform"], "");
    phone
        .ok(
            "POST",
            &format!("api/v1/account/approvals/{id}/deny"),
            Some(json!({})),
        )
        .await;
    let mine = phone.ok("GET", "api/v1/account/approvals/mine", None).await;
    assert_eq!(mine["reason"], "cancelled");
    let again = phone.body(Command::E2eeRequestApproval);
    let asked = phone
        .ok("POST", "api/v1/account/approvals", Some(again))
        .await;
    let id = asked["id"].as_str().unwrap();
    mac.ok(
        "POST",
        &format!("api/v1/account/approvals/{id}/deny"),
        Some(json!({})),
    )
    .await;
    let mine = phone.ok("GET", "api/v1/account/approvals/mine", None).await;
    assert_eq!(mine["state"], "denied");
    assert_eq!(mine["reason"], "rejected");

    // A request that ran out reads as expired to the phone, and is gone from the lists.
    let again = phone.body(Command::E2eeRequestApproval);
    let asked = phone
        .ok("POST", "api/v1/account/approvals", Some(again))
        .await;
    let mut tx = server.state.db().as_system().await.unwrap();
    let ran_out = sqlx::query(
        "UPDATE e2ee_device_approvals SET expires_at = now() - interval '1 second' WHERE id = $1",
    )
    .bind(uuid::Uuid::parse_str(asked["id"].as_str().unwrap()).unwrap())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(ran_out.rows_affected(), 1);
    let mine = phone.ok("GET", "api/v1/account/approvals/mine", None).await;
    assert_eq!(mine["state"], "expired");
    let list = mac
        .ok("GET", "api/v1/account/approvals?all=true", None)
        .await;
    assert_eq!(list, json!([]));

    // Approved in the end, from the tablet.
    approve(&tablet, &phone).await;
    assert_eq!(phone.sync().await.0, E2eeStatus::Ready { version: 1 });
}

/// Group mappings in an encrypted workspace (DRU-15): a group pushed by SCIM adds nobody by
/// itself. The people it would add wait, get no key, and the server refuses a wrap to one of
/// them; an owner approves them all at once, and a member's device wraps the key to everyone in
/// one pass; someone taken out of the group loses access, and the key is replaced.
#[tokio::test(flavor = "multi_thread")]
async fn a_group_adds_nobody_to_an_encrypted_workspace_until_an_owner_approves() {
    use base64::Engine as _;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", "http://127.0.0.1:9/"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__SCIM", "true"),
    ])
    .await
    else {
        return;
    };
    let state = &server.state;
    let pool = server.db.admin.pool().clone();

    // The provider's SCIM token (as an admin would make it under Settings → Groups).
    let token = format!(
        "drsc_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32])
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
                server.url.join(&format!("scim/v2/idp/{path}")).unwrap(),
            )
            .bearer_auth(&token)
            .json(&body);
        async move {
            let r = r.send().await.unwrap();
            let status = r.status().as_u16();
            (status, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };

    // Sam owns an encrypted workspace. Alex, Bea and 100 others are pushed, all in "eng".
    let sam = account(state, "sam@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let page = mac.create_page("Plans");
    mac.type_text(page, "launch on friday");
    mac.connect(None);
    eventually_db("the workspace on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    })
    .await;
    let mut members = Vec::new();
    for name in ["alex", "bea"]
        .into_iter()
        .map(str::to_owned)
        .chain((0..100).map(|n| format!("p{n}")))
    {
        let (status, made) = scim(
            "POST",
            "Users",
            json!({ "userName": format!("{name}@example.com"),
                    "emails": [{ "value": format!("{name}@example.com"), "primary": true }] }),
        )
        .await;
        assert_eq!(status, 201, "{made}");
        members.push(json!({ "value": made["id"] }));
    }
    let alex_scim = members[0]["value"].as_str().unwrap().to_owned();
    let (status, eng) = scim(
        "POST",
        "Groups",
        json!({ "displayName": "eng", "members": members }),
    )
    .await;
    assert_eq!(status, 201);
    let user = |email: &str| {
        let pool = pool.clone();
        let email = email.to_owned();
        async move {
            UserId::from_uuid(
                sqlx::query_scalar::<_, uuid::Uuid>("SELECT id FROM users WHERE email = $1")
                    .bind(email)
                    .fetch_one(&pool)
                    .await
                    .unwrap(),
            )
        }
    };
    let alex = user("alex@example.com").await;
    let bea = user("bea@example.com").await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;
    let tablet = Device::new(&server, bea, "Tablet").await;
    set_up(&tablet).await;

    // Sam may map "eng" (an admin opened it to him), and does, as editors.
    sqlx::query(
        "INSERT INTO idp_group_grants (provider, group_name, user_id) VALUES ('idp', $1, $2)",
    )
    .bind(eng["id"].as_str().unwrap())
    .bind(sam.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let (status, made) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "eng", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    // Applied in the background (another task may hold the mapping's lease meanwhile).
    eventually_db("the mapping applied", || {
        let pool = pool.clone();
        async move {
            drusite_server::groups::run_mappings(state).await.unwrap();
            sqlx::query_scalar::<_, bool>(
                "SELECT applied_version = version FROM group_mappings WHERE workspace_id = $1",
            )
            .bind(ws.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    })
    .await;

    // Nobody is in: 102 wait, none has a key, and the server refuses a wrap to one of them.
    let count = |sql: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(ws.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        count("SELECT count(*) FROM members_waiting WHERE workspace_id = $1").await,
        102
    );
    assert_eq!(
        count("SELECT count(*) FROM workspace_members WHERE workspace_id = $1").await,
        1
    );
    let grant: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM oauth_grants WHERE user_id = $1 LIMIT 1")
            .bind(sam.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap();
    let forged = drusite_proto::ShareKeys {
        workspace: ws.as_uuid().as_bytes().to_vec(),
        keys: vec![drusite_proto::ContainerKey {
            container: ws.as_uuid().as_bytes().to_vec(),
            epoch: 1,
            account_version: 1,
            wrapped: vec![0; 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16],
            chain: Vec::new(),
            user: alex.as_uuid().as_bytes().to_vec(),
        }],
        token_keys: Vec::new(),
    };
    assert!(
        drusite_server::sync::keywork::share(state, sam, grant, &forged)
            .await
            .is_err(),
        "no wrap to someone waiting"
    );
    assert_eq!(
        count("SELECT count(*) FROM e2ee_container_keys WHERE workspace_id = $1 AND user_id <> (SELECT created_by FROM workspaces WHERE id = $1)").await,
        0
    );

    // Sam approves all 102 at once. His device's key work names Alex and Bea (the ones with
    // encryption keys) together, in one pass, and both get the key.
    mac.disconnect();
    let (status, approved) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/group-mappings/approve"),
            Some(json!({ "mapping": made["id"] })),
        )
        .await;
    assert_eq!((status, approved["approved"].clone()), (200, json!(102)));
    assert_eq!(
        count("SELECT count(*) FROM workspace_members WHERE workspace_id = $1").await,
        103
    );
    let work = drusite_server::sync::keywork::work_for(state, sam, *ws.as_uuid())
        .await
        .unwrap();
    let waiting: Vec<Vec<u8>> = work
        .iter()
        .flat_map(|w| w.waiting.iter().map(|a| a.user.clone()))
        .collect();
    assert_eq!(work.len(), 1, "one container, one pass");
    assert_eq!(waiting.len(), 2);
    mac.connect(None);
    eventually_db("Alex's and Bea's wraps", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM e2ee_container_keys
                 WHERE container = $1 AND user_id = ANY($2)",
            )
            .bind(ws.as_uuid())
            .bind(vec![*alex.as_uuid(), *bea.as_uuid()])
            .fetch_one(&pool)
            .await
            .unwrap()
                == 2
        }
    })
    .await;
    laptop.connect(Some(ws));
    eventually("the page on Alex's laptop", || {
        laptop.text(page).is_some_and(|t| t.contains("friday"))
    })
    .await;
    laptop.disconnect();

    // Alex is taken out of "eng" at the provider: out of the workspace, and the key replaced
    // for everyone else.
    let (status, _) = scim(
        "PATCH",
        &format!("Groups/{}", eng["id"].as_str().unwrap()),
        json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                "Operations": [{ "op": "remove",
                                 "path": format!("members[value eq \"{alex_scim}\"]") }] }),
    )
    .await;
    assert_eq!(status, 200);
    drusite_server::groups::run_pending(state).await.unwrap();
    eventually_db("epoch 2, without Alex", || {
        let pool = pool.clone();
        async move {
            let to: Vec<uuid::Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM e2ee_container_keys WHERE container = $1 AND epoch = 2",
            )
            .bind(ws.as_uuid())
            .fetch_all(&pool)
            .await
            .unwrap();
            !to.is_empty() && !to.contains(alex.as_uuid())
        }
    })
    .await;
    mac.disconnect();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_shared_with_a_group_gets_a_new_key_when_someone_leaves_the_group() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let mut mac = Device::new(&server, sam, "Mac").await;
    set_up(&mac).await;
    let mut laptop = Device::new(&server, alex, "Laptop").await;
    set_up(&laptop).await;

    mac.handle(Command::CreateWorkspace {
        name: "Team".into(),
        icon: String::new(),
        encrypted: true,
    });
    let ws = mac.workspace();
    let plan = mac.create_page("Plan");
    mac.type_text(plan, "launch in may");
    mac.connect(None);
    eventually_db("the page on the server", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE id = $1")
                .bind(plan.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
                == 1
        }
    })
    .await;
    let (_, invited) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/invites"),
            Some(json!({"emails": ["alex@example.com"], "role": "editor"})),
        )
        .await;
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    assert_eq!(
        join(&server.url, &browser(&server.state, alex).await, &link).await,
        200
    );
    laptop.connect(Some(ws));

    // The plan goes to Sam's Private: only Sam has its tree's key.
    let (status, moved) = mac
        .move_page(ws, plan, drusite_core::trees::MoveTarget::Private)
        .await;
    assert_eq!(status, 200, "{moved}");
    let tree = uuid::Uuid::parse_str(moved["tree"].as_str().unwrap()).unwrap();
    mac.refresh_trees(ws).await;
    laptop.refresh_trees(ws).await;
    eventually("the plan not on Alex's laptop", || {
        !laptop.titles().contains(&"Plan".to_owned())
    })
    .await;

    // Sam shares it with a group of the workspace that Alex is in: Sam's Mac gives Alex the key.
    let (status, group) = mac
        .api(
            "POST",
            &format!("api/v1/workspaces/{ws}/share-groups"),
            Some(json!({"name": "Launch"})),
        )
        .await;
    assert_eq!(status, 200, "{group}");
    let group = group["id"].as_str().unwrap().to_owned();
    let (status, _) = mac
        .api(
            "PUT",
            &format!("api/v1/workspaces/{ws}/share-groups/{group}/members/{alex}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    let (status, shared) = mac
        .api(
            "PUT",
            &format!("api/v1/workspaces/{ws}/pages/{plan}/access/groups"),
            Some(json!({"id": group, "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{shared}");
    eventually_db("the tree's key for Alex", || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM e2ee_container_keys WHERE container = $1 AND user_id = $2",
            )
            .bind(tree)
            .bind(alex.as_uuid())
            .fetch_one(&pool)
            .await
            .unwrap()
                > 0
        }
    })
    .await;
    laptop.refresh_trees(ws).await;
    eventually("the plan on Alex's laptop, through the group", || {
        laptop.text(plan).is_some_and(|t| t.contains("may"))
    })
    .await;
    let epoch: i32 =
        sqlx::query_scalar("SELECT max(epoch) FROM e2ee_container_keys WHERE container = $1")
            .bind(tree)
            .fetch_one(&pool)
            .await
            .unwrap();

    // Alex leaves the group: the tree's key is replaced, for Sam only, and Alex loses the page.
    let (status, _) = mac
        .api(
            "DELETE",
            &format!("api/v1/workspaces/{ws}/share-groups/{group}/members/{alex}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    eventually_db("a new epoch of the tree, without Alex", || {
        let pool = pool.clone();
        async move {
            let who: Vec<uuid::Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM e2ee_container_keys WHERE container = $1 AND epoch = $2",
            )
            .bind(tree)
            .bind(epoch + 1)
            .fetch_all(&pool)
            .await
            .unwrap();
            who == vec![*sam.as_uuid()]
        }
    })
    .await;
    laptop.refresh_trees(ws).await;
    eventually("the plan gone from Alex's laptop", || {
        !laptop.titles().contains(&"Plan".to_owned())
    })
    .await;
    // Sam keeps writing, under the new key, and nothing is quarantined.
    mac.type_text(plan, " or june");
    eventually("the edit on Sam's Mac", || {
        mac.text(plan).is_some_and(|t| t.contains("june"))
    })
    .await;
    assert_eq!(mac.quarantined(), 0);
    mac.disconnect();
    laptop.disconnect();
}

/// Two people with account keys in an encrypted workspace, with its first key wrapped to both,
/// and a sign-in with the workspace's ID: just the rows, to send the server key work no app would.
async fn two_with_a_key(server: &common::Server) -> (UserId, UserId, uuid::Uuid) {
    let pool = server.db.admin.pool();
    let sam = account(&server.state, "sam@example.com").await;
    let alex = account(&server.state, "alex@example.com").await;
    let ws = uuid::Uuid::now_v7();
    sqlx::query("INSERT INTO workspaces (id, created_by, encryption) VALUES ($1, $2, 'encrypted')")
        .bind(ws)
        .bind(sam.as_uuid())
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO e2ee_container_epochs (workspace_id, container, epoch) VALUES ($1, $1, 1)",
    )
    .bind(ws)
    .execute(pool)
    .await
    .unwrap();
    for (user, role) in [(sam, "owner"), (alex, "editor")] {
        sqlx::query(
            "INSERT INTO e2ee_account_keys (user_id, version, signing_public, encryption_public,
                 sealed_private, recovery_public, root_wrapped_recovery)
             VALUES ($1, 1, decode(repeat('01', 32), 'hex'), '\\x02', '\\x03', '\\x04', '\\x05')",
        )
        .bind(user.as_uuid())
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3)",
        )
        .bind(ws)
        .bind(user.as_uuid())
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO e2ee_container_keys (workspace_id, container, epoch, user_id,
                 account_version, wrapped) VALUES ($1, $1, 1, $2, 1, '\\x00')",
        )
        .bind(ws)
        .bind(user.as_uuid())
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO oauth_grants (id, user_id, client_id, scope, dpop_jkt, auth_method,
             idle_expires_at, absolute_expires_at)
         VALUES ($1, $2, 'drusite-app', 'read write', '', 'password', now(), now())",
    )
    .bind(ws)
    .bind(sam.as_uuid())
    .execute(pool)
    .await
    .unwrap();
    (sam, alex, ws)
}

/// The next key of `container`, wrapped to `to`: random bytes of the right lengths.
fn next_key(
    ws: uuid::Uuid,
    container: uuid::Uuid,
    epoch: u32,
    to: &[UserId],
) -> drusite_proto::Rotate {
    drusite_proto::Rotate {
        workspace: ws.as_bytes().to_vec(),
        container: container.as_bytes().to_vec(),
        epoch,
        chain: vec![7; 2 + 24 + 32 + 16],
        keys: to
            .iter()
            .map(|u| drusite_proto::ContainerKey {
                container: container.as_bytes().to_vec(),
                epoch,
                account_version: 1,
                wrapped: vec![7; 2 + drusite_e2ee::wrap::ENCAPPED_LEN + 32 + 16],
                chain: Vec::new(),
                user: u.as_uuid().as_bytes().to_vec(),
            })
            .collect(),
        token_keys: Vec::new(),
    }
}

/// The people with a wrap of `container`'s newest key, and whether it's due to be replaced.
async fn newest_key(pool: &sqlx::PgPool, container: uuid::Uuid) -> (i32, bool, Vec<uuid::Uuid>) {
    sqlx::query_as(
        "SELECT e.epoch, e.rotation_due,
                array(SELECT k.user_id FROM e2ee_container_keys k
                      WHERE k.container = e.container AND k.epoch = e.epoch ORDER BY 1)
         FROM e2ee_container_epochs e WHERE e.container = $1 ORDER BY e.epoch DESC LIMIT 1",
    )
    .bind(container)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn someone_removed_cant_choose_the_next_key() {
    use drusite_server::sync::keywork;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let (sam, alex, ws) = two_with_a_key(&server).await;
    let grant = ws;

    // Alex is taken out of the workspace: their wraps go with them, and even one kept from before
    // makes them nobody to replace the key.
    sqlx::query("DELETE FROM workspace_members WHERE user_id = $1")
        .bind(alex.as_uuid())
        .execute(&pool)
        .await
        .unwrap();
    let answer = keywork::rotate(&server.state, alex, grant, &next_key(ws, ws, 2, &[sam])).await;
    assert!(
        matches!(
            answer,
            Err(drusite_server::sync::store::DocError::Forbidden)
        ),
        "{answer:?}"
    );
    let mut tx = server.state.db().as_system().await.unwrap();
    assert!(keywork::rotation_due(&mut tx, ws).await.unwrap());
    tx.commit().await.unwrap();
    assert_eq!(
        newest_key(&pool, ws).await,
        (1, true, vec![*sam.as_uuid()]),
        "Alex's wrap is gone"
    );
    let answer = keywork::rotate(&server.state, alex, grant, &next_key(ws, ws, 2, &[sam])).await;
    assert!(answer.is_err());
    assert!(
        keywork::work_for(&server.state, alex, ws)
            .await
            .unwrap()
            .is_empty()
    );

    // A page in a tree of its own, taken away from someone still in the workspace.
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
    )
    .bind(ws)
    .bind(alex.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let tree = uuid::Uuid::now_v7();
    for sql in [
        "INSERT INTO documents (id, workspace_id, kind, encrypted) VALUES ($1, $2, 'tree', true)",
        "INSERT INTO e2ee_container_epochs (container, workspace_id, epoch) VALUES ($1, $2, 1)",
        "INSERT INTO e2ee_container_keys (container, workspace_id, epoch, user_id, account_version, wrapped)
             SELECT $1, $2, 1, user_id, 1, '\\x00' FROM workspace_members WHERE workspace_id = $2",
    ] {
        sqlx::query(sql)
            .bind(tree)
            .bind(ws)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role) VALUES ($1, $2, $3, 'editor')",
    )
    .bind(tree)
    .bind(ws)
    .bind(sam.as_uuid())
    .execute(&pool)
    .await
    .unwrap();
    let answer = keywork::rotate(&server.state, alex, grant, &next_key(ws, tree, 2, &[sam])).await;
    assert!(matches!(
        answer,
        Err(drusite_server::sync::store::DocError::Forbidden)
    ));
    let mut tx = server.state.db().as_system().await.unwrap();
    keywork::tree_rotation_due(&mut tx, tree).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        newest_key(&pool, tree).await,
        (1, true, vec![*sam.as_uuid()])
    );
}

/// A removal and a replacement of the key at the same moment: whichever is second sees the first.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_replaced_while_someone_is_removed_is_replaced_again() {
    use drusite_server::sync::keywork;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let (sam, alex, ws) = two_with_a_key(&server).await;
    // The replacement reads who's in the workspace, and waits before it writes: held up here by a
    // lock on the table it writes to.
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE e2ee_container_epochs IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let rotating = tokio::spawn({
        let state = server.state.clone();
        async move { keywork::rotate(&state, sam, ws, &next_key(ws, ws, 2, &[sam, alex])).await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let removing = tokio::spawn({
        let state = server.state.clone();
        async move {
            let mut tx = state.db().as_system().await.unwrap();
            sqlx::query("DELETE FROM workspace_members WHERE user_id = $1")
                .bind(alex.as_uuid())
                .execute(&mut *tx)
                .await
                .unwrap();
            keywork::rotation_due(&mut tx, ws).await.unwrap();
            tx.commit().await.unwrap();
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    hold.commit().await.unwrap();
    let rotated = rotating.await.unwrap();
    removing.await.unwrap();
    let (epoch, due, people) = newest_key(&pool, ws).await;
    assert!(due, "still to be replaced: {rotated:?}, epoch {epoch}");
    assert_eq!(people, vec![*sam.as_uuid()], "none of Alex's: {rotated:?}");
}

/// An encrypted workspace with a page and the server's AI allowed, but nothing running its meeting
/// jobs yet, and a provider that refuses with what it was sent.
struct Meeting {
    server: common::Server,
    mac: Device,
    ws: WorkspaceId,
    base: String,
    asked: Arc<std::sync::atomic::AtomicUsize>,
}

impl Meeting {
    async fn new() -> Option<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let app = {
            let asked = Arc::clone(&asked);
            axum::Router::new().fallback(move |body: String| {
                asked.fetch_add(1, Ordering::SeqCst);
                async move {
                    (
                        axum::http::StatusCode::UNAUTHORIZED,
                        axum::Json(json!({ "error": { "message": format!("no: {body}") } })),
                    )
                }
            })
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let models = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let server = common::serve(&[
            ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
            ("DRUSITE__ASK__CHAT__BASE_URL", models.as_str()),
            ("DRUSITE__ASK__CHAT__MODEL", "qwen3"),
            ("DRUSITE__AI__PROVIDERS__LAB__BASE_URL", models.as_str()),
            (
                "DRUSITE__AI__PROVIDERS__LAB__MODELS",
                r#"["fake-whisper-1"]"#,
            ),
        ])
        .await?;
        let ada = account(&server.state, "ada@example.com").await;
        let mac = Device::new(&server, ada, "Mac").await;
        let ws = WorkspaceId::new();
        let pool = server.db.admin.pool();
        sqlx::query(
            "INSERT INTO workspaces (id, created_by, encryption) VALUES ($1, $2, 'encrypted')",
        )
        .bind(ws.as_uuid())
        .bind(ada.as_uuid())
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
        )
        .bind(ws.as_uuid())
        .bind(ada.as_uuid())
        .execute(pool)
        .await
        .unwrap();
        let base = format!("api/v1/workspaces/{ws}/meetings/{}", uuid::Uuid::now_v7());
        Some(Self {
            server,
            mac,
            ws,
            base,
            asked,
        })
    }

    async fn put(&self, path: &str, body: &[u8]) -> Value {
        let url = self.server.url.join(path).unwrap();
        let proof =
            drusite_core::auth::proof(&self.mac.key, "PUT", &url, Some(&self.mac.access), now())
                .unwrap();
        let response = reqwest::Client::new()
            .put(url)
            .header("authorization", format!("DPoP {}", self.mac.access))
            .header("dpop", proof)
            .body(body.to_vec())
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success(), "{}", response.status());
        response.json().await.unwrap_or(Value::Null)
    }

    async fn record(&self, audio: &[u8]) -> String {
        let sent = self.put(&format!("{}/recording", self.base), audio).await;
        sent["recording"].as_str().unwrap().to_owned()
    }

    async fn transcribe(&self, recording: &str) -> (u16, Value) {
        let body = json!({
            "blob": "a".repeat(64), "name": "standup.wav", "mime": "audio/wav",
            "transcription": "server:lab/fake-whisper-1",
            "recording": recording, "notes": "Ask about the budget",
        });
        self.mac
            .api("POST", &format!("{}/transcribe", self.base), Some(body))
            .await
    }

    async fn summarize(&self) {
        let (status, v) = self
            .mac
            .api(
                "POST",
                &format!("{}/summarize", self.base),
                Some(
                    json!({ "summaries": "server:ask/qwen3", "notes": "Ask about the budget",
                             "transcript": "Ask about the budget" }),
                ),
            )
            .await;
        assert_eq!(status, 202, "{v}");
    }

    async fn stored(&self, bytes: &[u8]) -> bool {
        let all = self.server.state.blobs().every_object().await.unwrap();
        all.iter().any(|o| o.as_ref() == bytes)
    }

    /// The jobs that keep something readable.
    async fn readable_jobs(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM meeting_jobs
             WHERE coalesce(readable, notes, instructions, transcript) IS NOT NULL",
        )
        .fetch_one(self.server.db.admin.pool())
        .await
        .unwrap()
    }

    /// The newest job's state and error, once it's over.
    async fn over(&self) -> (String, String) {
        for _ in 0..200 {
            let (state, error): (String, Option<String>) = sqlx::query_as(
                "SELECT state, error FROM meeting_jobs ORDER BY created_at DESC LIMIT 1",
            )
            .fetch_one(self.server.db.admin.pool())
            .await
            .unwrap();
            if state != "queued" && state != "running" {
                return (state, error.unwrap_or_default());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the job never ended");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_meeting_job_that_never_runs_keeps_nothing_readable() {
    let Some(m) = Meeting::new().await else {
        return;
    };
    let gone = async |audio: &'static [u8]| {
        for _ in 0..100 {
            if !m.stored(audio).await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    };

    // Stopped while it waits.
    let first = m.record(b"first recording").await;
    assert_eq!(m.transcribe(&first).await.0, 202);
    assert_eq!(m.readable_jobs().await, 1);
    let (status, _) = m
        .mac
        .api("DELETE", &format!("{}/transcribe", m.base), None)
        .await;
    assert_eq!(status, 204);
    assert_eq!(m.readable_jobs().await, 0);
    assert!(gone(b"first recording").await);

    // Replaced while it waits, by the same recording sent again: only the first copy goes.
    let one = m.record(b"second recording").await;
    assert_eq!(m.transcribe(&one).await.0, 202);
    let two = m.record(b"second recording").await;
    assert_ne!(one, two);
    assert_eq!(m.transcribe(&two).await.0, 202);
    assert_eq!(m.readable_jobs().await, 1);
    drusite_server::meetings::sweep_recordings(&m.server.state)
        .await
        .unwrap();
    assert!(m.stored(b"second recording").await);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM meeting_recordings")
        .fetch_one(m.server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(left, 1);

    // Sent, and never asked for.
    m.record(b"third recording").await;
    drusite_server::meetings::sweep_recordings(&m.server.state)
        .await
        .unwrap();
    assert!(
        m.stored(b"third recording").await,
        "it may still be asked for"
    );
    sqlx::query("UPDATE meeting_recordings SET created_at = now() - interval '2 hours'")
        .execute(m.server.db.admin.pool())
        .await
        .unwrap();
    drusite_server::meetings::sweep_recordings(&m.server.state)
        .await
        .unwrap();
    assert!(!m.stored(b"third recording").await);
    assert!(m.stored(b"second recording").await, "its job still waits");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_meeting_job_takes_only_a_recording_sent_for_it() {
    let Some(m) = Meeting::new().await else {
        return;
    };
    let file = b"a file the workspace keeps";
    let blob = blake3::hash(file).to_hex().to_string();
    let attachment = format!("api/v1/workspaces/{}/attachments/{blob}", m.ws);
    m.put(&attachment, file).await;
    let (status, v) = m.transcribe(&blob).await;
    assert_eq!(status, 400, "{v}");
    let recording = m.record(b"a recording").await;
    assert_eq!(m.transcribe(&recording).await.0, 202);
    let (status, v) = m.transcribe(&recording).await;
    assert_eq!(status, 400, "once: {v}");

    // A job from before recordings were kept apart, whose recording has a file's address.
    sqlx::query(
        "INSERT INTO meeting_recordings (id, workspace_id, address, among_files, job_id)
         VALUES ($1, $2, $3, true, $1)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(m.ws.as_uuid())
    .bind(&blob)
    .execute(m.server.db.admin.pool())
    .await
    .unwrap();
    drusite_server::meetings::sweep_recordings(&m.server.state)
        .await
        .unwrap();
    assert!(m.stored(file).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_meeting_job_follows_the_owners_choice_and_keeps_no_provider_words() {
    let Some(m) = Meeting::new().await else {
        return;
    };
    // Refused by the provider, which says what it was sent.
    m.summarize().await;
    let worker = drusite_server::meetings::spawn_worker(m.server.state.clone());
    let (state, error) = m.over().await;
    assert_eq!(state, "failed");
    assert!(error.contains("didn't accept the key"), "{error}");
    let kept: String = sqlx::query_scalar("SELECT string_agg(j::text, ' ') FROM meeting_jobs j")
        .fetch_one(m.server.db.admin.pool())
        .await
        .unwrap();
    assert!(!kept.contains("budget"), "{kept}");
    worker.abort();
    let asked = m.asked.load(std::sync::atomic::Ordering::SeqCst);
    assert!(asked > 0);

    // Asked for while it was allowed, run after an owner turned it off.
    let recording = m.record(b"a recording").await;
    assert_eq!(m.transcribe(&recording).await.0, 202);
    m.mac
        .ok(
            "PUT",
            &format!("api/v1/workspaces/{}/server-ai", m.ws),
            Some(json!({ "enabled": false })),
        )
        .await;
    let _worker = drusite_server::meetings::spawn_worker(m.server.state.clone());
    let (state, error) = m.over().await;
    assert_eq!(state, "failed");
    assert!(error.contains("hasn't let your server's AI"), "{error}");
    assert_eq!(
        m.asked.load(std::sync::atomic::Ordering::SeqCst),
        asked,
        "nothing was sent"
    );
    assert_eq!(m.readable_jobs().await, 0);
    assert!(!m.stored(b"a recording").await);
}
