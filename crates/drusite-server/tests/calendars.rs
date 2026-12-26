// SPDX-License-Identifier: AGPL-3.0-or-later

//! Connected calendars against a real server and fake calendar services: CalDAV with a
//! password, a Nextcloud through its login flow, a calendar feed, and Google through OAuth. Their
//! events come back merged and sorted; what signs in is sealed in the database, and no event is
//! stored there.

#![allow(clippy::unwrap_used, clippy::too_many_lines)]

mod common;

use std::sync::{Arc, Mutex};

use common::browser::{Browser, location};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method as HttpMethod, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use axum::{Json, Router};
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

/// A signed-in app.
struct App {
    key: SoftwareKey,
    access: String,
    server: Url,
}

impl App {
    async fn new(server: &common::Server, user: UserId) -> Self {
        let key = SoftwareKey::generate().unwrap();
        let mut tx = server.state.db().pool().begin().await.unwrap();
        let (_, tokens) = tokens::create_grant(
            &server.state,
            &mut tx,
            &NewGrant {
                user,
                client_id: "drusite-app",
                scope: "read write".to_owned(),
                dpop_jkt: Some(&key.jwk().thumbprint()),
                method: Method::Password,
                device_name: "Mac",
                resource: None,
                access: None,
                client_name: "",
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        Self {
            key,
            access: tokens.access_token,
            server: server.url.clone(),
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

    async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, v) = self.api(method, path, body).await;
        assert!(
            (200..300).contains(&status),
            "{method} {path}: {status} {v}"
        );
        v
    }
}

/// A browser signed in to `user`'s account.
async fn signed_in(server: &common::Server, user: UserId) -> Browser {
    let mut browser = Browser::new(&server.url);
    let cookie = drusite_server::auth::session::start(&server.state, user, 0, Method::Password)
        .await
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(reqwest::header::SET_COOKIE, cookie);
    browser.absorb(&headers);
    browser
}

/// What the fake services saw.
#[derive(Clone, Default)]
struct Fake {
    base: Arc<Mutex<String>>,
    polls: Arc<Mutex<u32>>,
    token_forms: Arc<Mutex<Vec<String>>>,
}

const WORK: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:review\r\n\
SUMMARY:Design review\r\nDTSTART:20261202T150000Z\r\nDTEND:20261202T160000Z\r\n\
LOCATION:https://meet.google.com/abc-defg-hij\r\n\
ATTENDEE;CN=Grace Hopper:mailto:grace@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:School\r\nBEGIN:VEVENT\r\n\
UID:term\r\nSUMMARY:Term starts\r\nDTSTART;VALUE=DATE:20261203\r\nDTEND;VALUE=DATE:20261204\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

fn multistatus(responses: &str) -> axum::response::Response {
    (
        StatusCode::MULTI_STATUS,
        [("content-type", "application/xml; charset=utf-8")],
        format!(r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/">{responses}</d:multistatus>"#),
    )
        .into_response()
}

/// A CalDAV server under `/dav/` and a Nextcloud's under `/nc/remote.php/dav/`, for `ada` with
/// the password `app-pass`.
async fn dav(
    headers: HeaderMap,
    method: HttpMethod,
    uri: Uri,
    body: Bytes,
) -> axum::response::Response {
    use base64::Engine as _;
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("ada:app-pass")
    );
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(&expected) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let path = uri.path().to_owned();
    let root = if path.starts_with("/nc/") {
        "/nc/remote.php/dav/"
    } else {
        "/dav/"
    };
    let rest = path.strip_prefix(root).unwrap_or("");
    let body = String::from_utf8_lossy(&body);
    match (method.as_str(), rest) {
        ("PROPFIND", "") => multistatus(&format!(
            "<d:response><d:href>{root}</d:href><d:propstat><d:prop><d:current-user-principal><d:href>{root}principals/ada/</d:href></d:current-user-principal></d:prop></d:propstat></d:response>"
        )),
        ("PROPFIND", "principals/ada/") => multistatus(&format!(
            "<d:response><d:href>{root}principals/ada/</d:href><d:propstat><d:prop><c:calendar-home-set><d:href>{root}calendars/ada/</d:href></c:calendar-home-set></d:prop></d:propstat></d:response>"
        )),
        ("PROPFIND", "calendars/ada/") => multistatus(&format!(
            "<d:response><d:href>{root}calendars/ada/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>\
             <d:response><d:href>{root}calendars/ada/work/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Work</d:displayname><a:calendar-color>#FF0000FF</a:calendar-color><c:supported-calendar-component-set><c:comp name=\"VEVENT\"/></c:supported-calendar-component-set></d:prop></d:propstat></d:response>\
             <d:response><d:href>{root}calendars/ada/tasks/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Tasks</d:displayname><c:supported-calendar-component-set><c:comp name=\"VTODO\"/></c:supported-calendar-component-set></d:prop></d:propstat></d:response>"
        )),
        ("REPORT", "calendars/ada/work/") => {
            assert!(body.contains("time-range"), "{body}");
            let escaped = WORK.replace('&', "&amp;").replace('<', "&lt;");
            multistatus(&format!(
                "<d:response><d:href>{root}calendars/ada/work/review.ics</d:href><d:propstat><d:prop><c:calendar-data>{escaped}</c:calendar-data></d:prop></d:propstat></d:response>"
            ))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn nc_start(State(f): State<Fake>) -> Json<Value> {
    let base = f.base.lock().unwrap().clone();
    Json(
        json!({ "poll": { "token": "poll-secret", "endpoint": format!("{base}nc/poll") }, "login": format!("{base}nc/login") }),
    )
}

async fn nc_poll(State(f): State<Fake>, body: String) -> axum::response::Response {
    assert_eq!(body, "token=poll-secret");
    let mut polls = f.polls.lock().unwrap();
    *polls += 1;
    if *polls == 1 {
        return StatusCode::NOT_FOUND.into_response();
    }
    let base = f.base.lock().unwrap().clone();
    Json(json!({ "server": format!("{base}nc"), "loginName": "ada", "appPassword": "app-pass" }))
        .into_response()
}

async fn google_token(State(f): State<Fake>, body: String) -> Json<Value> {
    f.token_forms.lock().unwrap().push(body);
    Json(
        json!({ "access_token": "google-access", "refresh_token": "google-refresh", "expires_in": 3600 }),
    )
}

async fn google_list(headers: HeaderMap) -> axum::response::Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer google-access") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(json!({ "items": [{ "id": "ada@example.com", "summary": "Ada", "primary": true, "backgroundColor": "#9fe1e7" }] })).into_response()
}

async fn google_events(Query(q): Query<Vec<(String, String)>>) -> Json<Value> {
    assert!(
        q.iter().any(|(k, v)| k == "singleEvents" && v == "true"),
        "{q:?}"
    );
    Json(json!({ "items": [
        { "id": "g1", "status": "confirmed", "summary": "Roadmap review", "htmlLink": "https://calendar.google.com/x",
          "start": { "dateTime": "2026-12-02T18:00:00-06:00" }, "end": { "dateTime": "2026-12-02T19:00:00-06:00" },
          "attendees": [{ "email": "ada@example.com", "self": true }, { "email": "room@resource.calendar.google.com", "resource": true }],
          "conferenceData": { "entryPoints": [{ "entryPointType": "video", "uri": "https://meet.google.com/xyz" }] } },
        { "id": "g2", "status": "cancelled", "summary": "Gone", "start": { "date": "2026-12-03" }, "end": { "date": "2026-12-04" } }
    ] }))
}

async fn fake_services() -> (Url, Fake) {
    let fake = Fake::default();
    let app = Router::new()
        .route("/dav/{*rest}", any(dav))
        .route("/dav/", any(dav))
        .route("/nc/remote.php/dav/{*rest}", any(dav))
        .route("/nc/remote.php/dav/", any(dav))
        .route("/nc/index.php/login/v2", post(nc_start))
        .route("/nc/poll", post(nc_poll))
        .route(
            "/feed.ics",
            get(|| async { ([("content-type", "text/calendar")], FEED) }),
        )
        .route("/not-a-calendar", get(|| async { "<html>hello</html>" }))
        .route("/google/token", post(google_token))
        .route(
            "/google/api/calendar/v3/users/me/calendarList",
            get(google_list),
        )
        .route(
            "/google/api/calendar/v3/calendars/{id}/events",
            get(google_events),
        )
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    *fake.base.lock().unwrap() = url.to_string();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, fake)
}

#[tokio::test(flavor = "multi_thread")]
async fn calendars_connect_and_their_events_come_back_merged() {
    let (fakes, fake) = fake_services().await;
    let token = format!("{fakes}google/token");
    let api = format!("{fakes}google/api");
    let authorize = format!("{fakes}google/authorize");
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__CALENDARS__REACH", "any"),
        ("DRUSITE__CALENDARS__GOOGLE__CLIENT_ID", "drusite-test"),
        (
            "DRUSITE__CALENDARS__GOOGLE__CLIENT_SECRET",
            "google-client-secret",
        ),
        (
            "DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__AUTHORIZE",
            &authorize,
        ),
        ("DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__TOKEN", &token),
        ("DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__API", &api),
    ])
    .await
    else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let app = App::new(&server, ada).await;

    // Google is set up here; Microsoft isn't.
    let overview = app.ok("GET", "api/v1/calendars", None).await;
    assert_eq!(
        (overview["google"].clone(), overview["microsoft"].clone()),
        (json!(true), json!(false))
    );
    let (status, v) = app
        .api("POST", "api/v1/calendars/oauth/microsoft", None)
        .await;
    assert_eq!(status, 503, "{v}");
    assert!(
        v["message"].as_str().unwrap().contains("isn't set up"),
        "{v}"
    );

    // CalDAV: a wrong password says what to do; the right one finds the calendar of events.
    let (status, v) = app
        .api(
            "POST",
            "api/v1/calendars/caldav",
            Some(json!({ "url": format!("{fakes}dav/"), "username": "ada", "password": "wrong" })),
        )
        .await;
    assert_eq!(status, 400, "{v}");
    assert!(
        v["message"].as_str().unwrap().contains("app password"),
        "{v}"
    );
    app.ok(
        "POST",
        "api/v1/calendars/caldav",
        Some(json!({ "url": format!("{fakes}dav/"), "username": "ada", "password": "app-pass" })),
    )
    .await;

    // A feed; and an address that isn't one.
    let (status, v) = app
        .api(
            "POST",
            "api/v1/calendars/feed",
            Some(json!({ "url": format!("{fakes}not-a-calendar") })),
        )
        .await;
    assert_eq!(status, 400, "{v}");
    app.ok(
        "POST",
        "api/v1/calendars/feed",
        Some(json!({ "url": format!("{fakes}feed.ics") })),
    )
    .await;

    // A Nextcloud: the app opens its login page and asks until the person has signed in.
    let flow = app
        .ok(
            "POST",
            "api/v1/calendars/nextcloud",
            Some(json!({ "url": format!("{fakes}nc") })),
        )
        .await;
    assert_eq!(flow["login"], format!("{fakes}nc/login"));
    let poll = format!(
        "api/v1/calendars/nextcloud/{}",
        flow["flow"].as_str().unwrap()
    );
    assert_eq!(app.ok("POST", &poll, None).await["done"], false);
    assert_eq!(app.ok("POST", &poll, None).await["done"], true);
    let (status, _) = app.api("POST", &poll, None).await;
    assert_eq!(status, 400, "a flow is used once");

    // Google: the browser goes there by way of this server, which knows it's Ada's, and comes back
    // with a code and the state.
    let start = app.ok("POST", "api/v1/calendars/oauth/google", None).await;
    let go = Url::parse(start["url"].as_str().unwrap()).unwrap();
    assert_eq!(go.origin(), server.url.origin());
    let mut browser = signed_in(&server, ada).await;
    let response = browser.get(&go).await;
    let to = location(&response, &server.url);
    assert!(to.as_str().starts_with(&authorize), "{to}");
    let pairs: std::collections::HashMap<_, _> = to.query_pairs().into_owned().collect();
    assert_eq!(
        pairs["redirect_uri"],
        server
            .url
            .join("api/v1/calendars/oauth/callback")
            .unwrap()
            .as_str()
    );
    assert_eq!(pairs["code_challenge_method"], "S256");
    let callback = server
        .url
        .join(&format!(
            "api/v1/calendars/oauth/callback?code=the-code&state={}",
            pairs["state"]
        ))
        .unwrap();
    let page = browser.get(&callback).await;
    assert_eq!(page.status(), 200);
    assert!(
        page.text()
            .await
            .unwrap()
            .contains("ada@example.com is connected")
    );
    let form = fake.token_forms.lock().unwrap()[0].clone();
    assert!(
        form.contains("code=the-code")
            && form.contains("code_verifier=")
            && form.contains("client_secret=google-client-secret"),
        "{form}"
    );
    // The same state again is refused: it's used up.
    let again = browser.get(&callback).await;
    assert_eq!(again.status(), 400);

    let overview = app.ok("GET", "api/v1/calendars", None).await;
    let accounts = overview["accounts"].as_array().unwrap();
    let kinds: Vec<&str> = accounts
        .iter()
        .map(|a| a["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["caldav", "ics", "caldav", "google"]);
    assert_eq!(
        accounts[0]["calendars"].as_array().unwrap().len(),
        1,
        "a calendar of to-dos isn't listed: {overview}"
    );
    assert_eq!(accounts[0]["calendars"][0]["name"], "Work");
    assert_eq!(accounts[0]["calendars"][0]["color"], "#FF0000");
    assert_eq!(accounts[1]["name"], "School");

    // The events of all of them, merged and in order; cancelled ones and rooms left out.
    let range = "api/v1/calendars/events?from=2026-12-01T00:00:00Z&to=2026-12-08T00:00:00Z";
    let got = app.ok("GET", range, None).await;
    assert_eq!(got["problems"], json!([]), "{got}");
    let titles: Vec<&str> = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap())
        .collect();
    assert_eq!(
        titles,
        [
            "Design review",
            "Design review",
            "Roadmap review",
            "Term starts"
        ]
    );
    let google = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["title"] == "Roadmap review")
        .unwrap();
    assert_eq!(google["start"], "2026-12-03T00:00:00Z");
    assert_eq!(google["meetingUrl"], "https://meet.google.com/xyz");
    assert_eq!(
        google["attendees"],
        json!([{ "name": null, "email": "ada@example.com" }])
    );
    assert_eq!(google["calendarName"], "Ada");
    let review = &got["events"][0];
    assert_eq!(review["meetingUrl"], "https://meet.google.com/abc-defg-hij");
    assert_eq!(review["attendees"][0]["name"], "Grace Hopper");
    let term = got["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["title"] == "Term starts")
        .unwrap();
    assert_eq!(
        (term["allDay"].clone(), term["start"].clone()),
        (json!(true), json!("2026-12-03"))
    );

    // Hiding a calendar hides its events, at once.
    let school = accounts[1]["calendars"][0]["id"].as_str().unwrap();
    app.ok(
        "PATCH",
        &format!("api/v1/calendars/shown/{school}"),
        Some(json!({ "shown": false })),
    )
    .await;
    let got = app.ok("GET", range, None).await;
    assert_eq!(got["events"].as_array().unwrap().len(), 3);

    // What signs in is sealed; no event is stored anywhere.
    let pool = server.db.admin.pool();
    let secrets: Vec<Vec<u8>> = sqlx::query_scalar("SELECT secret FROM calendar_accounts")
        .fetch_all(pool)
        .await
        .unwrap();
    assert_eq!(secrets.len(), 4);
    for s in &secrets {
        let text = String::from_utf8_lossy(s);
        for plain in ["app-pass", "google-refresh", "feed.ics"] {
            assert!(!text.contains(plain), "{plain} is in the database");
        }
    }
    let dump: String = sqlx::query_scalar(
        "SELECT string_agg(t::text, ' ') FROM (SELECT row_to_json(a)::text AS t FROM calendar_accounts a
         UNION ALL SELECT row_to_json(c)::text FROM calendars c UNION ALL SELECT row_to_json(p)::text FROM calendar_pending p) x",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    for title in [
        "Design review",
        "Roadmap",
        "Term starts",
        "grace@example.com",
    ] {
        assert!(!dump.contains(title), "{title} is in the database");
    }

    // Someone else sees none of it.
    let eve = App::new(&server, account(&server.state, "eve@example.com").await).await;
    assert_eq!(
        eve.ok("GET", "api/v1/calendars", None).await["accounts"],
        json!([])
    );
    assert_eq!(eve.ok("GET", range, None).await["events"], json!([]));
    let (status, _) = eve
        .api(
            "DELETE",
            &format!(
                "api/v1/calendars/accounts/{}",
                accounts[0]["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert_eq!(status, 404);

    // Disconnected: its sign-in is gone with it.
    app.ok(
        "DELETE",
        &format!(
            "api/v1/calendars/accounts/{}",
            accounts[3]["id"].as_str().unwrap()
        ),
        None,
    )
    .await;
    let got = app.ok("GET", range, None).await;
    assert!(!got["events"].to_string().contains("Roadmap"), "{got}");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM calendar_accounts")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(left, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calendar_on_a_private_address_needs_the_admin_to_allow_it() {
    let (fakes, _) = fake_services().await;
    let Some(server) = common::serve(&[("DRUSITE__AUTH__PASSWORD__ENABLED", "true")]).await else {
        return;
    };
    let app = App::new(&server, account(&server.state, "ada@example.com").await).await;
    let (status, v) = app
        .api(
            "POST",
            "api/v1/calendars/feed",
            Some(json!({ "url": format!("{fakes}feed.ics") })),
        )
        .await;
    assert_eq!(status, 400, "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("reach = \\\"any\\\"")
            || v["message"].as_str().unwrap().contains("reach = \"any\""),
        "{v}"
    );
    let overview = app.ok("GET", "api/v1/calendars", None).await;
    assert_eq!(overview["google"], false);
}

/// Google agrees to give someone's calendar to whichever account asked. A link that starts or
/// finishes that, sent to another person, mustn't get theirs.
#[tokio::test(flavor = "multi_thread")]
async fn a_calendar_connects_only_in_its_own_persons_browser() {
    let (fakes, fake) = fake_services().await;
    let token = format!("{fakes}google/token");
    let api = format!("{fakes}google/api");
    let authorize = format!("{fakes}google/authorize");
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__AUTH__SELF_SIGNUP", "true"),
        ("DRUSITE__CALENDARS__REACH", "any"),
        ("DRUSITE__CALENDARS__GOOGLE__CLIENT_ID", "drusite-test"),
        ("DRUSITE__CALENDARS__GOOGLE__CLIENT_SECRET", "secret"),
        (
            "DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__AUTHORIZE",
            &authorize,
        ),
        ("DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__TOKEN", &token),
        ("DRUSITE__CALENDARS__GOOGLE__ENDPOINTS__API", &api),
    ])
    .await
    else {
        return;
    };
    // Mal signs up, so there's a password to sign in with below.
    let mut mal_browser = Browser::new(&server.url);
    let (status, _) = mal_browser
        .post(
            "/api/v1/auth/password/signup",
            json!({ "email": "mal@example.com", "password": "correct horse battery" }),
        )
        .await;
    assert_eq!(status, 200);
    let mal = drusite_server::auth::users_by_email(&server.state, "mal@example.com")
        .await
        .unwrap()
        .unwrap();
    let app = App::new(&server, mal).await;
    let start = app.ok("POST", "api/v1/calendars/oauth/google", None).await;
    let go = Url::parse(start["url"].as_str().unwrap()).unwrap();

    // Ada, sent the link: her browser is told, and isn't sent to Google.
    let ada = account(&server.state, "ada@example.com").await;
    let mut ada_browser = signed_in(&server, ada).await;
    let response = ada_browser.get(&go).await;
    assert_eq!(response.status(), 403);
    assert!(response.headers().get("location").is_none());
    assert!(
        response
            .text()
            .await
            .unwrap()
            .contains("another Drusite account")
    );
    // A browser signed in to nothing is asked to sign in.
    let mut nobody = Browser::new(&server.url);
    let response = nobody.get(&go).await;
    let login = location(&response, &server.url);
    assert_eq!(login.path(), "/login");

    // Mal goes on, and sends Ada the link to Google instead: her answer isn't taken, whether her
    // browser has no cookie or one from a connection of her own.
    let to = location(&mal_browser.get(&go).await, &server.url);
    assert!(to.as_str().starts_with(&authorize), "{to}");
    let state = to
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let callback = server
        .url
        .join(&format!(
            "api/v1/calendars/oauth/callback?code=the-code&state={state}"
        ))
        .unwrap();
    assert_eq!(ada_browser.get(&callback).await.status(), 400);
    let ada_app = App::new(&server, ada).await;
    let hers = ada_app
        .ok("POST", "api/v1/calendars/oauth/google", None)
        .await;
    let hers = Url::parse(hers["url"].as_str().unwrap()).unwrap();
    assert_eq!(ada_browser.get(&hers).await.status(), 303);
    assert_eq!(ada_browser.get(&callback).await.status(), 400);
    assert!(fake.token_forms.lock().unwrap().is_empty());
    // It isn't used up by that: Mal's own browser finishes.
    assert_eq!(mal_browser.get(&callback).await.status(), 200);

    // The browser that wasn't signed in signs in and comes back to where it was.
    let start = app.ok("POST", "api/v1/calendars/oauth/google", None).await;
    let go = Url::parse(start["url"].as_str().unwrap()).unwrap();
    let login = location(&nobody.get(&go).await, &server.url);
    let request = login
        .query_pairs()
        .find(|(k, _)| k == "request")
        .unwrap()
        .1
        .into_owned();
    let info: Value = nobody
        .get(&nobody.url(&format!("/api/v1/auth/request/{request}")))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(info["client"], "Drusite to connect a calendar");
    let (status, step) = nobody
        .post(
            "/api/v1/auth/password/login",
            json!({ "email": "mal@example.com", "password": "correct horse battery",
                    "request": request }),
        )
        .await;
    assert_eq!(status, 200, "{step}");
    let next = nobody.url(step["next"].as_str().unwrap());
    let back = location(&nobody.get(&next).await, &server.url);
    assert_eq!(back, go);
    let to = location(&nobody.get(&back).await, &server.url);
    assert!(to.as_str().starts_with(&authorize), "{to}");
}

/// A server for one test, that can go away.
async fn serve_fake(app: Router) -> (Url, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, task)
}

const RANGE: &str = "api/v1/calendars/events?from=2026-12-01T00:00:00Z&to=2026-12-08T00:00:00Z";

/// A CalDAV server names the addresses to call next: never another server's.
#[tokio::test(flavor = "multi_thread")]
async fn a_caldav_server_cant_send_the_password_elsewhere() {
    let called = Arc::new(Mutex::new(0));
    let count = Arc::clone(&called);
    let (elsewhere, _task) = serve_fake(Router::new().fallback(move || {
        *count.lock().unwrap() += 1;
        async { StatusCode::OK }
    }))
    .await;
    let to = elsewhere.clone();
    let (dav, _task) = serve_fake(Router::new().fallback(move || {
        let answer = multistatus(&format!(
            "<d:response><d:href>/</d:href><d:propstat><d:prop><d:current-user-principal><d:href>{to}ada/</d:href></d:current-user-principal></d:prop></d:propstat></d:response>"
        ));
        async { answer }
    }))
    .await;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__CALENDARS__REACH", "any"),
    ])
    .await
    else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let app = App::new(&server, ada).await;
    let (status, v) = app
        .api(
            "POST",
            "api/v1/calendars/caldav",
            Some(json!({ "url": format!("{dav}dav/"), "username": "ada", "password": "app-pass" })),
        )
        .await;
    assert_eq!(status, 400, "{v}");
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("your password isn't for there"),
        "{v}"
    );

    // Nor one saved before that was checked.
    let (fakes, _) = fake_services().await;
    app.ok(
        "POST",
        "api/v1/calendars/caldav",
        Some(json!({ "url": format!("{fakes}dav/"), "username": "ada", "password": "app-pass" })),
    )
    .await;
    sqlx::query("UPDATE calendars SET remote = $1")
        .bind(format!("{elsewhere}calendars/ada/work/"))
        .execute(server.db.admin.pool())
        .await
        .unwrap();
    let got = app.ok("GET", RANGE, None).await;
    assert_eq!(got["events"], json!([]));
    assert_eq!(got["problems"].as_array().unwrap().len(), 1, "{got}");
    assert_eq!(*called.lock().unwrap(), 0);
}

/// Calendars connected while private addresses were allowed stop when they aren't any more.
#[tokio::test(flavor = "multi_thread")]
async fn saved_calendars_follow_the_reach_there_is_now() {
    let (fakes, _) = fake_services().await;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__CALENDARS__REACH", "any"),
    ])
    .await
    else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let mut app = App::new(&server, ada).await;
    app.ok(
        "POST",
        "api/v1/calendars/caldav",
        Some(json!({ "url": format!("{fakes}dav/"), "username": "ada", "password": "app-pass" })),
    )
    .await;
    app.ok(
        "POST",
        "api/v1/calendars/feed",
        Some(json!({ "url": format!("{fakes}feed.ics") })),
    )
    .await;
    let got = app.ok("GET", RANGE, None).await;
    assert_eq!(got["events"].as_array().unwrap().len(), 2, "{got}");

    let (public_only, _state) = server.second_node().await;
    app.server = public_only;
    let got = app.ok("GET", RANGE, None).await;
    assert_eq!(got["events"], json!([]), "{got}");
    let problems = got["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 2);
    for p in problems {
        assert!(
            p["message"].as_str().unwrap().contains("private network"),
            "{p}"
        );
    }
}

/// What a feed gives is read up to a limit, and why it couldn't be read never says its address,
/// which is often secret.
#[tokio::test(flavor = "multi_thread")]
async fn a_feed_that_fails_keeps_its_address_to_itself() {
    let long = Router::new().route(
        "/long.ics",
        get(|| async { format!("BEGIN:VCALENDAR\r\n{}", "X:y\r\n".repeat(4_000_000)) }),
    );
    let (long, _task) = serve_fake(long).await;
    let (feed, task) = serve_fake(Router::new().route(
        "/private-7f3a/basic.ics",
        get(|| async {
            (
                [("content-type", "text/calendar"), ("connection", "close")],
                FEED,
            )
        }),
    ))
    .await;
    let Some(server) = common::serve(&[
        ("DRUSITE__AUTH__PASSWORD__ENABLED", "true"),
        ("DRUSITE__CALENDARS__REACH", "any"),
    ])
    .await
    else {
        return;
    };
    let ada = account(&server.state, "ada@example.com").await;
    let app = App::new(&server, ada).await;
    let (status, v) = app
        .api(
            "POST",
            "api/v1/calendars/feed",
            Some(json!({ "url": format!("{long}long.ics") })),
        )
        .await;
    assert_eq!(status, 400, "{v}");
    assert!(v["message"].as_str().unwrap().contains("too long"), "{v}");

    app.ok(
        "POST",
        "api/v1/calendars/feed",
        Some(json!({ "url": format!("{feed}private-7f3a/basic.ics") })),
    )
    .await;
    task.abort();
    let _ = task.await;
    let got = app.ok("GET", RANGE, None).await;
    let message = got["problems"][0]["message"].as_str().unwrap();
    assert!(message.contains("didn't answer"), "{got}");
    assert!(!got.to_string().contains("7f3a"), "{got}");
    let kept: String = sqlx::query_scalar("SELECT problem FROM calendar_accounts")
        .fetch_one(server.db.admin.pool())
        .await
        .unwrap();
    assert_eq!(kept, message);
}
