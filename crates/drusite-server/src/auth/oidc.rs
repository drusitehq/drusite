// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sign-in with any OIDC provider (Authentik, Google, Keycloak, …), with the openidconnect
//! crate checking the ID token: signature, issuer, audience, expiry and nonce.
//!
//! What a sign-in may do is deliberate about `email_verified`:
//! - An account is found by (provider, subject), never by email.
//! - A first sign-in joins an existing account with the same email only if the provider is
//!   configured to (`link_by_verified_email`), says it verified the email, and the existing
//!   account's email is verified too. Otherwise a provider that lets anyone claim any email,
//!   or an attacker who signed up here with your email first, could take an account over.
//! - `allowed_email_domains` counts only verified emails, and `allowed_groups` is checked at
//!   every sign-in, not just the first.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration as StdDuration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Router, routing::get};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use openidconnect::core::{
    CoreAuthenticationFlow, CoreClient, CoreErrorResponseType, CoreJwsSigningAlgorithm,
    CoreProviderMetadata,
};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, IssuerUrl, JsonWebKey as _, Nonce,
    OAuth2TokenResponse as _, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RefreshToken,
    RequestTokenError, Scope, TokenResponse as _,
};
use serde::{Deserialize, Serialize};
use time::Duration;
use uuid::Uuid;

use super::error::{AuthError, AuthResult};
use super::login::next_url;
use super::pages::message_page;
use super::session::{self, Method};
use super::users;
use crate::app::AppState;
use crate::config::OidcProviderConfig;
use drusite_model::UserId;

const KIND: &str = "oidc";
const TTL: Duration = Duration::minutes(10);
const BINDING_COOKIE: &str = "drusite_oidc";
/// How long provider metadata (and its signing keys) is kept before it's fetched again.
const METADATA_TTL: StdDuration = StdDuration::from_secs(600);

/// Under `/api/v1/auth/oidc`. A provider that isn't configured or is off answers 404.
pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/{provider}/start", get(start))
        .route("/{provider}/callback", get(callback))
}

/// The path a provider sends the browser back to.
pub(super) fn callback_path(id: &str) -> String {
    format!("{}/{id}/callback", super::OIDC_PATH)
}

/// Provider metadata, fetched by discovery and kept for a while, and the HTTP client that
/// talks to providers: no redirects (a provider must answer directly), and a timeout.
#[derive(Debug)]
pub(super) struct Providers {
    http: reqwest::Client,
    cache: RwLock<HashMap<String, (Instant, CoreProviderMetadata)>>,
}

/// openidconnect's HTTP client, on this crate's reqwest.
#[derive(Debug, Clone)]
struct OidcHttp(reqwest::Client);

impl<'c> openidconnect::AsyncHttpClient<'c> for OidcHttp {
    type Error = HttpError;
    type Future = std::pin::Pin<
        Box<dyn Future<Output = Result<openidconnect::HttpResponse, HttpError>> + Send + 'c>,
    >;

    fn call(&'c self, request: openidconnect::HttpRequest) -> Self::Future {
        let client = self.0.clone();
        Box::pin(async move {
            let request = reqwest::Request::try_from(request)?;
            let response = client.execute(request).await?;
            let mut out = http::Response::builder().status(response.status());
            for (name, value) in response.headers() {
                out = out.header(name, value);
            }
            let body = response.bytes().await?.to_vec();
            Ok(out.body(body).unwrap_or_default())
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub(super) struct HttpError(#[from] reqwest::Error);

impl Providers {
    pub(super) fn new() -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(StdDuration::from_secs(10))
                .build()?,
            cache: RwLock::default(),
        })
    }

    fn client(&self) -> OidcHttp {
        OidcHttp(self.http.clone())
    }

    async fn metadata(
        &self,
        id: &str,
        config: &OidcProviderConfig,
        refresh: bool,
    ) -> AuthResult<CoreProviderMetadata> {
        let cached = self
            .cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(id)
            .filter(|(at, _)| !refresh && at.elapsed() < METADATA_TTL)
            .map(|(_, m)| m.clone());
        if let Some(metadata) = cached {
            return Ok(metadata);
        }
        let issuer = IssuerUrl::new(config.issuer.clone()).map_err(AuthError::internal)?;
        let metadata = CoreProviderMetadata::discover_async(issuer, &self.client())
            .await
            .map_err(|e| AuthError::internal(anyhow::anyhow!("OIDC discovery for {id}: {e}")))?;
        self.cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned(), (Instant::now(), metadata.clone()));
        Ok(metadata)
    }
}

fn provider<'a>(state: &'a AppState, id: &str) -> AuthResult<&'a OidcProviderConfig> {
    state
        .config()
        .auth
        .oidc
        .get(id)
        .filter(|p| p.enabled)
        .ok_or(AuthError::NotFound)
}

fn redirect_url(state: &AppState, id: &str) -> AuthResult<RedirectUrl> {
    RedirectUrl::new(format!(
        "{}{}",
        state.config().public_url.origin().ascii_serialization(),
        callback_path(id)
    ))
    .map_err(AuthError::internal)
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    provider: String,
    nonce: String,
    verifier: String,
    request: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
pub(super) struct StartQuery {
    request: Option<Uuid>,
}

async fn start(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<StartQuery>,
) -> Response {
    match start_inner(&state, &id, q).await {
        Ok(r) => r,
        Err(e) => failure_page(&e),
    }
}

async fn start_inner(state: &AppState, id: &str, q: StartQuery) -> AuthResult<Response> {
    let config = provider(state, id)?;
    let metadata = state.auth().providers.metadata(id, config, false).await?;
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id.clone()),
        config
            .client_secret
            .as_ref()
            .map(|s| ClientSecret::new(s.expose().to_owned())),
    )
    .set_redirect_uri(redirect_url(state, id)?);
    let (pkce, verifier) = PkceCodeChallenge::new_random_sha256();
    let nonce = Nonce::new_random();
    // A random value in a cookie ties the callback to this browser, so nobody can send you a
    // callback link that signs you in to their account.
    let binding = URL_SAFE_NO_PAD.encode(crate::crypto::random_bytes::<32>()?.as_ref());
    let challenge = session::put_challenge(
        state,
        KIND,
        &Pending {
            provider: id.to_owned(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
            request: q.request,
        },
        Some(&binding),
        TTL,
    )
    .await?;
    let mut request = client.authorize_url(
        CoreAuthenticationFlow::AuthorizationCode,
        move || CsrfToken::new(challenge.to_string()),
        move || nonce,
    );
    for scope in config.scopes.iter().filter(|s| *s != "openid") {
        request = request.add_scope(Scope::new(scope.clone()));
    }
    let (url, _, _) = request.set_pkce_challenge(pkce).url();
    let cookie = session::cookie(
        state,
        BINDING_COOKIE,
        &binding,
        super::OIDC_PATH,
        TTL.whole_seconds(),
    );
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to(url.as_str())).into_response())
}

#[derive(Debug, Deserialize)]
pub(super) struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn callback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Query<CallbackQuery>,
) -> Response {
    let clear = session::cookie(&state, BINDING_COOKIE, "", super::OIDC_PATH, 0);
    let mut response = match callback_inner(&state, &id, &headers, q).await {
        Ok(r) => r,
        Err(e) => failure_page(&e),
    };
    response.headers_mut().append(header::SET_COOKIE, clear);
    response
}

/// What the ID token says about the person.
struct Person {
    subject: String,
    email: Option<String>,
    email_verified: bool,
    name: String,
    groups: Vec<String>,
    /// Whether the groups claim was there (`present`), absent (`missing`), or too long to send
    /// and couldn't be fetched (`overage`).
    claim: &'static str,
    /// The provider's refresh token, when groups are to be read again later.
    refresh: Option<String>,
    /// The provider's session (`sid`), which a back-channel logout may name instead of `sub`.
    session: Option<String>,
}

impl std::fmt::Debug for Person {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Person")
            .field("subject", &self.subject)
            .field("email", &self.email)
            .field("groups", &self.groups.len())
            .field("claim", &self.claim)
            .field("refresh", &self.refresh.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

async fn callback_inner(
    state: &AppState,
    id: &str,
    headers: &HeaderMap,
    q: CallbackQuery,
) -> AuthResult<Response> {
    if let Some(error) = q.error {
        tracing::info!(provider = id, %error, "OIDC provider returned an error");
        return Err(AuthError::Forbidden(
            "provider_refused",
            "the sign-in was cancelled or refused at the provider",
        ));
    }
    let (Some(code), Some(challenge)) = (q.code, q.state.and_then(|s| s.parse::<Uuid>().ok()))
    else {
        return Err(AuthError::bad(
            "bad_callback",
            "the provider's answer is incomplete",
        ));
    };
    let binding = session::read_cookie(headers, BINDING_COOKIE);
    let pending: Pending = session::take_challenge(state, challenge, KIND, binding).await?;
    if pending.provider != id {
        return Err(AuthError::bad(
            "bad_callback",
            "this answer is for another provider",
        ));
    }
    let config = provider(state, id)?;
    let person = exchange(state, id, config, code, &pending).await?;
    let (user, epoch) = find_or_create(state, id, config, &person).await?;
    record_sign_in(state, id, config, &person, user).await?;
    // Roles from groups: a failure here mustn't stop the sign-in; the next read tries again.
    if let Err(error) = crate::groups::apply_user(state, *user.as_uuid()).await {
        tracing::warn!(%user, provider = id, %error, "applying roles from groups at sign-in");
    }
    let cookie = session::start(state, user, epoch, Method::Oidc).await?;
    tracing::info!(%user, provider = id, "signed in");
    Ok((
        [(header::SET_COOKIE, cookie)],
        Redirect::to(&next_url(pending.request)),
    )
        .into_response())
}

async fn exchange(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    code: String,
    pending: &Pending,
) -> AuthResult<Person> {
    let providers = &state.auth().providers;
    let metadata = providers.metadata(id, config, false).await?;
    let userinfo = metadata.userinfo_endpoint().map(|u| u.url().clone());
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id.clone()),
        config
            .client_secret
            .as_ref()
            .map(|s| ClientSecret::new(s.expose().to_owned())),
    )
    .set_redirect_uri(redirect_url(state, id)?);
    let token = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(AuthError::internal)?
        .set_pkce_verifier(PkceCodeVerifier::new(pending.verifier.clone()))
        .request_async(&providers.client())
        .await
        .map_err(|e| {
            tracing::warn!(provider = id, error = %e, "OIDC code exchange failed");
            AuthError::Unauthorized("provider_failed", "the provider didn't accept the sign-in")
        })?;
    let access = token.access_token().secret().clone();
    let refresh = token
        .refresh_token()
        .filter(|_| config.refreshes_groups())
        .map(|r| r.secret().clone());
    let id_token = token.id_token().ok_or(AuthError::Unauthorized(
        "provider_failed",
        "the provider sent no ID token",
    ))?;
    let nonce = Nonce::new(pending.nonce.clone());
    let claims = match id_token.claims(&client.id_token_verifier(), &nonce) {
        Ok(claims) => claims.clone(),
        Err(e) => {
            // Perhaps the provider rotated its keys: fetch them again and retry once.
            tracing::info!(provider = id, error = %e, "ID token didn't verify; refreshing keys");
            let metadata = providers.metadata(id, config, true).await?;
            let client = CoreClient::from_provider_metadata(
                metadata,
                ClientId::new(config.client_id.clone()),
                config
                    .client_secret
                    .as_ref()
                    .map(|s| ClientSecret::new(s.expose().to_owned())),
            );
            id_token
                .claims(&client.id_token_verifier(), &nonce)
                .map_err(|e| {
                    tracing::warn!(provider = id, error = %e, "ID token didn't verify");
                    AuthError::Unauthorized(
                        "provider_failed",
                        "the provider's ID token didn't verify",
                    )
                })?
                .clone()
        }
    };
    // The token verified, so its payload can be read for the claims openidconnect doesn't type.
    let payload = payload_of(&id_token.to_string());
    let subject = claims.subject().as_str().to_owned();
    let (groups, claim) = match read_groups_from(providers, config, &payload, &access).await {
        Some(read) => read,
        // Not in the ID token: some providers send groups only in userinfo.
        None => match &userinfo {
            Some(url) => userinfo_groups(providers, config, url, &access, &subject)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(provider = id, %error, "reading groups from userinfo at sign-in");
                    None
                })
                .unwrap_or((Vec::new(), "missing")),
            None => (Vec::new(), "missing"),
        },
    };
    let name = claims
        .name()
        .and_then(|n| n.get(None))
        .map(|n| n.as_str().to_owned())
        .or_else(|| claims.preferred_username().map(|u| u.as_str().to_owned()))
        .unwrap_or_default();
    Ok(Person {
        subject,
        email: claims.email().map(|e| e.as_str().to_owned()),
        email_verified: claims.email_verified().unwrap_or(false),
        name,
        groups,
        claim,
        refresh,
        session: payload
            .get("sid")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    })
}

/// The JSON payload of a JWT whose signature was already checked.
fn payload_of(jwt: &str) -> serde_json::Value {
    jwt.split('.')
        .nth(1)
        .and_then(|p| URL_SAFE_NO_PAD.decode(p).ok())
        .and_then(|p| serde_json::from_slice(&p).ok())
        .unwrap_or_default()
}

/// The claim `name` in `claims`: the key itself first (`https://example.com/groups`, as Auth0
/// namespaces them), else a dot path (`realm_access.roles` in Keycloak).
fn claim_at<'a>(claims: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    claims.get(name).or_else(|| {
        name.split('.')
            .try_fold(claims, |at, key| at.get(key))
            .filter(|_| name.contains('.'))
    })
}

/// The groups in a claim's value: a list of names, one name, or an object whose keys are the
/// names (Zitadel's roles). Anything else isn't groups.
fn group_names(value: &serde_json::Value) -> Option<Vec<String>> {
    let names: Vec<String> = match value {
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        serde_json::Value::String(one) => vec![one.clone()],
        serde_json::Value::Object(map) => map.keys().cloned().collect(),
        _ => return None,
    };
    let mut names: Vec<String> = names
        .iter()
        .filter_map(|n| crate::groups::clean_group(n).map(str::to_owned))
        .collect();
    names.sort();
    names.dedup();
    Some(names)
}

/// Reads the groups from verified claims (an ID token's, or userinfo's). When the provider
/// says there are too many to send (Entra ID's "overage": `_claim_names` names the claim
/// instead), they're fetched from Microsoft Graph with the access token. `None`: no claim.
async fn read_groups_from(
    providers: &Providers,
    config: &OidcProviderConfig,
    claims: &serde_json::Value,
    access: &str,
) -> Option<(Vec<String>, &'static str)> {
    if config.groups_claim.is_empty() {
        return Some((Vec::new(), "present"));
    }
    if let Some(names) = claim_at(claims, &config.groups_claim).and_then(group_names) {
        return Some((names, "present"));
    }
    let overage = claims
        .get("_claim_names")
        .and_then(|n| n.get(&config.groups_claim))
        .is_some();
    // Graph only answers for Entra ID: another provider's access token never goes there.
    if !overage || !(entra(config) || config.graph_api.is_some()) {
        return None;
    }
    let graph = config
        .graph_api
        .as_deref()
        .unwrap_or("https://graph.microsoft.com");
    match graph_groups(providers, graph, access).await {
        Ok(names) => Some((names, "present")),
        Err(error) => {
            tracing::warn!(%error, "the provider sent too many groups, and Graph didn't list them");
            Some((Vec::new(), "overage"))
        }
    }
}

/// Whether the provider is Microsoft Entra ID (whose overage Graph resolves).
fn entra(config: &OidcProviderConfig) -> bool {
    url::Url::parse(&config.issuer).is_ok_and(|u| {
        matches!(
            u.host_str(),
            Some("login.microsoftonline.com" | "sts.windows.net" | "login.microsoftonline.us")
        )
    })
}

/// The groups in the provider's userinfo for `subject`. `Ok(None)`: no groups claim there (or
/// a signed userinfo, which isn't read).
async fn userinfo_groups(
    providers: &Providers,
    config: &OidcProviderConfig,
    url: &url::Url,
    access: &str,
    subject: &str,
) -> Result<Option<(Vec<String>, &'static str)>, String> {
    let info = providers
        .http
        .get(url.clone())
        .bearer_auth(access)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("userinfo: {e}"))?;
    // A signed userinfo (application/jwt) isn't read: say so rather than guess.
    let Ok(info) = info.json::<serde_json::Value>().await else {
        return Ok(None);
    };
    if info.get("sub").and_then(|s| s.as_str()) != Some(subject) {
        return Err("userinfo is for someone else".into());
    }
    Ok(read_groups_from(providers, config, &info, access).await)
}

/// The groups of the signed-in person at Microsoft Graph, as object IDs (what Entra's groups
/// claim holds too). Needs `GroupMember.Read.All` for the app.
async fn graph_groups(
    providers: &Providers,
    graph: &str,
    access: &str,
) -> anyhow::Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Page {
        value: Vec<String>,
    }
    let page: Page = providers
        .http
        .post(format!(
            "{}/v1.0/me/getMemberObjects",
            graph.trim_end_matches('/')
        ))
        .bearer_auth(access)
        .json(&serde_json::json!({ "securityEnabledOnly": false }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(group_names(&serde_json::json!(page.value)).unwrap_or_default())
}

fn email_domain_allowed(config: &OidcProviderConfig, person: &Person) -> bool {
    if config.allowed_email_domains.is_empty() {
        return true;
    }
    let Some(email) = person.email.as_deref().filter(|_| person.email_verified) else {
        return false;
    };
    let domain = email.rsplit_once('@').map(|(_, d)| d.to_lowercase());
    domain.is_some_and(|d| {
        config
            .allowed_email_domains
            .iter()
            .any(|allowed| allowed.trim_start_matches('@').eq_ignore_ascii_case(&d))
    })
}

/// The account to sign in to, and its epoch from when that was decided.
async fn find_or_create(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    person: &Person,
) -> AuthResult<(UserId, i64)> {
    if !config.allowed_groups.is_empty()
        && !person
            .groups
            .iter()
            .any(|g| config.allowed_groups.contains(g))
    {
        return Err(AuthError::Forbidden(
            "not_allowed",
            "your account at the provider isn't in a group allowed to use this server",
        ));
    }
    if !email_domain_allowed(config, person) {
        return Err(AuthError::Forbidden(
            "not_allowed",
            "your email address isn't one allowed to use this server",
        ));
    }

    let known: Option<(Uuid, i64)> = sqlx::query_as(
        "UPDATE oidc_identities i SET last_login_at = now(), email = $3
         FROM users u
         WHERE i.provider = $1 AND i.subject = $2 AND u.id = i.user_id
         RETURNING i.user_id, u.sign_in_epoch",
    )
    .bind(id)
    .bind(&person.subject)
    .bind(&person.email)
    .fetch_optional(state.db().pool())
    .await?;
    let (user, epoch) = if let Some((user, epoch)) = known {
        (UserId::from_uuid(user), epoch)
    } else {
        let existing = match &person.email {
            Some(email) => users::by_email(state, email).await?,
            None => None,
        };
        // The account this provider's SCIM client made or linked for this verified email: it's
        // this person's, as the provider said so.
        let provisioned = match person.email.as_deref() {
            Some(email) if config.scim && person.email_verified => {
                super::scim::linked_account(state, id, email).await?
            }
            _ => None,
        };
        let joined = match existing {
            Some(account) if provisioned == Some(*account.id.as_uuid()) => Some(account),
            Some(account)
                if config.link_by_verified_email
                    && person.email_verified
                    && account.email_verified =>
            {
                Some(account)
            }
            Some(_) => {
                return Err(AuthError::Forbidden(
                    "account_exists",
                    "an account with your email already exists. Sign in to it another way; \
                     this provider can't be joined to it automatically",
                ));
            }
            // An invitation lets a verified email in even where the provider doesn't make
            // accounts by itself (its other rules, domains and groups, were checked above).
            None if config.auto_create
                || (person.email_verified
                    && match person.email.as_deref() {
                        Some(e) => crate::members::invited(state, e).await,
                        None => false,
                    }) =>
            {
                None
            }
            None => {
                return Err(AuthError::Forbidden(
                    "no_account",
                    "there's no account for you on this server; ask its administrator",
                ));
            }
        };
        let mut tx = state.db().pool().begin().await?;
        let account = match joined {
            Some(account) => {
                users::hold(&mut tx, account.id, account.epoch).await?;
                account
            }
            None => {
                let email = person.email.as_deref().ok_or(AuthError::Forbidden(
                    "no_email",
                    "the provider didn't share your email address, which a new account needs",
                ))?;
                let email = users::normalize_email(email)?;
                let verified = person.email_verified;
                users::create_in(&mut tx, UserId::new(), &email, &person.name, verified).await?
            }
        };
        let user = account.id;
        let inserted = sqlx::query(
            "INSERT INTO oidc_identities (provider, subject, user_id, email)
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(&person.subject)
        .bind(user.as_uuid())
        .bind(&person.email)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        if inserted.rows_affected() == 1 {
            tracing::info!(%user, provider = id, "OIDC identity added to account");
        }
        (user, account.epoch)
    };
    if users::by_id(state, user).await?.is_none_or(|a| a.disabled) {
        return Err(AuthError::Forbidden("disabled", "this account is disabled"));
    }
    if config.scim && super::scim::deactivated_at(state, id, *user.as_uuid()).await? {
        return Err(AuthError::Forbidden(
            "deactivated",
            "your account was deactivated at the sign-in provider",
        ));
    }
    Ok((user, epoch))
}

// ---------------------------------------------------------------------------------------------
// Groups, kept and read again (DRU-13)

/// What sealed a provider's refresh token is bound to: that provider and subject.
fn refresh_context(provider: &str, subject: &str) -> Vec<u8> {
    let mut c = b"drusite oidc refresh\0".to_vec();
    c.extend_from_slice(provider.as_bytes());
    c.push(0);
    c.extend_from_slice(subject.as_bytes());
    c
}

/// At most [`crate::groups::MAX_GROUPS`] groups, keeping first those that matter here: mapped,
/// opened to someone, or named in the provider's settings.
async fn trim_groups(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    mut groups: Vec<String>,
) -> Result<Vec<String>, AuthError> {
    if groups.len() <= crate::groups::MAX_GROUPS {
        return Ok(groups);
    }
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    let used: Vec<String> = sqlx::query_scalar(
        "SELECT group_name FROM group_mappings WHERE provider = $1 AND group_name = ANY($2)
         UNION SELECT group_name FROM idp_group_grants WHERE provider = $1 AND group_name = ANY($2)",
    )
    .bind(id)
    .bind(&groups)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    let matters = |g: &String| {
        used.contains(g) || config.admin_groups.contains(g) || config.allowed_groups.contains(g)
    };
    groups.sort_by_key(|g| !matters(g));
    groups.truncate(crate::groups::MAX_GROUPS);
    groups.sort();
    Ok(groups)
}

/// Keeps what a sign-in said about groups, and the refresh token to read them again with.
async fn record_sign_in(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    person: &Person,
    user: UserId,
) -> AuthResult<()> {
    let groups = trim_groups(state, id, config, person.groups.clone()).await?;
    // A token that can't be sealed isn't kept: groups are then read at sign-in only, and the
    // sign-in goes on.
    let sealed = reseal(
        state,
        id,
        &person.subject,
        *user.as_uuid(),
        person.refresh.as_deref(),
    )
    .await
    .unwrap_or_else(|error| {
        tracing::warn!(%error, provider = id, "couldn't keep the provider's refresh token");
        None
    });
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    // No claim (or too many groups, unlisted) isn't "no groups": the last ones read are kept,
    // so a provider's hiccup never takes anyone out of a workspace.
    sqlx::query(
        "UPDATE oidc_identities SET groups = CASE WHEN $4 = 'present' THEN $3 ELSE groups END,
             groups_read_at = now(), groups_claim = $4, groups_pending = true, session_id = $7,
             refresh_sealed = $5,
             refresh_due_at = CASE WHEN $5::bytea IS NULL THEN NULL
                                   ELSE now() + make_interval(mins => $6) END,
             refresh_claimed_until = NULL, refresh_error = NULL, refresh_failed_at = NULL
         WHERE provider = $1 AND subject = $2",
    )
    .bind(id)
    .bind(&person.subject)
    .bind(&groups)
    .bind(person.claim)
    .bind(sealed)
    .bind(i32::try_from(config.refresh_groups_minutes).unwrap_or(60))
    .bind(&person.session)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    Ok(())
}

/// How long to wait after a failed read before trying again.
fn retry_minutes(config: &OidcProviderConfig) -> i32 {
    i32::try_from(config.refresh_groups_minutes.clamp(1, 15)).unwrap_or(15)
}

/// Reads again the groups of every account due, with the provider's refresh token. Any node
/// may run it: each account is claimed for a few minutes. Returns how many were read.
pub async fn refresh_groups(state: &AppState) -> anyhow::Result<usize> {
    let mut done = 0;
    // Enough per run that a large server keeps up, and the worker's other jobs still get a turn.
    while done < 5000 {
        let due = claim(state, None).await?;
        if due.is_empty() {
            break;
        }
        done += due.len();
        read_claimed(state, due).await;
    }
    Ok(done)
}

/// Reads `user`'s groups again now, at every provider that keeps a refresh token for them
/// (an admin asked). An account another node is reading already is left to it.
pub async fn refresh_user(state: &AppState, user: Uuid) -> anyhow::Result<usize> {
    let due = claim(state, Some(user)).await?;
    let n = due.len();
    read_claimed(state, due).await;
    Ok(n)
}

type Claimed = (String, String, Uuid, Vec<u8>);

/// Claims accounts to read (those due, or all of `user`'s) for a few minutes, so no other node
/// uses the same refresh token meanwhile: a provider that rotates them would refuse the second
/// use, and the person would be signed out.
async fn claim(state: &AppState, user: Option<Uuid>) -> anyhow::Result<Vec<Claimed>> {
    // Two queries, not one with a condition, so each uses its index.
    const DUE: &str = "UPDATE oidc_identities
         SET refresh_claimed_until = now() + interval '10 minutes',
             refresh_due_at = greatest(refresh_due_at, now() + interval '10 minutes')
         WHERE (provider, subject) IN (
             SELECT provider, subject FROM oidc_identities
             WHERE refresh_sealed IS NOT NULL AND $1::uuid IS NULL AND refresh_due_at <= now()
               AND (refresh_claimed_until IS NULL OR refresh_claimed_until < now())
             ORDER BY refresh_due_at LIMIT 50 FOR UPDATE SKIP LOCKED)
         RETURNING provider, subject, user_id, refresh_sealed";
    const ONE: &str = "UPDATE oidc_identities
         SET refresh_claimed_until = now() + interval '10 minutes',
             refresh_due_at = greatest(refresh_due_at, now() + interval '10 minutes')
         WHERE (provider, subject) IN (
             SELECT provider, subject FROM oidc_identities
             WHERE refresh_sealed IS NOT NULL AND user_id = $1
               AND (refresh_claimed_until IS NULL OR refresh_claimed_until < now())
             FOR UPDATE SKIP LOCKED)
         RETURNING provider, subject, user_id, refresh_sealed";
    let mut tx = state.db().as_system().await?;
    let due: Vec<Claimed> = sqlx::query_as(if user.is_some() { ONE } else { DUE })
        .bind(user)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(due)
}

async fn read_claimed(state: &AppState, due: Vec<Claimed>) {
    futures_util::future::join_all(due.into_iter().map(
        |(provider, subject, user, sealed)| async move {
            if let Err(error) = refresh_one(state, &provider, &subject, user, &sealed).await {
                tracing::warn!(%error, %user, provider, "reading groups again");
            }
        },
    ))
    .await;
}

/// What one refresh came to.
enum Read {
    /// The provider answered with groups (or with none, said so).
    Groups(Vec<String>, &'static str, Option<String>),
    /// The provider answered, but neither its ID token nor userinfo had the groups claim: the
    /// groups stay as they were, and admins see why.
    NoClaim(Option<String>),
    /// The provider refused the refresh token: the account was disabled or deleted there, or
    /// its access to Drusite was revoked.
    Refused(String),
    /// Couldn't ask (the provider is down, say): nothing changes; try again soon. A refresh
    /// token the provider rotated before the failure is still kept.
    Failed(String, Option<String>),
}

async fn refresh_one(
    state: &AppState,
    id: &str,
    subject: &str,
    user: Uuid,
    sealed: &[u8],
) -> anyhow::Result<()> {
    let Some(config) = state
        .config()
        .auth
        .oidc
        .get(id)
        .filter(|c| c.enabled && c.refreshes_groups())
    else {
        // The provider is off or no longer reads groups again: forget its token.
        sqlx::query(
            "UPDATE oidc_identities SET refresh_sealed = NULL, refresh_due_at = NULL,
                 refresh_claimed_until = NULL
             WHERE provider = $1 AND subject = $2",
        )
        .bind(id)
        .bind(subject)
        .execute(state.db().pool())
        .await?;
        return Ok(());
    };
    let token = {
        let mut tx = state.db().as_system().await?;
        let plain = state
            .ai()
            .account_keys
            .open_secret(
                state.keys().source(),
                &mut tx,
                user,
                &refresh_context(id, subject),
                sealed,
            )
            .await?;
        tx.commit().await?;
        zeroize::Zeroizing::new(String::from_utf8_lossy(&plain).into_owned())
    };
    let mut read = ask_again(state, id, config, subject, &token).await;
    let minutes = i32::try_from(config.refresh_groups_minutes).unwrap_or(60);
    // A rotated refresh token is kept before anything else can fail: losing it would sign the
    // person out at the next read, when the provider refuses the old one.
    if let Read::Groups(_, _, rotated) | Read::NoClaim(rotated) | Read::Failed(_, rotated) =
        &mut read
        && let Some(sealed) = reseal(state, id, subject, user, rotated.take().as_deref()).await?
    {
        sqlx::query(
            "UPDATE oidc_identities SET refresh_sealed = $3 WHERE provider = $1 AND subject = $2",
        )
        .bind(id)
        .bind(subject)
        .bind(sealed)
        .execute(state.db().pool())
        .await?;
    }
    // Too many groups to send, and Graph didn't list them: a failure to read, not "no groups",
    // so nobody is signed out over it.
    if matches!(&read, Read::Groups(_, "overage", _)) {
        read = Read::NoClaim(None);
    }
    match read {
        Read::Groups(groups, claim, _) => {
            let groups = trim_groups(state, id, config, groups)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let allowed = config.allowed_groups.is_empty()
                || groups.iter().any(|g| config.allowed_groups.contains(g));
            // Changed groups are applied by the worker (`groups::run_pending`), which retries.
            sqlx::query(
                "UPDATE oidc_identities SET groups = $3, groups_read_at = now(), groups_claim = $4,
                     groups_pending = groups_pending OR groups IS DISTINCT FROM $3,
                     refresh_due_at = now() + make_interval(mins => $5),
                     refresh_claimed_until = NULL, refresh_error = NULL, refresh_failed_at = NULL
                 WHERE provider = $1 AND subject = $2",
            )
            .bind(id)
            .bind(subject)
            .bind(&groups)
            .bind(claim)
            .bind(minutes)
            .execute(state.db().pool())
            .await?;
            if !allowed {
                // Out of every group allowed to sign in: signed out now, not at the next sign-in.
                lapse(
                    state,
                    id,
                    subject,
                    user,
                    "no longer in a group allowed to sign in",
                )
                .await?;
            }
        }
        Read::NoClaim(_) => {
            sqlx::query(
                "UPDATE oidc_identities SET refresh_due_at = now() + make_interval(mins => $3),
                     refresh_claimed_until = NULL, refresh_error = $4, refresh_failed_at = now()
                 WHERE provider = $1 AND subject = $2",
            )
            .bind(id)
            .bind(subject)
            .bind(minutes)
            .bind(
                "the provider's answer to a refresh had no groups claim, in its ID token or \
                 userinfo; the groups from the last sign-in are kept",
            )
            .execute(state.db().pool())
            .await?;
        }
        Read::Refused(why) => lapse(state, id, subject, user, &why).await?,
        Read::Failed(why, _) => {
            sqlx::query(
                "UPDATE oidc_identities SET refresh_due_at = now() + make_interval(mins => $3),
                     refresh_claimed_until = NULL, refresh_error = $4, refresh_failed_at = now()
                 WHERE provider = $1 AND subject = $2",
            )
            .bind(id)
            .bind(subject)
            .bind(retry_minutes(config))
            .bind(&why)
            .execute(state.db().pool())
            .await?;
        }
    }
    Ok(())
}

/// A provider's new refresh token (they rotate), sealed; `None` keeps the old one.
async fn reseal(
    state: &AppState,
    id: &str,
    subject: &str,
    user: Uuid,
    rotated: Option<&str>,
) -> anyhow::Result<Option<Vec<u8>>> {
    let Some(token) = rotated else {
        return Ok(None);
    };
    let mut tx = state.db().as_system().await?;
    let sealed = state
        .ai()
        .account_keys
        .seal_secret(
            state.keys().source(),
            &mut tx,
            user,
            &refresh_context(id, subject),
            token.as_bytes(),
        )
        .await?;
    tx.commit().await?;
    Ok(Some(sealed))
}

/// Asks the provider again: a refresh, then the groups from the new ID token, or from userinfo
/// when the answer has none.
async fn ask_again(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    subject: &str,
    token: &str,
) -> Read {
    let providers = &state.auth().providers;
    let metadata = match providers.metadata(id, config, false).await {
        Ok(m) => m,
        Err(e) => return Read::Failed(format!("discovery: {e}"), None),
    };
    let userinfo = metadata.userinfo_endpoint().map(|u| u.url().clone());
    let client = CoreClient::from_provider_metadata(
        metadata,
        ClientId::new(config.client_id.clone()),
        config
            .client_secret
            .as_ref()
            .map(|s| ClientSecret::new(s.expose().to_owned())),
    );
    let refresh = RefreshToken::new(token.to_owned());
    let request = match client.exchange_refresh_token(&refresh) {
        Ok(r) => r,
        Err(e) => {
            return Read::Failed(format!("the provider has no token endpoint: {e}"), None);
        }
    };
    let answer = match request.request_async(&providers.client()).await {
        Ok(a) => a,
        Err(RequestTokenError::ServerResponse(r))
            if *r.error() == CoreErrorResponseType::InvalidGrant =>
        {
            return Read::Refused(
                "the provider refused the refresh token (the account was disabled or deleted \
                 there, or its access was revoked)"
                    .to_owned(),
            );
        }
        Err(e) => return Read::Failed(format!("refresh: {e}"), None),
    };
    let rotated = answer
        .refresh_token()
        .map(|r| r.secret().clone())
        .filter(|r| r != token);
    let access = answer.access_token().secret().clone();
    if let Some(id_token) = answer.id_token() {
        // A refreshed ID token has no nonce to check; its signature, issuer, audience and
        // expiry are checked as at sign-in, and it must be about the same person.
        let verified = id_token
            .claims(&client.id_token_verifier(), |_: Option<&Nonce>| Ok(()))
            .map(|c| c.subject().as_str() == subject);
        match verified {
            Ok(true) => {}
            Ok(false) => {
                return Read::Failed("the refreshed ID token is for someone else".into(), rotated);
            }
            Err(e) => {
                return Read::Failed(
                    format!("the refreshed ID token didn't verify: {e}"),
                    rotated,
                );
            }
        }
        if let Some((groups, claim)) = read_groups_from(
            providers,
            config,
            &payload_of(&id_token.to_string()),
            &access,
        )
        .await
        {
            return Read::Groups(groups, claim, rotated);
        }
    }
    let Some(url) = userinfo else {
        return Read::NoClaim(rotated);
    };
    match userinfo_groups(providers, config, &url, &access, subject).await {
        Ok(Some((groups, claim))) => Read::Groups(groups, claim, rotated),
        Ok(None) => Read::NoClaim(rotated),
        Err(why) => Read::Failed(why, rotated),
    }
}

/// The provider won't vouch for this person any more: its refresh token is forgotten, and
/// every device and browser they're signed in on is signed out. Their groups and memberships
/// stay as last read: a refusal can be a provider's mistake (or an expired token), and taking
/// someone out of a workspace deletes what's theirs there. They can't use any of it without
/// signing in again, which reads their groups afresh.
async fn lapse(
    state: &AppState,
    id: &str,
    subject: &str,
    user: Uuid,
    why: &str,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE oidc_identities SET refresh_sealed = NULL, refresh_due_at = NULL,
             refresh_claimed_until = NULL, refresh_error = $3, refresh_failed_at = now()
         WHERE provider = $1 AND subject = $2",
    )
    .bind(id)
    .bind(subject)
    .bind(why)
    .execute(state.db().pool())
    .await?;
    super::tokens::sign_out_everywhere(state, UserId::from_uuid(user), why)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    tracing::info!(%user, provider = id, why, "signed out: the provider no longer vouches for them");
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Back-channel logout (DRU-14)

#[derive(Debug, Deserialize)]
pub(super) struct LogoutForm {
    logout_token: String,
}

const LOGOUT_EVENT: &str = "http://schemas.openid.net/event/backchannel-logout";
/// How old a logout token may be, and so how long its `jti` is remembered against replay.
const LOGOUT_MAX_AGE_SECS: i64 = 10 * 60;

/// OpenID Connect Back-Channel Logout 1.0: the provider posts a signed logout token when
/// someone signs out there, or an admin ends their sessions; they're signed out of every device
/// and browser here. Answers 200, or 400 with the reason, as the spec asks.
pub(super) async fn backchannel_logout(
    State(state): State<AppState>,
    Path(id): Path<String>,
    axum::Form(form): axum::Form<LogoutForm>,
) -> Response {
    let no_store = [(header::CACHE_CONTROL, "no-store")];
    match logout(&state, &id, &form.logout_token).await {
        Ok(()) => (StatusCode::OK, no_store).into_response(),
        Err(why) => {
            tracing::info!(provider = id, why, "back-channel logout refused");
            (
                StatusCode::BAD_REQUEST,
                no_store,
                axum::Json(serde_json::json!({
                    "error": "invalid_request", "error_description": why,
                })),
            )
                .into_response()
        }
    }
}

async fn logout(state: &AppState, id: &str, token: &str) -> Result<(), String> {
    let config = provider(state, id).map_err(|_| "no such provider".to_owned())?;
    let claims = verify_logout_token(state, id, config, token).await?;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let iat = claims
        .get("iat")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    if (now - iat).abs() > LOGOUT_MAX_AGE_SECS {
        return Err("the logout token is too old (or from the future)".into());
    }
    if claims
        .get("exp")
        .and_then(serde_json::Value::as_i64)
        .is_some_and(|exp| exp < now)
    {
        return Err("the logout token has expired".into());
    }
    if claims.get("iss").and_then(serde_json::Value::as_str) != Some(config.issuer.as_str()) {
        return Err("the logout token is from another issuer".into());
    }
    let audience_ok = match claims.get("aud") {
        Some(serde_json::Value::String(a)) => *a == config.client_id,
        Some(serde_json::Value::Array(list)) => list
            .iter()
            .any(|a| a.as_str() == Some(config.client_id.as_str())),
        _ => false,
    };
    if !audience_ok {
        return Err("the logout token is for another client".into());
    }
    if claims.get("nonce").is_some() {
        return Err("a logout token has no nonce".into());
    }
    if claims
        .get("events")
        .and_then(|e| e.get(LOGOUT_EVENT))
        .is_none_or(|e| !e.is_object())
    {
        return Err("the logout token has no back-channel logout event".into());
    }
    let subject = claims.get("sub").and_then(serde_json::Value::as_str);
    let session = claims.get("sid").and_then(serde_json::Value::as_str);
    if subject.is_none() && session.is_none() {
        return Err("the logout token names neither sub nor sid".into());
    }
    let jti = claims
        .get("jti")
        .and_then(serde_json::Value::as_str)
        .ok_or("the logout token has no jti")?;
    let db = |e: sqlx::Error| {
        tracing::error!(error = %e, "back-channel logout");
        "the server couldn't record it".to_owned()
    };
    let mut tx = state.db().as_system().await.map_err(|e| e.to_string())?;
    sqlx::query("DELETE FROM oidc_logout_tokens WHERE seen_at < now() - make_interval(secs => $1)")
        .bind(i32::try_from(LOGOUT_MAX_AGE_SECS * 2).unwrap_or(i32::MAX))
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let fresh = sqlx::query(
        "INSERT INTO oidc_logout_tokens (provider, jti) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(jti)
    .execute(&mut *tx)
    .await
    .map_err(db)?
    .rows_affected()
        == 1;
    tx.commit().await.map_err(|e| e.to_string())?;
    if !fresh {
        return Err("that logout token was used already".into());
    }
    // By subject; or by the provider's session, which a sign-in recorded.
    let users: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM oidc_identities
         WHERE provider = $1 AND (subject = $2 OR (session_id IS NOT NULL AND session_id = $3))",
    )
    .bind(id)
    .bind(subject)
    .bind(session)
    .fetch_all(state.db().pool())
    .await
    .map_err(db)?;
    for user in users {
        if let Err(e) = super::tokens::sign_out_everywhere(
            state,
            UserId::from_uuid(user),
            "signed out at the sign-in provider",
        )
        .await
        {
            // Not done: forget the token, so the provider's retry is taken.
            if let Ok(mut tx) = state.db().as_system().await {
                let forgot =
                    sqlx::query("DELETE FROM oidc_logout_tokens WHERE provider = $1 AND jti = $2")
                        .bind(id)
                        .bind(jti)
                        .execute(&mut *tx)
                        .await;
                if forgot.is_ok() {
                    tx.commit().await.ok();
                }
            }
            return Err(e.to_string());
        }
        tracing::info!(%user, provider = id, "signed out by the provider (back-channel)");
    }
    Ok(())
}

/// A logout token's claims, once its signature checks out against the provider's keys.
async fn verify_logout_token(
    state: &AppState,
    id: &str,
    config: &OidcProviderConfig,
    token: &str,
) -> Result<serde_json::Value, String> {
    let mut parts = token.split('.');
    let (Some(head), Some(body), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("the logout token isn't a signed JWT".into());
    };
    let decode = |p: &str| {
        URL_SAFE_NO_PAD
            .decode(p)
            .map_err(|_| "the logout token isn't base64url".to_owned())
    };
    let header: serde_json::Value =
        serde_json::from_slice(&decode(head)?).map_err(|_| "its header isn't JSON".to_owned())?;
    let alg: CoreJwsSigningAlgorithm = serde_json::from_value(header["alg"].clone())
        .map_err(|_| "its algorithm isn't one this server checks".to_owned())?;
    if matches!(alg, CoreJwsSigningAlgorithm::None)
        || header["alg"].as_str().is_some_and(|a| a.starts_with("HS"))
    {
        return Err("a logout token must be signed with the provider's key".into());
    }
    let kid = header["kid"].as_str();
    let signature = decode(sig)?;
    let message = format!("{head}.{body}");
    let providers = &state.auth().providers;
    let mut metadata = providers
        .metadata(id, config, false)
        .await
        .map_err(|e| e.to_string())?;
    // A key ID the cached keys don't have: perhaps the provider rotated them. Fetched again at
    // most once a minute per provider, so junk tokens can't make the server hammer it.
    let known = |m: &CoreProviderMetadata| {
        kid.is_none_or(|k| {
            m.jwks()
                .keys()
                .iter()
                .any(|key| key.key_id().is_some_and(|i| i.as_str() == k))
        })
    };
    if !known(&metadata) && keys_refetch_allowed(id) {
        metadata = providers
            .metadata(id, config, true)
            .await
            .map_err(|e| e.to_string())?;
    }
    let verified = metadata.jwks().keys().iter().any(|key| {
        kid.is_none_or(|k| key.key_id().is_some_and(|i| i.as_str() == k))
            && key
                .verify_signature(&alg, message.as_bytes(), &signature)
                .is_ok()
    });
    if verified {
        serde_json::from_slice(&decode(body)?).map_err(|_| "its claims aren't JSON".to_owned())
    } else {
        Err("the logout token's signature didn't verify".into())
    }
}

/// Whether a provider's keys may be fetched again now for a logout token: once a minute each.
fn keys_refetch_allowed(id: &str) -> bool {
    static LAST: std::sync::Mutex<Option<HashMap<String, Instant>>> = std::sync::Mutex::new(None);
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let map = last.get_or_insert_with(HashMap::new);
    if map
        .get(id)
        .is_some_and(|at| at.elapsed() < StdDuration::from_secs(60))
    {
        return false;
    }
    map.insert(id.to_owned(), Instant::now());
    true
}

/// Errors end on a page in the browser: the provider sent it here, not the sign-in page's code.
fn failure_page(error: &AuthError) -> Response {
    let (status, text) = match error {
        AuthError::Forbidden(_, m) | AuthError::Unauthorized(_, m) => {
            (StatusCode::FORBIDDEN, (*m).to_owned())
        }
        AuthError::BadRequest(_, m) => (StatusCode::BAD_REQUEST, m.clone()),
        AuthError::NotFound => (
            StatusCode::NOT_FOUND,
            "There's no such sign-in provider.".to_owned(),
        ),
        other => {
            // Let it log itself.
            let response = AuthError::Internal(anyhow::anyhow!("{other}")).into_response();
            (
                response.status(),
                "Something went wrong on the server. Try again later.".to_owned(),
            )
        }
    };
    (
        status,
        super::pages::security_headers(),
        Html(message_page("Can't sign in", &text)),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(domains: &[&str]) -> OidcProviderConfig {
        OidcProviderConfig {
            enabled: true,
            display_name: "x".into(),
            issuer: "https://idp.example".to_owned(),
            client_id: "c".into(),
            client_secret: None,
            scopes: vec!["openid".into()],
            auto_create: true,
            link_by_verified_email: false,
            allowed_email_domains: domains.iter().map(|d| (*d).to_owned()).collect(),
            allowed_groups: vec![],
            groups_claim: "groups".into(),
            admin_groups: vec![],
            refresh_groups_minutes: 60,
            scim: false,
            graph_api: None,
        }
    }

    fn person(email: &str, verified: bool) -> Person {
        Person {
            subject: "s".into(),
            email: Some(email.into()),
            email_verified: verified,
            name: String::new(),
            groups: vec![],
            claim: "present",
            refresh: None,
            session: None,
        }
    }

    #[test]
    fn groups_are_read_from_lists_paths_and_objects() {
        let claims = serde_json::json!({
            "groups": ["b", "a", "a", "", "x\ny"],
            "https://example.com/groups": ["ns"],
            "realm_access": { "roles": ["kc"] },
            "urn:zitadel:iam:org:project:roles": { "admin": {}, "user": {} },
            "one": "solo",
            "count": 3,
        });
        let read = |name: &str| claim_at(&claims, name).and_then(group_names);
        assert_eq!(
            read("groups"),
            Some(vec!["a".into(), "b".into()]),
            "sorted, deduped, cleaned"
        );
        assert_eq!(read("https://example.com/groups"), Some(vec!["ns".into()]));
        assert_eq!(read("realm_access.roles"), Some(vec!["kc".into()]));
        assert_eq!(
            read("urn:zitadel:iam:org:project:roles"),
            Some(vec!["admin".into(), "user".into()])
        );
        assert_eq!(read("one"), Some(vec!["solo".into()]));
        assert_eq!(read("count"), None, "a number isn't groups");
        assert_eq!(read("absent"), None);
        assert_eq!(read("realm_access.absent"), None);
    }

    #[test]
    fn refresh_tokens_are_kept_only_with_offline_access() {
        let mut c = config(&[]);
        assert!(!c.refreshes_groups(), "no offline_access");
        c.scopes.push("offline_access".into());
        assert!(c.refreshes_groups());
        c.refresh_groups_minutes = 0;
        assert!(!c.refreshes_groups(), "turned off");
        c.refresh_groups_minutes = 60;
        c.groups_claim.clear();
        assert!(!c.refreshes_groups(), "no groups to read");
    }

    #[test]
    fn domains_count_only_verified_emails() {
        let c = config(&["example.com"]);
        assert!(email_domain_allowed(&c, &person("a@EXAMPLE.com", true)));
        assert!(!email_domain_allowed(&c, &person("a@example.com", false)));
        assert!(!email_domain_allowed(
            &c,
            &person("a@example.com.evil", true)
        ));
        assert!(email_domain_allowed(
            &config(&[]),
            &person("a@any.where", false)
        ));
    }
}
