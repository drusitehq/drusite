// SPDX-License-Identifier: AGPL-3.0-or-later

//! SCIM 2.0 provisioning (DRU-14, docs/self-hosting/scim.md, RFC 7643 and 7644).
//!
//! A provider with `scim = true` pushes its accounts and groups to `/scim/v2/<provider>`, with a
//! bearer token a server admin made for it. Groups are known by the ID this server gives them,
//! which a rename keeps, and feed the mappings of `crate::groups` like the groups claim does:
//! a change applies to every workspace within seconds, without anyone signing in.
//!
//! - **Accounts**: a provider's account is linked to the Drusite account with its email, only if
//!   that account's email is verified; otherwise one is made. An account an admin disabled
//!   stays disabled.
//! - **Deactivating** one (`active: false`, or deleting it) signs it out of every device and
//!   takes away what its groups gave; it can't sign in through the provider until it's active.
//! - **Groups**: replacing a group's members changes only what the group gives. Memberships
//!   made in Drusite (an invitation, an owner's choice) are other sources, and stay.
//!
//! Only what the providers send is understood: the core attributes, `eq` filters on the
//! attributes they look accounts and groups up by, and PATCH on `active`, names and `members`.

use std::collections::BTreeSet;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use super::secret::{self, Kind};
use super::{AuthError, Authenticated, users};
use crate::app::AppState;

const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
/// The most resources in one page of a list.
const MAX_PAGE: i64 = 200;
/// The most members one request may set or add: a provider sends a large group in pages.
const MAX_MEMBERS: usize = 20_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/scim/v2/{provider}/ServiceProviderConfig",
            get(service_provider_config),
        )
        .route("/scim/v2/{provider}/ResourceTypes", get(resource_types))
        .route("/scim/v2/{provider}/Schemas", get(schemas))
        .route(
            "/scim/v2/{provider}/Users",
            get(list_users).post(create_user),
        )
        .route(
            "/scim/v2/{provider}/Users/{id}",
            get(get_user)
                .put(replace_user)
                .patch(patch_user)
                .delete(delete_user),
        )
        .route(
            "/scim/v2/{provider}/Groups",
            get(list_groups).post(create_group),
        )
        .route(
            "/scim/v2/{provider}/Groups/{id}",
            get(get_group)
                .put(replace_group)
                .patch(patch_group)
                .delete(delete_group),
        )
        .route(
            "/api/v1/admin/scim/{provider}/tokens",
            get(list_tokens).post(make_token),
        )
        .route(
            "/api/v1/admin/scim/{provider}/tokens/{id}",
            delete(revoke_token),
        )
}

// ---------------------------------------------------------------------------------------------
// Errors and answers

/// An error as SCIM clients expect it (RFC 7644 §3.12).
#[derive(Debug)]
struct ScimError {
    status: StatusCode,
    scim_type: Option<&'static str>,
    detail: String,
}

impl ScimError {
    fn new(status: StatusCode, scim_type: Option<&'static str>, detail: impl Into<String>) -> Self {
        Self {
            status,
            scim_type,
            detail: detail.into(),
        }
    }
    fn bad(scim_type: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, Some(scim_type), detail)
    }
    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, None, "no such resource")
    }
    fn conflict(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, Some("uniqueness"), detail)
    }
}

impl From<sqlx::Error> for ScimError {
    fn from(e: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &e
            && db.is_unique_violation()
        {
            return Self::conflict("that already exists");
        }
        tracing::error!(error = %e, "SCIM request failed");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, None, "internal error")
    }
}

impl From<anyhow::Error> for ScimError {
    fn from(e: anyhow::Error) -> Self {
        tracing::error!(error = %e, "SCIM request failed");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, None, "internal error")
    }
}

impl IntoResponse for ScimError {
    fn into_response(self) -> Response {
        let mut body = json!({
            "schemas": [ERROR_SCHEMA],
            "status": self.status.as_u16().to_string(),
            "detail": self.detail,
        });
        if let Some(t) = self.scim_type {
            body["scimType"] = json!(t);
        }
        scim_json(self.status, &body)
    }
}

fn scim_json(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/scim+json"),
    );
    response
}

type ScimResult = Result<Response, ScimError>;

fn internal(e: impl std::fmt::Display) -> ScimError {
    ScimError::from(anyhow::anyhow!("{e}"))
}

// ---------------------------------------------------------------------------------------------
// Who's asking

/// The provider, if it takes SCIM, and the request's bearer token is one of its live tokens.
async fn client(state: &AppState, provider: &str, headers: &HeaderMap) -> Result<(), ScimError> {
    let on = state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(|c| c.enabled && c.scim);
    if !on {
        return Err(ScimError::not_found());
    }
    let unauthorized = || {
        ScimError::new(
            StatusCode::UNAUTHORIZED,
            None,
            "a valid SCIM token is needed (Authorization: Bearer …)",
        )
    };
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| {
            h.strip_prefix("Bearer ")
                .or_else(|| h.strip_prefix("bearer "))
        })
        .map(str::trim)
        .ok_or_else(unauthorized)?;
    let hash = secret::hash(Kind::Scim, token).ok_or_else(unauthorized)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM scim_tokens WHERE provider = $1 AND token_hash = $2 AND revoked_at IS NULL",
    )
    .bind(provider)
    .bind(&hash[..])
    .fetch_optional(&mut *tx)
    .await?;
    let id = found.ok_or_else(unauthorized)?;
    // Written at most once a minute: a provider's parallel requests don't queue on the row.
    sqlx::query(
        "UPDATE scim_tokens SET last_used_at = now()
         WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

fn base(state: &AppState, provider: &str) -> String {
    format!(
        "{}/scim/v2/{provider}",
        state.config().public_url.as_str().trim_end_matches('/')
    )
}

fn when(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Discovery

async fn service_provider_config(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    Ok(scim_json(
        StatusCode::OK,
        &json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
            "documentationUri": "https://docs.drusite.dev/self-hosting/scim.html",
            "patch": { "supported": true },
            "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
            "filter": { "supported": true, "maxResults": MAX_PAGE },
            "changePassword": { "supported": false },
            "sort": { "supported": false },
            "etag": { "supported": false },
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Bearer token",
                "description": "A token a server admin makes under Settings → Groups",
            }],
            "meta": { "resourceType": "ServiceProviderConfig" },
        }),
    ))
}

async fn resource_types(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let base = base(&state, &provider);
    let types = [
        ("User", "/Users", USER_SCHEMA),
        ("Group", "/Groups", GROUP_SCHEMA),
    ]
    .map(|(name, endpoint, schema)| {
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"],
            "id": name, "name": name, "endpoint": endpoint, "schema": schema,
            "meta": { "resourceType": "ResourceType",
                      "location": format!("{base}/ResourceTypes/{name}") },
        })
    });
    Ok(scim_json(StatusCode::OK, &list(&types, 1, 2)))
}

async fn schemas(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let attr = |name: &str, kind: &str| {
        json!({ "name": name, "type": kind, "multiValued": false, "required": false,
                "mutability": "readWrite", "returned": "default", "uniqueness": "none" })
    };
    let user = json!({
        "id": USER_SCHEMA, "name": "User",
        "attributes": [attr("userName", "string"), attr("displayName", "string"),
                       attr("externalId", "string"), attr("active", "boolean"),
                       { "name": "emails", "type": "complex", "multiValued": true }],
    });
    let group = json!({
        "id": GROUP_SCHEMA, "name": "Group",
        "attributes": [attr("displayName", "string"), attr("externalId", "string"),
                       { "name": "members", "type": "complex", "multiValued": true }],
    });
    Ok(scim_json(StatusCode::OK, &list(&[user, group], 1, 2)))
}

fn list(resources: &[Value], start: i64, total: i64) -> Value {
    json!({
        "schemas": [LIST_SCHEMA],
        "totalResults": total,
        "startIndex": start,
        "itemsPerPage": resources.len(),
        "Resources": resources,
    })
}

// ---------------------------------------------------------------------------------------------
// Reading what a provider sends

/// A boolean as providers send them: `true`, or Entra ID's `"True"`.
fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// An account's attributes as Drusite keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UserFields {
    user_name: String,
    external_id: Option<String>,
    email: String,
    display_name: String,
    active: bool,
}

impl UserFields {
    fn from_resource(body: &Value) -> Result<Self, ScimError> {
        let user_name = text(body.get("userName"))
            .ok_or_else(|| ScimError::bad("invalidValue", "userName is required"))?;
        let emails = body.get("emails").and_then(Value::as_array);
        let email = emails
            .and_then(|list| {
                list.iter()
                    .find(|e| e.get("primary").and_then(as_bool) == Some(true))
                    .or_else(|| list.first())
            })
            .and_then(|e| text(e.get("value")))
            .or_else(|| user_name.contains('@').then(|| user_name.clone()))
            .ok_or_else(|| {
                ScimError::bad(
                    "invalidValue",
                    "an email address is required (emails, or a userName that is one)",
                )
            })?;
        let name = body.get("name");
        let display_name = text(body.get("displayName"))
            .or_else(|| text(name.and_then(|n| n.get("formatted"))))
            .or_else(|| {
                let given = text(name.and_then(|n| n.get("givenName")));
                let family = text(name.and_then(|n| n.get("familyName")));
                match (given, family) {
                    (Some(g), Some(f)) => Some(format!("{g} {f}")),
                    (g, f) => g.or(f),
                }
            })
            .unwrap_or_default();
        Ok(Self {
            user_name,
            external_id: text(body.get("externalId")),
            email: users::normalize_email(&email)
                .map_err(|_| ScimError::bad("invalidValue", "that email address isn't valid"))?,
            display_name,
            active: body.get("active").and_then(as_bool).unwrap_or(true),
        })
    }

    /// Applies one PATCH operation's value at `path` (lower-cased), or a whole object of them.
    fn patch(&mut self, path: Option<&str>, value: &Value, remove: bool) -> Result<(), ScimError> {
        let Some(path) = path else {
            let Value::Object(map) = value else {
                return Err(ScimError::bad(
                    "invalidValue",
                    "an operation without a path needs an object",
                ));
            };
            for (k, v) in map {
                self.patch(Some(&k.to_ascii_lowercase()), v, remove)?;
            }
            return Ok(());
        };
        match path {
            "active" => {
                self.active = as_bool(value)
                    .ok_or_else(|| ScimError::bad("invalidValue", "active is true or false"))?;
            }
            "username" => {
                if let Some(v) = text(Some(value)) {
                    self.user_name = v;
                }
            }
            "displayname" | "name.formatted" => {
                self.display_name = text(Some(value)).unwrap_or_default();
            }
            "externalid" => {
                self.external_id = if remove { None } else { text(Some(value)) };
            }
            p if p == "emails" || p.starts_with("emails[") => {
                let email = match value {
                    Value::Array(list) => list
                        .iter()
                        .find(|e| e.get("primary").and_then(as_bool) == Some(true))
                        .or_else(|| list.first())
                        .and_then(|e| text(e.get("value"))),
                    Value::Object(_) => text(value.get("value")),
                    other => text(Some(other)),
                };
                if let Some(email) = email {
                    self.email = users::normalize_email(&email).map_err(|_| {
                        ScimError::bad("invalidValue", "that email address isn't valid")
                    })?;
                }
            }
            // Attributes Drusite doesn't keep (names' parts, phone numbers, the enterprise
            // extension): accepted and ignored, as providers send what they have.
            _ => {}
        }
        Ok(())
    }
}

/// A PatchOp's operations, as read from the request.
#[derive(Debug)]
struct PatchBody {
    operations: Vec<Operation>,
}

#[derive(Debug)]
struct Operation {
    op: String,
    path: Option<String>,
    value: Value,
}

/// The most operations one PATCH may carry (a provider sends a handful; a group's members go in
/// one operation's value).
const MAX_OPERATIONS: usize = 1000;

/// Reads a PatchOp field by field, each checked for its type, rather than handing the request to
/// a deserializer: only `op`, `path` and `value` are taken, and nothing else in it is kept.
fn patch_body(body: &Value) -> Result<PatchBody, ScimError> {
    if body
        .get("schemas")
        .and_then(Value::as_array)
        .is_some_and(|s| !s.iter().any(|v| v.as_str() == Some(PATCH_SCHEMA)))
    {
        return Err(ScimError::bad("invalidSyntax", "not a PatchOp"));
    }
    let list = body
        .get("Operations")
        .or_else(|| body.get("operations"))
        .and_then(Value::as_array)
        .ok_or_else(|| ScimError::bad("invalidSyntax", "a PatchOp needs Operations"))?;
    if list.len() > MAX_OPERATIONS {
        return Err(ScimError::bad(
            "tooMany",
            format!("at most {MAX_OPERATIONS} operations a request"),
        ));
    }
    let operations = list
        .iter()
        .map(|o| {
            let op = o
                .get("op")
                .and_then(Value::as_str)
                .ok_or_else(|| ScimError::bad("invalidSyntax", "each operation needs an op"))?;
            let path = match o.get("path") {
                None | Some(Value::Null) => None,
                Some(Value::String(p)) => Some(p.clone()),
                Some(_) => return Err(ScimError::bad("invalidPath", "a path is text")),
            };
            Ok(Operation {
                op: op.to_owned(),
                path,
                value: o.get("value").cloned().unwrap_or(Value::Null),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PatchBody { operations })
}

/// `attribute eq "value"`, the one filter providers use to look something up.
fn filter(filter: Option<&str>, allowed: &[&str]) -> Result<Option<(String, String)>, ScimError> {
    let Some(f) = filter.map(str::trim).filter(|f| !f.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        ScimError::bad(
            "invalidFilter",
            "only `attribute eq \"value\"` is understood",
        )
    };
    let mut parts = f.splitn(3, ' ');
    let (attr, op, value) = (
        parts.next().ok_or_else(invalid)?,
        parts.next().ok_or_else(invalid)?,
        parts.next().ok_or_else(invalid)?,
    );
    if !op.eq_ignore_ascii_case("eq") {
        return Err(invalid());
    }
    let attr = attr.to_ascii_lowercase();
    if !allowed.contains(&attr.as_str()) {
        return Err(invalid());
    }
    let value: String = serde_json::from_str(value).map_err(|_| invalid())?;
    Ok(Some((attr, value)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    filter: Option<String>,
    start_index: Option<i64>,
    count: Option<i64>,
    excluded_attributes: Option<String>,
}

impl ListQuery {
    fn page(&self) -> (i64, i64) {
        (
            self.start_index.unwrap_or(1).max(1),
            self.count.unwrap_or(100).clamp(0, MAX_PAGE),
        )
    }
    fn without_members(&self) -> bool {
        self.excluded_attributes.as_deref().is_some_and(|a| {
            a.split(',')
                .any(|a| a.trim().eq_ignore_ascii_case("members"))
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Accounts

type UserRow = (
    Uuid,
    Option<String>,
    String,
    String,
    String,
    bool,
    OffsetDateTime,
    OffsetDateTime,
);

const USER_COLUMNS: &str =
    "id, external_id, user_name, email, display_name, active, created_at, updated_at";

fn user_resource(state: &AppState, provider: &str, row: &UserRow) -> Value {
    let (id, external_id, user_name, email, display_name, active, created, updated) = row;
    let mut v = json!({
        "schemas": [USER_SCHEMA],
        "id": id,
        "userName": user_name,
        "displayName": display_name,
        "name": { "formatted": display_name },
        "emails": [{ "value": email, "primary": true, "type": "work" }],
        "active": active,
        "meta": {
            "resourceType": "User",
            "created": when(*created),
            "lastModified": when(*updated),
            "location": format!("{}/Users/{id}", base(state, provider)),
        },
    });
    if let Some(e) = external_id {
        v["externalId"] = json!(e);
    }
    v
}

async fn user_row(conn: &mut PgConnection, provider: &str, id: Uuid) -> Result<UserRow, ScimError> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM scim_users WHERE provider = $1 AND id = $2 AND NOT deleted"
    )))
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(ScimError::not_found)
}

fn path_id(id: &str) -> Result<Uuid, ScimError> {
    id.parse().map_err(|_| ScimError::not_found())
}

async fn list_users(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let (start, count) = q.page();
    let found = filter(
        q.filter.as_deref(),
        &["username", "externalid", "emails.value", "emails", "id"],
    )?;
    let (condition, value) = match &found {
        None => ("true", String::new()),
        Some((a, v)) => (
            match a.as_str() {
                "username" => "lower(user_name) = lower($2)",
                "externalid" => "external_id = $2",
                "id" => "id::text = $2",
                _ => "lower(email) = lower($2)",
            },
            v.clone(),
        ),
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM scim_users WHERE provider = $1 AND NOT deleted AND {condition}"
    )))
    .bind(&provider)
    .bind(&value)
    .fetch_one(&mut *tx)
    .await?;
    let rows: Vec<UserRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS} FROM scim_users WHERE provider = $1 AND NOT deleted AND {condition}
         ORDER BY created_at, id OFFSET $3 LIMIT $4"
    )))
    .bind(&provider)
    .bind(&value)
    .bind(start - 1)
    .bind(count)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let resources: Vec<Value> = rows
        .iter()
        .map(|r| user_resource(&state, &provider, r))
        .collect();
    Ok(scim_json(StatusCode::OK, &list(&resources, start, total)))
}

async fn get_user(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row = user_row(&mut tx, &provider, id).await?;
    tx.commit().await.map_err(internal)?;
    Ok(scim_json(
        StatusCode::OK,
        &user_resource(&state, &provider, &row),
    ))
}

/// The Drusite account for a provider's new account, and whether this push made it. An
/// existing account with that email is linked only if it already signs in through this
/// provider with that email, or the provider is trusted to link by verified email
/// (`link_by_verified_email`) and the account's email is verified. Otherwise the push is refused:
/// anyone who can give themselves that email at the provider would get the account.
async fn account_for(
    state: &AppState,
    provider: &str,
    fields: &UserFields,
) -> Result<(Uuid, bool), ScimError> {
    let Some(account) = users::by_email(state, &fields.email)
        .await
        .map_err(internal)?
    else {
        return match users::create(state, &fields.email, &fields.display_name, true).await {
            Ok(account) => Ok((*account.id.as_uuid(), true)),
            Err(AuthError::BadRequest("account_exists", _)) => Err(ScimError::conflict(
                "an account with that email was just made",
            )),
            Err(e) => Err(internal(e)),
        };
    };
    let trusted = state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(|c| c.link_by_verified_email);
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let (taken, signs_in_here): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM scim_users WHERE provider = $1 AND user_id = $2),
                EXISTS (SELECT 1 FROM oidc_identities
                        WHERE provider = $1 AND user_id = $2 AND lower(email) = lower($3))",
    )
    .bind(provider)
    .bind(account.id.as_uuid())
    .bind(&fields.email)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    if taken {
        return Err(ScimError::conflict(
            "another of this provider's accounts is linked to that email",
        ));
    }
    if signs_in_here || (trusted && account.email_verified) {
        Ok((*account.id.as_uuid(), false))
    } else {
        Err(ScimError::conflict(
            "a Drusite account has that email and doesn't sign in through this provider, so it \
             isn't linked (link_by_verified_email is off, or its email isn't verified)",
        ))
    }
}

async fn create_user(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let fields = UserFields::from_resource(&body)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let existing: Option<(Uuid, bool, Uuid)> = sqlx::query_as(
        "SELECT id, deleted, user_id FROM scim_users
         WHERE provider = $1 AND lower(user_name) = lower($2)",
    )
    .bind(&provider)
    .bind(&fields.user_name)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let (id, user, revived) = match existing {
        Some((_, false, _)) => {
            return Err(ScimError::conflict("an account with that userName exists"));
        }
        // Deleted at the provider before, and sent again: the same Drusite account, back.
        Some((id, true, user)) => (id, user, true),
        None => {
            let (user, made) = account_for(&state, &provider, &fields).await?;
            let id = Uuid::now_v7();
            let mut tx = state.db().as_system().await.map_err(internal)?;
            sqlx::query(
                "INSERT INTO scim_users (provider, id, user_name, email, active, user_id,
                                         made_account)
                 VALUES ($1, $2, $3, $4, false, $5, $6)",
            )
            .bind(&provider)
            .bind(id)
            .bind(&fields.user_name)
            .bind(&fields.email)
            .bind(user)
            .bind(made)
            .execute(&mut *tx)
            .await?;
            tx.commit().await.map_err(internal)?;
            (id, user, false)
        }
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: UserRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE scim_users SET external_id = $3, user_name = $4, email = $5, display_name = $6,
             active = $7, deleted = false, updated_at = now()
         WHERE provider = $1 AND id = $2 RETURNING {USER_COLUMNS}"
    )))
    .bind(&provider)
    .bind(id)
    .bind(&fields.external_id)
    .bind(&fields.user_name)
    .bind(&fields.email)
    .bind(&fields.display_name)
    .bind(fields.active)
    .fetch_one(&mut *tx)
    .await?;
    if revived {
        pending(&mut tx, &[user]).await?;
    }
    tx.commit().await.map_err(internal)?;
    tracing::info!(provider, %user, "SCIM account linked");
    if !fields.active {
        deactivated(&state, &provider, user).await;
    }
    let mut response = scim_json(StatusCode::CREATED, &user_resource(&state, &provider, &row));
    if let Ok(location) = HeaderValue::from_str(&format!("{}/Users/{id}", base(&state, &provider)))
    {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Saves `fields` over the account `id`, and acts on a change of `active`.
async fn save_user(
    state: &AppState,
    provider: &str,
    id: Uuid,
    change: impl FnOnce(&mut UserFields) -> Result<(), ScimError>,
) -> ScimResult {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let current: Option<(UserRow, Uuid)> = sqlx::query_as::<
        _,
        (
            Uuid,
            Option<String>,
            String,
            String,
            String,
            bool,
            OffsetDateTime,
            OffsetDateTime,
            Uuid,
        ),
    >(sqlx::AssertSqlSafe(format!(
        "SELECT {USER_COLUMNS}, user_id FROM scim_users
             WHERE provider = $1 AND id = $2 AND NOT deleted FOR UPDATE"
    )))
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .map(|r| ((r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7), r.8));
    let (row, user) = current.ok_or_else(ScimError::not_found)?;
    let before = UserFields {
        user_name: row.2.clone(),
        external_id: row.1.clone(),
        email: row.3.clone(),
        display_name: row.4.clone(),
        active: row.5,
    };
    let mut after = before.clone();
    change(&mut after)?;
    let row: UserRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE scim_users SET user_name = $3, external_id = $4, email = $5, display_name = $6,
             active = $7, updated_at = now()
         WHERE provider = $1 AND id = $2 RETURNING {USER_COLUMNS}"
    )))
    .bind(provider)
    .bind(id)
    .bind(&after.user_name)
    .bind(&after.external_id)
    .bind(&after.email)
    .bind(&after.display_name)
    .bind(after.active)
    .fetch_one(&mut *tx)
    .await?;
    if before.active != after.active {
        pending(&mut tx, &[user]).await?;
    }
    tx.commit().await.map_err(internal)?;
    if before.active && !after.active {
        deactivated(state, provider, user).await;
    } else if !before.active && after.active {
        tracing::info!(provider, %user, "SCIM account active again");
        crate::groups::kick_pending(state);
    }
    Ok(scim_json(
        StatusCode::OK,
        &user_resource(state, provider, &row),
    ))
}

async fn replace_user(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let fields = UserFields::from_resource(&body)?;
    // A replace that leaves `active` out doesn't reactivate anyone.
    let keeps_active = body.get("active").is_none();
    save_user(&state, &provider, id, |f| {
        let active = f.active;
        *f = fields;
        if keeps_active {
            f.active = active;
        }
        Ok(())
    })
    .await
}

async fn patch_user(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let patch = patch_body(&body)?;
    save_user(&state, &provider, id, |f| {
        for op in &patch.operations {
            let path = op.path.as_deref().map(str::to_ascii_lowercase);
            match op.op.to_ascii_lowercase().as_str() {
                "add" | "replace" => f.patch(path.as_deref(), &op.value, false)?,
                "remove" => f.patch(path.as_deref(), &Value::Null, true)?,
                _ => {
                    return Err(ScimError::bad(
                        "invalidSyntax",
                        "op is add, replace or remove",
                    ));
                }
            }
        }
        Ok(())
    })
    .await
}

async fn delete_user(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // Kept, inactive, so the person can't sign in through the provider; its group memberships
    // go, and with them what they gave.
    let user: Option<Uuid> = sqlx::query_scalar(
        "UPDATE scim_users SET active = false, deleted = true, updated_at = now()
         WHERE provider = $1 AND id = $2 AND NOT deleted RETURNING user_id",
    )
    .bind(&provider)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let user = user.ok_or_else(ScimError::not_found)?;
    sqlx::query("DELETE FROM scim_group_members WHERE provider = $1 AND member_id = $2")
        .bind(&provider)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    pending(&mut tx, &[user]).await?;
    tx.commit().await.map_err(internal)?;
    deactivated(&state, &provider, user).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// An account deactivated or deleted at the provider: signed out of every device now, and what
/// its groups gave taken away (the change is pending already).
async fn deactivated(state: &AppState, provider: &str, user: Uuid) {
    let reason = "deactivated at the sign-in provider";
    if let Err(error) =
        super::tokens::sign_out_everywhere(state, UserId::from_uuid(user), reason).await
    {
        tracing::warn!(%error, %user, provider, "signing a deactivated account out");
    }
    tracing::info!(provider, %user, "SCIM account deactivated: signed out everywhere");
    crate::groups::kick_pending(state);
}

/// Marks people's groups as changed, for the worker (and [`crate::groups::kick_pending`]).
async fn pending(conn: &mut PgConnection, people: &[Uuid]) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO groups_pending (user_id) SELECT unnest($1::uuid[]) ON CONFLICT DO NOTHING",
    )
    .bind(people)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Whether the provider deactivated `user`: then they can't sign in through it.
pub(super) async fn deactivated_at(
    state: &AppState,
    provider: &str,
    user: Uuid,
) -> Result<bool, AuthError> {
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    let inactive: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM scim_users
                        WHERE provider = $1 AND user_id = $2 AND NOT active)",
    )
    .bind(provider)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    Ok(inactive)
}

/// The account this provider's SCIM push made for `email`, for the first sign-in through the
/// provider (an existing account it linked already signs in through it).
pub(super) async fn linked_account(
    state: &AppState,
    provider: &str,
    email: &str,
) -> Result<Option<Uuid>, AuthError> {
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    let user: Option<Uuid> = sqlx::query_scalar(
        "SELECT s.user_id FROM scim_users s JOIN users u ON u.id = s.user_id
         WHERE s.provider = $1 AND s.made_account AND NOT s.deleted
           AND lower(s.email) = lower($2) AND lower(u.email) = lower($2)
           AND NOT EXISTS (SELECT 1 FROM oidc_identities i
                           WHERE i.provider = $1 AND i.user_id = s.user_id)",
    )
    .bind(provider)
    .bind(email)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    Ok(user)
}

// ---------------------------------------------------------------------------------------------
// Groups

type GroupRow = (Uuid, Option<String>, String, OffsetDateTime, OffsetDateTime);

async fn group_resource(
    state: &AppState,
    conn: &mut PgConnection,
    provider: &str,
    row: &GroupRow,
    members: bool,
) -> Result<Value, ScimError> {
    let (id, external_id, display_name, created, updated) = row;
    let mut v = json!({
        "schemas": [GROUP_SCHEMA],
        "id": id,
        "displayName": display_name,
        "meta": {
            "resourceType": "Group",
            "created": when(*created),
            "lastModified": when(*updated),
            "location": format!("{}/Groups/{id}", base(state, provider)),
        },
    });
    if let Some(e) = external_id {
        v["externalId"] = json!(e);
    }
    if members {
        let list: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT u.id, u.user_name FROM scim_group_members m
             JOIN scim_users u ON u.provider = m.provider AND u.id = m.member_id
             WHERE m.provider = $1 AND m.group_id = $2 ORDER BY u.user_name",
        )
        .bind(provider)
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let base = base(state, provider);
        v["members"] = list
            .into_iter()
            .map(|(m, name)| json!({ "value": m, "display": name, "$ref": format!("{base}/Users/{m}") }))
            .collect();
    }
    Ok(v)
}

const GROUP_COLUMNS: &str = "id, external_id, display_name, created_at, updated_at";

async fn list_groups(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let (start, count) = q.page();
    let found = filter(q.filter.as_deref(), &["displayname", "externalid", "id"])?;
    let (condition, value) = match &found {
        None => ("true", String::new()),
        Some((a, v)) => (
            match a.as_str() {
                "displayname" => "display_name = $2",
                "externalid" => "external_id = $2",
                _ => "id::text = $2",
            },
            v.clone(),
        ),
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM scim_groups WHERE provider = $1 AND {condition}"
    )))
    .bind(&provider)
    .bind(&value)
    .fetch_one(&mut *tx)
    .await?;
    let rows: Vec<GroupRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {GROUP_COLUMNS} FROM scim_groups WHERE provider = $1 AND {condition}
         ORDER BY created_at, id OFFSET $3 LIMIT $4"
    )))
    .bind(&provider)
    .bind(&value)
    .bind(start - 1)
    .bind(count)
    .fetch_all(&mut *tx)
    .await?;
    // Members only when looking groups up (a filter): a page of every group with every member
    // would be the whole directory at once.
    let members = found.is_some() && !q.without_members();
    let mut resources = Vec::with_capacity(rows.len());
    for row in &rows {
        resources.push(group_resource(&state, &mut tx, &provider, row, members).await?);
    }
    tx.commit().await.map_err(internal)?;
    Ok(scim_json(StatusCode::OK, &list(&resources, start, total)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetQuery {
    excluded_attributes: Option<String>,
}

async fn get_group(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(q): Query<GetQuery>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let members = !q.excluded_attributes.as_deref().is_some_and(|a| {
        a.split(',')
            .any(|a| a.trim().eq_ignore_ascii_case("members"))
    });
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: GroupRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {GROUP_COLUMNS} FROM scim_groups WHERE provider = $1 AND id = $2"
    )))
    .bind(&provider)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ScimError::not_found)?;
    let v = group_resource(&state, &mut tx, &provider, &row, members).await?;
    tx.commit().await.map_err(internal)?;
    Ok(scim_json(StatusCode::OK, &v))
}

/// The member IDs in a `members` value: `[{"value": id}, …]`.
fn member_ids(value: &Value) -> Result<Vec<Uuid>, ScimError> {
    let items: Vec<&Value> = match value {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![value],
        Value::Null => Vec::new(),
        _ => {
            return Err(ScimError::bad(
                "invalidValue",
                "members is a list of {value}",
            ));
        }
    };
    if items.len() > MAX_MEMBERS {
        return Err(ScimError::bad(
            "tooMany",
            format!("at most {MAX_MEMBERS} members a request"),
        ));
    }
    items
        .iter()
        .map(|m| {
            text(m.get("value"))
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| ScimError::bad("invalidValue", "a member's value is a user's id"))
        })
        .collect()
}

/// `members[value eq "id"]`: the member a remove names in its path.
fn member_in_path(path: &str) -> Option<Uuid> {
    let inner = path.strip_prefix("members[")?.strip_suffix(']')?;
    match filter(Some(inner), &["value"]) {
        Ok(Some((_, v))) => v.parse().ok(),
        _ => None,
    }
}

/// A change to a group's members.
enum Members {
    Keep,
    Replace(Vec<Uuid>),
    Add(Vec<Uuid>),
    Remove(Vec<Uuid>),
    RemoveAll,
}

/// Applies member changes to group `id`, and marks everyone whose groups changed as pending.
/// Returns how many accounts it named that this provider hasn't sent (they're skipped).
async fn change_members(
    conn: &mut PgConnection,
    provider: &str,
    id: Uuid,
    changes: Vec<Members>,
) -> Result<(), ScimError> {
    let before: BTreeSet<Uuid> = sqlx::query_scalar(
        "SELECT member_id FROM scim_group_members WHERE provider = $1 AND group_id = $2",
    )
    .bind(provider)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let mut after = before.clone();
    for change in changes {
        match change {
            Members::Keep => {}
            Members::Replace(list) => after = list.into_iter().collect(),
            Members::Add(list) => after.extend(list),
            Members::Remove(list) => {
                for m in list {
                    after.remove(&m);
                }
            }
            Members::RemoveAll => after.clear(),
        }
    }
    let added: Vec<Uuid> = after.difference(&before).copied().collect();
    let removed: Vec<Uuid> = before.difference(&after).copied().collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(());
    }
    // Only the provider's own accounts can be members; others are skipped, not an error, as a
    // provider may send a member it failed to create.
    let inserted: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO scim_group_members (provider, group_id, member_id)
         SELECT $1, $2, u.id FROM scim_users u
         WHERE u.provider = $1 AND u.id = ANY($3)
         ON CONFLICT DO NOTHING RETURNING member_id",
    )
    .bind(provider)
    .bind(id)
    .bind(&added)
    .fetch_all(&mut *conn)
    .await?;
    if inserted.len() < added.len() {
        tracing::warn!(
            provider,
            group = %id,
            skipped = added.len() - inserted.len(),
            "SCIM group named members this provider hasn't sent"
        );
    }
    sqlx::query(
        "DELETE FROM scim_group_members
         WHERE provider = $1 AND group_id = $2 AND member_id = ANY($3)",
    )
    .bind(provider)
    .bind(id)
    .bind(&removed)
    .execute(&mut *conn)
    .await?;
    let changed: Vec<Uuid> = inserted.into_iter().chain(removed).collect();
    let people: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM scim_users WHERE provider = $1 AND id = ANY($2)")
            .bind(provider)
            .bind(&changed)
            .fetch_all(&mut *conn)
            .await?;
    pending(conn, &people).await?;
    Ok(())
}

async fn create_group(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let name = text(body.get("displayName"))
        .ok_or_else(|| ScimError::bad("invalidValue", "displayName is required"))?;
    if crate::groups::clean_group(&name).is_none() {
        return Err(ScimError::bad(
            "invalidValue",
            "a group's name is 1 to 256 characters",
        ));
    }
    let members = member_ids(body.get("members").unwrap_or(&Value::Null))?;
    let id = Uuid::now_v7();
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: GroupRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO scim_groups (provider, id, external_id, display_name)
         VALUES ($1, $2, $3, $4) RETURNING {GROUP_COLUMNS}"
    )))
    .bind(&provider)
    .bind(id)
    .bind(text(body.get("externalId")))
    .bind(&name)
    .fetch_one(&mut *tx)
    .await?;
    change_members(&mut tx, &provider, id, vec![Members::Replace(members)]).await?;
    // Turning SCIM on: mappings and grants made before it, of the group by this name, now
    // follow the pushed group.
    crate::groups::rekey_in(&mut tx, &provider, &name, &id.to_string())
        .await
        .map_err(internal)?;
    let v = group_resource(&state, &mut tx, &provider, &row, true).await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(provider, group = %id, name, "SCIM group made");
    crate::groups::kick_pending(&state);
    let mut response = scim_json(StatusCode::CREATED, &v);
    if let Ok(location) = HeaderValue::from_str(&format!("{}/Groups/{id}", base(&state, &provider)))
    {
        response.headers_mut().insert(header::LOCATION, location);
    }
    Ok(response)
}

/// Saves a group's name and members; a rename keeps its ID, so its mappings stay.
async fn save_group(
    state: &AppState,
    provider: &str,
    id: Uuid,
    name: Option<String>,
    external_id: Option<Option<String>>,
    members: Vec<Members>,
    answer_members: bool,
) -> ScimResult {
    if let Some(n) = &name
        && crate::groups::clean_group(n).is_none()
    {
        return Err(ScimError::bad(
            "invalidValue",
            "a group's name is 1 to 256 characters",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: GroupRow = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE scim_groups SET display_name = coalesce($3, display_name),
             external_id = CASE WHEN $4 THEN $5 ELSE external_id END, updated_at = now()
         WHERE provider = $1 AND id = $2 RETURNING {GROUP_COLUMNS}"
    )))
    .bind(provider)
    .bind(id)
    .bind(&name)
    .bind(external_id.is_some())
    .bind(external_id.flatten())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(ScimError::not_found)?;
    change_members(&mut tx, provider, id, members).await?;
    let v = group_resource(state, &mut tx, provider, &row, answer_members).await?;
    tx.commit().await.map_err(internal)?;
    crate::groups::kick_pending(state);
    Ok(scim_json(StatusCode::OK, &v))
}

async fn replace_group(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let name = text(body.get("displayName"))
        .ok_or_else(|| ScimError::bad("invalidValue", "displayName is required"))?;
    // A full replace: the members sent are the group's members now. Only what the group gives
    // changes; memberships made in Drusite are sources of their own.
    let members = member_ids(body.get("members").unwrap_or(&Value::Null))?;
    save_group(
        &state,
        &provider,
        id,
        Some(name),
        Some(text(body.get("externalId"))),
        vec![Members::Replace(members)],
        true,
    )
    .await
}

async fn patch_group(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let patch = patch_body(&body)?;
    let mut name = None;
    let mut external_id = None;
    let mut changes = Vec::new();
    for op in patch.operations {
        let kind = op.op.to_ascii_lowercase();
        let path = op.path.as_deref().map(str::trim);
        let lower = path.map(str::to_ascii_lowercase);
        match (kind.as_str(), lower.as_deref()) {
            ("add", Some("members")) => changes.push(Members::Add(member_ids(&op.value)?)),
            ("replace", Some("members")) => {
                changes.push(Members::Replace(member_ids(&op.value)?));
            }
            ("remove", Some("members")) => changes.push(if op.value.is_null() {
                Members::RemoveAll
            } else {
                Members::Remove(member_ids(&op.value)?)
            }),
            ("remove", Some(p)) if p.starts_with("members[") => {
                let member = lower.as_deref().and_then(member_in_path).ok_or_else(|| {
                    ScimError::bad("invalidPath", "members[value eq \"id\"] names one member")
                })?;
                changes.push(Members::Remove(vec![member]));
            }
            ("add" | "replace", Some("displayname")) => name = text(Some(&op.value)),
            ("add" | "replace", Some("externalid")) => external_id = Some(text(Some(&op.value))),
            ("remove", Some("externalid")) => external_id = Some(None),
            ("add" | "replace", None) => {
                if let Some(n) = text(op.value.get("displayName")) {
                    name = Some(n);
                }
                if let Some(e) = op.value.get("externalId") {
                    external_id = Some(text(Some(e)));
                }
                if let Some(m) = op.value.get("members") {
                    changes.push(if kind == "add" {
                        Members::Add(member_ids(m)?)
                    } else {
                        Members::Replace(member_ids(m)?)
                    });
                }
            }
            ("add" | "replace" | "remove", _) => {
                changes.push(Members::Keep);
            }
            _ => {
                return Err(ScimError::bad(
                    "invalidSyntax",
                    "op is add, replace or remove",
                ));
            }
        }
    }
    save_group(&state, &provider, id, name, external_id, changes, false).await
}

async fn delete_group(
    State(state): State<AppState>,
    Path((provider, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> ScimResult {
    client(&state, &provider, &headers).await?;
    let id = path_id(&id)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    change_members(&mut tx, &provider, id, vec![Members::RemoveAll]).await?;
    let gone = sqlx::query("DELETE FROM scim_groups WHERE provider = $1 AND id = $2")
        .bind(&provider)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ScimError::not_found());
    }
    // Its mappings and grants go too: the ID will never come back.
    crate::groups::forget_in(&mut tx, &provider, &id.to_string())
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(provider, group = %id, "SCIM group deleted");
    crate::groups::kick_pending(&state);
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------------------------
// Tokens, for the admins

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenView {
    id: Uuid,
    name: String,
    created_at: i64,
    last_used_at: Option<i64>,
    created_by: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TokensView {
    /// Where the provider's SCIM client sends to.
    url: String,
    tokens: Vec<TokenView>,
    users: i64,
    groups: i64,
}

fn ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or_default()
}

async fn scim_admin(
    state: &AppState,
    auth: &Authenticated,
    provider: &str,
    writes: bool,
) -> Result<(), AuthError> {
    if writes && !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change the server",
        ));
    }
    if !crate::groups::is_admin(state, auth.user).await? {
        return Err(AuthError::Forbidden(
            "not_admin",
            "only the server's admins can do that",
        ));
    }
    let on = state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(|c| c.enabled && c.scim);
    if on {
        Ok(())
    } else {
        Err(AuthError::bad(
            "no_scim",
            "that provider doesn't take SCIM (set scim = true in its settings)",
        ))
    }
}

async fn list_tokens(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(provider): Path<String>,
) -> Result<Json<TokensView>, AuthError> {
    scim_admin(&state, &auth, &provider, false).await?;
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    type TokenRow = (
        Uuid,
        String,
        OffsetDateTime,
        Option<OffsetDateTime>,
        Option<String>,
    );
    let rows: Vec<TokenRow> = sqlx::query_as(
        "SELECT t.id, t.name, t.created_at, t.last_used_at, u.email
             FROM scim_tokens t LEFT JOIN users u ON u.id = t.created_by
             WHERE t.provider = $1 AND t.revoked_at IS NULL ORDER BY t.created_at",
    )
    .bind(&provider)
    .fetch_all(&mut *tx)
    .await?;
    let (users, groups): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM scim_users WHERE provider = $1 AND active),
                (SELECT count(*) FROM scim_groups WHERE provider = $1)",
    )
    .bind(&provider)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    Ok(Json(TokensView {
        url: base(&state, &provider),
        tokens: rows
            .into_iter()
            .map(|(id, name, created, used, by)| TokenView {
                id,
                name,
                created_at: ms(created),
                last_used_at: used.map(ms),
                created_by: by,
            })
            .collect(),
        users,
        groups,
    }))
}

#[derive(Debug, Deserialize)]
struct NewToken {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MadeToken {
    id: Uuid,
    /// Shown once: only its hash is kept.
    token: String,
}

/// The most live tokens a provider may have: one per SCIM client, and a spare for rotating.
const MAX_TOKENS: i64 = 10;

async fn make_token(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(provider): Path<String>,
    Json(new): Json<NewToken>,
) -> Result<Json<MadeToken>, AuthError> {
    scim_admin(&state, &auth, &provider, true).await?;
    let name: String = new.name.trim().chars().take(100).collect();
    let token = secret::generate(Kind::Scim).map_err(AuthError::internal)?;
    let hash = secret::hash(Kind::Scim, &token)
        .ok_or_else(|| AuthError::internal(anyhow::anyhow!("a new token didn't hash")))?;
    let id = Uuid::now_v7();
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM scim_tokens WHERE provider = $1 AND revoked_at IS NULL",
    )
    .bind(&provider)
    .fetch_one(&mut *tx)
    .await?;
    if live >= MAX_TOKENS {
        return Err(AuthError::bad(
            "too_many",
            format!("a provider can have at most {MAX_TOKENS} SCIM tokens; revoke one first"),
        ));
    }
    sqlx::query(
        "INSERT INTO scim_tokens (id, provider, token_hash, name, created_by)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(&provider)
    .bind(&hash[..])
    .bind(&name)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    tracing::info!(provider, token = %id, by = %auth.user, "SCIM token made");
    Ok(Json(MadeToken { id, token }))
}

async fn revoke_token(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((provider, id)): Path<(String, Uuid)>,
) -> Result<(), AuthError> {
    scim_admin(&state, &auth, &provider, true).await?;
    let mut tx = state.db().as_system().await.map_err(AuthError::internal)?;
    let done = sqlx::query(
        "UPDATE scim_tokens SET revoked_at = now()
         WHERE provider = $1 AND id = $2 AND revoked_at IS NULL",
    )
    .bind(&provider)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(AuthError::internal)?;
    if done.rows_affected() == 0 {
        return Err(AuthError::NotFound);
    }
    tracing::info!(provider, token = %id, by = %auth.user, "SCIM token revoked");
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_patch_is_read_field_by_field() {
        let read = patch_body(&json!({
            "schemas": [PATCH_SCHEMA],
            "operations": [
                { "op": "Replace", "path": "active", "value": "False", "extra": { "x": 1 } },
                { "op": "add", "value": { "displayName": "Eng" } },
                { "op": "remove", "path": null }
            ]
        }))
        .unwrap();
        let ops: Vec<(&str, Option<&str>, &Value)> = read
            .operations
            .iter()
            .map(|o| (o.op.as_str(), o.path.as_deref(), &o.value))
            .collect();
        assert_eq!(
            ops,
            vec![
                ("Replace", Some("active"), &json!("False")),
                ("add", None, &json!({ "displayName": "Eng" })),
                ("remove", None, &Value::Null),
            ]
        );
        let refused = |body: Value| patch_body(&body).unwrap_err().scim_type;
        assert_eq!(
            refused(json!({ "Operations": "no" })),
            Some("invalidSyntax")
        );
        assert_eq!(
            refused(json!({ "Operations": [{ "path": "active" }] })),
            Some("invalidSyntax")
        );
        assert_eq!(
            refused(json!({ "Operations": [{ "op": "add", "path": 3 }] })),
            Some("invalidPath")
        );
        assert_eq!(
            refused(json!({ "schemas": ["urn:x"], "Operations": [] })),
            Some("invalidSyntax")
        );
        let many: Vec<Value> = (0..=MAX_OPERATIONS)
            .map(|_| json!({ "op": "add" }))
            .collect();
        assert_eq!(refused(json!({ "Operations": many })), Some("tooMany"));
    }

    #[test]
    fn accounts_are_read_as_providers_send_them() {
        // Okta: name parts, a primary work email.
        let okta = UserFields::from_resource(&json!({
            "userName": "ada@example.com",
            "name": { "givenName": "Ada", "familyName": "Lovelace" },
            "emails": [{ "value": "ada@example.org", "primary": false },
                       { "value": "ada@example.com", "primary": true }],
            "active": true,
        }))
        .unwrap();
        assert_eq!(okta.email, "ada@example.com");
        assert_eq!(okta.display_name, "Ada Lovelace");
        // Entra ID: "False" as a string, no emails but a userName that is one.
        let mut entra = UserFields::from_resource(&json!({
            "userName": "bob@example.com", "displayName": "Bob", "active": "False",
            "externalId": "00000000-0000-0000-0000-000000000001",
        }))
        .unwrap();
        assert!(!entra.active);
        assert_eq!(entra.email, "bob@example.com");
        entra.patch(Some("active"), &json!("True"), false).unwrap();
        assert!(entra.active);
        // A patch without a path is an object of attributes.
        entra
            .patch(
                None,
                &json!({ "active": false, "displayName": "Robert" }),
                false,
            )
            .unwrap();
        assert_eq!(
            (entra.active, entra.display_name.as_str()),
            (false, "Robert")
        );
        assert!(UserFields::from_resource(&json!({ "userName": "no-email" })).is_err());
    }

    #[test]
    fn filters_and_member_paths_are_understood() {
        assert_eq!(
            filter(Some(r#"userName eq "ada@example.com""#), &["username"]).unwrap(),
            Some(("username".into(), "ada@example.com".into()))
        );
        assert!(filter(Some(r#"userName sw "a""#), &["username"]).is_err());
        assert!(filter(Some(r#"title eq "x""#), &["username"]).is_err());
        let id = Uuid::now_v7();
        assert_eq!(
            member_in_path(&format!(r#"members[value eq "{id}"]"#)),
            Some(id)
        );
        assert_eq!(
            member_ids(&json!([{ "value": id.to_string() }])).unwrap(),
            vec![id]
        );
    }
}
