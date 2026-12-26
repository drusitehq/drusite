// SPDX-License-Identifier: AGPL-3.0-or-later

//! Calendars people connect, to see their upcoming events in the apps and make meeting notes from
//! them (docs/self-hosting/calendars.md).
//!
//! - A connection belongs to the person, not a workspace. What it signs in with (an OAuth refresh
//!   token, a CalDAV app password, a feed's address, which is often secret) is sealed with the
//!   account's data key ([`crate::ai::accounts::AccountKeys`]), so a database dump holds only
//!   ciphertext. It's opened only for the request that needs it, and never sent to an app.
//! - Events are never stored on the server. A device asks for a range; the server fetches it from
//!   each calendar and passes it on, keeping it in memory for a minute so a second device's ask
//!   needn't fetch again. So nobody's events are ever at rest here, whatever their workspaces are.
//! - Google and Microsoft need an OAuth app the server's admin registers (`[calendars.google]`,
//!   `[calendars.microsoft]`): the browser signs in at the provider and comes back to
//!   `/api/v1/calendars/oauth/callback`. CalDAV and feeds need nothing; Nextcloud can hand over an
//!   app password with its Login Flow v2, so nobody types a password.

pub mod ical;
pub mod providers;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_model::UserId;
use futures_util::StreamExt as _;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest as _;
use sqlx::PgConnection;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ai::net::Outbound;
use crate::app::AppState;
use crate::ask::AskError;
use crate::auth::{Authenticated, oauth, session, web};
use providers::{Event, Found, ProviderError};

/// The most connections one account keeps.
const MAX_ACCOUNTS: i64 = 20;
/// How long a connection being made waits for the person, in minutes.
const PENDING_MINUTES: i32 = 15;
/// How long fetched events are kept in memory.
const FRESH: Duration = Duration::from_secs(60);
/// The most ranges kept for one person, and the most events in one that's kept.
const MAX_FRESH: usize = 8;
const MAX_FRESH_EVENTS: usize = 5_000;
/// The longest range a device may ask for, in days.
const MAX_DAYS: i64 = 62;

type Tokens = HashMap<Uuid, (Zeroizing<String>, Instant)>;
type FreshEvents = HashMap<(Uuid, String), (Instant, Arc<Fetched>)>;

/// The calendars' HTTP clients, the access tokens held for a while, and the events fetched in the
/// last minute.
#[derive(Debug)]
pub struct CalendarState {
    /// For CalDAV servers and feeds: within `[calendars] reach`.
    pub http: Outbound,
    /// For Google and Microsoft.
    pub api: reqwest::Client,
    tokens: Mutex<Tokens>,
    fresh: Mutex<FreshEvents>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Fetched {
    events: Vec<ShownEvent>,
    problems: Vec<Problem>,
}

/// An event, with the calendar it's from.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ShownEvent {
    #[serde(flatten)]
    event: Event,
    calendar: Uuid,
    calendar_name: String,
    color: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Problem {
    account: Uuid,
    name: String,
    message: String,
    /// The connection needs signing in again.
    reconnect: bool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CalendarState {
    pub fn from_config(config: &crate::config::Config) -> Self {
        let reach = config.calendars.reach;
        let agent = concat!("Drusite/", env!("CARGO_PKG_VERSION"));
        // Never another client instead: it would go anywhere.
        let http = Outbound::new(reach, agent)
            .expect("the calendars' HTTP client is made of fixed settings");
        let api = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent(agent)
            .build()
            .unwrap_or_default();
        Self {
            http,
            api,
            tokens: Mutex::new(HashMap::new()),
            fresh: Mutex::new(HashMap::new()),
        }
    }

    fn forget_events(&self, user: Uuid) {
        lock(&self.fresh).retain(|(u, _), _| *u != user);
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/calendars", get(overview))
        .route("/api/v1/calendars/events", get(events))
        .route("/api/v1/calendars/oauth/callback", get(oauth_callback))
        .route("/api/v1/calendars/oauth/{provider}", post(oauth_start))
        .route("/api/v1/calendars/oauth/go/{id}", get(oauth_go))
        .route("/api/v1/calendars/caldav", post(add_caldav))
        .route("/api/v1/calendars/feed", post(add_feed))
        .route("/api/v1/calendars/nextcloud", post(nextcloud_start))
        .route("/api/v1/calendars/nextcloud/{flow}", post(nextcloud_poll))
        .route(
            "/api/v1/calendars/accounts/{account}",
            delete(remove_account),
        )
        .route(
            "/api/v1/calendars/accounts/{account}/refresh",
            post(refresh_account),
        )
        .route("/api/v1/calendars/shown/{calendar}", patch(change_calendar))
}

fn on(state: &AppState) -> Result<(), AskError> {
    if state.config().calendars.enabled {
        Ok(())
    } else {
        Err(AskError::Unavailable(
            "calendars_off",
            "This server doesn't connect calendars.".to_owned(),
        ))
    }
}

/// What a sealed secret is bound to: its kind, and the connection (or pending one) it's for.
fn context(what: &str, id: Uuid) -> Vec<u8> {
    let mut c = b"drusite calendar secret\0".to_vec();
    c.extend_from_slice(what.as_bytes());
    c.push(0);
    c.extend_from_slice(id.as_bytes());
    c
}

async fn seal(
    state: &AppState,
    conn: &mut PgConnection,
    user: Uuid,
    what: &str,
    id: Uuid,
    secret: &str,
) -> Result<Vec<u8>, AskError> {
    state
        .ai()
        .account_keys
        .seal_secret(
            state.keys().source(),
            conn,
            user,
            &context(what, id),
            secret.as_bytes(),
        )
        .await
        .map_err(|e| AskError::Internal(e.into()))
}

async fn open(
    state: &AppState,
    conn: &mut PgConnection,
    user: Uuid,
    what: &str,
    id: Uuid,
    sealed: &[u8],
) -> Result<Zeroizing<String>, AskError> {
    let plain = state
        .ai()
        .account_keys
        .open_secret(
            state.keys().source(),
            conn,
            user,
            &context(what, id),
            sealed,
        )
        .await
        .map_err(|e| AskError::Internal(e.into()))?;
    Ok(Zeroizing::new(String::from_utf8_lossy(&plain).into_owned()))
}

fn redirect_uri(state: &AppState) -> String {
    let base = state.config().public_url.as_str().trim_end_matches('/');
    format!("{base}/api/v1/calendars/oauth/callback")
}

// ---- What's connected --------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountOut {
    id: Uuid,
    kind: String,
    name: String,
    url: Option<String>,
    problem: Option<String>,
    calendars: Vec<CalendarOut>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CalendarOut {
    id: Uuid,
    name: String,
    color: Option<String>,
    shown: bool,
}

/// `GET /api/v1/calendars`: what this server can connect, and what's connected.
async fn overview(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<serde_json::Value>, AskError> {
    let c = &state.config().calendars;
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    type AccountRow = (Uuid, String, String, Option<String>, Option<String>);
    let accounts: Vec<AccountRow> = sqlx::query_as(
        "SELECT id, kind, name, url, problem FROM calendar_accounts WHERE user_id = $1
         ORDER BY created_at",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let calendars: Vec<(Uuid, Uuid, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT id, account_id, name, color, shown FROM calendars WHERE user_id = $1
         ORDER BY position, name",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let out: Vec<AccountOut> = accounts
        .into_iter()
        .map(|(id, kind, name, url, problem)| AccountOut {
            calendars: calendars
                .iter()
                .filter(|c| c.1 == id)
                .map(|c| CalendarOut {
                    id: c.0,
                    name: c.2.clone(),
                    color: c.3.clone(),
                    shown: c.4,
                })
                .collect(),
            id,
            url: if kind == "caldav" { url } else { None },
            kind,
            name,
            problem,
        })
        .collect();
    Ok(Json(json!({
        "enabled": c.enabled,
        "google": c.enabled && c.google.is_some(),
        "microsoft": c.enabled && c.microsoft.is_some(),
        "accounts": out,
    })))
}

/// A connection to save.
struct NewAccount<'a> {
    kind: &'a str,
    name: &'a str,
    url: Option<&'a str>,
    username: Option<&'a str>,
    secret: &'a str,
    found: &'a [Found],
}

/// Saves a new connection and its calendars (all shown), refusing past the limit.
async fn save_account(state: &AppState, user: UserId, a: NewAccount<'_>) -> Result<Uuid, AskError> {
    let uid = *user.as_uuid();
    let mut tx = state.db().as_user(user).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM calendar_accounts WHERE user_id = $1")
            .bind(uid)
            .fetch_one(&mut *tx)
            .await?;
    if count >= MAX_ACCOUNTS {
        return Err(AskError::Invalid(format!(
            "An account can connect up to {MAX_ACCOUNTS} calendars."
        )));
    }
    let id = Uuid::now_v7();
    let sealed = seal(state, &mut tx, uid, a.kind, id, a.secret).await?;
    sqlx::query(
        "INSERT INTO calendar_accounts (id, user_id, kind, name, url, username, secret)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(uid)
    .bind(a.kind)
    .bind(a.name)
    .bind(a.url)
    .bind(a.username)
    .bind(sealed)
    .execute(&mut *tx)
    .await?;
    for (i, f) in a.found.iter().enumerate() {
        sqlx::query(
            "INSERT INTO calendars (id, account_id, user_id, remote, name, color, position)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (account_id, remote) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(id)
        .bind(uid)
        .bind(&f.remote)
        .bind(&f.name)
        .bind(&f.color)
        .bind(i32::try_from(i).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    state.calendars().forget_events(uid);
    tracing::info!(kind = a.kind, "a calendar was connected");
    Ok(id)
}

#[allow(clippy::needless_pass_by_value)]
fn provider_error(e: ProviderError) -> AskError {
    AskError::Invalid(e.to_string())
}

// ---- CalDAV and feeds ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CalDavBody {
    url: String,
    username: String,
    password: String,
}

fn checked_url(state: &AppState, typed: &str) -> Result<Url, AskError> {
    let t = typed.trim();
    let with_scheme = if t.contains("://") {
        t.to_owned()
    } else {
        format!("https://{t}")
    };
    let url = Url::parse(&with_scheme)
        .map_err(|_| AskError::Invalid("That isn't an address.".to_owned()))?;
    if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
        return Err(AskError::Invalid(
            "The address starts with https://.".to_owned(),
        ));
    }
    if crate::ai::net::refused(&url, state.config().calendars.reach).is_some() {
        return Err(AskError::Invalid(providers::OUT_OF_REACH.to_owned()));
    }
    Ok(url)
}

/// `POST /api/v1/calendars/caldav`: a CalDAV account by address, user name and (app) password.
async fn add_caldav(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<CalDavBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let username = body.username.trim();
    let mut url = checked_url(&state, &body.url)?;
    let http = &state.calendars().http;
    // A Nextcloud's own address: its CalDAV is under remote.php/dav.
    if (url.path() == "/" || url.path().is_empty())
        && let Ok(dav) = providers::nextcloud_dav(&url)
    {
        let probe = providers::Dav {
            http,
            base: dav.clone(),
            username,
            password: &body.password,
        };
        if probe.calendars().await.is_ok() {
            url = dav;
        }
    }
    let dav = providers::Dav {
        http,
        base: url.clone(),
        username,
        password: &body.password,
    };
    let found = dav.calendars().await.map_err(provider_error)?;
    if found.is_empty() {
        return Err(AskError::Invalid(
            "That account has no calendars of events.".to_owned(),
        ));
    }
    let name = format!("{username} on {}", url.host_str().unwrap_or("CalDAV"));
    let id = save_account(
        &state,
        auth.user,
        NewAccount {
            kind: "caldav",
            name: &name,
            url: Some(url.as_str()),
            username: Some(username),
            secret: &body.password,
            found: &found,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "account": id }))))
}

#[derive(Deserialize)]
struct FeedBody {
    url: String,
    name: Option<String>,
}

/// `POST /api/v1/calendars/feed`: a calendar feed (`webcal://…`, an `.ics` address).
async fn add_feed(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<FeedBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let url = providers::feed_url(&body.url).map_err(provider_error)?;
    checked_url(&state, url.as_str())?;
    let text = providers::feed(&state.calendars().http, &url)
        .await
        .map_err(provider_error)?;
    let name = body
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| ical::name(&text))
        .unwrap_or_else(|| url.host_str().unwrap_or("Calendar").to_owned());
    let name: String = name.chars().take(80).collect();
    let found = [Found {
        remote: "feed".to_owned(),
        name: name.clone(),
        color: None,
    }];
    let id = save_account(
        &state,
        auth.user,
        NewAccount {
            kind: "ics",
            name: &name,
            url: None,
            username: None,
            secret: url.as_str(),
            found: &found,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({ "account": id }))))
}

// ---- Nextcloud's login flow --------------------------------------------------------------------

#[derive(Deserialize)]
struct NextcloudBody {
    url: String,
}

/// `POST /api/v1/calendars/nextcloud`: starts Nextcloud's Login Flow v2. The app opens `login`
/// in the browser and polls `/nextcloud/{flow}` until the person has signed in there.
async fn nextcloud_start(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(body): Json<NextcloudBody>,
) -> Result<Json<serde_json::Value>, AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let base = checked_url(&state, &body.url)?;
    let flow = providers::nextcloud_start(&state.calendars().http, &base)
        .await
        .map_err(provider_error)?;
    let endpoint = checked_url(&state, &flow.poll.endpoint)?;
    // The app opens this one.
    if !Url::parse(&flow.login).is_ok_and(|u| matches!(u.scheme(), "https" | "http")) {
        return Err(AskError::Invalid(
            "That doesn't look like a Nextcloud.".to_owned(),
        ));
    }
    let user = *auth.user.as_uuid();
    let id = Uuid::now_v7();
    let mut tx = state.db().as_user(auth.user).await?;
    sweep(&mut tx).await?;
    let sealed = seal(
        &state,
        &mut tx,
        user,
        "nextcloud-poll",
        id,
        &flow.poll.token,
    )
    .await?;
    sqlx::query(
        "INSERT INTO calendar_pending (id, user_id, kind, url, endpoint, secret)
         VALUES ($1, $2, 'nextcloud', $3, $4, $5)",
    )
    .bind(id)
    .bind(user)
    .bind(base.as_str())
    .bind(endpoint.as_str())
    .bind(sealed)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "flow": id, "login": flow.login })))
}

/// `POST /api/v1/calendars/nextcloud/{flow}`: whether the person has signed in yet; once they
/// have, the Nextcloud is connected with the app password it made.
async fn nextcloud_poll(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(flow): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let row: Option<(Option<String>, Option<String>, Vec<u8>)> = sqlx::query_as(
        "SELECT url, endpoint, secret FROM calendar_pending
         WHERE id = $1 AND user_id = $2 AND kind = 'nextcloud'
         AND created_at > now() - make_interval(mins => $3)",
    )
    .bind(flow)
    .bind(user)
    .bind(PENDING_MINUTES)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((Some(url), Some(endpoint), sealed)) = row else {
        return Err(AskError::Invalid(
            "That sign-in has expired; start again.".to_owned(),
        ));
    };
    let token = open(&state, &mut tx, user, "nextcloud-poll", flow, &sealed).await?;
    tx.commit().await?;
    let poll = providers::Poll {
        token: token.to_string(),
        endpoint,
    };
    let Some(done) = providers::nextcloud_poll(&state.calendars().http, &poll)
        .await
        .map_err(provider_error)?
    else {
        return Ok(Json(json!({ "done": false })));
    };
    let done_password = Zeroizing::new(done.app_password);
    // The address Nextcloud calls itself, if the app password may go there; else the one given.
    let given = checked_url(&state, &url)?;
    let base = checked_url(&state, &done.server)
        .ok()
        .filter(|named| providers::same_service(&given, named))
        .unwrap_or(given);
    let dav = providers::nextcloud_dav(&base).map_err(provider_error)?;
    let found = providers::Dav {
        http: &state.calendars().http,
        base: dav.clone(),
        username: &done.login_name,
        password: &done_password,
    }
    .calendars()
    .await
    .map_err(provider_error)?;
    let name = format!(
        "{} on {}",
        done.login_name,
        base.host_str().unwrap_or("Nextcloud")
    );
    let id = save_account(
        &state,
        auth.user,
        NewAccount {
            kind: "caldav",
            name: &name,
            url: Some(dav.as_str()),
            username: Some(&done.login_name),
            secret: &done_password,
            found: &found,
        },
    )
    .await?;
    let mut tx = state.db().as_user(auth.user).await?;
    sqlx::query("DELETE FROM calendar_pending WHERE id = $1")
        .bind(flow)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "done": true, "account": id })))
}

async fn sweep(conn: &mut PgConnection) -> Result<(), AskError> {
    sqlx::query(
        "DELETE FROM calendar_pending WHERE created_at < now() - make_interval(mins => $1)",
    )
    .bind(PENDING_MINUTES)
    .execute(conn)
    .await?;
    Ok(())
}

// ---- Google and Microsoft -----------------------------------------------------------------------

struct OAuthApp<'a> {
    client_id: &'a str,
    client_secret: &'a str,
    authorize: String,
    token: String,
    /// Where its calendars are read.
    api: String,
    scope: &'static str,
}

fn app<'a>(state: &'a AppState, provider: &str) -> Result<OAuthApp<'a>, AskError> {
    let c = &state.config().calendars;
    let missing = |name: &str| {
        AskError::Unavailable(
            "calendar_not_set_up",
            format!(
                "This server isn't set up for {name}; its admin adds an OAuth app first \
                 (docs/self-hosting/calendars.md)."
            ),
        )
    };
    match provider {
        "google" => {
            let g = c
                .google
                .as_ref()
                .ok_or_else(|| missing("Google Calendar"))?;
            let e = g.endpoints.clone();
            Ok(OAuthApp {
                client_id: &g.client_id,
                client_secret: g.client_secret.expose(),
                authorize: e.as_ref().map_or_else(
                    || "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
                    |e| e.authorize.clone(),
                ),
                token: e.as_ref().map_or_else(
                    || "https://oauth2.googleapis.com/token".to_owned(),
                    |e| e.token.clone(),
                ),
                api: e.map_or_else(|| providers::GOOGLE_API.to_owned(), |e| e.api),
                scope: "https://www.googleapis.com/auth/calendar.readonly",
            })
        }
        "microsoft" => {
            let m = c
                .microsoft
                .as_ref()
                .ok_or_else(|| missing("Outlook and Microsoft 365"))?;
            let tenant: String = m
                .tenant
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '.')
                .collect();
            let e = m.endpoints.clone();
            Ok(OAuthApp {
                client_id: &m.client_id,
                client_secret: m.client_secret.expose(),
                authorize: e.as_ref().map_or_else(
                    || format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize"),
                    |e| e.authorize.clone(),
                ),
                token: e.as_ref().map_or_else(
                    || format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token"),
                    |e| e.token.clone(),
                ),
                api: e.map_or_else(|| providers::GRAPH_API.to_owned(), |e| e.api),
                scope: "offline_access Calendars.Read User.Read",
            })
        }
        _ => Err(AskError::NotFound),
    }
}

/// `POST /api/v1/calendars/oauth/{google|microsoft}`: where to send the browser to sign in: first
/// to this server ([`oauth_go`]), which sends it on.
async fn oauth_start(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(provider): Path<String>,
) -> Result<Json<serde_json::Value>, AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    app(&state, &provider)?;
    let verifier = random_text().map_err(AskError::Internal)?;
    let state_id = Uuid::now_v7();
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    sweep(&mut tx).await?;
    let sealed = seal(&state, &mut tx, user, &provider, state_id, &verifier).await?;
    sqlx::query("INSERT INTO calendar_pending (id, user_id, kind, secret) VALUES ($1, $2, $3, $4)")
        .bind(state_id)
        .bind(user)
        .bind(&provider)
        .bind(sealed)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let base = state.config().public_url.as_str().trim_end_matches('/');
    Ok(Json(
        json!({ "url": format!("{base}{}", go_path(state_id)) }),
    ))
}

fn random_text() -> anyhow::Result<Zeroizing<String>> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(raw)))
}

/// Where the browser starts connecting a calendar.
fn go_path(id: Uuid) -> String {
    format!("{OAUTH_PATH}/go/{id}")
}

const OAUTH_PATH: &str = "/api/v1/calendars/oauth";
const BINDING_COOKIE: &str = "drusite_calendar";
const WRONG_BROWSER: &str = "Finish connecting the calendar in the browser you started in: go back \
     to Drusite and connect it again.";
const EXPIRED: &str =
    "That sign-in has expired or was used already. Connect the calendar again from Drusite.";

/// `GET /api/v1/calendars/oauth/go/{id}`: the browser on its way to Google or Microsoft.
///
/// Whoever agrees there gives their calendar to the account that asked for it, so it has to be
/// the same person: the browser must be signed in to that account (it's sent to sign in if it
/// isn't), and gets a cookie the answer is checked against. A link to here, or to the provider,
/// sent to someone else gets them no further.
async fn oauth_go(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Response {
    match go(&state, &headers, id).await {
        Ok(response) => response,
        Err(message) => page(StatusCode::BAD_REQUEST, "Calendar not connected", &message),
    }
}

async fn go(state: &AppState, headers: &HeaderMap, id: Uuid) -> Result<Response, String> {
    on(state).map_err(|e| e.to_string())?;
    let mut tx = state.db().as_system().await.map_err(|e| internal(&e))?;
    let row: Option<(Uuid, String, Vec<u8>)> = sqlx::query_as(
        "SELECT user_id, kind, secret FROM calendar_pending
         WHERE id = $1 AND kind IN ('google', 'microsoft')
           AND created_at > now() - make_interval(mins => $2)",
    )
    .bind(id)
    .bind(PENDING_MINUTES)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal(&e))?;
    tx.commit().await.map_err(|e| internal(&e))?;
    let (user, provider, sealed) = row.ok_or_else(|| EXPIRED.to_owned())?;
    let user_id = UserId::from_uuid(user);
    if !web::signed_in_as(state, headers, user_id)
        .await
        .map_err(|e| internal(&e))?
    {
        let sign_in = oauth::sign_in_then(state, &go_path(id), "Drusite to connect a calendar")
            .await
            .map_err(|e| internal(&e))?;
        if session::current(state, headers)
            .await
            .map_err(|e| internal(&e))?
            .is_none()
        {
            return Ok(Redirect::to(&sign_in).into_response());
        }
        let message = format!(
            "This browser is signed in to another Drusite account than the one that asked to \
             connect a calendar. If that was you, <a href=\"{sign_in}\">sign in to that \
             account</a>. If someone sent you here, close this page."
        );
        return Ok((
            StatusCode::FORBIDDEN,
            crate::auth::pages::security_headers(),
            Html(crate::auth::pages::message_page_html(
                "Another account",
                &message,
            )),
        )
            .into_response());
    }
    let binding = random_text().map_err(|e| internal(&e))?;
    let mut tx = state
        .db()
        .as_user(user_id)
        .await
        .map_err(|e| internal(&e))?;
    let verifier = open(state, &mut tx, user, &provider, id, &sealed)
        .await
        .map_err(|e| internal(&e))?;
    sqlx::query("UPDATE calendar_pending SET binding = $2 WHERE id = $1")
        .bind(id)
        .bind(blake3::hash(binding.as_bytes()).as_bytes().as_slice())
        .execute(&mut *tx)
        .await
        .map_err(|e| internal(&e))?;
    tx.commit().await.map_err(|e| internal(&e))?;
    let url = provider_url(state, &provider, id, &verifier).map_err(|e| e.to_string())?;
    let cookie = session::cookie(
        state,
        BINDING_COOKIE,
        &binding,
        OAUTH_PATH,
        i64::from(PENDING_MINUTES) * 60,
    );
    Ok((
        [
            (header::SET_COOKIE, cookie),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        Redirect::to(url.as_str()),
    )
        .into_response())
}

/// The provider's sign-in page, for the connection `id`.
fn provider_url(
    state: &AppState,
    provider: &str,
    id: Uuid,
    verifier: &str,
) -> Result<Url, AskError> {
    let app = app(state, provider)?;
    let challenge = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse(&app.authorize).map_err(|e| AskError::Internal(e.into()))?;
    url.query_pairs_mut()
        .append_pair("client_id", app.client_id)
        .append_pair("redirect_uri", &redirect_uri(state))
        .append_pair("response_type", "code")
        .append_pair("scope", app.scope)
        .append_pair("state", &id.to_string())
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    if provider == "google" {
        url.query_pairs_mut()
            .append_pair("access_type", "offline")
            .append_pair("prompt", "consent");
    } else {
        url.query_pairs_mut()
            .append_pair("prompt", "select_account");
    }
    Ok(url)
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

fn page(status: StatusCode, title: &str, message: &str) -> Response {
    (
        status,
        // The sign-in pages' headers, Cache-Control: no-store among them.
        crate::auth::pages::security_headers(),
        Html(crate::auth::pages::message_page(title, message)),
    )
        .into_response()
}

/// `GET /api/v1/calendars/oauth/callback`: the browser back from Google or Microsoft. The `state`
/// (single use, 15 minutes) says whose it is, and the cookie from [`oauth_go`] that it's their
/// browser.
async fn oauth_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<Callback>,
) -> Response {
    let binding = session::read_cookie(&headers, BINDING_COOKIE);
    match finish_oauth(&state, binding, q).await {
        Ok(name) => page(
            StatusCode::OK,
            "Calendar connected",
            &format!(
                "{name} is connected to Drusite. You can close this tab and go back to the app."
            ),
        ),
        Err(message) => page(StatusCode::BAD_REQUEST, "Calendar not connected", &message),
    }
}

fn internal(e: &dyn std::fmt::Display) -> String {
    tracing::error!(error = %e, "finishing a calendar sign-in");
    "Something went wrong on the server; try again.".to_owned()
}

async fn finish_oauth(
    state: &AppState,
    binding: Option<&str>,
    q: Callback,
) -> Result<String, String> {
    if let Some(e) = q.error {
        return Err(match e.as_str() {
            "access_denied" => "You didn't allow Drusite to read the calendar. Connect it again \
                                from Drusite to try again."
                .to_owned(),
            _ => format!(
                "The sign-in didn't finish: {}",
                q.error_description.unwrap_or(e)
            ),
        });
    }
    let expired = || EXPIRED.to_owned();
    let pending: Uuid = q
        .state
        .as_deref()
        .and_then(|s| s.parse().ok())
        .ok_or_else(expired)?;
    let code = q.code.ok_or_else(expired)?;
    // Whose it is (and used up, but not by another browser), then the rest as them.
    let binding = binding.ok_or(WRONG_BROWSER)?;
    let mut tx = state.db().as_system().await.map_err(|e| internal(&e))?;
    type Waiting = (Uuid, String, Vec<u8>, Option<Vec<u8>>);
    let row: Option<Waiting> = sqlx::query_as(
        "DELETE FROM calendar_pending WHERE id = $1 AND kind IN ('google', 'microsoft')
         AND created_at > now() - make_interval(mins => $2)
         RETURNING user_id, kind, secret, binding",
    )
    .bind(pending)
    .bind(PENDING_MINUTES)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| internal(&e))?;
    let (user, provider, sealed, bound) = row.ok_or_else(expired)?;
    let given = blake3::hash(binding.as_bytes());
    if !bound.is_some_and(|b| {
        bool::from(subtle::ConstantTimeEq::ct_eq(
            b.as_slice(),
            given.as_bytes().as_slice(),
        ))
    }) {
        return Err(WRONG_BROWSER.to_owned());
    }
    tx.commit().await.map_err(|e| internal(&e))?;
    let user_id = UserId::from_uuid(user);
    let mut tx = state
        .db()
        .as_user(user_id)
        .await
        .map_err(|e| internal(&e))?;
    let verifier = open(state, &mut tx, user, &provider, pending, &sealed)
        .await
        .map_err(|e| internal(&e))?;
    tx.commit().await.map_err(|e| internal(&e))?;
    let app = app(state, &provider).map_err(|e| e.to_string())?;
    let redirect = redirect_uri(state);
    let form = [
        ("client_id", app.client_id),
        ("client_secret", app.client_secret),
        ("code", code.as_str()),
        ("redirect_uri", redirect.as_str()),
        ("grant_type", "authorization_code"),
        ("code_verifier", verifier.as_str()),
    ];
    let answer = state
        .calendars()
        .api
        .post(&app.token)
        .form(&form)
        .send()
        .await
        .map_err(|e| internal(&e))?;
    if !answer.status().is_success() {
        let body = answer.text().await.unwrap_or_default();
        tracing::warn!(provider, body = %body.chars().take(300).collect::<String>(), "a calendar sign-in was refused");
        return Err(
            "The calendar's provider didn't accept the sign-in. The server's admin can check its \
             OAuth app (the redirect URI and the secret); then try again."
                .to_owned(),
        );
    }
    let token: TokenAnswer = providers::json(answer).await.map_err(|e| internal(&e))?;
    let access = Zeroizing::new(token.access_token);
    let refresh = Zeroizing::new(token.refresh_token.ok_or_else(|| {
        "The provider gave no lasting sign-in; connect the calendar again.".to_owned()
    })?);
    let http = &state.calendars().api;
    let (name, found) = if provider == "google" {
        let found = providers::google_calendars(http, &app.api, &access)
            .await
            .map_err(|e| e.to_string())?;
        let name = found
            .first()
            .map_or_else(|| "Google Calendar".to_owned(), |f| f.remote.clone());
        (name, found)
    } else {
        let name = providers::microsoft_name(http, &app.api, &access)
            .await
            .map_err(|e| e.to_string())?;
        let found = providers::microsoft_calendars(http, &app.api, &access)
            .await
            .map_err(|e| e.to_string())?;
        (name, found)
    };
    let id = save_account(
        state,
        user_id,
        NewAccount {
            kind: &provider,
            name: &name,
            url: None,
            username: None,
            secret: &refresh,
            found: &found,
        },
    )
    .await
    .map_err(|e| match e {
        AskError::Invalid(m) => m,
        other => internal(&other),
    })?;
    if let Some(secs) = token.expires_in {
        lock(&state.calendars().tokens).insert(
            id,
            (
                access,
                Instant::now() + Duration::from_secs(secs.saturating_sub(60)),
            ),
        );
    }
    Ok(name)
}

/// A fresh access token for an OAuth connection, from its refresh token.
async fn access_token(
    state: &AppState,
    account: Uuid,
    provider: &str,
    refresh: &str,
) -> Result<Zeroizing<String>, ProviderError> {
    if let Some((t, until)) = lock(&state.calendars().tokens).get(&account)
        && *until > Instant::now()
    {
        return Ok(t.clone());
    }
    let app = app(state, provider).map_err(|e| ProviderError::Failed(e.to_string()))?;
    let mut form = vec![
        ("client_id", app.client_id),
        ("client_secret", app.client_secret),
        ("refresh_token", refresh),
        ("grant_type", "refresh_token"),
    ];
    if provider == "microsoft" {
        form.push(("scope", app.scope));
    }
    let r = state
        .calendars()
        .api
        .post(&app.token)
        .form(&form)
        .send()
        .await
        .map_err(|e| providers::no_answer("The sign-in server", &e))?;
    if matches!(
        r.status(),
        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED
    ) {
        return Err(ProviderError::SignIn(
            "The calendar's sign-in stopped working; connect it again.".to_owned(),
        ));
    }
    if !r.status().is_success() {
        return Err(ProviderError::Failed(format!(
            "the sign-in server answered {}",
            r.status()
        )));
    }
    let t: TokenAnswer = providers::json(r).await?;
    let token = Zeroizing::new(t.access_token);
    let until =
        Instant::now() + Duration::from_secs(t.expires_in.unwrap_or(1800).saturating_sub(60));
    lock(&state.calendars().tokens).insert(account, (token.clone(), until));
    Ok(token)
}

// ---- Events -------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct Range {
    from: String,
    to: String,
    /// Fetch again, rather than give what was fetched in the last minute.
    #[serde(default)]
    fresh: bool,
}

/// One calendar of a connection: its row's ID, the provider's ID, its name and colour.
type Cal = (Uuid, String, String, Option<String>);

/// One connection, ready to fetch.
struct Connection {
    id: Uuid,
    kind: String,
    name: String,
    url: Option<String>,
    username: Option<String>,
    secret: Zeroizing<String>,
    calendars: Vec<Cal>,
}

/// `GET /api/v1/calendars/events?from=…&to=…`: the shown calendars' events in the range,
/// fetched now, with what failed.
async fn events(
    State(state): State<AppState>,
    auth: Authenticated,
    Query(range): Query<Range>,
) -> Result<Json<serde_json::Value>, AskError> {
    on(&state)?;
    let from: Timestamp = range
        .from
        .parse()
        .map_err(|_| AskError::Invalid("from must be an RFC 3339 time".to_owned()))?;
    let to: Timestamp = range
        .to
        .parse()
        .map_err(|_| AskError::Invalid("to must be an RFC 3339 time".to_owned()))?;
    if to <= from || to.duration_since(from) > jiff::SignedDuration::from_hours(24 * MAX_DAYS) {
        return Err(AskError::Invalid(format!(
            "Ask for up to {MAX_DAYS} days at a time."
        )));
    }
    let user = *auth.user.as_uuid();
    let key = (user, format!("{from}/{to}"));
    if !range.fresh {
        let cached = lock(&state.calendars().fresh)
            .get(&key)
            .filter(|(at, _)| at.elapsed() < FRESH)
            .map(|(_, f)| Arc::clone(f));
        if let Some(f) = cached {
            return Ok(Json(serde_json::to_value(&*f)?));
        }
    }
    let connections = load(&state, auth.user).await?;
    // A few at once: each may hold a long answer.
    let budget = Arc::new(ical::Budget::default());
    let fetching: Vec<_> = connections
        .iter()
        .map(|c| fetch(&state, c, from, to, &budget))
        .collect();
    let results: Vec<_> = futures_util::stream::iter(fetching)
        .buffered(4)
        .collect()
        .await;
    let mut shown = Vec::new();
    let mut problems = Vec::new();
    let mut tx = state.db().as_user(auth.user).await?;
    for (c, result) in connections.iter().zip(results) {
        match result {
            Ok(list) => {
                shown.extend(list);
                sqlx::query(
                    "UPDATE calendar_accounts SET problem = NULL
                     WHERE id = $1 AND problem IS NOT NULL",
                )
                .bind(c.id)
                .execute(&mut *tx)
                .await?;
            }
            Err(e) => {
                let reconnect = matches!(e, ProviderError::SignIn(_));
                tracing::info!(kind = %c.kind, error = %e, "a calendar couldn't be read");
                sqlx::query("UPDATE calendar_accounts SET problem = $2 WHERE id = $1")
                    .bind(c.id)
                    .bind(e.to_string())
                    .execute(&mut *tx)
                    .await?;
                problems.push(Problem {
                    account: c.id,
                    name: c.name.clone(),
                    message: e.to_string(),
                    reconnect,
                });
            }
        }
    }
    tx.commit().await?;
    shown.sort_by(|a, b| {
        sort_key(&a.event)
            .cmp(&sort_key(&b.event))
            .then(a.event.title.cmp(&b.event.title))
    });
    let fetched = Arc::new(Fetched {
        events: shown,
        problems,
    });
    {
        let mut fresh = lock(&state.calendars().fresh);
        fresh.retain(|_, (at, _)| at.elapsed() < FRESH);
        // Devices ask for the same few ranges: one asking for many is only filling memory.
        let kept = fresh.keys().filter(|(u, _)| *u == user).count();
        if kept < MAX_FRESH && fetched.events.len() <= MAX_FRESH_EVENTS {
            fresh.insert(key, (Instant::now(), Arc::clone(&fetched)));
        }
    }
    Ok(Json(serde_json::to_value(&*fetched)?))
}

/// When an event starts, for sorting: an all-day one at the start of its day (UTC).
fn sort_key(e: &Event) -> String {
    if e.all_day {
        format!("{}T00:00:00Z", e.start)
    } else {
        e.start.clone()
    }
}

async fn load(state: &AppState, user: UserId) -> Result<Vec<Connection>, AskError> {
    let uid = *user.as_uuid();
    let mut tx = state.db().as_user(user).await?;
    type Row = (
        Uuid,
        String,
        String,
        Option<String>,
        Option<String>,
        Vec<u8>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, name, url, username, secret FROM calendar_accounts
         WHERE user_id = $1 ORDER BY created_at",
    )
    .bind(uid)
    .fetch_all(&mut *tx)
    .await?;
    let calendars: Vec<(Uuid, Uuid, String, String, Option<String>)> = sqlx::query_as(
        "SELECT id, account_id, remote, name, color FROM calendars WHERE user_id = $1 AND shown",
    )
    .bind(uid)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = Vec::new();
    for (id, kind, name, url, username, sealed) in rows {
        let cals: Vec<Cal> = calendars
            .iter()
            .filter(|c| c.1 == id)
            .map(|c| (c.0, c.2.clone(), c.3.clone(), c.4.clone()))
            .collect();
        if cals.is_empty() {
            continue;
        }
        let secret = open(state, &mut tx, uid, &kind, id, &sealed).await?;
        out.push(Connection {
            id,
            kind,
            name,
            url,
            username,
            secret,
            calendars: cals,
        });
    }
    tx.commit().await?;
    Ok(out)
}

fn shown_in(list: Vec<Event>, (id, _, name, color): &Cal) -> Vec<ShownEvent> {
    list.into_iter()
        .map(|event| ShownEvent {
            event,
            calendar: *id,
            calendar_name: name.clone(),
            color: color.clone(),
        })
        .collect()
}

async fn fetch(
    state: &AppState,
    c: &Connection,
    from: Timestamp,
    to: Timestamp,
    budget: &Arc<ical::Budget>,
) -> Result<Vec<ShownEvent>, ProviderError> {
    let mut out = Vec::new();
    match c.kind.as_str() {
        "google" | "microsoft" => {
            let token = access_token(state, c.id, &c.kind, &c.secret).await?;
            let base = app(state, &c.kind)
                .map_err(|e| ProviderError::Failed(e.to_string()))?
                .api;
            for cal in &c.calendars {
                let prefix = cal.0.to_string();
                let api = &state.calendars().api;
                let list = if c.kind == "google" {
                    providers::google_events(api, &base, &token, &cal.1, &prefix, from, to).await?
                } else {
                    providers::microsoft_events(api, &base, &token, &cal.1, &prefix, from, to)
                        .await?
                };
                out.extend(shown_in(list, cal));
            }
        }
        "caldav" => {
            let base = Url::parse(c.url.as_deref().unwrap_or_default())
                .map_err(|e| ProviderError::Failed(e.to_string()))?;
            let dav = providers::Dav {
                http: &state.calendars().http,
                base,
                username: c.username.as_deref().unwrap_or_default(),
                password: &c.secret,
            };
            for cal in &c.calendars {
                let list = dav
                    .events(&cal.1, &cal.0.to_string(), from, to, budget)
                    .await?;
                out.extend(shown_in(list, cal));
            }
        }
        "ics" => {
            let url = Url::parse(&c.secret).map_err(|e| ProviderError::Failed(e.to_string()))?;
            let text = providers::feed(&state.calendars().http, &url).await?;
            let prefixes = c.calendars.iter().map(|cal| cal.0.to_string()).collect();
            let lists = providers::feed_events(text, prefixes, from, to, budget).await?;
            for (cal, list) in c.calendars.iter().zip(lists) {
                out.extend(shown_in(list, cal));
            }
        }
        _ => {}
    }
    Ok(out)
}

// ---- Changing what's connected -----------------------------------------------------------------

#[derive(Deserialize)]
struct CalendarChange {
    shown: bool,
}

/// `PATCH /api/v1/calendars/shown/{calendar}`: shows or hides one calendar.
async fn change_calendar(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(calendar): Path<Uuid>,
    Json(body): Json<CalendarChange>,
) -> Result<Json<serde_json::Value>, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let done = sqlx::query("UPDATE calendars SET shown = $3 WHERE id = $1 AND user_id = $2")
        .bind(calendar)
        .bind(user)
        .bind(body.shown)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if done.rows_affected() == 0 {
        return Err(AskError::NotFound);
    }
    state.calendars().forget_events(user);
    Ok(Json(json!({ "shown": body.shown })))
}

/// `DELETE /api/v1/calendars/accounts/{account}`: disconnects it, forgetting its sign-in.
async fn remove_account(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(account): Path<Uuid>,
) -> Result<StatusCode, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let done = sqlx::query("DELETE FROM calendar_accounts WHERE id = $1 AND user_id = $2")
        .bind(account)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if done.rows_affected() == 0 {
        return Err(AskError::NotFound);
    }
    lock(&state.calendars().tokens).remove(&account);
    state.calendars().forget_events(user);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/calendars/accounts/{account}/refresh`: looks for calendars added or removed at
/// the provider since. New ones show; ones gone are forgotten.
async fn refresh_account(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(account): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AskError> {
    on(&state)?;
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let uid = *auth.user.as_uuid();
    let c = load_one(&state, auth.user, account).await?;
    let found = match c.kind.as_str() {
        "google" | "microsoft" => {
            let token = access_token(&state, c.id, &c.kind, &c.secret)
                .await
                .map_err(provider_error)?;
            let api = &state.calendars().api;
            let base = app(&state, &c.kind)?.api;
            if c.kind == "google" {
                providers::google_calendars(api, &base, &token).await
            } else {
                providers::microsoft_calendars(api, &base, &token).await
            }
            .map_err(provider_error)?
        }
        "caldav" => {
            let base = Url::parse(c.url.as_deref().unwrap_or_default())
                .map_err(|e| AskError::Internal(e.into()))?;
            providers::Dav {
                http: &state.calendars().http,
                base,
                username: c.username.as_deref().unwrap_or_default(),
                password: &c.secret,
            }
            .calendars()
            .await
            .map_err(provider_error)?
        }
        _ => return Ok(Json(json!({ "ok": true }))),
    };
    let mut tx = state.db().as_user(auth.user).await?;
    let remotes: Vec<String> = found.iter().map(|f| f.remote.clone()).collect();
    sqlx::query("DELETE FROM calendars WHERE account_id = $1 AND NOT (remote = ANY($2))")
        .bind(account)
        .bind(&remotes)
        .execute(&mut *tx)
        .await?;
    for (i, f) in found.iter().enumerate() {
        sqlx::query(
            "INSERT INTO calendars (id, account_id, user_id, remote, name, color, position)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (account_id, remote) DO UPDATE
             SET name = EXCLUDED.name, color = EXCLUDED.color, position = EXCLUDED.position",
        )
        .bind(Uuid::now_v7())
        .bind(account)
        .bind(uid)
        .bind(&f.remote)
        .bind(&f.name)
        .bind(&f.color)
        .bind(i32::try_from(i).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE calendar_accounts SET problem = NULL, updated_at = now() WHERE id = $1")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    state.calendars().forget_events(uid);
    Ok(Json(json!({ "ok": true })))
}

async fn load_one(state: &AppState, user: UserId, account: Uuid) -> Result<Connection, AskError> {
    let uid = *user.as_uuid();
    let mut tx = state.db().as_user(user).await?;
    type Row = (String, String, Option<String>, Option<String>, Vec<u8>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT kind, name, url, username, secret FROM calendar_accounts
         WHERE id = $1 AND user_id = $2",
    )
    .bind(account)
    .bind(uid)
    .fetch_optional(&mut *tx)
    .await?;
    let (kind, name, url, username, sealed) = row.ok_or(AskError::NotFound)?;
    let secret = open(state, &mut tx, uid, &kind, account, &sealed).await?;
    tx.commit().await?;
    Ok(Connection {
        id: account,
        kind,
        name,
        url,
        username,
        secret,
        calendars: Vec::new(),
    })
}
