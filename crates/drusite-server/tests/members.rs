// SPDX-License-Identifier: AGPL-3.0-or-later

//! Workspaces with other people, against a real server and PostgreSQL: inviting, joining as the
//! invited address only, roles and the last owner, removal, the invite link, deleting and
//! restoring, and invitations making accounts when self-signup is off.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use drusite_core::api::Command;
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::{UserId, WorkspaceId};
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

    fn connect(&self, server: &Url) {
        let core = Arc::clone(&self.core);
        let server = server.clone();
        let key = self.key.clone();
        let access = self.access.clone();
        tokio::spawn(async move {
            drusite_core::sync::net::run(core, &server, &access, &key, None, now()).await
        });
    }

    fn workspace(&self) -> WorkspaceId {
        self.core.lock().unwrap().workspace_id()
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

async fn join(server: &Url, cookie: Option<&str>, link: &str, post: bool) -> (u16, Value) {
    let token = link.rsplit('/').next().unwrap();
    let url = server.join(&format!("api/v1/join/{token}")).unwrap();
    let client = reqwest::Client::new();
    let mut request = if post {
        client.post(url).json(&json!({}))
    } else {
        client.get(url)
    };
    if let Some(c) = cookie {
        request = request.header("cookie", c);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

/// A workspace on the server, owned by ada, named "Work".
async fn workspace(server: &common::Server, ada: UserId) -> (Device, WorkspaceId) {
    let mac = Device::new(&server.state, ada).await;
    mac.core
        .lock()
        .unwrap()
        .handle(Command::UpdateWorkspace {
            name: Some("Work".into()),
            icon: None,
        })
        .unwrap();
    mac.connect(&server.url);
    let ws = mac.workspace();
    for _ in 0..200 {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces WHERE id = $1)")
                .bind(ws.as_uuid())
                .fetch_one(server.db.admin.pool())
                .await
                .unwrap();
        if exists {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (mac, ws)
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_join_roles_and_removal() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let base = format!("api/v1/workspaces/{ws}");

    // Ada invites Bob as an editor; the link works once, for Bob's address only.
    let (status, invited) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites"),
            Some(json!({"emails": ["bob@example.com"], "role": "editor"})),
        )
        .await;
    assert_eq!(status, 200, "{invited}");
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    assert!(link.contains("/join/"));

    let (status, info) = join(&server.url, None, &link, false).await;
    assert_eq!(status, 200);
    assert_eq!(info["workspace"], "Work");
    assert_eq!(info["role"], "editor");
    assert!(info["signedIn"].is_null());

    // Signed in as someone else: refused, saying why.
    let eve = account(&server.state, "eve@example.com").await;
    let eve_browser = browser(&server.state, eve).await;
    let (status, info) = join(&server.url, Some(&eve_browser), &link, true).await;
    assert_eq!(status, 400, "{info}");

    // Bob joins.
    let bob = account(&server.state, "bob@example.com").await;
    let bob_browser = browser(&server.state, bob).await;
    let (status, info) = join(&server.url, Some(&bob_browser), &link, true).await;
    assert_eq!(status, 200, "{info}");
    assert_eq!(info["already"], true);
    // Once only.
    let (status, _) = join(&server.url, Some(&bob_browser), &link, true).await;
    assert_eq!(status, 404);

    // Bob sees the workspace in his list, by name, and the members.
    let phone = Device::new(&server.state, bob).await;
    let (_, list) = phone
        .api(&server.url, "GET", "api/v1/workspaces", None)
        .await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|w| w["name"] == "Work" && w["role"] == "editor")
    );
    let (status, members) = phone
        .api(&server.url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(members["members"].as_array().unwrap().len(), 2);
    // An editor can't invite unless owners allow it, nor change roles.
    let (status, _) = phone
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites"),
            Some(json!({"emails": ["carol@example.com"], "role": "viewer"})),
        )
        .await;
    assert_eq!(status, 403);
    let (status, _) = mac
        .api(
            &server.url,
            "PATCH",
            &format!("{base}/settings"),
            Some(json!({"editorsCanInvite": true})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = phone
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites"),
            Some(json!({"emails": ["carol@example.com"], "role": "viewer"})),
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = phone
        .api(
            &server.url,
            "PATCH",
            &format!("{base}/members/{}", ada.as_uuid()),
            Some(json!({"role": "viewer"})),
        )
        .await;
    assert_eq!(status, 403);

    // The last owner can't step down or leave.
    let (status, body) = mac
        .api(
            &server.url,
            "PATCH",
            &format!("{base}/members/{}", ada.as_uuid()),
            Some(json!({"role": "editor"})),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    let (status, _) = mac
        .api(
            &server.url,
            "DELETE",
            &format!("{base}/members/{}", ada.as_uuid()),
            None,
        )
        .await;
    assert_eq!(status, 400);

    // Removed: at once, and the device can find out why.
    let (status, _) = mac
        .api(
            &server.url,
            "DELETE",
            &format!("{base}/members/{}", bob.as_uuid()),
            None,
        )
        .await;
    assert_eq!(status, 200);
    let (_, state) = phone
        .api(&server.url, "GET", &format!("{base}/membership"), None)
        .await;
    assert_eq!(state["state"], "removed");
    let (status, _) = phone
        .api(&server.url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_invite_link_and_deleting_a_workspace() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let base = format!("api/v1/workspaces/{ws}");

    // A link for viewers, only for example.org addresses.
    let (status, made) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/invite-link"),
            Some(json!({"role": "viewer", "domains": "@example.org"})),
        )
        .await;
    assert_eq!(status, 200);
    let link = made["link"].as_str().unwrap().to_owned();
    let outsider = account(&server.state, "sam@other.test").await;
    let (status, _) = join(
        &server.url,
        Some(&browser(&server.state, outsider).await),
        &link,
        true,
    )
    .await;
    assert_eq!(status, 400);
    let carol = account(&server.state, "carol@example.org").await;
    let (status, info) = join(
        &server.url,
        Some(&browser(&server.state, carol).await),
        &link,
        true,
    )
    .await;
    assert_eq!(status, 200, "{info}");
    let role: String = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws.as_uuid())
    .bind(carol.as_uuid())
    .fetch_one(server.db.admin.pool())
    .await
    .unwrap();
    assert_eq!(role, "viewer");
    // Turned off, it stops working.
    mac.api(
        &server.url,
        "POST",
        &format!("{base}/invite-link"),
        Some(json!({"role": null})),
    )
    .await;
    let (status, _) = join(&server.url, None, &link, false).await;
    assert_eq!(status, 404);

    // Deleted: gone from Carol's list and refused, restorable by the owner for 30 days.
    let carol_device = Device::new(&server.state, carol).await;
    let (status, _) = mac.api(&server.url, "DELETE", &base, None).await;
    assert_eq!(status, 200);
    let (_, list) = carol_device
        .api(&server.url, "GET", "api/v1/workspaces", None)
        .await;
    assert!(list.as_array().unwrap().is_empty());
    let (_, state) = carol_device
        .api(&server.url, "GET", &format!("{base}/membership"), None)
        .await;
    assert_eq!(state["state"], "deleted");
    let (_, deleted) = mac
        .api(&server.url, "GET", "api/v1/workspaces/deleted", None)
        .await;
    assert_eq!(deleted[0]["name"], "Work");
    let (status, _) = mac
        .api(&server.url, "POST", &format!("{base}/restore"), None)
        .await;
    assert_eq!(status, 200);
    let (_, list) = carol_device
        .api(&server.url, "GET", "api/v1/workspaces", None)
        .await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // Purged only after 30 days.
    sqlx::query("UPDATE workspaces SET deleting_at = now() - interval '31 days' WHERE id = $1")
        .bind(ws.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(
        drusite_server::members::purge(&server.state).await.unwrap(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_makes_an_account_when_self_signup_is_off() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let signup = |email: &'static str| {
        let url = server.url.join("api/v1/auth/password/signup").unwrap();
        async move {
            reqwest::Client::new()
                .post(url)
                .json(&json!({"email": email, "name": "", "password": "correct horse battery staple 9"}))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    assert_eq!(signup("dan@example.com").await, 403, "self-signup is off");
    mac.api(
        &server.url,
        "POST",
        &format!("api/v1/workspaces/{ws}/invites"),
        Some(json!({"emails": ["dan@example.com"], "role": "viewer"})),
    )
    .await;
    assert_ne!(signup("dan@example.com").await, 403, "invited, so allowed");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_an_account() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool();
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, work) = workspace(&server, ada).await;
    // Bob has a workspace of his own, and joins Ada's as an editor.
    let bob = account(&server.state, "bob@example.com").await;
    let (phone, solo) = workspace(&server, bob).await;
    let (_, invited) = mac
        .api(
            &server.url,
            "POST",
            &format!("api/v1/workspaces/{work}/invites"),
            Some(json!({"emails": ["bob@example.com"], "role": "editor"})),
        )
        .await;
    let link = invited[0]["link"].as_str().unwrap().to_owned();
    let bob_browser = browser(&server.state, bob).await;
    assert_eq!(
        join(&server.url, Some(&bob_browser), &link, true).await.0,
        200
    );

    // Ada is the last owner of a workspace Bob is in: not yet.
    let (status, plan) = mac
        .api(&server.url, "GET", "api/v1/account/deletion", None)
        .await;
    assert_eq!(status, 200, "{plan}");
    assert_eq!(plan["lastOwner"], json!([work.to_string()]));
    let (status, v) = mac
        .api(
            &server.url,
            "DELETE",
            "api/v1/account/deletion",
            Some(json!({"email": "ada@example.com"})),
        )
        .await;
    assert_eq!(status, 400, "{v}");

    // An agent's token can't delete the account it works for.
    let agent_key = SoftwareKey::generate().unwrap();
    let mut tx = server.state.db().pool().begin().await.unwrap();
    let (_, agent_tokens) = tokens::create_grant(
        &server.state,
        &mut tx,
        &NewGrant {
            user: bob,
            client_id: "some-agent",
            scope: "read write".to_owned(),
            dpop_jkt: Some(&agent_key.jwk().thumbprint()),
            method: Method::Password,
            device_name: "",
            resource: Some(server.url.join("mcp").unwrap().as_str()),
            access: None,
            client_name: "An agent",
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let agent = Device {
        core: Arc::clone(&phone.core),
        key: agent_key,
        access: agent_tokens.access_token,
        _dir: tempfile::tempdir().unwrap(),
    };
    let (status, _) = agent
        .api(
            &server.url,
            "DELETE",
            "api/v1/account/deletion",
            Some(json!({"email": "bob@example.com"})),
        )
        .await;
    // Refused: its token is for `/mcp` only, and the route refuses agents besides.
    assert!(matches!(status, 401 | 403), "{status}");

    // Bob deletes his: the email must match.
    let (status, plan) = phone
        .api(&server.url, "GET", "api/v1/account/deletion", None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(plan["deleted"], json!([solo.to_string()]));
    assert_eq!(plan["left"], json!([work.to_string()]));
    let (status, _) = phone
        .api(
            &server.url,
            "DELETE",
            "api/v1/account/deletion",
            Some(json!({"email": "someone@example.com"})),
        )
        .await;
    assert_eq!(status, 400);
    let (status, v) = phone
        .api(
            &server.url,
            "DELETE",
            "api/v1/account/deletion",
            Some(json!({"email": "Bob@Example.com"})),
        )
        .await;
    assert_eq!(status, 200, "{v}");

    // His account, his own workspace and his sign-ins are gone; Ada's workspace stays.
    let count = |sql: &'static str, id: uuid::Uuid| async move {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap()
    };
    assert_eq!(
        count("SELECT count(*) FROM users WHERE id = $1", *bob.as_uuid()).await,
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM workspaces WHERE id = $1",
            *solo.as_uuid()
        )
        .await,
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM workspaces WHERE id = $1",
            *work.as_uuid()
        )
        .await,
        1
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM oauth_grants WHERE user_id = $1",
            *bob.as_uuid()
        )
        .await,
        0
    );
    let (status, _) = phone
        .api(&server.url, "GET", "api/v1/workspaces", None)
        .await;
    assert_eq!(status, 401);
    // Ada is the only member now, so hers could go too.
    let (_, plan) = mac
        .api(&server.url, "GET", "api/v1/account/deletion", None)
        .await;
    assert_eq!(plan["deleted"], json!([work.to_string()]));
}

/// A new link for an invitation goes only to someone who could make the same invitation: the link
/// is what lets someone in, with the invitation's role.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_link_needs_the_right_to_invite() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let base = format!("api/v1/workspaces/{ws}");
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'editor')",
    )
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .execute(server.db.admin.pool())
    .await
    .unwrap();
    let phone = Device::new(&server.state, bob).await;
    let mut ids = Vec::new();
    let mut links = Vec::new();
    for (email, role) in [
        ("carol@example.com", "owner"),
        ("dan@example.com", "viewer"),
    ] {
        let (status, made) = mac
            .api(
                &server.url,
                "POST",
                &format!("{base}/invites"),
                Some(json!({"emails": [email], "role": role})),
            )
            .await;
        assert_eq!(status, 200, "{made}");
        links.push(made[0]["link"].as_str().unwrap().to_owned());
        let id: uuid::Uuid =
            sqlx::query_scalar("SELECT id FROM workspace_invites WHERE email = $1")
                .bind(email)
                .fetch_one(server.db.admin.pool())
                .await
                .unwrap();
        ids.push(id);
    }
    let renew = |id: uuid::Uuid| format!("{base}/invites/{id}/renew");

    // Editors can't invite here, so they get no link, and the ones sent still work.
    for id in &ids {
        let (status, body) = phone.api(&server.url, "POST", &renew(*id), None).await;
        assert_eq!(status, 403, "{body}");
        assert!(body["link"].is_null());
    }
    for link in &links {
        assert_eq!(join(&server.url, None, link, false).await.0, 200);
    }
    // Where they can, they renew what they could make: not an owner's.
    mac.api(
        &server.url,
        "PATCH",
        &format!("{base}/settings"),
        Some(json!({"editorsCanInvite": true})),
    )
    .await;
    let (status, body) = phone.api(&server.url, "POST", &renew(ids[0]), None).await;
    assert_eq!(status, 403, "{body}");
    let (status, body) = phone.api(&server.url, "POST", &renew(ids[1]), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(join(&server.url, None, &links[1], false).await.0, 404);

    // An owner renews any, one that ran out too; never one revoked.
    sqlx::query("UPDATE workspace_invites SET expires_at = now() - interval '1 day' WHERE id = $1")
        .bind(ids[0])
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    let (status, body) = mac.api(&server.url, "POST", &renew(ids[0]), None).await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = mac
        .api(
            &server.url,
            "DELETE",
            &format!("{base}/invites/{}", ids[0]),
            None,
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = mac.api(&server.url, "POST", &renew(ids[0]), None).await;
    assert_eq!(status, 404);
}

/// A link limited to some domains is for people who have an address there: one typed at sign-up
/// and never verified doesn't count.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_limited_to_a_domain_needs_a_verified_address() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let link = |domains: &'static str| {
        let mac = &mac;
        let url = &server.url;
        async move {
            let (status, made) = mac
                .api(
                    url,
                    "POST",
                    &format!("api/v1/workspaces/{ws}/invite-link"),
                    Some(json!({"role": "viewer", "domains": domains})),
                )
                .await;
            assert_eq!(status, 200);
            made["link"].as_str().unwrap().to_owned()
        }
    };
    let mal = account(&server.state, "mal@example.org").await;
    let verified = |yes: bool| {
        sqlx::query("UPDATE users SET email_verified = $2 WHERE id = $1")
            .bind(mal.as_uuid())
            .bind(yes)
            .execute(server.db.admin.pool())
    };
    verified(false).await.unwrap();
    let cookie = browser(&server.state, mal).await;
    let limited = link("example.org").await;
    let (_, info) = join(&server.url, Some(&cookie), &limited, false).await;
    assert!(
        info["problem"].as_str().unwrap().contains("verified"),
        "{info}"
    );
    let (status, _) = join(&server.url, Some(&cookie), &limited, true).await;
    assert_eq!(status, 400);
    verified(true).await.unwrap();
    let (status, info) = join(&server.url, Some(&cookie), &limited, true).await;
    assert_eq!(status, 200, "{info}");

    // Without domains, the link is all it takes.
    let open = link("").await;
    let zoe = account(&server.state, "zoe@other.test").await;
    sqlx::query("UPDATE users SET email_verified = false WHERE id = $1")
        .bind(zoe.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    let cookie = browser(&server.state, zoe).await;
    // Only from this server's own page: a sibling subdomain's carries the cookie too.
    let from = |origin: String| {
        let token = open.rsplit('/').next().unwrap();
        reqwest::Client::new()
            .post(server.url.join(&format!("api/v1/join/{token}")).unwrap())
            .header("cookie", &cookie)
            .header("origin", origin)
            .send()
    };
    let refused = from("https://evil.example.com".to_owned()).await.unwrap();
    assert_eq!(refused.status(), 403);
    let ours = server.state.config().public_url.origin();
    let joined = from(ours.ascii_serialization()).await.unwrap();
    assert_eq!(joined.status(), 200);
}

/// Moving a page to Private takes back the invitations to it that nobody used yet.
#[tokio::test(flavor = "multi_thread")]
async fn an_invitation_to_a_page_ends_when_the_page_becomes_private() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let base = format!("api/v1/workspaces/{ws}");
    let drusite_core::api::Response::PageCreated { page } = mac
        .core
        .lock()
        .unwrap()
        .handle(Command::CreatePage {
            parent: None,
            title: "Plan".into(),
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let page = page.id;
    for _ in 0..200 {
        let here: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM documents WHERE id = $1)")
                .bind(page.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap();
        if here {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (status, made) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites"),
            Some(json!({"emails": ["gus@other.test"], "role": "editor", "page": page})),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let link = made[0]["link"].as_str().unwrap().to_owned();
    assert_eq!(join(&server.url, None, &link, false).await.0, 200);
    let gus = account(&server.state, "gus@other.test").await;
    let cookie = browser(&server.state, gus).await;
    // Nor does it make a guest while the workspace has none.
    for allow in [false, true] {
        let (status, _) = mac
            .api(
                &server.url,
                "PATCH",
                &format!("{base}/settings"),
                Some(json!({"allowGuests": allow})),
            )
            .await;
        assert_eq!(status, 200);
        if !allow {
            let (status, _) = join(&server.url, Some(&cookie), &link, true).await;
            assert_eq!(status, 403);
        }
    }
    let (status, moved) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/pages/{page}/move"),
            Some(json!({"to": "private"})),
        )
        .await;
    assert_eq!(status, 200, "{moved}");
    assert_eq!(moved["private"], true);

    let (status, _) = join(&server.url, Some(&cookie), &link, true).await;
    assert_eq!(status, 404);
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM workspace_invites")
        .fetch_one(&pool)
        .await
        .unwrap();
    let (status, _) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites/{id}/renew"),
            None,
        )
        .await;
    assert_eq!(status, 404, "and a new link doesn't bring it back");
}

/// A request that waited for the workspace goes by the roles there are once it has it: an owner
/// demoted meanwhile owns nothing, and an invitation used meanwhile lets nobody back in.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waited_goes_by_the_roles_now() {
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let pool = server.db.admin.pool().clone();
    let ada = account(&server.state, "ada@example.com").await;
    let bob = account(&server.state, "bob@example.com").await;
    let (mac, ws) = workspace(&server, ada).await;
    let base = format!("api/v1/workspaces/{ws}");
    let phone = Device::new(&server.state, bob).await;
    for sql in [
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
        "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    ] {
        sqlx::query(sql)
            .bind(ws.as_uuid())
            .bind(bob.as_uuid())
            .execute(&pool)
            .await
            .unwrap();
    }
    let (_, made) = mac
        .api(
            &server.url,
            "POST",
            &format!("{base}/invites"),
            Some(json!({"emails": ["carol@example.com"], "role": "editor"})),
        )
        .await;
    let link = made[0]["link"].as_str().unwrap().to_owned();
    let carol = account(&server.state, "carol@example.com").await;
    let cookie = browser(&server.state, carol).await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
        .bind(ws.as_uuid())
        .execute(&mut *tx)
        .await
        .unwrap();
    for sql in [
        "UPDATE workspace_members SET role = 'viewer' WHERE workspace_id = $1 AND user_id = $2",
        "UPDATE member_sources SET role = 'viewer' WHERE workspace_id = $1 AND user_id = $2",
        "UPDATE workspace_invites SET used_at = now(), used_by = $2 WHERE workspace_id = $1",
    ] {
        sqlx::query(sql)
            .bind(ws.as_uuid())
            .bind(bob.as_uuid())
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let demoted = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        tx.commit().await.unwrap();
    };
    let url = &server.url;
    let (role, settings, invite_link, group, delete) = (
        format!("{base}/members/{}", bob.as_uuid()),
        format!("{base}/settings"),
        format!("{base}/invite-link"),
        format!("{base}/share-groups"),
        base.clone(),
    );
    let (a, b, c, d, e, joined, ()) = tokio::join!(
        phone.api(url, "PATCH", &role, Some(json!({"role": "owner"}))),
        phone.api(
            url,
            "PATCH",
            &settings,
            Some(json!({"editorsCanInvite": true}))
        ),
        phone.api(url, "POST", &invite_link, Some(json!({"role": "editor"}))),
        phone.api(url, "POST", &group, Some(json!({"name": "Mine"}))),
        phone.api(url, "DELETE", &delete, None),
        join(url, Some(&cookie), &link, true),
        demoted,
    );
    assert_eq!((a.0, b.0, c.0, d.0, e.0), (403, 403, 403, 403, 403));
    assert_eq!(joined.0, 404);
    let (role, invites, link, deleting, carols): (String, bool, bool, bool, bool) = sqlx::query_as(
        "SELECT m.role, w.editors_can_invite, w.invite_link_hash IS NOT NULL,
                w.deleting_at IS NOT NULL,
                EXISTS (SELECT 1 FROM workspace_members c
                        WHERE c.workspace_id = w.id AND c.user_id = $3)
         FROM workspaces w JOIN workspace_members m ON m.workspace_id = w.id AND m.user_id = $2
         WHERE w.id = $1",
    )
    .bind(ws.as_uuid())
    .bind(bob.as_uuid())
    .bind(carol.as_uuid())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(role, "viewer");
    assert!(!invites && !link && !deleting && !carols);
}
