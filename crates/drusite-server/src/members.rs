// SPDX-License-Identifier: AGPL-3.0-or-later

//! Workspaces with other people: the members and their roles, invitations by email and by
//! link, joining, leaving and removal, and deleting a workspace (with 30 days to restore it).
//!
//! - **Roles** are the three the server has always had: owner, editor, viewer. A workspace can
//!   have several owners; the last one can't leave or step down.
//! - **Invitations** are one-use links for one email, for 7 days. Only a hash of each token is
//!   kept; the link is shown (and sent, when the server can send email) when it's made, and
//!   "New link" replaces it, for someone who could make the same invitation. The workspace's **invite link**, off by default, lets anyone with
//!   it join as an editor or viewer, optionally only with a verified address at some domains.
//! - **Joining** is a page of this server (`/join/<token>`): the person signs in, or makes an
//!   account (an invitation allows that even when self-signup is off, unless
//!   `[workspaces] invites_create_accounts` is false), and joins. The email they signed in
//!   with must be the invited one.
//! - **Removal** takes effect at once: the person's sync subscriptions to the workspace stop
//!   (every push and catch-up checks membership), their agent grants for it are revoked, and
//!   their devices delete their copy when they next connect.

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::policy::Role;
use crate::sync::store;

/// How long an emailed invitation works.
const INVITE_DAYS: i64 = 7;
/// How long a deleted workspace can be restored.
pub const RESTORE_DAYS: i64 = 30;

pub fn routes(state: &AppState) -> Router<AppState> {
    // Joining goes by the browser's session cookie, which a page on a sibling subdomain can have
    // sent: only this server's own page may ask.
    let join = Router::new()
        .route("/api/v1/join/{token}", get(join_info).post(join))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::auth::session::same_origin_only,
        ));
    Router::new()
        .merge(join)
        .route("/api/v1/workspaces/{ws}/members", get(list_members))
        .route(
            "/api/v1/workspaces/{ws}/members/{user}",
            patch(change_role).delete(remove_member),
        )
        .route("/api/v1/workspaces/{ws}/invites", post(invite))
        .route(
            "/api/v1/workspaces/{ws}/invites/{id}",
            delete(revoke_invite),
        )
        .route(
            "/api/v1/workspaces/{ws}/invites/{id}/renew",
            post(renew_invite),
        )
        .route("/api/v1/workspaces/{ws}/settings", patch(change_settings))
        .route("/api/v1/workspaces/{ws}/invite-link", post(set_invite_link))
        .route("/api/v1/workspaces/{ws}", delete(delete_workspace))
        .route("/api/v1/workspaces/{ws}/restore", post(restore_workspace))
        .route("/api/v1/workspaces/deleted", get(deleted_workspaces))
        .route("/api/v1/workspaces/{ws}/membership", get(membership))
}

/// Runs one query as the system, in a transaction of its own (row-level security hides these
/// tables from a plain connection).
macro_rules! sys {
    ($state:expr, $q:expr, $op:ident) => {{
        let mut tx = $state.db().as_system().await.map_err(internal)?;
        let out = $q.$op(&mut *tx).await;
        tx.commit().await.map_err(internal)?;
        out
    }};
}

/// Tells every node that `user`'s access changed: see [`notify_members`].
pub(crate) async fn notify_member(state: &AppState, user: UserId) {
    notify_members(state, vec![*user.as_uuid()]).await;
}

/// Tells every node that these people's access changed, so their connections start over. A node that
/// isn't listening just now sees it from their `access_version` once it is.
pub(crate) async fn notify_members(state: &AppState, users: Vec<Uuid>) {
    if users.is_empty() {
        return;
    }
    let Err(error) = record_access_change(state, &users).await else {
        return;
    };
    // The change itself is made, and the database went away before this: tell this node now, and
    // the others once it's back.
    tracing::warn!(%error, "telling the other nodes that people's access changed");
    for user in &users {
        state.hub().membership_changed(UserId::from_uuid(*user));
    }
    let state = state.clone();
    tokio::spawn(async move {
        for wait in [1, 2, 4, 8, 15, 30, 60] {
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
            if record_access_change(&state, &users).await.is_ok() {
                return;
            }
        }
    });
}

async fn record_access_change(state: &AppState, users: &[Uuid]) -> Result<(), sqlx::Error> {
    let mut tx = state.db().pool().begin().await?;
    // Locked in order: two changes to the same people at once wait for each other. An account just
    // deleted has no row, and its connections close all the same.
    sqlx::query(
        "WITH locked AS (SELECT id FROM users WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE)
         UPDATE users u SET access_version = access_version + 1 FROM locked WHERE u.id = locked.id",
    )
    .bind(users)
    .execute(&mut *tx)
    .await?;
    sqlx::query("SELECT pg_notify($1, id::text) FROM unnest($2::uuid[]) AS a(id)")
        .bind(crate::sync::CHANNEL)
        .bind(users)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// How many times `user`'s access has changed; `None` when the account is gone.
pub(crate) async fn access_version(
    state: &AppState,
    user: UserId,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT access_version FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_optional(state.db().pool())
        .await
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// The asker's role in `ws`, or "not a member".
async fn role_of(state: &AppState, user: UserId, ws: Uuid) -> Result<Role, AuthError> {
    let mut tx = state.db().as_user(user).await.map_err(internal)?;
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = drusite_user_id()",
    )
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let role: Option<Role> = role.and_then(|r| r.parse().ok());
    tx.commit().await.map_err(internal)?;
    let deleting: Option<Option<OffsetDateTime>> = sys!(
        state,
        sqlx::query_scalar("SELECT deleting_at FROM workspaces WHERE id = $1").bind(ws),
        fetch_optional
    )
    .map_err(internal)?;
    if matches!(deleting, Some(Some(_))) && role != Some(Role::Owner) {
        return Err(AuthError::NotFound);
    }
    role.ok_or(AuthError::NotFound)
}

fn owner(role: Role) -> Result<(), AuthError> {
    if role == Role::Owner {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "not_owner",
            "only the workspace's owners can do that",
        ))
    }
}

fn writable(auth: &Authenticated) -> Result<(), AuthError> {
    if auth.can_write() {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change the workspace",
        ))
    }
}

fn new_token() -> Result<String, AuthError> {
    Ok(URL_SAFE_NO_PAD.encode(
        crate::crypto::random_bytes::<32>()
            .map_err(internal)?
            .as_ref(),
    ))
}

fn token_hash(token: &str) -> Vec<u8> {
    blake3::keyed_hash(
        &blake3::hash(b"drusite 2026 invite").into(),
        token.as_bytes(),
    )
    .as_bytes()
    .to_vec()
}

fn join_url(state: &AppState, token: &str) -> String {
    let mut url = state.config().public_url.clone();
    url.set_path(&format!("/join/{token}"));
    url.to_string()
}

fn role_name(role: &str) -> Result<&'static str, AuthError> {
    match role {
        "owner" => Ok("owner"),
        "editor" => Ok("editor"),
        "viewer" => Ok("viewer"),
        _ => Err(AuthError::bad(
            "bad_role",
            "a role is owner, editor or viewer",
        )),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    user: Uuid,
    name: String,
    email: String,
    role: String,
    /// Unix milliseconds.
    added_at: i64,
    you: bool,
    /// The role they have directly (an invitation, a link, an owner's choice), if any.
    direct: Option<String>,
    /// The groups that give them a role here, highest first.
    groups: Vec<MemberGroup>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberGroup {
    provider_name: String,
    group: String,
    role: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingInvite {
    id: Uuid,
    email: String,
    role: String,
    /// For a page: its ID (a guest, or a member given a restricted page).
    page: Option<Uuid>,
    expires_at: i64,
}

/// An agent token that can read this encrypted workspace through the server
/// (docs/security/e2ee.md §6.9), and whose it is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TokenMember {
    id: Uuid,
    name: String,
    user: Uuid,
    /// It may edit (up to its person's role); otherwise it only reads.
    write: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MembersView {
    members: Vec<Member>,
    agent_tokens: Vec<TokenMember>,
    invites: Vec<PendingInvite>,
    editors_can_invite: bool,
    allow_guests: bool,
    /// Whether the invite link is on, and the role it gives.
    invite_link: Option<String>,
    invite_link_domains: String,
    /// The asker's role.
    role: String,
    /// The server can send email, so invitations are sent rather than copied.
    can_email: bool,
    /// The server lets an invitation make a new account.
    invites_create_accounts: bool,
}

fn ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or_default()
}

async fn list_members(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<MembersView>, AuthError> {
    let role = role_of(&state, auth.user, ws).await?;
    // Co-members are listed through the system: a member sees only their own row otherwise.
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let rows: Vec<(Uuid, String, String, String, OffsetDateTime)> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.email, m.role, m.added_at
         FROM workspace_members m JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 ORDER BY m.added_at",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let invites: Vec<(Uuid, String, String, Option<Uuid>, OffsetDateTime)> =
        if matches!(role, Role::Owner | Role::Editor) {
            sqlx::query_as(
                "SELECT id, email, role, page_id, expires_at FROM workspace_invites
                 WHERE workspace_id = $1 AND used_at IS NULL AND revoked_at IS NULL
                   AND expires_at > now()
                 ORDER BY created_at DESC",
            )
            .bind(ws)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?
        } else {
            Vec::new()
        };
    let sources: Vec<(Uuid, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT s.user_id, s.role, m.provider, coalesce(g.display_name, m.group_name)
         FROM member_sources s
         LEFT JOIN group_mappings m ON m.id = s.mapping_id
         LEFT JOIN scim_groups g ON g.provider = m.provider AND g.id::text = m.group_name
         WHERE s.workspace_id = $1",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let tokens = crate::agent_tokens::readers_of(&mut tx, ws)
        .await
        .map_err(internal)?;
    let settings: (bool, bool, Option<String>, String) = sqlx::query_as(
        "SELECT editors_can_invite, allow_guests, invite_link_role, invite_link_domains
         FROM workspaces WHERE id = $1",
    )
    .bind(ws)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(MembersView {
        members: rows
            .into_iter()
            .map(|(user, name, email, role, added)| Member {
                direct: sources
                    .iter()
                    .find(|s| s.0 == user && s.2.is_none())
                    .map(|s| s.1.clone()),
                groups: {
                    let mut groups: Vec<MemberGroup> = sources
                        .iter()
                        .filter(|s| s.0 == user)
                        .filter_map(|s| {
                            Some(MemberGroup {
                                provider_name: state
                                    .config()
                                    .auth
                                    .oidc
                                    .get(s.2.as_deref()?)
                                    .map_or_else(
                                        || s.2.clone().unwrap_or_default(),
                                        |c| c.display_name.clone(),
                                    ),
                                group: s.3.clone()?,
                                role: s.1.clone(),
                            })
                        })
                        .collect();
                    groups.sort_by(|a, b| {
                        crate::groups::rank(&b.role)
                            .cmp(&crate::groups::rank(&a.role))
                            .then(a.group.cmp(&b.group))
                    });
                    groups
                },
                you: user == *auth.user.as_uuid(),
                name: if name.is_empty() {
                    email.split('@').next().unwrap_or(&email).to_owned()
                } else {
                    name
                },
                user,
                email,
                role,
                added_at: ms(added),
            })
            .collect(),
        agent_tokens: tokens
            .into_iter()
            .map(|(id, name, user, write)| TokenMember {
                id,
                name,
                user,
                write,
            })
            .collect(),
        invites: invites
            .into_iter()
            .map(|(id, email, role, page, expires)| PendingInvite {
                id,
                email,
                role,
                page,
                expires_at: ms(expires),
            })
            .collect(),
        editors_can_invite: settings.0,
        allow_guests: settings.1 && state.config().workspaces.guests,
        invite_link: if role == Role::Owner {
            settings.2
        } else {
            None
        },
        invite_link_domains: settings.3,
        role: role.as_str().to_owned(),
        can_email: state.mailer().can_send(),
        invites_create_accounts: state.config().workspaces.invites_create_accounts,
    }))
}

/// Whether `by` may make an invitation to `ws` (or, with `page`, to one of its pages) giving
/// `role`: an owner, or an editor where owners let editors invite; someone who may share the page;
/// and only owners make owners. A new link for an invitation asks the same, as the link is what
/// lets someone in.
async fn may_invite(
    conn: &mut PgConnection,
    by: UserId,
    ws: Uuid,
    role: &str,
    page: Option<Uuid>,
) -> Result<(), AuthError> {
    let mine = crate::access::member_role(conn, by, ws)
        .await?
        .ok_or(AuthError::NotFound)?;
    if let Some(page) = page {
        crate::access::may_share(conn, by, ws, page).await?;
    } else {
        let editors: bool =
            sqlx::query_scalar("SELECT editors_can_invite FROM workspaces WHERE id = $1")
                .bind(ws)
                .fetch_one(&mut *conn)
                .await
                .map_err(internal)?;
        if !(mine == Role::Owner || (mine == Role::Editor && editors)) {
            return Err(AuthError::Forbidden(
                "may_not_invite",
                "only owners can invite people to this workspace",
            ));
        }
    }
    if role == "owner" && mine != Role::Owner {
        return Err(AuthError::Forbidden(
            "not_owner",
            "only owners can invite owners",
        ));
    }
    Ok(())
}

/// The refusal where a page would go to someone outside a workspace that doesn't allow guests.
pub(crate) fn guests_off() -> AuthError {
    AuthError::Forbidden(
        "guests_off",
        "this workspace doesn't allow guests: only its members can be added",
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteRequest {
    emails: Vec<String>,
    role: String,
    /// For a page: share it with these people (members get it at once; others become guests).
    #[serde(default)]
    page: Option<Uuid>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Invited {
    email: String,
    /// The link to send, when one was made (not for a member given a page at once).
    link: Option<String>,
    /// It was emailed.
    sent: bool,
    /// They were already a member: added to the page at once.
    added: bool,
}

/// Makes an invitation (or, for a page and someone already a member, gives them the page).
pub(crate) async fn make_invite(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    by: UserId,
    email: &str,
    role: &str,
    page: Option<Uuid>,
) -> Result<String, AuthError> {
    let token = new_token()?;
    sqlx::query(
        "INSERT INTO workspace_invites
             (id, workspace_id, email, role, page_id, token_hash, invited_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::now_v7())
    .bind(ws)
    .bind(email)
    .bind(role)
    .bind(page)
    .bind(token_hash(&token))
    .bind(by.as_uuid())
    .bind(OffsetDateTime::now_utc() + time::Duration::days(INVITE_DAYS))
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(join_url(state, &token))
}

fn clean_email(e: &str) -> Option<String> {
    let e = e.trim();
    let (local, domain) = e.split_once('@')?;
    (!local.is_empty() && domain.contains('.') && !e.contains(char::is_whitespace))
        .then(|| e.to_owned())
}

/// Locks the memberships of those among `emails` who are in `ws` already, all at once: each is then
/// given a page, which locks its tree, and memberships come before trees.
async fn lock_invited(
    conn: &mut PgConnection,
    ws: Uuid,
    emails: &[String],
) -> Result<(), AuthError> {
    let emails: Vec<String> = emails.iter().map(|e| e.trim().to_lowercase()).collect();
    let people: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = ANY($1)")
        .bind(&emails)
        .fetch_all(&mut *conn)
        .await
        .map_err(internal)?;
    crate::share_groups::lock_members(conn, Some(&[ws]), &people)
        .await
        .map_err(internal)
}

async fn invite(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(req): Json<InviteRequest>,
) -> Result<Json<Vec<Invited>>, AuthError> {
    writable(&auth)?;
    let wanted = role_name(&req.role)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    may_invite(&mut tx, auth.user, ws, wanted, req.page).await?;
    tx.commit().await.map_err(internal)?;
    if req.emails.is_empty() || req.emails.len() > 50 {
        return Err(AuthError::bad(
            "bad_emails",
            "invite between 1 and 50 people at once",
        ));
    }
    let name = store::workspace_name(&state, auth.user, ws)
        .await
        .unwrap_or_default();
    let inviter: (String, String) =
        sqlx::query_as("SELECT display_name, email FROM users WHERE id = $1")
            .bind(auth.user.as_uuid())
            .fetch_one(state.db().pool())
            .await
            .map_err(internal)?;
    let inviter = if inviter.0.is_empty() {
        inviter.1
    } else {
        inviter.0
    };
    let mut out = Vec::new();
    let mut tx = state.db().as_system().await.map_err(internal)?;
    if req.page.is_some() {
        lock_invited(&mut tx, ws, &req.emails).await?;
    }
    for raw in &req.emails {
        let email = clean_email(raw).ok_or_else(|| {
            AuthError::bad("bad_email", format!("“{raw}” isn't an email address"))
        })?;
        // A member already: for a page, give it to them now; for the workspace, nothing to do.
        let member: Option<Uuid> = sqlx::query_scalar(
            "SELECT m.user_id FROM workspace_members m JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1 AND lower(u.email) = lower($2)",
        )
        .bind(ws)
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?;
        if let Some(user) = member {
            if let Some(page) = req.page {
                crate::access::grant(&mut tx, ws, page, user, wanted).await?;
            }
            out.push(Invited {
                email,
                link: None,
                sent: false,
                added: true,
            });
            continue;
        }
        if let Some(page) = req.page {
            if !crate::access::guests_allowed(&state, &mut tx, ws).await? {
                return Err(guests_off());
            }
            // A page every member sees, shared with someone outside: it moves to a tree of its
            // own that every member still has, so the guest can have it without the rest.
            if crate::access::tree_in(&mut tx, ws, page).await?.is_none() {
                tx.commit().await.map_err(internal)?;
                crate::access::move_to(
                    &state,
                    auth.user,
                    ws,
                    page,
                    crate::access::Target::NewTree {
                        everyone: Some("editor"),
                    },
                )
                .await?;
                tx = state.db().as_system().await.map_err(internal)?;
                lock_invited(&mut tx, ws, &req.emails).await?;
            }
        }
        let link = make_invite(&state, &mut tx, ws, auth.user, &email, wanted, req.page).await?;
        let what = match req.page {
            Some(_) => "a page in".to_owned(),
            None => String::new(),
        };
        let body = format!(
            "{inviter} invited you to {what}{name} on {server}.\n\nJoin: {link}\n\nThe link \
             works once, for this email address, for {INVITE_DAYS} days.",
            what = if what.is_empty() {
                String::new()
            } else {
                format!("{what} ")
            },
            server = state.config().public_url,
        );
        let sent = state.mailer().can_send()
            && state
                .mailer()
                .send(&email, &format!("{inviter} invited you to {name}"), body)
                .await
                .is_ok();
        out.push(Invited {
            email,
            link: Some(link),
            sent,
            added: false,
        });
    }
    tx.commit().await.map_err(internal)?;
    if let Some(page) = req.page {
        crate::access::changed(&state, ws, page).await;
    }
    Ok(Json(out))
}

async fn revoke_invite(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    let role = role_of(&state, auth.user, ws).await?;
    if !matches!(role, Role::Owner | Role::Editor) {
        return Err(AuthError::NotFound);
    }
    sys!(
        state,
        sqlx::query(
            "UPDATE workspace_invites SET revoked_at = now()
         WHERE id = $1 AND workspace_id = $2 AND used_at IS NULL",
        )
        .bind(id)
        .bind(ws),
        execute
    )
    .map_err(internal)?;
    Ok(())
}

/// A new link for a pending invitation (the old one stops working), sent again if it can be. Whoever
/// has the link can join with the invitation's role, so only someone who could make the same
/// invitation now gets one.
async fn renew_invite(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Invited>, AuthError> {
    writable(&auth)?;
    role_of(&state, auth.user, ws).await?;
    let token = new_token()?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // The workspace first, so who may invite can't change meanwhile.
    crate::groups::lock_workspaces(&mut tx, &[ws])
        .await
        .map_err(internal)?;
    let invite: Option<(String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT email, role, page_id FROM workspace_invites
         WHERE id = $1 AND workspace_id = $2 AND used_at IS NULL AND revoked_at IS NULL
         FOR UPDATE",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let (email, role, page) = invite.ok_or(AuthError::NotFound)?;
    may_invite(&mut tx, auth.user, ws, &role, page).await?;
    if page.is_some() && !crate::access::guests_allowed(&state, &mut tx, ws).await? {
        return Err(guests_off());
    }
    sqlx::query("UPDATE workspace_invites SET token_hash = $2, expires_at = $3 WHERE id = $1")
        .bind(id)
        .bind(token_hash(&token))
        .bind(OffsetDateTime::now_utc() + time::Duration::days(INVITE_DAYS))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    let link = join_url(&state, &token);
    let sent = state.mailer().can_send()
        && state
            .mailer()
            .send(
                &email,
                "Your Drusite invitation",
                format!("Join: {link}\n\nThe link works once, for this email address, for {INVITE_DAYS} days."),
            )
            .await
            .is_ok();
    Ok(Json(Invited {
        email,
        link: Some(link),
        sent,
        added: false,
    }))
}

#[derive(Debug, Deserialize)]
struct RoleChange {
    role: String,
}

/// How many owners `ws` has.
async fn owners(conn: &mut PgConnection, ws: Uuid) -> Result<i64, AuthError> {
    sqlx::query_scalar(
        "SELECT count(*) FROM workspace_members WHERE workspace_id = $1 AND role = 'owner'",
    )
    .bind(ws)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)
}

async fn change_role(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, user)): Path<(Uuid, Uuid)>,
    Json(change): Json<RoleChange>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(role_of(&state, auth.user, ws).await?)?;
    let wanted = role_name(&change.role)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // The workspace before its member's row: the order every membership change locks in.
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
         FOR NO KEY UPDATE",
    )
    .bind(ws)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let current = current.ok_or(AuthError::NotFound)?;
    if current == "owner" && wanted != "owner" && owners(&mut tx, ws).await? <= 1 {
        return Err(AuthError::bad(
            "last_owner",
            "make someone else an owner first: a workspace needs one",
        ));
    }
    // A group's role is a floor: an owner can raise someone above it, not below.
    let mapped = crate::groups::mapped_roles(&mut tx, ws, user)
        .await
        .map_err(internal)?;
    if let Some((floor, _, group)) = mapped.first()
        && crate::groups::rank(wanted) < crate::groups::rank(floor)
    {
        let as_role = match floor.as_str() {
            "owner" => "an owner",
            "editor" => "an editor",
            _ => "a viewer",
        };
        return Err(AuthError::bad(
            "role_from_group",
            format!(
                "they're {as_role} through the group {group}: change that group's role, or take \
                 them out of the group, to give them less"
            ),
        ));
    }
    // Equal to what a group gives, for someone not kept: the group alone goes on deciding (no
    // direct source is made). Someone kept stays kept, at the new role.
    let kept: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM member_sources
                        WHERE workspace_id = $1 AND user_id = $2 AND mapping_id IS NULL)",
    )
    .bind(ws)
    .bind(user)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let direct = match mapped.first() {
        Some((floor, _, _)) if floor == wanted && !kept => None,
        _ => Some(wanted),
    };
    crate::groups::set_direct(&mut tx, ws, user, direct)
        .await
        .map_err(internal)?;
    let settled = crate::groups::settle(&mut tx, ws, user, "").await?;
    tx.commit().await.map_err(internal)?;
    if settled.changed {
        notify_member(&state, UserId::from_uuid(user)).await;
    }
    Ok(())
}

/// Removes someone (an owner removing anyone, or anyone leaving). At once: their agents'
/// access to the workspace goes, and their connections drop the workspace.
async fn remove_member(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, user)): Path<(Uuid, Uuid)>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    let role = role_of(&state, auth.user, ws).await?;
    let leaving = user == *auth.user.as_uuid();
    if !leaving {
        owner(role)?;
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // The workspace first, so the owners counted below can't change meanwhile.
    if leaving {
        crate::groups::lock_workspaces(&mut tx, &[ws])
            .await
            .map_err(internal)?;
    } else {
        crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    }
    let current: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
         FOR NO KEY UPDATE",
    )
    .bind(ws)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let current = current.ok_or(AuthError::NotFound)?;
    if current == "owner" && owners(&mut tx, ws).await? <= 1 {
        return Err(AuthError::bad(
            "last_owner",
            "make someone else an owner first: a workspace needs one",
        ));
    }
    let mapped = crate::groups::mapped_roles(&mut tx, ws, user)
        .await
        .map_err(internal)?;
    if let Some((_, _, group)) = mapped.first() {
        return Err(AuthError::bad(
            "member_from_group",
            if leaving {
                format!(
                    "you're a member through your group {group} at your sign-in provider; ask \
                     its administrators, or this workspace's owners, to take you out"
                )
            } else {
                format!(
                    "they're a member through the group {group}: take them out of the group, \
                     or remove the group from this workspace"
                )
            },
        ));
    }
    remove_in(&mut tx, ws, user).await?;
    // An encrypted workspace's key is replaced, so they can't read anything written from now
    // on (docs/phase11.md §5.5): the next member's device to connect does it.
    let encrypted = crate::sync::keywork::rotation_due(&mut tx, ws)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    notify_member(&state, UserId::from_uuid(user)).await;
    if encrypted {
        crate::sync::keywork::nudge(&state, ws).await;
    }
    tracing::info!(%ws, %user, leaving, "removed from a workspace");
    Ok(())
}

/// Takes `user` out of `ws`: their membership, their page access there, their view history
/// there, and their agents' access to it.
pub(crate) async fn remove_in(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
) -> Result<(), AuthError> {
    sqlx::query("DELETE FROM workspace_members WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    // Their own document (their Ask chats, in an encrypted workspace) goes with them, and its key.
    sqlx::query(
        "DELETE FROM e2ee_container_epochs WHERE workspace_id = $1 AND container IN
             (SELECT id FROM documents WHERE workspace_id = $1 AND kind = 'account' AND created_by = $2)",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query(
        "DELETE FROM documents WHERE workspace_id = $1 AND kind = 'account' AND created_by = $2",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    // Their trees locked first (after the workspace's, which callers hold), so a group share
    // settling them meanwhile can't put a row back after this.
    let trees: Vec<Uuid> = sqlx::query_scalar(
        "SELECT tree_id FROM page_access WHERE workspace_id = $1 AND user_id = $2
         UNION SELECT a.tree_id FROM page_group_access a
         JOIN share_group_members m ON m.group_id = a.group_id
         WHERE a.workspace_id = $1 AND m.user_id = $2",
    )
    .bind(ws)
    .bind(user)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    crate::share_groups::lock_trees(conn, &trees)
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM page_access WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    // Out of the workspace's own groups too (DRU-16).
    sqlx::query(
        "DELETE FROM share_group_members m USING share_groups g
         WHERE g.id = m.group_id AND g.workspace_id = $1 AND g.kind = 'local' AND m.user_id = $2",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    sqlx::query("DELETE FROM page_viewers WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    // Agents signed in as them stop reaching it too: every agent request checks membership. Their
    // agent tokens' keys of it go now (docs/security/e2ee.md §6.9); the rotation that follows
    // leaves them out.
    sqlx::query(
        "DELETE FROM e2ee_token_keys k USING oauth_grants g
         WHERE k.grant_id = g.id AND k.workspace_id = $1 AND g.user_id = $2",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsChange {
    editors_can_invite: Option<bool>,
    allow_guests: Option<bool>,
}

async fn change_settings(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(change): Json<SettingsChange>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(role_of(&state, auth.user, ws).await?)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    sqlx::query(
        "UPDATE workspaces SET editors_can_invite = coalesce($2, editors_can_invite),
                               allow_guests = coalesce($3, allow_guests)
         WHERE id = $1",
    )
    .bind(ws)
    .bind(change.editors_can_invite)
    .bind(change.allow_guests)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinkChange {
    /// `editor` or `viewer` turns it on (a new link each time); `null` turns it off.
    role: Option<String>,
    #[serde(default)]
    domains: String,
}

#[derive(Debug, Serialize)]
struct LinkMade {
    link: Option<String>,
}

async fn set_invite_link(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(change): Json<LinkChange>,
) -> Result<Json<LinkMade>, AuthError> {
    writable(&auth)?;
    owner(role_of(&state, auth.user, ws).await?)?;
    let domains: Vec<String> = change
        .domains
        .split([' ', ','])
        .map(|d| d.trim().trim_start_matches('@').to_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    let role = match change.role.as_deref() {
        None => None,
        Some(r @ ("editor" | "viewer")) => Some(r),
        Some(_) => {
            return Err(AuthError::bad(
                "bad_role",
                "an invite link makes editors or viewers",
            ));
        }
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    let link = if let Some(role) = role {
        let token = new_token()?;
        sqlx::query(
            "UPDATE workspaces SET invite_link_hash = $2, invite_link_role = $3,
                                   invite_link_domains = $4
             WHERE id = $1",
        )
        .bind(ws)
        .bind(token_hash(&token))
        .bind(role)
        .bind(domains.join(" "))
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        Some(join_url(&state, &token))
    } else {
        sqlx::query(
            "UPDATE workspaces SET invite_link_hash = NULL, invite_link_role = NULL WHERE id = $1",
        )
        .bind(ws)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        None
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(LinkMade { link }))
}

/// What a join link is for.
enum Found {
    Invite {
        id: Uuid,
        ws: Uuid,
        email: String,
        role: String,
        page: Option<Uuid>,
        by: Option<Uuid>,
    },
    Link {
        ws: Uuid,
        role: String,
        domains: String,
    },
}

/// An invitation as `find` reads it: id, workspace, email, role, page, who invited.
type InviteRow = (Uuid, Uuid, String, String, Option<Uuid>, Option<Uuid>);

async fn find(conn: &mut PgConnection, token: &str) -> Result<Found, AuthError> {
    let hash = token_hash(token);
    let invite: Option<InviteRow> = sqlx::query_as(
        "SELECT i.id, i.workspace_id, i.email, i.role, i.page_id, i.invited_by
         FROM workspace_invites i JOIN workspaces w ON w.id = i.workspace_id
         WHERE i.token_hash = $1 AND i.used_at IS NULL AND i.revoked_at IS NULL
           AND i.expires_at > now() AND w.deleting_at IS NULL",
    )
    .bind(&hash)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    if let Some((id, ws, email, role, page, by)) = invite {
        return Ok(Found::Invite {
            id,
            ws,
            email,
            role,
            page,
            by,
        });
    }
    let link: Option<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, invite_link_role, invite_link_domains FROM workspaces
         WHERE invite_link_hash = $1 AND invite_link_role IS NOT NULL AND deleting_at IS NULL",
    )
    .bind(&hash)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    link.map(|(ws, role, domains)| Found::Link { ws, role, domains })
        .ok_or(AuthError::NotFound)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct JoinInfo {
    workspace: String,
    invited_by: Option<String>,
    role: String,
    /// For a page: it's one page shared, not the whole workspace.
    page: bool,
    /// The invited email, for an invitation (not for the workspace's link).
    email: Option<String>,
    signed_in: Option<String>,
    /// Why the signed-in account can't join, if it can't.
    problem: Option<String>,
    already: bool,
}

fn domain_ok(domains: &str, email: &str) -> bool {
    let domain = email.rsplit('@').next().unwrap_or_default().to_lowercase();
    domains.is_empty() || domains.split(' ').any(|d| d == domain)
}

/// The signed-in account on the join page.
struct Me {
    user: UserId,
    email: String,
    /// The address is proved theirs: a sign-up with a password or passkey takes any.
    verified: bool,
}

/// Why `me` can't join by what the link is for, if they can't.
fn problem(state: &AppState, found: &Found, me: &Me) -> Option<String> {
    let mine = &me.email;
    match found {
        Found::Invite { email, .. } if !email.eq_ignore_ascii_case(mine) => Some(format!(
            "You're signed in as {mine}, but the invitation is for {email}. Sign in as {email} to join."
        )),
        Found::Link { domains, .. } if !domain_ok(domains, mine) => Some(format!(
            "This link is only for addresses at {}.",
            domains.replace(' ', ", ")
        )),
        Found::Link { domains, .. } if !domains.is_empty() && !me.verified => {
            let how = if state
                .config()
                .auth
                .enabled_methods()
                .contains(&crate::config::LoginMethod::MagicLink)
            {
                "Sign in once with a link sent to that address to verify it, or ask"
            } else {
                "Ask"
            };
            Some(format!(
                "This link is only for verified addresses at {}, and {mine} isn't verified yet. \
                 {how} an owner of the workspace to invite you by email.",
                domains.replace(' ', ", ")
            ))
        }
        _ => None,
    }
}

async fn describe(
    state: &AppState,
    headers: &HeaderMap,
    token: &str,
) -> Result<(Found, Option<Me>, JoinInfo), AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let found = find(&mut tx, token).await?;
    let session = crate::auth::session::current(state, headers).await?;
    let me: Option<Me> = match session {
        Some(s) => {
            let (email, verified): (String, bool) =
                sqlx::query_as("SELECT email, email_verified FROM users WHERE id = $1")
                    .bind(s.user.as_uuid())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(internal)?;
            Some(Me {
                user: s.user,
                email,
                verified,
            })
        }
        None => None,
    };
    let (ws, role, page, email, by) = match &found {
        Found::Invite {
            ws,
            role,
            page,
            email,
            by,
            ..
        } => (*ws, role.clone(), page.is_some(), Some(email.clone()), *by),
        Found::Link { ws, role, .. } => (*ws, role.clone(), false, None, None),
    };
    let invited_by: Option<String> = match by {
        Some(by) => sqlx::query_scalar(
            "SELECT coalesce(nullif(display_name, ''), email) FROM users WHERE id = $1",
        )
        .bind(by)
        .fetch_optional(&mut *tx)
        .await
        .map_err(internal)?,
        None => None,
    };
    let already = match &me {
        Some(Me { user, .. }) => sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2)",
        )
        .bind(ws)
        .bind(user.as_uuid())
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?,
        None => false,
    };
    tx.commit().await.map_err(internal)?;
    let problem = me.as_ref().and_then(|me| problem(state, &found, me));
    let name = match &me {
        Some(Me { user, .. }) => store::workspace_name(state, *user, ws).await.ok(),
        None => None,
    };
    // Someone not yet a member can't read the workspace document: the system reads the name.
    let name = match name.filter(|n| !n.is_empty()) {
        Some(n) => n,
        None => system_workspace_name(state, ws).await,
    };
    let info = JoinInfo {
        workspace: name,
        invited_by,
        role,
        page,
        email,
        signed_in: me.as_ref().map(|me| me.email.clone()),
        problem,
        already,
    };
    Ok((found, me, info))
}

/// A workspace's name, read as the system (for someone not a member yet).
pub(crate) async fn system_workspace_name(state: &AppState, ws: Uuid) -> String {
    let read = async {
        let mut tx = state.db().as_system().await?;
        let opened = store::load(state, &mut tx, ws).await?;
        tx.commit().await?;
        let Some(opened) = opened else {
            return Ok::<_, anyhow::Error>(String::new());
        };
        let doc = drusite_crdt::Workspace::load_all(&opened.parts())?;
        Ok(doc
            .settings()?
            .into_iter()
            .find_map(|(k, v)| match v {
                drusite_crdt::SettingValue::Text(t) if k == "workspaceName" => Some(t),
                _ => None,
            })
            .unwrap_or_default())
    };
    read.await
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Personal".to_owned())
}

async fn join_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Result<Json<JoinInfo>, AuthError> {
    Ok(Json(describe(&state, &headers, &token).await?.2))
}

/// Joins as the signed-in browser's account.
async fn join(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Result<Json<JoinInfo>, AuthError> {
    let (found, me, mut info) = describe(&state, &headers, &token).await?;
    let me = me.ok_or(AuthError::Unauthorized("not_signed_in", "sign in first"))?;
    let user = me.user;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // What the link is for, read again with the workspace locked: used, revoked or replaced
    // meanwhile (or used by this person, who was then removed), it lets nobody in.
    let (Found::Invite { ws, .. } | Found::Link { ws, .. }) = &found;
    crate::groups::lock_workspaces(&mut tx, &[*ws])
        .await
        .map_err(internal)?;
    let found = find(&mut tx, &token).await?;
    if let Some(problem) = problem(&state, &found, &me) {
        return Err(AuthError::bad("cannot_join", problem));
    }
    let ws = match &found {
        Found::Invite {
            id, ws, role, page, ..
        } => {
            // Used first: revoking it, or moving its page to Private, waits for this or wins.
            let taken = sqlx::query(
                "UPDATE workspace_invites SET used_at = now(), used_by = $2
                 WHERE id = $1 AND used_at IS NULL AND revoked_at IS NULL",
            )
            .bind(id)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
            if taken.rows_affected() == 0 {
                return Err(AuthError::NotFound);
            }
            match page {
                // A page: a member gets the page; anyone else joins as a guest of it.
                Some(page) => {
                    let member: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM workspace_members
                                        WHERE workspace_id = $1 AND user_id = $2)",
                    )
                    .bind(ws)
                    .bind(user.as_uuid())
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(internal)?;
                    if !member {
                        // Guests may have been turned off since the invitation was made.
                        if !crate::access::guests_allowed(&state, &mut tx, *ws).await? {
                            return Err(guests_off());
                        }
                        crate::access::add_guest(&mut tx, *ws, *user.as_uuid()).await?;
                    }
                    crate::access::grant(&mut tx, *ws, *page, *user.as_uuid(), role).await?;
                }
                None => add_member(&mut tx, *ws, *user.as_uuid(), role).await?,
            }
            *ws
        }
        Found::Link { ws, role, .. } => {
            add_member(&mut tx, *ws, *user.as_uuid(), role).await?;
            *ws
        }
    };
    tx.commit().await.map_err(internal)?;
    if let Found::Invite {
        page: Some(page), ..
    } = &found
    {
        crate::access::changed(&state, ws, *page).await;
    }
    notify_member(&state, user).await;
    // An encrypted workspace: someone who may invite wraps its key to them (§5.1).
    crate::sync::keywork::nudge(&state, ws).await;
    tracing::info!(%ws, %user, "joined a workspace");
    info.already = true;
    Ok(Json(info))
}

/// Adds a member, or raises a guest to a member. An existing member keeps the higher role.
async fn add_member(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
    role: &str,
) -> Result<(), AuthError> {
    crate::groups::lock_workspaces(conn, &[ws])
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO workspace_members (workspace_id, user_id, role) VALUES ($1, $2, $3)
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = CASE
             WHEN workspace_members.role = 'owner' OR excluded.role = 'owner' THEN 'owner'
             WHEN workspace_members.role = 'editor' OR excluded.role = 'editor' THEN 'editor'
             ELSE 'viewer' END",
    )
    .bind(ws)
    .bind(user)
    .bind(role)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    // Their direct source: the higher of what they had directly and this.
    sqlx::query(
        "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, $3)
         ON CONFLICT (workspace_id, user_id) WHERE mapping_id IS NULL DO UPDATE SET role = CASE
             WHEN member_sources.role = 'owner' OR excluded.role = 'owner' THEN 'owner'
             WHEN member_sources.role = 'editor' OR excluded.role = 'editor' THEN 'editor'
             ELSE 'viewer' END",
    )
    .bind(ws)
    .bind(user)
    .bind(role)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    crate::groups::settle(conn, ws, user, "").await?;
    // Pages shared with a group they're in (DRU-16).
    crate::share_groups::settle_people(conn, Some(&[ws]), &[user])
        .await
        .map_err(internal)?;
    sqlx::query("DELETE FROM workspace_guests WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
    Ok(())
}

/// Whether an invitation for `email` is waiting, so signing up may make the account even when
/// self-signup is off.
pub async fn invited(state: &AppState, email: &str) -> bool {
    if !state.config().workspaces.invites_create_accounts {
        return false;
    }
    let found: Result<bool, _> = async {
        let mut tx = state.db().as_system().await?;
        let found: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_invites
                            WHERE lower(email) = lower($1) AND used_at IS NULL
                              AND revoked_at IS NULL AND expires_at > now())",
        )
        .bind(email)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(found)
    }
    .await;
    found.unwrap_or(false)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Membership {
    /// `member`, `guest`, `removed` (this person was in it and isn't any more), `stranger` (it
    /// exists, and this person never was in it), `deleted` (its owner deleted it) or `missing`
    /// (this server has no such workspace).
    state: String,
}

/// What became of a workspace a device holds: still theirs, or removed, deleted or unknown.
/// A device asks when the workspace isn't in its account's list any more, and deletes its copy if
/// they were removed or it was deleted. So only someone who really was in it is `removed`: a
/// `stranger` may hold notes a lost server had, which another of its people brought back first.
async fn membership(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Membership>, AuthError> {
    let (here, deleting, member, guest, was_in): (bool, bool, bool, bool, bool) =
        sys!(state, sqlx::query_as(
            "SELECT w.id IS NOT NULL, w.deleting_at IS NOT NULL,
                    EXISTS (SELECT 1 FROM workspace_members m WHERE m.workspace_id = $1 AND m.user_id = $2),
                    EXISTS (SELECT 1 FROM workspace_guests g WHERE g.workspace_id = $1 AND g.user_id = $2),
                    EXISTS (SELECT 1 FROM workspace_departures d WHERE d.workspace_id = $1 AND d.user_id = $2)
             FROM (SELECT 1) one LEFT JOIN workspaces w ON w.id = $1",
        )
        .bind(ws)
        .bind(auth.user.as_uuid()), fetch_one)
        .map_err(internal)?;
    let state = match (here, deleting) {
        // Deleted for good since this person was in it.
        (false, _) if was_in => "deleted",
        (false, _) => "missing",
        _ if !member && !guest && !was_in => "stranger",
        (true, true) => "deleted",
        _ if member => "member",
        _ if guest => "guest",
        _ => "removed",
    };
    Ok(Json(Membership {
        state: state.to_owned(),
    }))
}

/// Everyone with something in `ws`: its members and its guests.
async fn everyone_in(conn: &mut PgConnection, ws: Uuid) -> Result<Vec<Uuid>, AuthError> {
    sqlx::query_scalar(
        "SELECT user_id FROM workspace_members WHERE workspace_id = $1
         UNION SELECT user_id FROM workspace_guests WHERE workspace_id = $1",
    )
    .bind(ws)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)
}

/// Deletes a workspace, as its owner: gone from everyone's list at once, and for good after
/// [`RESTORE_DAYS`] unless restored.
async fn delete_workspace(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(role_of(&state, auth.user, ws).await?)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    sqlx::query("UPDATE workspaces SET deleting_at = now() WHERE id = $1 AND deleting_at IS NULL")
        .bind(ws)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let people = everyone_in(&mut tx, ws).await?;
    tx.commit().await.map_err(internal)?;
    notify_members(&state, people).await;
    tracing::info!(%ws, user = %auth.user, "workspace deleted, restorable for {RESTORE_DAYS} days");
    Ok(())
}

async fn restore_workspace(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(role_of(&state, auth.user, ws).await?)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, true).await?;
    sqlx::query("UPDATE workspaces SET deleting_at = NULL WHERE id = $1")
        .bind(ws)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let people = everyone_in(&mut tx, ws).await?;
    tx.commit().await.map_err(internal)?;
    // Theirs again: open connections were refused its pages meanwhile.
    notify_members(&state, people).await;
    // Groups were left alone while it was deleted: bring everyone in line again.
    crate::groups::reapply_workspace(&state, ws).await;
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Deleted {
    id: Uuid,
    name: String,
    /// When it goes for good, in Unix milliseconds.
    deleted_for_good_at: i64,
}

async fn deleted_workspaces(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<Vec<Deleted>>, AuthError> {
    let rows: Vec<(Uuid, OffsetDateTime)> = sys!(
        state,
        sqlx::query_as(
            "SELECT w.id, w.deleting_at FROM workspaces w
         JOIN workspace_members m ON m.workspace_id = w.id
         WHERE m.user_id = $1 AND m.role = 'owner' AND w.deleting_at IS NOT NULL
         ORDER BY w.deleting_at DESC",
        )
        .bind(auth.user.as_uuid()),
        fetch_all
    )
    .map_err(internal)?;
    let mut out = Vec::new();
    for (id, at) in rows {
        out.push(Deleted {
            id,
            name: system_workspace_name(&state, id).await,
            deleted_for_good_at: ms(at + time::Duration::days(RESTORE_DAYS)),
        });
    }
    Ok(Json(out))
}

/// Deletes for good the workspaces deleted more than [`RESTORE_DAYS`] ago: their documents,
/// files' records, search index, history and keys go with them (so what's left in S3 can't be
/// opened). Runs hourly.
pub async fn purge(state: &AppState) -> anyhow::Result<u64> {
    let mut tx = state.db().as_system().await?;
    let gone =
        sqlx::query("DELETE FROM workspaces WHERE deleting_at < now() - make_interval(days => $1)")
            .bind(i32::try_from(RESTORE_DAYS).unwrap_or(30))
            .execute(&mut *tx)
            .await?
            .rows_affected();
    tx.commit().await?;
    if gone > 0 {
        tracing::info!(gone, "deleted workspaces for good");
    }
    Ok(gone)
}
