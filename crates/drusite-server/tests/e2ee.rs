// SPDX-License-Identifier: AGPL-3.0-or-later

//! End-to-end encryption, the account half (docs/phase11.md §3), against a real server: setting
//! up, approving a second device by comparing codes, recovering on a third with the words, a new
//! recovery key, and removing a device (new keys every remaining device adopts).

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};

use drusite_core::api::{Command, E2eeStatus, Response, SecretText};
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::UserId;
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
            _dir: dir,
        }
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
