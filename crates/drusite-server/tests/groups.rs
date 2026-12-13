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

    // An encrypted workspace takes no mappings, and one with mappings doesn't become encrypted.
    sqlx::query("UPDATE workspaces SET encryption = 'encrypted' WHERE id = $1")
        .bind(mine.as_uuid())
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    let (status, error) = hiro_mac
        .api(
            url,
            "POST",
            &format!("{base}/group-mappings"),
            Some(json!({ "provider": "idp", "group": "side", "role": "viewer" })),
        )
        .await;
    assert_eq!((status, error["error"].clone()), (403, json!("encrypted")));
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
