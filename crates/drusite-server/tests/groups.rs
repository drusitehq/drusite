// SPDX-License-Identifier: AGPL-3.0-or-later

//! Roles from groups at an OIDC provider (DRU-13), against a real server, PostgreSQL and a
//! small provider that signs people in, refreshes their tokens, answers userinfo, and can
//! refuse or fail: mappings, sources and the role floor, keeping someone, leaving a group, the
//! provider disabling an account, outages, the last owner, server admins and opened groups.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use common::browser::{Browser, location};

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_core::api::Command;
use drusite_core::{Core, StoreKey};
use drusite_dpop::SoftwareKey;
use drusite_model::{UserId, WorkspaceId};
use drusite_server::app::AppState;
use drusite_server::auth::session::Method;
use drusite_server::auth::tokens::{self, NewGrant};
use reqwest::StatusCode;
use serde_json::{Value, json};
use url::Url;

fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

mod provider {
    //! A provider with what group refreshes need: refresh tokens that rotate, userinfo, and
    //! switches to refuse someone's refresh, fail every refresh, or leave the ID token out.

    use super::*;
    use axum::extract::{Form, Query, State};
    use axum::http::HeaderMap;
    use axum::response::{IntoResponse, Redirect, Response};
    use axum::routing::{get, post};

    #[derive(Clone, Default)]
    pub(super) struct Switches {
        /// Subjects whose refresh tokens are refused (disabled at the provider).
        pub(super) refused: HashSet<String>,
        /// Every refresh answers 503.
        pub(super) down: bool,
        /// Refreshes answer without an ID token, so userinfo is asked.
        pub(super) no_id_token: bool,
        /// ID tokens carry no groups claim: only userinfo has it.
        pub(super) groups_in_userinfo_only: bool,
        /// Neither ID tokens nor userinfo carry the groups claim (a misconfigured mapper).
        pub(super) no_groups: bool,
    }

    #[derive(Clone)]
    pub(super) struct Provider {
        pub(super) issuer: String,
        /// Each subject's claims now; the next sign-in is as `next`.
        pub(super) people: Arc<Mutex<HashMap<String, Value>>>,
        pub(super) next: Arc<Mutex<String>>,
        pub(super) switches: Arc<Mutex<Switches>>,
        /// Live refresh tokens, to their subject.
        refresh: Arc<Mutex<HashMap<String, String>>>,
        codes: Arc<Mutex<HashMap<String, (String, String)>>>,
        key: Arc<SoftwareKey>,
    }

    impl Provider {
        pub(super) fn person(&self, sub: &str, claims: Value) {
            let mut claims = claims;
            claims["sub"] = json!(sub);
            self.people.lock().unwrap().insert(sub.to_owned(), claims);
            *self.next.lock().unwrap() = sub.to_owned();
        }

        pub(super) fn groups(&self, sub: &str, groups: &[&str]) {
            self.people.lock().unwrap().get_mut(sub).unwrap()["groups"] = json!(groups);
        }

        /// Any claims, signed with the provider's key (a logout token, say).
        pub(super) fn sign(&self, claims: &Value) -> String {
            let header = URL_SAFE_NO_PAD
                .encode(json!({ "alg": "ES256", "kid": "k1", "typ": "logout+jwt" }).to_string());
            let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
            let signature = self.key.sign(format!("{header}.{payload}").as_bytes());
            format!("{header}.{payload}.{}", URL_SAFE_NO_PAD.encode(signature))
        }

        fn id_token(&self, sub: &str, nonce: Option<&str>) -> String {
            let now = super::now();
            let mut claims = json!({
                "iss": self.issuer, "aud": "drusite", "iat": now, "exp": now + 300,
            });
            if let Some(n) = nonce {
                claims["nonce"] = json!(n);
            }
            let switches = self.switches.lock().unwrap().clone();
            for (k, v) in self.people.lock().unwrap()[sub].as_object().unwrap() {
                if k == "groups" && (switches.groups_in_userinfo_only || switches.no_groups) {
                    continue;
                }
                claims[k] = v.clone();
            }
            let header = URL_SAFE_NO_PAD
                .encode(json!({ "alg": "ES256", "kid": "k1", "typ": "JWT" }).to_string());
            let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
            let signature = self.key.sign(format!("{header}.{payload}").as_bytes());
            format!("{header}.{payload}.{}", URL_SAFE_NO_PAD.encode(signature))
        }

        fn new_refresh(&self, sub: &str) -> String {
            let token = format!("rt-{}", fastrand::u64(..));
            self.refresh
                .lock()
                .unwrap()
                .insert(token.clone(), sub.to_owned());
            token
        }
    }

    pub(super) async fn start() -> Provider {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let provider = Provider {
            issuer: url.as_str().trim_end_matches('/').to_owned(),
            people: Arc::default(),
            next: Arc::default(),
            switches: Arc::default(),
            refresh: Arc::default(),
            codes: Arc::default(),
            key: Arc::new(SoftwareKey::generate().unwrap()),
        };
        let app = axum::Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/jwks", get(jwks))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .route("/userinfo", get(userinfo))
            .with_state(provider.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        provider
    }

    async fn discovery(State(p): State<Provider>) -> axum::Json<Value> {
        let i = &p.issuer;
        axum::Json(json!({
            "issuer": i,
            "authorization_endpoint": format!("{i}/authorize"),
            "token_endpoint": format!("{i}/token"),
            "userinfo_endpoint": format!("{i}/userinfo"),
            "jwks_uri": format!("{i}/jwks"),
            "response_types_supported": ["code"],
            "subject_types_supported": ["public"],
            "id_token_signing_alg_values_supported": ["ES256"],
        }))
    }

    async fn jwks(State(p): State<Provider>) -> axum::Json<Value> {
        let jwk = p.key.jwk();
        axum::Json(json!({ "keys": [{
            "kty": "EC", "crv": "P-256", "x": jwk.x, "y": jwk.y,
            "kid": "k1", "use": "sig", "alg": "ES256",
        }]}))
    }

    async fn authorize(
        State(p): State<Provider>,
        Query(q): Query<HashMap<String, String>>,
    ) -> Redirect {
        assert!(
            q["scope"].split(' ').any(|s| s == "offline_access"),
            "Drusite asks for offline_access when it reads groups again"
        );
        let code = format!("code-{}", fastrand::u64(..));
        let sub = p.next.lock().unwrap().clone();
        p.codes
            .lock()
            .unwrap()
            .insert(code.clone(), (q["nonce"].clone(), sub));
        let mut back = Url::parse(&q["redirect_uri"]).unwrap();
        back.query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &q["state"]);
        Redirect::to(back.as_str())
    }

    async fn token(State(p): State<Provider>, Form(f): Form<HashMap<String, String>>) -> Response {
        let error = |status: StatusCode, code: &str| {
            (status, axum::Json(json!({ "error": code }))).into_response()
        };
        let (sub, nonce) = match f["grant_type"].as_str() {
            "authorization_code" => {
                let (nonce, sub) = p.codes.lock().unwrap().remove(&f["code"]).unwrap();
                (sub, Some(nonce))
            }
            "refresh_token" => {
                let switches = p.switches.lock().unwrap().clone();
                if switches.down {
                    return error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable");
                }
                let Some(sub) = p.refresh.lock().unwrap().remove(&f["refresh_token"]) else {
                    return error(StatusCode::BAD_REQUEST, "invalid_grant");
                };
                if switches.refused.contains(&sub) {
                    return error(StatusCode::BAD_REQUEST, "invalid_grant");
                }
                (sub, None)
            }
            other => panic!("unexpected grant {other}"),
        };
        let mut answer = json!({
            "access_token": format!("at-{sub}"), "token_type": "Bearer", "expires_in": 300,
            "refresh_token": p.new_refresh(&sub),
        });
        if nonce.is_some() || !p.switches.lock().unwrap().no_id_token {
            answer["id_token"] = json!(p.id_token(&sub, nonce.as_deref()));
        }
        axum::Json(answer).into_response()
    }

    async fn userinfo(State(p): State<Provider>, headers: HeaderMap) -> axum::Json<Value> {
        let sub = headers["authorization"]
            .to_str()
            .unwrap()
            .trim_start_matches("Bearer at-")
            .to_owned();
        let mut claims = p.people.lock().unwrap()[&sub].clone();
        if p.switches.lock().unwrap().no_groups {
            claims.as_object_mut().unwrap().remove("groups");
        }
        axum::Json(claims)
    }
}

/// Signs `sub` in through the provider in a new browser; returns their account.
async fn sign_in(server: &common::Server, idp: &provider::Provider, sub: &str) -> UserId {
    *idp.next.lock().unwrap() = sub.to_owned();
    let mut browser = Browser::new(&server.url);
    let response = browser
        .get(&browser.url("/api/v1/auth/oidc/idp/start"))
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let at_provider = location(&response, &browser.base);
    let response = browser.get(&at_provider).await;
    let callback = location(&response, &browser.base);
    let response = browser.get(&callback).await;
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "{:?}",
        response.text().await
    );
    let user: uuid::Uuid = sqlx::query_scalar(
        "SELECT user_id FROM oidc_identities WHERE provider = 'idp' AND subject = $1",
    )
    .bind(sub)
    .fetch_one(server.state.db().pool())
    .await
    .unwrap();
    UserId::from_uuid(user)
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
                method: Method::Oidc,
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

/// A workspace named `name` on the server, made by `owner`'s device.
async fn workspace(server: &common::Server, device: &Device, name: &str) -> WorkspaceId {
    device
        .core
        .lock()
        .unwrap()
        .handle(Command::UpdateWorkspace {
            name: Some(name.into()),
            icon: None,
        })
        .unwrap();
    let core = Arc::clone(&device.core);
    let (url, key, access) = (
        server.url.clone(),
        device.key.clone(),
        device.access.clone(),
    );
    tokio::spawn(async move {
        drusite_core::sync::net::run(core, &url, &access, &key, None, now()).await
    });
    let ws = device.core.lock().unwrap().workspace_id();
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
    ws
}

/// Applies every changed mapping, waiting for one another task may be applying (adding a mapping
/// starts one, which may claim it first: up to 30 s for hundreds of people on a slow runner).
async fn apply_mappings(state: &AppState) {
    for _ in 0..600 {
        drusite_server::groups::run_mappings(state).await.unwrap();
        // group_mappings is row-level secured: counted as the system.
        let mut tx = state.db().as_system().await.unwrap();
        let pending: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM group_mappings WHERE removing OR applied_version < version",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        if pending == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("mappings never finished applying");
}

/// Reads everyone's groups again now, as the hourly job would.
async fn read_again(state: &AppState) {
    sqlx::query(
        "UPDATE oidc_identities SET refresh_due_at = now() WHERE refresh_sealed IS NOT NULL",
    )
    .execute(state.db().pool())
    .await
    .unwrap();
    drusite_server::auth::refresh_groups(state).await.unwrap();
    // Changed groups are applied by the worker's next step.
    drusite_server::groups::run_pending(state).await.unwrap();
}

/// `user`'s role in `ws`, read as the database's owner.
async fn role(server: &common::Server, ws: WorkspaceId, user: UserId) -> Option<String> {
    sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws.as_uuid())
    .bind(user.as_uuid())
    .fetch_optional(server.db.admin.pool())
    .await
    .unwrap()
}

fn member(members: &Value, user: UserId) -> &Value {
    members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["user"] == json!(user.as_uuid()))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn groups_give_and_take_roles() {
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "true"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ALLOWED_GROUPS", r#"["users"]"#),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let person = |sub: &str, groups: &[&str]| {
        idp.person(
            sub,
            json!({ "email": format!("{sub}@example.com"), "email_verified": true,
                    "name": sub, "groups": groups }),
        );
    };

    // Ada is an admin; her workspace "Family".
    person("ada", &["users", "admins"]);
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let (_, me) = ada_mac.api(url, "GET", "api/v1/admin", None).await;
    assert_eq!(me["admin"], true);
    let family = workspace(&server, &ada_mac, "Family").await;
    let base = format!("api/v1/workspaces/{family}");

    // Gus signed in before any mapping: mapping his group later still reaches him.
    person("gus", &["users", "eng"]);
    let gus = sign_in(&server, &idp, "gus").await;
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "family", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let family_mapping = made["id"].as_str().unwrap().to_owned();
    let (status, _) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "eng", "role": "viewer" })),
        )
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    assert_eq!(role(&server, family, gus).await.as_deref(), Some("viewer"));

    // Bob signs in with the group: an editor at once, because of it.
    person("bob", &["users", "family"]);
    let bob = sign_in(&server, &idp, "bob").await;
    assert_eq!(role(&server, family, bob).await.as_deref(), Some("editor"));
    let (_, members) = ada_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    let b = member(&members, bob);
    assert_eq!(b["direct"], Value::Null);
    assert_eq!(b["groups"][0]["group"], "family");
    assert_eq!(b["groups"][0]["providerName"], "Test IdP");

    // The group's role is a floor: not below it, and not removed while in the group.
    let (status, error) = ada_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/members/{bob}"),
            Some(json!({ "role": "viewer" })),
        )
        .await;
    assert_eq!(status, 400);
    assert_eq!(error["error"], "role_from_group", "{error}");
    let (status, error) = ada_mac
        .api(url, "DELETE", &format!("{base}/members/{bob}"), None)
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (400, json!("member_from_group"))
    );
    let bob_phone = Device::new(state, bob).await;
    let (status, error) = bob_phone
        .api(url, "DELETE", &format!("{base}/members/{bob}"), None)
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (400, json!("member_from_group"))
    );
    // Above it is fine, and equal to it leaves the group alone to decide.
    let (status, _) = ada_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/members/{bob}"),
            Some(json!({ "role": "owner" })),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(role(&server, family, bob).await.as_deref(), Some("owner"));
    ada_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/members/{bob}"),
            Some(json!({ "role": "editor" })),
        )
        .await;
    // Raising him above his group kept him (a direct part); back at the group's role, he stays
    // kept until an owner lets the group decide.
    let (_, members) = ada_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(member(&members, bob)["direct"], "editor");
    let (status, _) = ada_mac
        .api(
            url,
            "PUT",
            &format!("{base}/members/{bob}/keep"),
            Some(json!({ "keep": false })),
        )
        .await;
    assert_eq!(status, 200);
    let (_, members) = ada_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(member(&members, bob)["direct"], Value::Null);

    // Ada keeps Bob; then he leaves the group at the provider, and stays.
    let (status, _) = ada_mac
        .api(
            url,
            "PUT",
            &format!("{base}/members/{bob}/keep"),
            Some(json!({ "keep": true })),
        )
        .await;
    assert_eq!(status, 200);
    // Changing a kept member's role, even to the group's own, keeps them kept.
    ada_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/members/{bob}"),
            Some(json!({ "role": "owner" })),
        )
        .await;
    ada_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/members/{bob}"),
            Some(json!({ "role": "editor" })),
        )
        .await;
    let (_, members) = ada_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(member(&members, bob)["direct"], "editor");
    idp.groups("bob", &["users"]);
    read_again(state).await;
    assert_eq!(role(&server, family, bob).await.as_deref(), Some("editor"));

    // Carol leaves the group: out of the workspace without signing in, and it's logged.
    person("carol", &["users", "family"]);
    let carol = sign_in(&server, &idp, "carol").await;
    assert_eq!(
        role(&server, family, carol).await.as_deref(),
        Some("editor")
    );
    idp.groups("carol", &["users"]);
    read_again(state).await;
    assert_eq!(role(&server, family, carol).await, None);
    let (_, events) = ada_mac
        .api(url, "GET", &format!("{base}/membership-events"), None)
        .await;
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["change"] == "removed"
                && e["user"] == json!(carol.as_uuid())
                && e["group"] == "family"),
        "{events}"
    );

    // The provider is down: nothing changes, and admins see why.
    person("dan", &["users", "family"]);
    let dan = sign_in(&server, &idp, "dan").await;
    let dan_phone = Device::new(state, dan).await;
    idp.switches.lock().unwrap().down = true;
    read_again(state).await;
    assert_eq!(role(&server, family, dan).await.as_deref(), Some("editor"));
    let (_, report) = ada_mac
        .api(
            url,
            "GET",
            "api/v1/admin/accounts?email=dan@example.com",
            None,
        )
        .await;
    assert!(
        report["identities"][0]["error"]
            .as_str()
            .unwrap()
            .contains("refresh"),
        "{report}"
    );
    idp.switches.lock().unwrap().down = false;

    // Dan is disabled at the provider: signed out everywhere, and his memberships stay as last
    // read (a refusal can be the provider's mistake, and taking him out deletes what's his).
    idp.switches.lock().unwrap().refused.insert("dan".into());
    idp.groups("dan", &["users"]);
    read_again(state).await;
    let (status, _) = dan_phone.api(url, "GET", "api/v1/me", None).await;
    assert_eq!(status, 401, "his device is signed out");
    assert_eq!(role(&server, family, dan).await.as_deref(), Some("editor"));
    let (_, report) = ada_mac
        .api(
            url,
            "GET",
            "api/v1/admin/accounts?email=dan@example.com",
            None,
        )
        .await;
    assert!(
        report["identities"][0]["error"]
            .as_str()
            .unwrap()
            .contains("refused"),
        "{report}"
    );
    // Enabled again: signing in reads his groups afresh, and family's role goes.
    idp.switches.lock().unwrap().refused.remove("dan");
    sign_in(&server, &idp, "dan").await;
    assert_eq!(role(&server, family, dan).await, None);

    // Refreshes without an ID token read userinfo instead.
    idp.switches.lock().unwrap().no_id_token = true;
    person("erin", &["users"]);
    let erin = sign_in(&server, &idp, "erin").await;
    assert_eq!(role(&server, family, erin).await, None);
    idp.groups("erin", &["users", "family"]);
    read_again(state).await;
    assert_eq!(role(&server, family, erin).await.as_deref(), Some("editor"));
    idp.switches.lock().unwrap().no_id_token = false;

    // Out of every group allowed to sign in: signed out now, not at the next sign-in. Her
    // groups are as read (still "family"), so her role there stays until she leaves it.
    let erin_phone = Device::new(state, erin).await;
    idp.groups("erin", &["family"]);
    read_again(state).await;
    assert_eq!(erin_phone.api(url, "GET", "api/v1/me", None).await.0, 401);
    assert_eq!(role(&server, family, erin).await.as_deref(), Some("editor"));
    idp.groups("erin", &[]);
    sqlx::query(
        "UPDATE oidc_identities SET groups = '{}', groups_pending = true WHERE subject = 'erin'",
    )
    .execute(state.db().pool())
    .await
    .unwrap();
    drusite_server::groups::run_pending(state).await.unwrap();
    assert_eq!(role(&server, family, erin).await, None);

    // The last owner is never taken out by a group. Fay is an owner through "owners"; Ada
    // leaves; then Fay leaves the group and stays the owner, directly.
    let (status, _) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "owners", "role": "owner" })),
        )
        .await;
    assert_eq!(status, 200);
    person("fay", &["users", "owners"]);
    let fay = sign_in(&server, &idp, "fay").await;
    assert_eq!(role(&server, family, fay).await.as_deref(), Some("owner"));
    let fay_mac = Device::new(state, fay).await;
    let (status, error) = ada_mac
        .api(url, "DELETE", &format!("{base}/members/{ada}"), None)
        .await;
    assert_eq!(status, 200, "{error}");
    idp.groups("fay", &["users"]);
    read_again(state).await;
    assert_eq!(role(&server, family, fay).await.as_deref(), Some("owner"));
    let (_, members) = fay_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(member(&members, fay)["direct"], "owner");
    let (_, events) = fay_mac
        .api(url, "GET", &format!("{base}/membership-events"), None)
        .await;
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["change"] == "kept_last_owner"),
        "{events}"
    );

    // Taking a mapping off takes everyone it alone kept in out, and leaves the rest.
    person("hal", &["users", "family"]);
    let hal = sign_in(&server, &idp, "hal").await;
    let (status, _) = fay_mac
        .api(
            url,
            "DELETE",
            &format!("{base}/group-mappings/{family_mapping}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    assert_eq!(role(&server, family, hal).await, None);
    assert_eq!(
        role(&server, family, bob).await.as_deref(),
        Some("editor"),
        "kept"
    );
    assert_eq!(
        role(&server, family, gus).await.as_deref(),
        Some("viewer"),
        "other group"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_admins_open_groups_and_owners_map_only_what_is_opened() {
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "true"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let person = |sub: &str, groups: &[&str]| {
        idp.person(
            sub,
            json!({ "email": format!("{sub}@example.com"), "email_verified": true,
                    "name": sub, "groups": groups }),
        );
    };
    person("ada", &["admins", "finance"]);
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    person("hiro", &["side"]);
    let hiro = sign_in(&server, &idp, "hiro").await;
    let hiro_mac = Device::new(state, hiro).await;
    let mine = workspace(&server, &hiro_mac, "Hiro's").await;
    let base = format!("api/v1/workspaces/{mine}");

    // Hiro isn't an admin, and can't map a group nobody opened to him.
    let (_, me) = hiro_mac.api(url, "GET", "api/v1/admin", None).await;
    assert_eq!(me["admin"], false);
    assert_eq!(
        hiro_mac
            .api(url, "GET", "api/v1/admin/groups", None)
            .await
            .0,
        403
    );
    let (status, error) = hiro_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "finance", "role": "viewer" })),
        )
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (403, json!("group_not_opened"))
    );

    // Ada opens "side" to him: he sees it among the groups he may map, and maps it.
    let (status, _) = ada_mac
        .api(
            url,
            "POST",
            "api/v1/admin/groups/grants",
            Some(json!({ "provider": "idp", "group": "side", "email": "hiro@example.com" })),
        )
        .await;
    assert_eq!(status, 200);
    let (_, view) = hiro_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["groups"][0]["group"], "side", "{view}");
    let (status, _) = hiro_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "side", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;

    // The admins' page lists the group, whom it's opened to and where it's mapped.
    let (_, groups) = ada_mac
        .api(url, "GET", "api/v1/admin/groups?q=sid", None)
        .await;
    let side = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group"] == "side")
        .unwrap();
    assert_eq!(side["people"], 1);
    assert_eq!(side["openedTo"][0]["email"], "hiro@example.com");
    assert_eq!(side["mappedIn"][0]["name"], "Hiro's");
    assert_eq!(groups["providers"][0]["refreshes"], true);
    // Without a search it lists only groups in use (opened, mapped or named in the config):
    // "finance", which only someone has, is found by searching for it.
    let listed = |view: &Value| -> Vec<String> {
        let mut names: Vec<String> = view["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g["group"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    let (_, all) = ada_mac.api(url, "GET", "api/v1/admin/groups", None).await;
    assert_eq!(listed(&all), ["admins", "side"]);
    let (_, found) = ada_mac
        .api(url, "GET", "api/v1/admin/groups?q=fin", None)
        .await;
    assert_eq!(listed(&found), ["finance"]);
    // The same in a page's Share sheet: of Ada's own groups, only the one in use is offered.
    let hers = workspace(&server, &ada_mac, "Ada's").await;
    let (_, offered) = ada_mac
        .api(
            url,
            "GET",
            &format!("api/v1/workspaces/{hers}/share-groups"),
            None,
        )
        .await;
    let offered: Vec<&str> = offered
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|g| g["group"].as_str())
        .collect();
    assert_eq!(offered, ["admins"]);

    // In an encrypted workspace (DRU-15), a group adds nobody by itself: Kim, in "side", waits
    // outside it until its owner approves her; leaving the group takes her out again.
    sqlx::query("UPDATE workspaces SET encryption = 'encrypted' WHERE id = $1")
        .bind(mine.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    person("kim", &["side"]);
    let kim = sign_in(&server, &idp, "kim").await;
    assert_eq!(
        role(&server, mine, kim).await,
        None,
        "waiting, not a member"
    );
    let (_, view) = hiro_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["waiting"][0]["email"], "kim@example.com", "{view}");
    assert_eq!(view["waiting"][0]["groups"][0], "side");
    assert_eq!(view["mappings"][0]["waiting"], 1);
    // Only an owner approves.
    let kim_mac = Device::new(state, kim).await;
    let mapping = view["mappings"][0]["id"].as_str().unwrap().to_owned();
    let (status, _) = kim_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings/approve"),
            Some(json!({ "mapping": mapping })),
        )
        .await;
    assert_eq!(status, 404);
    let (status, approved) = hiro_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings/approve"),
            Some(json!({ "mapping": mapping })),
        )
        .await;
    assert_eq!((status, approved["approved"].clone()), (200, json!(1)));
    assert_eq!(role(&server, mine, kim).await.as_deref(), Some("editor"));
    let (_, events) = hiro_mac
        .api(url, "GET", &format!("{base}/membership-events"), None)
        .await;
    let changes: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["user"] == json!(kim.as_uuid()))
        .map(|e| e["change"].as_str().unwrap())
        .collect();
    assert_eq!(changes, ["approved", "waiting"], "{events}");
    // Applying her groups again changes nothing: she's a member through the group now.
    drusite_server::groups::apply_user(state, *kim.as_uuid())
        .await
        .unwrap();
    assert_eq!(role(&server, mine, kim).await.as_deref(), Some("editor"));
    // The group's role raised to owner: in an encrypted workspace that waits too (an owner may
    // let others in), and Kim stays an editor until it's approved.
    let (status, _) = hiro_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/group-mappings/{mapping}"),
            Some(json!({ "role": "owner" })),
        )
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    assert_eq!(role(&server, mine, kim).await.as_deref(), Some("editor"));
    let (_, view) = hiro_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["waiting"][0]["role"], "owner", "{view}");
    let (status, _) = hiro_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings/approve"),
            Some(json!({ "users": [kim] })),
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(role(&server, mine, kim).await.as_deref(), Some("owner"));
    // Out of the group: out of the workspace (and its key is due to be replaced).
    idp.groups("kim", &[]);
    read_again(state).await;
    assert_eq!(role(&server, mine, kim).await, None);
    // Someone waiting who leaves the group stops waiting.
    person("lee", &["side"]);
    let lee = sign_in(&server, &idp, "lee").await;
    let waiting = |user: UserId| {
        let pool = server.db.admin.pool().clone();
        async move {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM members_waiting WHERE user_id = $1")
                .bind(user.as_uuid())
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(waiting(lee).await, 1);
    idp.groups("lee", &[]);
    read_again(state).await;
    assert_eq!(waiting(lee).await, 0);
    sqlx::query("UPDATE workspaces SET encryption = 'standard' WHERE id = $1")
        .bind(mine.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();

    // Forgetting a group takes it out of every workspace and closes it.
    let (status, _) = ada_mac
        .api(url, "DELETE", "api/v1/admin/groups/idp/side", None)
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    let (_, view) = hiro_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["mappings"], json!([]));
    assert_eq!(view["groups"], json!([]));

    // Leaving the admin group ends being an admin, at the next read.
    idp.groups("ada", &["finance"]);
    read_again(state).await;
    let (_, me) = ada_mac.api(url, "GET", "api/v1/admin", None).await;
    assert_eq!(me["admin"], false);
}

/// A mapping reaches hundreds of people, applied by two server nodes at once: each person once,
/// no deadlock, every change logged, and taking it off again empties the workspace of them.
#[tokio::test(flavor = "multi_thread")]
async fn a_mapping_reaches_hundreds_from_two_nodes_at_once() {
    const PEOPLE: usize = 500;
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let settings = [
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", issuer.as_str()),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "true"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
    ];
    let Some(server) = common::serve(&settings).await else {
        return;
    };
    let (_, other) = server.second_node_with(&settings).await;
    let url = &server.url;
    let state = &server.state;
    idp.person(
        "ada",
        json!({ "email": "ada@example.com", "email_verified": true, "groups": ["admins"] }),
    );
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let ws = workspace(&server, &ada_mac, "Company").await;
    let base = format!("api/v1/workspaces/{ws}");

    // Everyone in "staff", as their sign-ins would have left them.
    sqlx::query(
        "WITH made AS (
             INSERT INTO users (id, email, email_verified)
             SELECT gen_random_uuid(), 'p' || n || '@example.com', true
             FROM generate_series(1, $1) AS n RETURNING id, email)
         INSERT INTO oidc_identities (provider, subject, user_id, email, groups, groups_read_at)
         SELECT 'idp', email, id, email, ARRAY['staff'], now() FROM made",
    )
    .bind(i32::try_from(PEOPLE).unwrap())
    .execute(server.db.admin.pool())
    .await
    .unwrap();

    let started = std::time::Instant::now();
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "staff", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200);
    let (a, b) = tokio::join!(
        drusite_server::groups::run_mappings(state),
        drusite_server::groups::run_mappings(&other),
    );
    a.unwrap();
    b.unwrap();
    apply_mappings(state).await;
    let elapsed = started.elapsed();
    let count = |sql: &'static str| {
        let pool = server.db.admin.pool().clone();
        let ws = *ws.as_uuid();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(ws)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    assert_eq!(
        count("SELECT count(*) FROM workspace_members WHERE workspace_id = $1 AND role = 'editor'")
            .await,
        i64::try_from(PEOPLE).unwrap()
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM member_sources WHERE workspace_id = $1 AND mapping_id IS NOT NULL"
        )
        .await,
        i64::try_from(PEOPLE).unwrap(),
        "one source each, though two nodes applied it"
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM membership_events WHERE workspace_id = $1 AND change = 'added'"
        )
        .await,
        i64::try_from(PEOPLE).unwrap()
    );
    eprintln!("{PEOPLE} people added through a mapping in {elapsed:?}");

    let id = made["id"].as_str().unwrap();
    ada_mac
        .api(url, "DELETE", &format!("{base}/group-mappings/{id}"), None)
        .await;
    let (a, b) = tokio::join!(
        drusite_server::groups::run_mappings(state),
        drusite_server::groups::run_mappings(&other),
    );
    a.unwrap();
    b.unwrap();
    apply_mappings(state).await;
    assert_eq!(
        count("SELECT count(*) FROM workspace_members WHERE workspace_id = $1").await,
        1,
        "only Ada, who made it"
    );
}

/// Sign-in reads groups from userinfo when the ID token has none, and a sign-in with no groups
/// claim at all keeps the last ones read. Removing a mapping waits while its workspace is being
/// deleted, and an owner can't change an admin's mapping of a group not opened to them.
#[tokio::test(flavor = "multi_thread")]
async fn sign_in_reads_userinfo_and_removals_never_skip_anyone() {
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "true"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let person = |sub: &str, groups: &[&str]| {
        idp.person(
            sub,
            json!({ "email": format!("{sub}@example.com"), "email_verified": true,
                    "name": sub, "groups": groups }),
        );
    };
    person("ada", &["admins"]);
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let team = workspace(&server, &ada_mac, "Team").await;
    let base = format!("api/v1/workspaces/{team}");
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "team", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    apply_mappings(state).await;

    // Groups only in userinfo are read at sign-in too.
    idp.switches.lock().unwrap().groups_in_userinfo_only = true;
    person("ivy", &["team"]);
    let ivy = sign_in(&server, &idp, "ivy").await;
    assert_eq!(role(&server, team, ivy).await.as_deref(), Some("editor"));
    idp.switches.lock().unwrap().groups_in_userinfo_only = false;

    // No groups claim anywhere at the next sign-in: her last groups are kept.
    idp.switches.lock().unwrap().no_groups = true;
    sign_in(&server, &idp, "ivy").await;
    assert_eq!(role(&server, team, ivy).await.as_deref(), Some("editor"));
    idp.switches.lock().unwrap().no_groups = false;

    // Jon, an owner too, didn't get "team" opened to him: Ada's mapping stays Ada's to change.
    person("jon", &[]);
    let jon = sign_in(&server, &idp, "jon").await;
    let jon_mac = Device::new(state, jon).await;
    for sql in [
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
        "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, 'owner')",
    ] {
        sqlx::query(sql)
            .bind(team.as_uuid())
            .bind(jon.as_uuid())
            .execute(server.db.admin.pool())
            .await
            .unwrap();
    }
    let mapping = made["id"].as_str().unwrap();
    let (status, error) = jon_mac
        .api(
            url,
            "PATCH",
            &format!("{base}/group-mappings/{mapping}"),
            Some(json!({ "role": "owner" })),
        )
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (403, json!("group_not_opened"))
    );

    // An owner changing Ivy's role while her groups are applied, over and over: the two lock
    // in the same order, so neither fails.
    let changes = (0..10).map(|n| {
        let ada_mac = &ada_mac;
        let path = format!("{base}/members/{ivy}");
        async move {
            let role = if n % 2 == 0 { "owner" } else { "editor" };
            ada_mac
                .api(url, "PATCH", &path, Some(json!({ "role": role })))
                .await
                .0
        }
    });
    let applies = (0..10).map(|_| drusite_server::groups::apply_user(state, *ivy.as_uuid()));
    let (statuses, applied) = tokio::join!(
        futures_util::future::join_all(changes),
        futures_util::future::join_all(applies)
    );
    assert!(statuses.iter().all(|s| *s == 200), "{statuses:?}");
    assert!(applied.iter().all(Result::is_ok));

    // The workspace is deleted, then the group forgotten: its removal waits, keeping Ivy's
    // source from the group, until the workspace is restored; then it goes (she stays, kept
    // directly by the role changes above).
    let (status, _) = ada_mac.api(url, "DELETE", &base, None).await;
    assert_eq!(status, 200);
    let (status, _) = ada_mac
        .api(url, "DELETE", "api/v1/admin/groups/idp/team", None)
        .await;
    assert_eq!(status, 200);
    drusite_server::groups::run_mappings(state).await.unwrap();
    let from_groups = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM member_sources
             WHERE workspace_id = $1 AND user_id = $2 AND mapping_id IS NOT NULL",
        )
        .bind(team.as_uuid())
        .bind(ivy.as_uuid())
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap()
    };
    assert_eq!(
        from_groups().await,
        1,
        "kept while the workspace is being deleted"
    );
    let (status, _) = ada_mac
        .api(url, "POST", &format!("{base}/restore"), None)
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    assert_eq!(from_groups().await, 0);
    assert!(role(&server, team, ivy).await.is_some(), "kept directly");
}

/// SCIM (DRU-14): a provider pushes accounts and groups; a mapping gives roles to people who
/// never signed in; a rename keeps the mapping; a full replace of a group's members keeps
/// memberships made in Drusite; removing someone from the group, or deactivating them, takes it
/// away at once; a back-channel logout signs them out everywhere. Hundreds in one push.
#[tokio::test(flavor = "multi_thread")]
async fn scim_pushes_accounts_and_groups_and_logouts_sign_out() {
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
        ("DRUSITE__AUTH__OIDC__IDP__SCIM", "true"),
        // Accounts come from SCIM: a sign-in makes none.
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "false"),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let http = reqwest::Client::new();

    // Ada, an admin, has signed in through the provider before.
    let ada_id = uuid::Uuid::now_v7();
    for sql in [
        "INSERT INTO users (id, email, email_verified, display_name)
         VALUES ($1, 'ada@example.com', true, 'Ada')",
        "INSERT INTO oidc_identities (provider, subject, user_id, email)
         VALUES ('idp', 'ada', $1, 'ada@example.com')",
    ] {
        sqlx::query(sql)
            .bind(ada_id)
            .execute(server.db.admin.pool())
            .await
            .unwrap();
    }
    idp.person(
        "ada",
        json!({ "email": "ada@example.com", "email_verified": true, "name": "Ada",
                "groups": ["admins"] }),
    );
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let team = workspace(&server, &ada_mac, "Team").await;
    let base = format!("api/v1/workspaces/{team}");

    // No token, or a wrong one: refused.
    let scim = url.join("scim/v2/idp/").unwrap();
    let r = http.get(scim.join("Users").unwrap()).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            "api/v1/admin/scim/idp/tokens",
            Some(json!({ "name": "Test IdP" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    let token = made["token"].as_str().unwrap().to_owned();
    assert!(token.starts_with("drsc_"));
    let call = |method: &str, path: &str, body: Option<Value>| {
        let mut r = http
            .request(method.parse().unwrap(), scim.join(path).unwrap())
            .bearer_auth(&token)
            .header("content-type", "application/scim+json");
        if let Some(b) = body {
            r = r.body(b.to_string());
        }
        async move {
            let r = r.send().await.unwrap();
            let status = r.status().as_u16();
            (status, r.json::<Value>().await.unwrap_or(Value::Null))
        }
    };
    let (status, config) = call("GET", "ServiceProviderConfig", None).await;
    assert_eq!(
        (status, config["patch"]["supported"].clone()),
        (200, json!(true))
    );

    // Bob and Carol, pushed before they ever sign in.
    let user = |name: &str| {
        json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                "userName": format!("{name}@example.com"), "displayName": name,
                "emails": [{ "value": format!("{name}@example.com"), "primary": true }],
                "active": true, "externalId": format!("ext-{name}") })
    };
    let (status, bob_scim) = call("POST", "Users", Some(user("bob"))).await;
    assert_eq!(status, 201, "{bob_scim}");
    let (_, carol_scim) = call("POST", "Users", Some(user("carol"))).await;
    let (status, _) = call("POST", "Users", Some(user("bob"))).await;
    assert_eq!(status, 409, "the same userName twice");
    let (_, found) = call(
        "GET",
        "Users?filter=userName%20eq%20%22bob%40example.com%22",
        None,
    )
    .await;
    assert_eq!(found["totalResults"], 1);
    assert_eq!(found["Resources"][0]["id"], bob_scim["id"]);
    let account = |email: &str| {
        let email = email.to_owned();
        let pool = server.db.admin.pool().clone();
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
    let bob = account("bob@example.com").await;
    let carol = account("carol@example.com").await;

    // An account whose email isn't verified is linked only if it already signs in through this
    // provider with that email (Dan: the provider vouches for it); otherwise it's refused (Eve).
    let dan_id = uuid::Uuid::now_v7();
    for sql in [
        "INSERT INTO users (id, email, email_verified) VALUES ($1, 'dan@example.com', false)",
        "INSERT INTO oidc_identities (provider, subject, user_id, email)
         VALUES ('idp', 'dan', $1, 'dan@example.com')",
        "INSERT INTO users (id, email, email_verified)
         VALUES (gen_random_uuid(), 'eve@example.com', false)",
    ] {
        sqlx::query(sql)
            .bind(dan_id)
            .execute(server.db.admin.pool())
            .await
            .unwrap();
    }
    let (status, _) = call("POST", "Users", Some(user("dan"))).await;
    assert_eq!(status, 201);
    assert_eq!(account("dan@example.com").await, UserId::from_uuid(dan_id));
    let (status, error) = call("POST", "Users", Some(user("eve"))).await;
    assert_eq!(
        (status, error["scimType"].clone()),
        (409, json!("uniqueness"))
    );
    // A verified account that doesn't sign in through the provider isn't linked either
    // (link_by_verified_email is off): someone who gives themselves that email there would get it.
    sqlx::query(
        "INSERT INTO users (id, email, email_verified)
         VALUES (gen_random_uuid(), 'frank@example.com', true)",
    )
    .execute(server.db.admin.pool())
    .await
    .unwrap();
    let (status, _) = call("POST", "Users", Some(user("frank"))).await;
    assert_eq!(status, 409, "not taken over");

    // A mapping made by name before SCIM pushed that group (from the groups claim) follows the
    // pushed group once it arrives.
    let legacy = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO group_mappings (id, workspace_id, provider, group_name, role)
         VALUES ($1, $2, 'idp', 'Legacy', 'viewer')",
    )
    .bind(legacy)
    .bind(team.as_uuid())
    .execute(server.db.admin.pool())
    .await
    .unwrap();
    let (status, pushed) = call(
        "POST",
        "Groups",
        Some(json!({ "displayName": "Legacy", "members": [{ "value": bob_scim["id"] }] })),
    )
    .await;
    assert_eq!(status, 201);
    let keyed: String = sqlx::query_scalar("SELECT group_name FROM group_mappings WHERE id = $1")
        .bind(legacy)
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(keyed, pushed["id"].as_str().unwrap());
    let (status, _) = call(
        "DELETE",
        &format!("Groups/{}", pushed["id"].as_str().unwrap()),
        None,
    )
    .await;
    assert_eq!(status, 204);
    apply_mappings(state).await;

    // A group, mapped by its name; Bob and Carol are editors without signing in.
    let (status, eng) = call(
        "POST",
        "Groups",
        Some(
            json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
                     "displayName": "Engineering",
                     "members": [{ "value": bob_scim["id"] }, { "value": carol_scim["id"] }] }),
        ),
    )
    .await;
    assert_eq!(status, 201, "{eng}");
    let eng_id = eng["id"].as_str().unwrap().to_owned();
    let (status, error) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "Nobody", "role": "editor" })),
        )
        .await;
    assert_eq!(
        (status, error["error"].clone()),
        (400, json!("no_such_group"))
    );
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "Engineering", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    apply_mappings(state).await;
    assert_eq!(role(&server, team, bob).await.as_deref(), Some("editor"));
    assert_eq!(role(&server, team, carol).await.as_deref(), Some("editor"));

    // Renamed at the provider: same ID, same mapping, the new name shown.
    let patch = |ops: Value| json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": ops });
    let (status, _) = call(
        "PATCH",
        &format!("Groups/{eng_id}"),
        Some(patch(
            json!([{ "op": "replace", "path": "displayName", "value": "Eng" }]),
        )),
    )
    .await;
    assert_eq!(status, 200);
    let (_, view) = ada_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["mappings"][0]["label"], "Eng", "{view}");
    assert_eq!(view["mappings"][0]["group"], json!(eng_id));
    let (_, members) = ada_mac
        .api(url, "GET", &format!("{base}/members"), None)
        .await;
    assert_eq!(member(&members, bob)["groups"][0]["group"], "Eng");

    // Bob signs in for the first time: the account SCIM made is his (auto_create is off).
    idp.person(
        "bob",
        json!({ "email": "bob@example.com", "email_verified": true, "name": "Bob",
                "groups": [] }),
    );
    assert_eq!(sign_in(&server, &idp, "bob").await, bob);

    // Carol is also a member directly. A full replace of the group without her keeps her (the
    // membership made in Drusite); Bob, whom it still lists, stays through the group.
    sqlx::query(
        "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, 'viewer')",
    )
    .bind(team.as_uuid())
    .bind(carol.as_uuid())
    .execute(server.db.admin.pool())
    .await
    .unwrap();
    let (status, _) = call(
        "PUT",
        &format!("Groups/{eng_id}"),
        Some(
            json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
                     "displayName": "Eng", "members": [{ "value": bob_scim["id"] }] }),
        ),
    )
    .await;
    assert_eq!(status, 200);
    drusite_server::groups::run_pending(state).await.unwrap();
    assert_eq!(
        role(&server, team, carol).await.as_deref(),
        Some("viewer"),
        "kept, directly"
    );
    assert_eq!(role(&server, team, bob).await.as_deref(), Some("editor"));

    // Taken out of the group at the provider: out of the workspace, within the push.
    let (status, _) = call(
        "PATCH",
        &format!("Groups/{eng_id}"),
        Some(patch(json!([{ "op": "remove",
                             "path": format!("members[value eq \"{}\"]", bob_scim["id"].as_str().unwrap()) }]))),
    )
    .await;
    assert_eq!(status, 200);
    for _ in 0..100 {
        if role(&server, team, bob).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        role(&server, team, bob).await,
        None,
        "applied without waiting for the worker"
    );

    // Deactivated at the provider: signed out everywhere, and can't sign in through it.
    let carol_phone = Device::new(state, carol).await;
    assert_eq!(carol_phone.api(url, "GET", "api/v1/me", None).await.0, 200);
    let (status, _) = call(
        "PATCH",
        &format!("Users/{}", carol_scim["id"].as_str().unwrap()),
        Some(patch(
            json!([{ "op": "Replace", "path": "active", "value": "False" }]),
        )),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(carol_phone.api(url, "GET", "api/v1/me", None).await.0, 401);
    idp.person(
        "carol",
        json!({ "email": "carol@example.com", "email_verified": true, "name": "Carol",
                "groups": [] }),
    );
    let mut browser = Browser::new(&server.url);
    let response = browser
        .get(&browser.url("/api/v1/auth/oidc/idp/start"))
        .await;
    let at_provider = location(&response, &browser.base);
    let response = browser.get(&at_provider).await;
    let callback = location(&response, &browser.base);
    let response = browser.get(&callback).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(response.text().await.unwrap().contains("deactivated"));

    // Deleted at the provider, then sent again: the same account comes back.
    let (status, dan_scim) = call(
        "GET",
        "Users?filter=userName%20eq%20%22dan%40example.com%22",
        None,
    )
    .await;
    assert_eq!(status, 200);
    let dan_scim_id = dan_scim["Resources"][0]["id"].as_str().unwrap().to_owned();
    let (status, _) = call("DELETE", &format!("Users/{dan_scim_id}"), None).await;
    assert_eq!(status, 204);
    assert_eq!(
        call("GET", &format!("Users/{dan_scim_id}"), None).await.0,
        404
    );
    let (status, again) = call("POST", "Users", Some(user("dan"))).await;
    assert_eq!(status, 201, "{again}");
    assert_eq!(again["id"].as_str().unwrap(), dan_scim_id);
    assert_eq!(account("dan@example.com").await, UserId::from_uuid(dan_id));

    // Back-channel logout: Bob's devices are signed out; the same token can't be used twice,
    // and one for another client, or unsigned, does nothing.
    let bob_mac = Device::new(state, bob).await;
    let logout = |claims: Value| {
        let form = [("logout_token", idp.sign(&claims))];
        let r = http
            .post(url.join("api/v1/auth/oidc/idp/backchannel-logout").unwrap())
            .form(&form);
        async move { r.send().await.unwrap().status().as_u16() }
    };
    let claims = |aud: &str, jti: &str| {
        json!({ "iss": issuer, "aud": aud, "iat": now(), "jti": jti, "sub": "bob",
                "events": { "http://schemas.openid.net/event/backchannel-logout": {} } })
    };
    assert_eq!(logout(claims("someone-else", "j0")).await, 400);
    assert_eq!(bob_mac.api(url, "GET", "api/v1/me", None).await.0, 200);
    let forged = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({ "alg": "none" }).to_string()),
        URL_SAFE_NO_PAD.encode(claims("drusite", "j1").to_string())
    );
    let r = http
        .post(url.join("api/v1/auth/oidc/idp/backchannel-logout").unwrap())
        .form(&[("logout_token", forged)])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert_eq!(logout(claims("drusite", "j2")).await, 200);
    assert_eq!(bob_mac.api(url, "GET", "api/v1/me", None).await.0, 401);
    assert_eq!(logout(claims("drusite", "j2")).await, 400, "replayed");

    // Deleting the group at the provider takes its mapping off.
    let (status, _) = call("DELETE", &format!("Groups/{eng_id}"), None).await;
    assert_eq!(status, 204);
    apply_mappings(state).await;
    let (_, view) = ada_mac
        .api(url, "GET", &format!("{base}/group-mappings"), None)
        .await;
    assert_eq!(view["mappings"], json!([]));

    // Hundreds pushed, then one group of all of them: everyone in, quickly.
    let mut ids = Vec::new();
    for n in 0..300 {
        let (status, made) = call("POST", "Users", Some(user(&format!("p{n}")))).await;
        assert_eq!(status, 201, "{made}");
        ids.push(json!({ "value": made["id"] }));
    }
    let (status, big) = call(
        "POST",
        "Groups",
        Some(json!({ "displayName": "Everyone", "members": ids })),
    )
    .await;
    assert_eq!(status, 201);
    let started = std::time::Instant::now();
    let (status, _) = ada_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": big["id"], "role": "viewer" })),
        )
        .await;
    assert_eq!(status, 200);
    apply_mappings(state).await;
    let viewers: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members WHERE workspace_id = $1 AND role = 'viewer'",
    )
    .bind(team.as_uuid())
    .fetch_one(server.db.admin.pool())
    .await
    .unwrap();
    assert!(viewers >= 300, "{viewers}");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );

    // A revoked token stops working at once.
    let (_, tokens) = ada_mac
        .api(url, "GET", "api/v1/admin/scim/idp/tokens", None)
        .await;
    assert_eq!(
        tokens["users"], 302,
        "active ones (Bob, Dan and 300; Carol was deactivated): {tokens}"
    );
    let id = tokens["tokens"][0]["id"].as_str().unwrap();
    let (status, _) = ada_mac
        .api(
            url,
            "DELETE",
            &format!("api/v1/admin/scim/idp/tokens/{id}"),
            None,
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(call("GET", "Users", None).await.0, 401);
}

/// Okta's and Entra ID's provisioning, as their documentation shows the requests: what each
/// sends to look up, make, change, deactivate and remove accounts and groups.
#[tokio::test(flavor = "multi_thread")]
async fn okta_and_entra_provisioning_requests_are_understood() {
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Test IdP"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS", r#"["admins"]"#),
        ("DRUSITE__AUTH__OIDC__IDP__GROUPS_CLAIM", "groups"),
        ("DRUSITE__AUTH__OIDC__OKTA__DISPLAY_NAME", "Okta"),
        (
            "DRUSITE__AUTH__OIDC__OKTA__ISSUER",
            "https://example.okta.com",
        ),
        ("DRUSITE__AUTH__OIDC__OKTA__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__OKTA__SCIM", "true"),
        ("DRUSITE__AUTH__OIDC__ENTRA__DISPLAY_NAME", "Entra ID"),
        (
            "DRUSITE__AUTH__OIDC__ENTRA__ISSUER",
            "https://login.microsoftonline.com/00000000-0000-0000-0000-000000000000/v2.0",
        ),
        ("DRUSITE__AUTH__OIDC__ENTRA__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__ENTRA__SCIM", "true"),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let pool = server.db.admin.pool().clone();
    let http = reqwest::Client::new();
    let ada_id = uuid::Uuid::now_v7();
    for sql in [
        "INSERT INTO users (id, email, email_verified, display_name)
         VALUES ($1, 'ada@example.com', true, 'Ada')",
        "INSERT INTO oidc_identities (provider, subject, user_id, email)
         VALUES ('idp', 'ada', $1, 'ada@example.com')",
    ] {
        sqlx::query(sql).bind(ada_id).execute(&pool).await.unwrap();
    }
    idp.person(
        "ada",
        json!({ "email": "ada@example.com", "email_verified": true, "name": "Ada",
                "groups": ["admins"] }),
    );
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let team = workspace(&server, &ada_mac, "Team").await;
    let base = format!("api/v1/workspaces/{team}");
    let patch = |ops: Value| json!({ "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": ops });
    let account = |email: &str| {
        let email = email.to_owned();
        let pool = pool.clone();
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
    let active = |provider: &'static str, id: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT active FROM scim_users WHERE provider = $1 AND id = $2::uuid",
            )
            .bind(provider)
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let settle = || async {
        drusite_server::groups::run_pending(state).await.unwrap();
    };

    for provider in ["okta", "entra"] {
        let (status, made) = ada_mac
            .api(
                url,
                "POST",
                &format!("api/v1/admin/scim/{provider}/tokens"),
                Some(json!({ "name": provider })),
            )
            .await;
        assert_eq!(status, 200, "{made}");
        let token = made["token"].as_str().unwrap().to_owned();
        let scim = url.join(&format!("scim/v2/{provider}/")).unwrap();
        let call = |method: &str, path: &str, body: Option<Value>| {
            let mut r = http
                .request(method.parse().unwrap(), scim.join(path).unwrap())
                .bearer_auth(&token)
                .header("content-type", "application/scim+json; charset=utf-8");
            if let Some(b) = body {
                r = r.body(b.to_string());
            }
            async move {
                let r = r.send().await.unwrap();
                let status = r.status().as_u16();
                (status, r.json::<Value>().await.unwrap_or(Value::Null))
            }
        };

        if provider == "okta" {
            // Okta looks the person up first, pages from 1, then makes them.
            let (status, none) = call(
                "GET",
                "Users?filter=userName%20eq%20%22bea%40example.com%22&startIndex=1&count=100",
                None,
            )
            .await;
            assert_eq!((status, none["totalResults"].clone()), (200, json!(0)));
            let (status, bea) = call(
                "POST",
                "Users",
                Some(json!({
                    "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                    "userName": "bea@example.com",
                    "name": { "givenName": "Bea", "familyName": "Lee" },
                    "emails": [{ "primary": true, "value": "bea@example.com", "type": "work" }],
                    "displayName": "Bea Lee", "locale": "en-US", "externalId": "00u1abcd",
                    "groups": [], "password": { "value": "ignored" }, "active": true
                })),
            )
            .await;
            assert_eq!(status, 201, "{bea}");
            let id = bea["id"].as_str().unwrap().to_owned();
            let (status, got) = call("GET", &format!("Users/{id}"), None).await;
            assert_eq!(
                (status, got["userName"].clone()),
                (200, json!("bea@example.com"))
            );
            // A profile change: Okta replaces the whole account.
            let (status, put) = call(
                "PUT",
                &format!("Users/{id}"),
                Some(json!({
                    "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"], "id": id,
                    "userName": "bea@example.com",
                    "name": { "givenName": "Bea", "familyName": "Lim" },
                    "emails": [{ "primary": true, "value": "bea@example.com", "type": "work" }],
                    "displayName": "Bea Lim", "active": true
                })),
            )
            .await;
            assert_eq!(
                (status, put["displayName"].clone()),
                (200, json!("Bea Lim"))
            );
            // Deactivated and back: a PATCH with no path.
            let (status, _) = call(
                "PATCH",
                &format!("Users/{id}"),
                Some(patch(
                    json!([{ "op": "replace", "value": { "active": false } }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            assert!(!active("okta", id.clone()).await);
            let (status, _) = call(
                "PATCH",
                &format!("Users/{id}"),
                Some(patch(
                    json!([{ "op": "replace", "value": { "active": true } }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            assert!(active("okta", id.clone()).await);

            // Group push: made empty, then members added; looked up by name.
            let (status, group) = call(
                "POST",
                "Groups",
                Some(
                    json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
                             "displayName": "design", "members": [] }),
                ),
            )
            .await;
            assert_eq!(status, 201, "{group}");
            let gid = group["id"].as_str().unwrap().to_owned();
            let (status, made) = ada_mac
                .api(
                    url,
                    "POST",
                    &format!("{base}/group-mappings"),
                    Some(json!({ "provider": "okta", "group": gid, "role": "editor" })),
                )
                .await;
            assert_eq!(status, 200, "{made}");
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(json!([{ "op": "add", "path": "members",
                                    "value": [{ "value": id, "display": "bea@example.com" }] }]))),
            )
            .await;
            assert!(status == 200 || status == 204, "{status}");
            settle().await;
            let bea_account = account("bea@example.com").await;
            assert_eq!(
                role(&server, team, bea_account).await.as_deref(),
                Some("editor")
            );
            let (status, found) = call(
                "GET",
                "Groups?filter=displayName%20eq%20%22design%22&startIndex=1&count=100",
                None,
            )
            .await;
            assert_eq!((status, found["totalResults"].clone()), (200, json!(1)));
            // Renamed: a PATCH with no path, the whole group's attributes.
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(json!([{ "op": "replace",
                                    "value": { "id": gid, "displayName": "designers" } }]))),
            )
            .await;
            assert_eq!(status, 200);
            let (_, got) = call("GET", &format!("Groups/{gid}"), None).await;
            assert_eq!(got["displayName"], "designers");
            // Taken out of the group, then the group's push unlinked: the role goes.
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(json!([{ "op": "remove",
                                    "path": format!("members[value eq \"{id}\"]") }]))),
            )
            .await;
            assert_eq!(status, 200);
            settle().await;
            assert_eq!(role(&server, team, bea_account).await, None);
            let (status, _) = call("DELETE", &format!("Groups/{gid}"), None).await;
            assert_eq!(status, 204);
        } else {
            // Entra's checks: lookups that find nobody, and IDs that aren't one of ours.
            let (status, none) = call(
                "GET",
                "Users?filter=userName+eq+%22non-existent-user%40contoso.com%22",
                None,
            )
            .await;
            assert_eq!((status, none["totalResults"].clone()), (200, json!(0)));
            let (status, _) = call("GET", "Users/not-a-real-id", None).await;
            assert_eq!(status, 404);
            let (status, _) = call(
                "GET",
                "Groups?excludedAttributes=members&filter=displayName+eq+%22Group1%22",
                None,
            )
            .await;
            assert_eq!(status, 200);

            let (status, cy) = call(
                "POST",
                "Users",
                Some(json!({
                    "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User",
                                "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User"],
                    "externalId": "0a21f0f2-8d2a-4f8e-bf98-7363c4aed4ef",
                    "userName": "cy@contoso.com", "active": true,
                    "emails": [{ "primary": true, "type": "work", "value": "cy@contoso.com" }],
                    "meta": { "resourceType": "User" },
                    "name": { "formatted": "Cy Ng", "familyName": "Ng", "givenName": "Cy" },
                    "roles": [],
                    "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User":
                        { "department": "Design" }
                })),
            )
            .await;
            assert_eq!(status, 201, "{cy}");
            let id = cy["id"].as_str().unwrap().to_owned();
            assert_eq!(cy["displayName"], "Cy Ng");
            let (status, again) = call(
                "POST",
                "Users",
                Some(
                    json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                             "userName": "cy@contoso.com", "active": true }),
                ),
            )
            .await;
            assert_eq!(
                (status, again["scimType"].clone()),
                (409, json!("uniqueness"))
            );
            let (_, by_external) = call(
                "GET",
                "Users?filter=externalId+eq+%220a21f0f2-8d2a-4f8e-bf98-7363c4aed4ef%22",
                None,
            )
            .await;
            assert_eq!(by_external["Resources"][0]["id"], json!(id));
            // Entra's PATCH: capitalised ops, a filtered email path, and active as text.
            let (status, changed) = call(
                "PATCH",
                &format!("Users/{id}"),
                Some(patch(json!([
                    { "op": "Replace", "path": "emails[type eq \"work\"].value",
                      "value": "cy.ng@contoso.com" },
                    { "op": "Replace", "path": "name.familyName", "value": "Ng" },
                    { "op": "Add", "path": "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:department",
                      "value": "Research" },
                    { "op": "Replace", "path": "displayName", "value": "Cy Ng (Research)" }
                ]))),
            )
            .await;
            assert_eq!(status, 200, "{changed}");
            assert_eq!(changed["emails"][0]["value"], "cy.ng@contoso.com");
            assert_eq!(changed["displayName"], "Cy Ng (Research)");
            let (status, _) = call(
                "PATCH",
                &format!("Users/{id}"),
                Some(patch(
                    json!([{ "op": "Replace", "path": "active", "value": "False" }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            assert!(!active("entra", id.clone()).await);
            let (status, _) = call(
                "PATCH",
                &format!("Users/{id}"),
                Some(patch(
                    json!([{ "op": "Replace", "path": "active", "value": "True" }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            assert!(active("entra", id.clone()).await);

            // A group: made without members, mapped, then members added and removed as lists.
            let (status, group) = call(
                "POST",
                "Groups",
                Some(
                    json!({ "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
                             "externalId": "8aa1a0c0-c4c3-4bc0-b4a5-2ef676900159",
                             "displayName": "Group1", "meta": { "resourceType": "Group" } }),
                ),
            )
            .await;
            assert_eq!(status, 201, "{group}");
            let gid = group["id"].as_str().unwrap().to_owned();
            let (status, made) = ada_mac
                .api(
                    url,
                    "POST",
                    &format!("{base}/group-mappings"),
                    Some(json!({ "provider": "entra", "group": gid, "role": "viewer" })),
                )
                .await;
            assert_eq!(status, 200, "{made}");
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(
                    json!([{ "op": "Add", "path": "members", "value": [{ "value": id }] }]),
                )),
            )
            .await;
            assert!(status == 200 || status == 204, "{status}");
            settle().await;
            // The Drusite account keeps the email it was made with (sign-in doesn't change it
            // either); the provider's record has the new one.
            let cy_account = account("cy@contoso.com").await;
            assert_eq!(
                role(&server, team, cy_account).await.as_deref(),
                Some("viewer")
            );
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(
                    json!([{ "op": "Replace", "path": "displayName", "value": "Group1 renamed" }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            let (status, _) = call(
                "PATCH",
                &format!("Groups/{gid}"),
                Some(patch(
                    json!([{ "op": "Remove", "path": "members", "value": [{ "value": id }] }]),
                )),
            )
            .await;
            assert_eq!(status, 200);
            settle().await;
            assert_eq!(role(&server, team, cy_account).await, None);
            // Deleted at Entra: gone from the provider's list, the account kept.
            let (status, _) = call("DELETE", &format!("Users/{id}"), None).await;
            assert_eq!(status, 204);
            let (status, _) = call("GET", &format!("Users/{id}"), None).await;
            assert_eq!(status, 404);
            let (status, _) = call("DELETE", &format!("Groups/{gid}"), None).await;
            assert_eq!(status, 204);
        }
    }
}

/// Entra ID's overage: someone in more groups than fit in a token gets `_claim_names` instead
/// of the groups claim, and their groups are read from Microsoft Graph with their access token.
#[tokio::test(flavor = "multi_thread")]
async fn too_many_groups_for_the_token_are_read_from_graph() {
    use axum::response::IntoResponse as _;
    use axum::routing::post;
    let idp = provider::start().await;
    let issuer = idp.issuer.clone();
    // A Graph that answers getMemberObjects for each access token, as object IDs.
    let asked: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let graph = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::clone(&asked);
        let app = axum::Router::new().route(
            "/v1.0/me/getMemberObjects",
            post(
                move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                    let asked = Arc::clone(&asked);
                    async move {
                        let token = headers["authorization"]
                            .to_str()
                            .unwrap()
                            .trim_start_matches("Bearer ")
                            .to_owned();
                        asked.lock().unwrap().push((token.clone(), body));
                        let groups = match token.as_str() {
                            "at-ada" => json!(["0b1c-admins", "7e2f-eng"]),
                            "at-bob" => json!(["7e2f-eng"]),
                            _ => return axum::http::StatusCode::FORBIDDEN.into_response(),
                        };
                        axum::Json(json!({ "value": groups })).into_response()
                    }
                },
            ),
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        at
    };
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__OIDC__IDP__DISPLAY_NAME", "Entra ID"),
        ("DRUSITE__AUTH__OIDC__IDP__ISSUER", &issuer),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_ID", "drusite"),
        ("DRUSITE__AUTH__OIDC__IDP__CLIENT_SECRET", "s3cret"),
        ("DRUSITE__AUTH__OIDC__IDP__AUTO_CREATE", "true"),
        (
            "DRUSITE__AUTH__OIDC__IDP__SCOPES",
            r#"["openid", "email", "profile", "offline_access"]"#,
        ),
        (
            "DRUSITE__AUTH__OIDC__IDP__ADMIN_GROUPS",
            r#"["0b1c-admins"]"#,
        ),
        ("DRUSITE__AUTH__OIDC__IDP__GRAPH_API", &graph),
    ])
    .await
    else {
        return;
    };
    let url = &server.url;
    let state = &server.state;
    let overage = |sub: &str| {
        idp.person(
            sub,
            json!({ "email": format!("{sub}@example.com"), "email_verified": true, "name": sub,
                    "_claim_names": { "groups": "src1" },
                    "_claim_sources": { "src1": { "endpoint":
                        "https://graph.windows.net/tenant/users/x/getMemberObjects" } } }),
        );
    };

    // Ada's admin group comes from Graph, with her access token.
    overage("ada");
    let ada = sign_in(&server, &idp, "ada").await;
    let ada_mac = Device::new(state, ada).await;
    let (_, me) = ada_mac.api(url, "GET", "api/v1/admin", None).await;
    assert_eq!(me["admin"], true, "an admin through a group Graph lists");
    {
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].0, "at-ada");
        assert_eq!(asked[0].1, json!({ "securityEnabledOnly": false }));
    }

    // A group Graph lists gives a role.
    let team = workspace(&server, &ada_mac, "Team").await;
    let (status, made) = ada_mac
        .api(
            url,
            "POST",
            &format!("api/v1/workspaces/{team}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "7e2f-eng", "role": "editor" })),
        )
        .await;
    assert_eq!(status, 200, "{made}");
    overage("bob");
    let bob = sign_in(&server, &idp, "bob").await;
    apply_mappings(state).await;
    assert_eq!(role(&server, team, bob).await.as_deref(), Some("editor"));

    // Graph refusing (the app lacks the permission) signs Carol in with no groups, and says why.
    overage("carol");
    let carol = sign_in(&server, &idp, "carol").await;
    apply_mappings(state).await;
    assert_eq!(role(&server, team, carol).await, None);
}
