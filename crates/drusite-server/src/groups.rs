// SPDX-License-Identifier: AGPL-3.0-or-later

//! Roles from groups at an OIDC provider (DRU-13, docs/self-hosting/groups.md).
//!
//! - **Mappings**: a workspace says "members of group G at provider P are editors here". Its
//!   owners make them, for groups a server admin opened to them; server admins (a provider's
//!   `admin_groups`) may map any group in workspaces they own.
//! - **Sources**: every membership records why it exists (`member_sources`): a direct source
//!   (an invitation, a link, an owner's choice, making the workspace) and one per mapping. The
//!   role in `workspace_members` is the highest of them, so every access check is unchanged.
//!   Leaving a group takes away that group's source only; with none left, the person is out.
//! - **When**: a person's groups are read at each sign-in and again on a schedule
//!   (`refresh_groups_minutes`, in `auth::oidc`), and [`apply_user`] brings their sources in
//!   line. A changed mapping is applied by [`run_mappings`] to everyone it concerns, on any
//!   node, so a restart or a crash loses nothing.
//! - **Never**: the last owner is never removed or demoted (they keep a direct owner source,
//!   and the change is logged); in an encrypted workspace a mapping adds nobody by itself:
//!   they wait for an owner's approval (DRU-15), and removals replace the keys; a workspace
//!   being deleted is left as it is until it's restored or gone.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};

/// The most groups kept per account and provider, and the longest name.
pub(crate) const MAX_GROUPS: usize = 500;
pub(crate) const MAX_GROUP_LEN: usize = 256;
/// The most mappings a workspace may have.
const MAX_MAPPINGS: i64 = 100;
/// How long a node may work on one mapping before another may take it over.
const LEASE_MINUTES: i32 = 10;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/group-mappings",
            get(list_mappings).post(add_mapping),
        )
        .route(
            "/api/v1/workspaces/{ws}/group-mappings/{id}",
            patch(change_mapping).delete(remove_mapping),
        )
        .route(
            "/api/v1/workspaces/{ws}/members/{user}/keep",
            put(keep_member),
        )
        .route(
            "/api/v1/workspaces/{ws}/group-mappings/approve",
            post(approve_waiting),
        )
        .route("/api/v1/workspaces/{ws}/membership-events", get(events))
        .route("/api/v1/admin", get(admin_status))
        .route("/api/v1/admin/groups", get(admin_groups))
        .route(
            "/api/v1/admin/groups/grants",
            post(add_grant).delete(remove_grant),
        )
        .route("/api/v1/admin/accounts", get(admin_account))
        .route(
            "/api/v1/admin/accounts/{user}/refresh",
            post(admin_refresh_account),
        )
        .route(
            "/api/v1/admin/groups/{provider}/{group}",
            delete(forget_group),
        )
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// A role's rank: owner above editor above viewer; anything else below them all.
pub(crate) fn rank(role: &str) -> u8 {
    match role {
        "owner" => 3,
        "editor" => 2,
        "viewer" => 1,
        _ => 0,
    }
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

/// A group name as a provider sends it: kept exactly, but not empty, not too long, and with no
/// control characters.
pub(crate) fn clean_group(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty() && name.len() <= MAX_GROUP_LEN && !name.chars().any(char::is_control))
        .then_some(name)
}

// ---------------------------------------------------------------------------------------------
// Locks
//
// Every path that changes memberships takes its locks in one order, so two of them (on any
// nodes) never wait on each other in a circle: a person (an advisory lock, see [`lock_person`]),
// then the directory shares' (see [`lock_group_shares`]), then workspaces' rows (by id), then
// `workspace_members` rows. The row locks are `NO KEY
// UPDATE`, which doesn't stop anyone inserting rows that refer to them (pages, edits,
// sessions): only other membership changes wait.

/// Serializes the membership changes of one person: applying their groups, deleting their
/// account. An advisory lock, not the `users` row, so their own writes never wait on it.
pub(crate) async fn lock_person(conn: &mut PgConnection, user: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('drusite person ' || $1::text, 0))")
        .bind(user)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Locks workspaces' rows, in id order, before any of their members' rows.
pub(crate) async fn lock_workspaces(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT id FROM workspaces WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE")
        .bind(ids)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Locks `ws`, then checks that `by` owns it as things are now, so losing the role meanwhile stops
/// what they asked for. `deleted`: also while it's deleted (to restore it, say).
pub(crate) async fn lock_as_owner(
    conn: &mut PgConnection,
    ws: Uuid,
    by: UserId,
    deleted: bool,
) -> Result<(), AuthError> {
    lock_workspaces(conn, &[ws]).await?;
    let owner: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
                        WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.role = 'owner'
                          AND (w.deleting_at IS NULL OR $3))",
    )
    .bind(ws)
    .bind(by.as_uuid())
    .bind(deleted)
    .fetch_one(&mut *conn)
    .await?;
    if owner {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "not_owner",
            "only the workspace's owners can do that",
        ))
    }
}

/// Between applying someone's groups and starting to share with a directory group: shared among
/// people's groups being applied, alone for the group's first share (`first_share`), which reads
/// who is in it. Otherwise someone who just left could be read as still in it, and their groups
/// applied before the share is there to take them out of. Taken after the person's lock and before
/// any other.
pub(crate) async fn lock_group_shares(
    conn: &mut PgConnection,
    first_share: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query(if first_share {
        "SELECT pg_advisory_xact_lock(hashtextextended('drusite directory shares', 0))"
    } else {
        "SELECT pg_advisory_xact_lock_shared(hashtextextended('drusite directory shares', 0))"
    })
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A deadlock or a serialization failure: the transaction can simply be tried again.
fn retryable(error: &AuthError) -> bool {
    matches!(error, AuthError::Internal(e)
        if e.downcast_ref::<sqlx::Error>().and_then(|e| match e {
            sqlx::Error::Database(db) => db.code().map(|c| c == "40P01" || c == "40001"),
            _ => None,
        }) == Some(true))
}

// ---------------------------------------------------------------------------------------------
// Sources and settling

/// Sets `user`'s direct source in `ws` to `role`, or removes it (`None`). The membership row
/// must exist. Call [`settle`] after.
pub(crate) async fn set_direct(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
    role: Option<&str>,
) -> Result<(), sqlx::Error> {
    match role {
        Some(role) => {
            sqlx::query(
                "INSERT INTO member_sources (workspace_id, user_id, role) VALUES ($1, $2, $3)
                 ON CONFLICT (workspace_id, user_id) WHERE mapping_id IS NULL
                 DO UPDATE SET role = excluded.role",
            )
            .bind(ws)
            .bind(user)
            .bind(role)
            .execute(&mut *conn)
            .await?;
        }
        None => {
            sqlx::query(
                "DELETE FROM member_sources
                 WHERE workspace_id = $1 AND user_id = $2 AND mapping_id IS NULL",
            )
            .bind(ws)
            .bind(user)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// The roles `user`'s mappings give in `ws`, highest first, with the group behind each.
pub(crate) async fn mapped_roles(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
) -> Result<Vec<(String, String, String)>, sqlx::Error> {
    let mut rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT s.role, m.provider, m.group_name FROM member_sources s
         JOIN group_mappings m ON m.id = s.mapping_id
         WHERE s.workspace_id = $1 AND s.user_id = $2",
    )
    .bind(ws)
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    rows.sort_by(|a, b| rank(&b.0).cmp(&rank(&a.0)).then(a.2.cmp(&b.2)));
    Ok(rows)
}

/// What [`settle`] did.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Settled {
    /// The role changed, or the person was added or removed.
    pub changed: bool,
    /// The workspace is encrypted and its key is now due to be replaced.
    pub rotate: bool,
}

async fn log(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
    change: &str,
    role: Option<&str>,
    source: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO membership_events (workspace_id, user_id, change, role, source)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(ws)
    .bind(user)
    .bind(change)
    .bind(role)
    .bind(source)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Brings `user`'s role in `ws` in line with their sources: the highest of them, or out of the
/// workspace with none. The last owner is never demoted or removed: they keep a direct owner
/// source instead, and that's logged. Locks the workspace's row (callers lock it before any
/// member's row, see [`lock_workspaces`]), so two people settling at once can't both decide
/// they aren't the last owner. `cause` names what changed, for the log.
pub(crate) async fn settle(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
    cause: &str,
) -> Result<Settled, AuthError> {
    lock_workspaces(conn, &[ws]).await?;
    let current: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
         FOR NO KEY UPDATE",
    )
    .bind(ws)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(current) = current else {
        return Ok(Settled::default());
    };
    let roles: Vec<String> = sqlx::query_scalar(
        "SELECT role FROM member_sources WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws)
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let wanted = roles.iter().max_by_key(|r| rank(r)).cloned();
    if wanted.as_deref() == Some(current.as_str()) {
        return Ok(Settled::default());
    }
    if current == "owner" && wanted.as_deref() != Some("owner") {
        let owners: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM workspace_members WHERE workspace_id = $1 AND role = 'owner'",
        )
        .bind(ws)
        .fetch_one(&mut *conn)
        .await?;
        if owners <= 1 {
            set_direct(conn, ws, user, Some("owner")).await?;
            log(conn, ws, user, "kept_last_owner", Some("owner"), cause).await?;
            tracing::info!(%ws, %user, cause, "kept as the workspace's last owner");
            return Ok(Settled::default());
        }
    }
    match wanted {
        Some(role) => {
            sqlx::query(
                "UPDATE workspace_members SET role = $3 WHERE workspace_id = $1 AND user_id = $2",
            )
            .bind(ws)
            .bind(user)
            .bind(&role)
            .execute(&mut *conn)
            .await?;
            log(conn, ws, user, "role", Some(&role), cause).await?;
            Ok(Settled {
                changed: true,
                ..Settled::default()
            })
        }
        None => {
            crate::members::remove_in(conn, ws, user).await?;
            let rotate = crate::sync::keywork::rotation_due(conn, ws)
                .await
                .map_err(internal)?;
            log(conn, ws, user, "removed", None, cause).await?;
            Ok(Settled {
                changed: true,
                rotate,
            })
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Applying mappings to a person

/// The (provider, group) pairs that count for `user`: those of providers that are configured,
/// on, and read groups.
pub(crate) async fn groups_of(
    state: &AppState,
    conn: &mut PgConnection,
    user: Uuid,
) -> Result<(Vec<String>, Vec<String>), sqlx::Error> {
    // A provider that deactivated them (SCIM) vouches for none of their groups, those its tokens
    // named too.
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT i.provider, i.groups FROM oidc_identities i
         WHERE i.user_id = $1
           AND NOT EXISTS (SELECT 1 FROM scim_users u WHERE u.provider = i.provider
                             AND u.user_id = i.user_id AND NOT u.active)",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    let oidc = &state.config().auth.oidc;
    // A SCIM provider that hasn't pushed a group yet (SCIM just turned on): its claim groups
    // still count, so nobody loses a role before the first push arrives.
    let pushing: Vec<String> = sqlx::query_scalar("SELECT DISTINCT provider FROM scim_groups")
        .fetch_all(&mut *conn)
        .await?;
    let (mut providers, mut groups) = (Vec::new(), Vec::new());
    for (provider, list) in rows {
        if !oidc
            .get(&provider)
            .is_some_and(|c| c.reads_groups() && !(c.scim && pushing.contains(&provider)))
        {
            continue;
        }
        for group in list {
            providers.push(provider.clone());
            groups.push(group);
        }
    }
    // A provider that pushes by SCIM: the groups it pushed, by their ID, while active.
    let pushed: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.provider, m.group_id::text FROM scim_users u
         JOIN scim_group_members m ON m.provider = u.provider AND m.member_id = u.id
         WHERE u.user_id = $1 AND u.active",
    )
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    for (provider, group) in pushed {
        if oidc.get(&provider).is_some_and(|c| c.enabled && c.scim) {
            providers.push(provider);
            groups.push(group);
        }
    }
    Ok((providers, groups))
}

/// Puts `user` on the waiting list for what mapping `d` would give them (or updates the role
/// it would give). Whether they started waiting just now.
async fn wait(
    conn: &mut PgConnection,
    d: &(Uuid, Uuid, String, String),
    user: Uuid,
) -> Result<bool, sqlx::Error> {
    let started: bool = sqlx::query_scalar(
        "INSERT INTO members_waiting (workspace_id, user_id, mapping_id, role)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (workspace_id, user_id, mapping_id) DO UPDATE SET role = excluded.role
         RETURNING (xmax = 0)",
    )
    .bind(d.1)
    .bind(user)
    .bind(d.0)
    .bind(&d.2)
    .fetch_one(&mut *conn)
    .await?;
    Ok(started)
}

/// Brings `user`'s mapped sources in line with their groups and the mappings, in every
/// workspace, and settles each workspace that changed. Their connections start over if
/// anything did. Tried again on a deadlock; on success their groups are no longer pending.
pub async fn apply_user(state: &AppState, user: Uuid) -> Result<(), AuthError> {
    let mut tries = 0u64;
    loop {
        match apply_user_once(state, user).await {
            Err(error) if tries < 3 && retryable(&error) => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50 * tries)).await;
            }
            done => return done,
        }
    }
}

async fn apply_user_once(state: &AppState, user: Uuid) -> Result<(), AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // One at a time per person: a sign-in, a refresh and a mapping's job may race.
    lock_person(&mut tx, user).await?;
    lock_group_shares(&mut tx, false).await?;
    sqlx::query("UPDATE oidc_identities SET groups_pending = false WHERE user_id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM groups_pending WHERE user_id = $1")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let (providers, groups) = groups_of(state, &mut tx, user).await?;
    // What the mappings say. Workspaces being deleted are left alone, both ways. In an encrypted
    // one, a mapping adds nobody and raises nobody's role by itself: an owner approves it.
    let desired: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT m.id, m.workspace_id, m.role, m.provider || ':' || m.group_name
         FROM group_mappings m JOIN workspaces w ON w.id = m.workspace_id
         WHERE NOT m.removing AND w.deleting_at IS NULL
           AND (m.provider, m.group_name) IN (SELECT * FROM unnest($1::text[], $2::text[]))",
    )
    .bind(&providers)
    .bind(&groups)
    .fetch_all(&mut *tx)
    .await?;
    let waiting: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT w.mapping_id, w.workspace_id FROM members_waiting w
             JOIN workspaces ws ON ws.id = w.workspace_id
             WHERE w.user_id = $1 AND ws.deleting_at IS NULL",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let current: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT s.mapping_id, s.workspace_id, s.role, m.provider || ':' || m.group_name
         FROM member_sources s
         JOIN group_mappings m ON m.id = s.mapping_id
         JOIN workspaces w ON w.id = s.workspace_id
         WHERE s.user_id = $1 AND w.deleting_at IS NULL",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let now: BTreeMap<Uuid, &(Uuid, Uuid, String, String)> =
        current.iter().map(|c| (c.0, c)).collect();
    let wanted: BTreeSet<Uuid> = desired.iter().map(|d| d.0).collect();

    // Every workspace touched, locked in one order so concurrent people can't deadlock.
    let mut touched: BTreeMap<Uuid, String> = BTreeMap::new();
    for d in &desired {
        if now.get(&d.0).is_none_or(|c| c.2 != d.2) {
            touched.entry(d.1).or_insert_with(|| d.3.clone());
        }
    }
    for c in &current {
        if !wanted.contains(&c.0) {
            touched.entry(c.1).or_insert_with(|| c.3.clone());
        }
    }
    for w in &waiting {
        if !wanted.contains(&w.0) {
            touched.entry(w.1).or_default();
        }
    }
    if touched.is_empty() {
        // Their groups may still decide which pages they have (DRU-16); no workspace lock
        // follows, so the trees' locks come in order.
        let shared =
            crate::share_groups::sync_person(&mut tx, user, &providers, &groups, &[]).await?;
        tx.commit().await.map_err(internal)?;
        if !shared.is_empty() {
            crate::members::notify_member(state, UserId::from_uuid(user)).await;
            crate::share_groups::nudge(state, &shared).await;
        }
        return Ok(());
    }
    let ids: Vec<Uuid> = touched.keys().copied().collect();
    lock_workspaces(&mut tx, &ids).await?;
    // A membership made by a server older than sources has none: it's direct. (Without this,
    // losing a group would take such a member out.)
    sqlx::query(
        "INSERT INTO member_sources (workspace_id, user_id, role)
         SELECT m.workspace_id, m.user_id, m.role FROM workspace_members m
         WHERE m.user_id = $1 AND m.workspace_id = ANY($2)
           AND NOT EXISTS (SELECT 1 FROM member_sources s
                           WHERE s.workspace_id = m.workspace_id AND s.user_id = m.user_id)",
    )
    .bind(user)
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    // Under the locks, as they are now: which of them are encrypted (a conversion may have
    // finished meanwhile), and this person's sources (an owner's approval may have added one).
    let sealed: BTreeSet<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspaces WHERE id = ANY($1) AND encryption = 'encrypted'",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    let current: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT s.mapping_id, s.workspace_id, s.role, m.provider || ':' || m.group_name
         FROM member_sources s
         JOIN group_mappings m ON m.id = s.mapping_id
         JOIN workspaces w ON w.id = s.workspace_id
         WHERE s.user_id = $1 AND w.deleting_at IS NULL",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    let now: BTreeMap<Uuid, &(Uuid, Uuid, String, String)> =
        current.iter().map(|c| (c.0, c)).collect();

    let mut changed = false;
    let mut still_waiting: Vec<Uuid> = Vec::new();
    for d in &desired {
        match now.get(&d.0) {
            // An encrypted workspace: a source for someone who is a member already (they hold
            // the key); anyone else waits for an owner. Checked under the workspace's lock, so an
            // approval or a removal can't slip in between.
            None if sealed.contains(&d.1) => {
                let role_now: Option<String> = sqlx::query_scalar(
                    "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2",
                )
                .bind(d.1)
                .bind(user)
                .fetch_optional(&mut *tx)
                .await?;
                match role_now {
                    // A member already, and the group gives no more than they have: a source.
                    Some(r) if rank(&d.2) <= rank(&r) => {
                        sqlx::query(
                            "INSERT INTO member_sources (workspace_id, user_id, mapping_id, role)
                             VALUES ($1, $2, $3, $4)
                             ON CONFLICT (workspace_id, user_id, mapping_id)
                                 WHERE mapping_id IS NOT NULL DO NOTHING",
                        )
                        .bind(d.1)
                        .bind(user)
                        .bind(d.0)
                        .bind(&d.2)
                        .execute(&mut *tx)
                        .await?;
                    }
                    // Not a member, or the group would raise them (to owner, say, who may
                    // let others in): an owner approves it first.
                    _ => {
                        if wait(&mut tx, d, user).await? {
                            log(&mut tx, d.1, user, "waiting", Some(&d.2), &d.3).await?;
                        }
                        still_waiting.push(d.0);
                    }
                }
            }
            None => {
                let added = sqlx::query(
                    "INSERT INTO workspace_members (workspace_id, user_id, role)
                     VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
                )
                .bind(d.1)
                .bind(user)
                .bind(&d.2)
                .execute(&mut *tx)
                .await?;
                if added.rows_affected() == 1 {
                    // A guest of the workspace becomes a member, as with an invitation.
                    sqlx::query(
                        "DELETE FROM workspace_guests WHERE workspace_id = $1 AND user_id = $2",
                    )
                    .bind(d.1)
                    .bind(user)
                    .execute(&mut *tx)
                    .await?;
                    log(&mut tx, d.1, user, "added", Some(&d.2), &d.3).await?;
                    changed = true;
                }
                sqlx::query(
                    "INSERT INTO member_sources (workspace_id, user_id, mapping_id, role)
                     VALUES ($1, $2, $3, $4)",
                )
                .bind(d.1)
                .bind(user)
                .bind(d.0)
                .bind(&d.2)
                .execute(&mut *tx)
                .await?;
            }
            // A mapping's role raised, in an encrypted workspace: the raise waits for an owner;
            // the source keeps the role it had.
            Some(c) if sealed.contains(&d.1) && rank(&d.2) > rank(&c.2) => {
                if wait(&mut tx, d, user).await? {
                    log(&mut tx, d.1, user, "waiting", Some(&d.2), &d.3).await?;
                }
                still_waiting.push(d.0);
            }
            Some(c) if c.2 != d.2 => {
                sqlx::query(
                    "UPDATE member_sources SET role = $3
                     WHERE user_id = $1 AND mapping_id = $2",
                )
                .bind(user)
                .bind(d.0)
                .bind(&d.2)
                .execute(&mut *tx)
                .await?;
            }
            Some(_) => {}
        }
    }
    for c in &current {
        if !wanted.contains(&c.0) {
            sqlx::query("DELETE FROM member_sources WHERE user_id = $1 AND mapping_id = $2")
                .bind(user)
                .bind(c.0)
                .execute(&mut *tx)
                .await?;
        }
    }
    // No longer waiting: they left the group, the mapping went, they were approved, or the
    // workspace isn't encrypted any more.
    sqlx::query(
        "DELETE FROM members_waiting
         WHERE user_id = $1 AND workspace_id = ANY($2) AND NOT (mapping_id = ANY($3))",
    )
    .bind(user)
    .bind(&ids)
    .bind(&still_waiting)
    .execute(&mut *tx)
    .await?;
    let mut rotate = Vec::new();
    for (ws, cause) in &touched {
        let settled = settle(&mut tx, *ws, user, cause).await?;
        changed |= settled.changed;
        if settled.rotate {
            rotate.push(*ws);
        }
    }
    // The pages their groups share with them (DRU-16), now that the workspaces they're in are
    // settled: after the workspaces' locks, the trees'.
    let shared = crate::share_groups::sync_person(&mut tx, user, &providers, &groups, &ids).await?;
    changed |= !shared.is_empty();
    tx.commit().await.map_err(internal)?;
    crate::share_groups::nudge(state, &shared).await;
    if changed {
        crate::members::notify_member(state, UserId::from_uuid(user)).await;
        tracing::info!(%user, workspaces = touched.len(), "roles from groups applied");
    }
    for ws in rotate {
        crate::sync::keywork::nudge(state, ws).await;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Applying changed mappings

/// Applies every mapping that changed (or is being removed) to everyone it concerns, then marks
/// it applied (or deletes it). Any node may run it; each mapping is leased to one at a time.
pub async fn run_mappings(state: &AppState) -> anyhow::Result<usize> {
    let mut done = 0;
    loop {
        let mut tx = state.db().as_system().await?;
        let claimed: Option<(Uuid, String, String, i32, bool)> = sqlx::query_as(
            "UPDATE group_mappings SET applying_until = now() + make_interval(mins => $1)
             WHERE id = (SELECT m.id FROM group_mappings m
                         JOIN workspaces w ON w.id = m.workspace_id
                         -- A workspace being deleted waits: restoring it applies them again.
                         WHERE (m.removing OR m.applied_version < m.version)
                           AND (m.applying_until IS NULL OR m.applying_until < now())
                           AND w.deleting_at IS NULL
                         ORDER BY m.created_at LIMIT 1 FOR UPDATE OF m SKIP LOCKED)
             RETURNING id, provider, group_name, version, removing",
        )
        .bind(LEASE_MINUTES)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let Some((id, provider, group, version, removing)) = claimed else {
            return Ok(done);
        };
        let mut tx = state.db().as_system().await?;
        let people: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM oidc_identities WHERE provider = $1 AND groups @> ARRAY[$2]
             UNION SELECT u.user_id FROM scim_group_members m
                 JOIN scim_users u ON u.provider = m.provider AND u.id = m.member_id
                 WHERE m.provider = $1 AND m.group_id::text = $2
             UNION SELECT user_id FROM member_sources WHERE mapping_id = $3
             UNION SELECT user_id FROM members_waiting WHERE mapping_id = $3",
        )
        .bind(&provider)
        .bind(&group)
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let mut failed = 0usize;
        for (n, person) in people.iter().enumerate() {
            if let Err(error) = apply_user(state, *person).await {
                tracing::warn!(%error, mapping = %id, user = %person, "applying a group mapping");
                failed += 1;
            }
            if n % 200 == 199 {
                // Still at it: keep the lease.
                let mut tx = state.db().as_system().await?;
                sqlx::query(
                    "UPDATE group_mappings SET applying_until = now() + make_interval(mins => $2)
                     WHERE id = $1",
                )
                .bind(id)
                .bind(LEASE_MINUTES)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
            }
        }
        let mut tx = state.db().as_system().await?;
        let finished = if failed > 0 {
            false
        } else if removing {
            // Gone only once nobody holds a source from it: the cascade must never take one
            // away unsettled.
            sqlx::query(
                "DELETE FROM group_mappings WHERE id = $1 AND removing
                   AND NOT EXISTS (SELECT 1 FROM member_sources WHERE mapping_id = $1)",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected()
                == 1
        } else {
            // A change made meanwhile has a higher version: it stays pending.
            sqlx::query(
                "UPDATE group_mappings SET applied_version = greatest(applied_version, $2),
                     applying_until = NULL
                 WHERE id = $1",
            )
            .bind(id)
            .bind(version)
            .execute(&mut *tx)
            .await?;
            true
        };
        if !finished {
            // Someone failed (or it was added again while being removed): try again in a
            // minute, or at once if it's no longer being removed.
            sqlx::query(
                "UPDATE group_mappings SET applying_until =
                     CASE WHEN removing OR $2 THEN now() + interval '1 minute' END
                 WHERE id = $1",
            )
            .bind(id)
            .bind(failed > 0)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        if finished {
            tracing::info!(mapping = %id, people = people.len(), removing, "group mapping applied");
            done += 1;
        } else {
            tracing::warn!(mapping = %id, failed, removing, "group mapping not finished; trying again");
        }
    }
}

/// Applies the groups of people whose groups changed but weren't applied yet (a sign-in or a
/// read whose apply failed, groups read again, a SCIM push), a batch at a time. Returns how many
/// were applied; a failure stays pending, for the worker's next minute.
pub async fn run_pending(state: &AppState) -> anyhow::Result<usize> {
    let mut tx = state.db().as_system().await?;
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM oidc_identities WHERE groups_pending
         UNION SELECT user_id FROM groups_pending LIMIT 200",
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut applied = 0;
    for person in &people {
        match apply_user(state, *person).await {
            Ok(()) => applied += 1,
            Err(error) => tracing::warn!(%error, user = %person, "applying someone's groups"),
        }
    }
    Ok(applied)
}

/// Starts [`run_mappings`] now, in the background (the worker would get to it within a minute).
fn kick(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = run_mappings(&state).await {
            tracing::warn!(%error, "applying group mappings");
        }
    });
}

/// Whether [`kick_pending`] is running for this server, and whether a push asked for another pass.
#[derive(Debug, Default)]
pub(crate) struct Kick {
    running: std::sync::atomic::AtomicBool,
    again: std::sync::atomic::AtomicBool,
}

/// Starts [`run_pending`] now, in the background: a SCIM push applies within seconds.
pub(crate) fn kick_pending(state: &AppState) {
    use std::sync::atomic::Ordering;
    // One run per server at a time, however many pushes ask: a provider's first sync is
    // hundreds of requests. A push during a run asks for one more pass.
    let kick = state.groups_kick();
    kick.again.store(true, Ordering::SeqCst);
    if kick.running.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let kick = state.groups_kick();
        loop {
            kick.again.store(false, Ordering::SeqCst);
            // Until a pass applies nobody: a large group's push is more than one batch, and
            // someone who keeps failing is left to the worker.
            loop {
                match run_pending(&state).await {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(%error, "applying changed groups");
                        break;
                    }
                }
            }
            kick.running.store(false, Ordering::SeqCst);
            if !kick.again.load(Ordering::SeqCst) || kick.running.swap(true, Ordering::SeqCst) {
                break;
            }
        }
    });
}

/// Every minute: changed mappings, then groups due to be read again.
pub fn spawn_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if let Err(error) = run_mappings(&state).await {
                tracing::warn!(%error, "applying group mappings");
            }
            if let Err(error) = crate::auth::refresh_groups(&state).await {
                tracing::warn!(%error, "reading groups again");
            }
            if let Err(error) = run_pending(&state).await {
                tracing::warn!(%error, "applying changed groups");
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    })
}

/// Re-applies every mapping of `ws` (after it's restored from deletion).
pub(crate) async fn reapply_workspace(state: &AppState, ws: Uuid) {
    let bumped = async {
        let mut tx = state.db().as_system().await?;
        sqlx::query("UPDATE group_mappings SET version = version + 1 WHERE workspace_id = $1")
            .bind(ws)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    if let Err(error) = bumped {
        tracing::warn!(%error, %ws, "re-applying a restored workspace's group mappings");
    }
    kick(state);
}

// ---------------------------------------------------------------------------------------------
// Who may do what

/// Whether `user` is a server admin: in one of a provider's `admin_groups`, as last read.
pub async fn is_admin(state: &AppState, user: UserId) -> Result<bool, AuthError> {
    let oidc = &state.config().auth.oidc;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // A provider that deactivated someone (SCIM) vouches for none of their groups.
    let deactivated: Vec<String> =
        sqlx::query_scalar("SELECT provider FROM scim_users WHERE user_id = $1 AND NOT active")
            .bind(user.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    let rows: Vec<(String, Vec<String>)> =
        sqlx::query_as("SELECT provider, groups FROM oidc_identities WHERE user_id = $1")
            .bind(user.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    // A SCIM provider's groups count by their name, only where one pushed group has it: two of
    // the same name (one anyone could have made) make neither an admin group.
    let pushed: Vec<(String, String)> = if oidc.values().any(|c| c.enabled && c.scim) {
        sqlx::query_as(
            "SELECT g.provider, g.display_name FROM scim_users u
             JOIN scim_group_members m ON m.provider = u.provider AND m.member_id = u.id
             JOIN scim_groups g ON g.provider = m.provider AND g.id = m.group_id
             WHERE u.user_id = $1 AND u.active
               AND (SELECT count(*) FROM scim_groups o
                    WHERE o.provider = g.provider AND o.display_name = g.display_name) = 1",
        )
        .bind(user.as_uuid())
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };
    tx.commit().await.map_err(internal)?;
    let from_claims = rows.iter().any(|(provider, groups)| {
        !deactivated.contains(provider)
            && oidc
                .get(provider)
                .is_some_and(|c| c.enabled && groups.iter().any(|g| c.admin_groups.contains(g)))
    });
    let from_scim = pushed.iter().any(|(provider, name)| {
        oidc.get(provider)
            .is_some_and(|c| c.enabled && c.scim && c.admin_groups.contains(name))
    });
    Ok(from_claims || from_scim)
}

/// The groups the config names (`admin_groups`, `allowed_groups`), as (providers, names): in use
/// whether or not anything in Drusite maps them.
pub(crate) fn configured_groups(state: &AppState) -> (Vec<String>, Vec<String>) {
    state
        .config()
        .auth
        .oidc
        .iter()
        .flat_map(|(id, c)| {
            c.admin_groups
                .iter()
                .chain(&c.allowed_groups)
                .map(move |g| (id.clone(), g.clone()))
        })
        .unzip()
}

async fn admin(state: &AppState, auth: &Authenticated) -> Result<(), AuthError> {
    if is_admin(state, auth.user).await? {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "not_admin",
            "only the server's admins can do that",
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

/// The provider `id`, if it's on and reads groups.
fn group_provider<'a>(
    state: &'a AppState,
    id: &str,
) -> Result<&'a crate::config::OidcProviderConfig, AuthError> {
    state
        .config()
        .auth
        .oidc
        .get(id)
        .filter(|c| c.reads_groups())
        .ok_or_else(|| {
            AuthError::bad(
                "bad_provider",
                "there's no such sign-in provider, or it doesn't read groups",
            )
        })
}

/// The asker's role in `ws`; owners only.
async fn owner_of(state: &AppState, auth: &Authenticated, ws: Uuid) -> Result<(), AuthError> {
    let (role, _) = crate::access::standing(state, auth.user, ws).await?;
    match role {
        Some(crate::policy::Role::Owner) => Ok(()),
        Some(_) => Err(AuthError::Forbidden(
            "not_owner",
            "only the workspace's owners can do that",
        )),
        None => Err(AuthError::NotFound),
    }
}

/// Whether `user` may map (provider, group): an admin, or someone it was opened to.
async fn may_map(
    state: &AppState,
    user: UserId,
    provider: &str,
    group: &str,
) -> Result<bool, AuthError> {
    if is_admin(state, user).await? {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM idp_group_grants
                        WHERE provider = $1 AND group_name = $2 AND user_id = $3)",
    )
    .bind(provider)
    .bind(group)
    .bind(user.as_uuid())
    .fetch_one(state.db().pool())
    .await?)
}

fn ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or_default()
}

fn provider_name(state: &AppState, id: &str) -> String {
    state
        .config()
        .auth
        .oidc
        .get(id)
        .map_or_else(|| id.to_owned(), |c| c.display_name.clone())
}

/// What a person typed for a group, as mappings and grants keep it: a SCIM provider's group
/// by its ID (found by its name, or the ID itself), anyone else's by its name.
async fn resolve_group(state: &AppState, provider: &str, typed: &str) -> Result<String, AuthError> {
    let scim = state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(|c| c.scim);
    if !scim {
        return Ok(typed.to_owned());
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM scim_groups WHERE provider = $1 AND (id::text = $2 OR display_name = $2)
         ORDER BY id::text = $2 DESC LIMIT 2",
    )
    .bind(provider)
    .bind(typed)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    match ids.as_slice() {
        [] => Err(AuthError::bad(
            "no_such_group",
            "the provider hasn't sent a group by that name (through SCIM)",
        )),
        [one] => Ok(one.to_string()),
        _ => Err(AuthError::bad(
            "ambiguous_group",
            "the provider sent two groups by that name: rename one there",
        )),
    }
}

/// The names of SCIM groups among `pairs` of (provider, group as kept); others are their own.
pub(crate) async fn labels(
    conn: &mut PgConnection,
    pairs: &[(String, String)],
) -> Result<BTreeMap<(String, String), String>, sqlx::Error> {
    let (providers, groups): (Vec<String>, Vec<String>) = pairs.iter().cloned().unzip();
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT g.provider, g.id::text, g.display_name FROM scim_groups g
         JOIN unnest($1::text[], $2::text[]) AS p(provider, key)
           ON p.provider = g.provider AND p.key = g.id::text",
    )
    .bind(&providers)
    .bind(&groups)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(p, k, name)| ((p, k), name))
        .collect())
}

fn label_of(labels: &BTreeMap<(String, String), String>, provider: &str, group: &str) -> String {
    labels
        .get(&(provider.to_owned(), group.to_owned()))
        .cloned()
        .unwrap_or_else(|| group.to_owned())
}

// ---------------------------------------------------------------------------------------------
// A workspace's mappings

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MappingView {
    id: Uuid,
    provider: String,
    provider_name: String,
    group: String,
    /// The group's name: a SCIM group's is kept apart from its ID.
    label: String,
    role: String,
    /// How many members have a role through it.
    members: i64,
    /// Still being applied to everyone it concerns.
    pending: bool,
    /// People it would add to this encrypted workspace, waiting for an owner's approval.
    waiting: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Mappable {
    provider: String,
    provider_name: String,
    group: String,
    label: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MappingsView {
    mappings: Vec<MappingView>,
    /// Groups the asker may map, as far as the server knows them. Admins may also type any.
    groups: Vec<Mappable>,
    /// Providers whose groups can be mapped here.
    providers: Vec<Mappable>,
    admin: bool,
    encrypted: bool,
    /// In an encrypted workspace: people its groups would add, waiting for an owner's approval.
    waiting: Vec<WaitingView>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WaitingView {
    user: Uuid,
    name: String,
    email: String,
    /// The highest role their groups give.
    role: String,
    /// The groups that would add them, by name.
    groups: Vec<String>,
    /// The mappings that would add them.
    mappings: Vec<Uuid>,
    since: i64,
}

/// The most waiting people listed.
const MAX_WAITING: i64 = 5000;

async fn list_mappings(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<MappingsView>, AuthError> {
    owner_of(&state, &auth, ws).await?;
    let admin = is_admin(&state, auth.user).await?;
    let encrypted = crate::access::is_encrypted(&state, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let rows: Vec<(Uuid, String, String, String, i64, bool, i64)> = sqlx::query_as(
        "SELECT m.id, m.provider, m.group_name, m.role,
                (SELECT count(*) FROM member_sources s WHERE s.mapping_id = m.id),
                m.applied_version < m.version,
                (SELECT count(*) FROM members_waiting w
                 WHERE w.workspace_id = m.workspace_id AND w.mapping_id = m.id)
         FROM group_mappings m WHERE m.workspace_id = $1 AND NOT m.removing
         ORDER BY m.provider, m.group_name",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    type WaitingRow = (Uuid, String, String, String, Uuid, String, OffsetDateTime);
    let waiting_rows: Vec<WaitingRow> = sqlx::query_as(
        "SELECT w.user_id, u.display_name, u.email, w.role, w.mapping_id,
                coalesce(g.display_name, m.group_name), w.since
         FROM members_waiting w
         JOIN users u ON u.id = w.user_id
         JOIN group_mappings m ON m.id = w.mapping_id
         LEFT JOIN scim_groups g ON g.provider = m.provider AND g.id::text = m.group_name
         WHERE w.workspace_id = $1 AND NOT m.removing
         ORDER BY w.since, u.email LIMIT $2",
    )
    .bind(ws)
    .bind(MAX_WAITING)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let mut waiting: Vec<WaitingView> = Vec::new();
    for (user, name, email, role, mapping, group, since) in waiting_rows {
        match waiting.iter_mut().find(|w| w.user == user) {
            Some(w) => {
                if rank(&role) > rank(&w.role) {
                    w.role = role;
                }
                w.groups.push(group);
                w.mappings.push(mapping);
            }
            None => waiting.push(WaitingView {
                user,
                name,
                email,
                role,
                groups: vec![group],
                mappings: vec![mapping],
                since: ms(since),
            }),
        }
    }
    let known: Vec<(String, String)> = if admin {
        // The groups people have, most common first; enough to choose from.
        let mut tx = state.db().as_system().await.map_err(internal)?;
        let mut known: Vec<(String, String)> = sqlx::query_as(
            "SELECT provider, g FROM oidc_identities, unnest(groups) AS g
             GROUP BY provider, g ORDER BY count(*) DESC, g LIMIT 500",
        )
        .fetch_all(&mut *tx)
        .await?;
        known.retain(|(p, _)| !state.config().auth.oidc.get(p).is_some_and(|c| c.scim));
        known.extend(
            sqlx::query_as::<_, (String, String)>(
                "SELECT provider, id::text FROM scim_groups ORDER BY display_name LIMIT 500",
            )
            .fetch_all(&mut *tx)
            .await?,
        );
        tx.commit().await.map_err(internal)?;
        known
    } else {
        sqlx::query_as(
            "SELECT provider, group_name FROM idp_group_grants WHERE user_id = $1
             ORDER BY provider, group_name",
        )
        .bind(auth.user.as_uuid())
        .fetch_all(state.db().pool())
        .await?
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let pairs: Vec<(String, String)> = rows
        .iter()
        .map(|r| (r.1.clone(), r.2.clone()))
        .chain(known.iter().cloned())
        .collect();
    let labels = labels(&mut tx, &pairs).await?;
    tx.commit().await.map_err(internal)?;
    let oidc = &state.config().auth.oidc;
    let usable = |p: &str| oidc.get(p).is_some_and(|c| c.reads_groups());
    let mut providers: Vec<Mappable> = oidc
        .iter()
        .filter(|(id, _)| usable(id))
        .map(|(id, c)| Mappable {
            provider: id.clone(),
            provider_name: c.display_name.clone(),
            group: String::new(),
            label: String::new(),
        })
        .collect();
    providers.sort_by(|a, b| a.provider_name.cmp(&b.provider_name));
    Ok(Json(MappingsView {
        mappings: rows
            .into_iter()
            .map(
                |(id, provider, group, role, members, pending, waiting)| MappingView {
                    provider_name: provider_name(&state, &provider),
                    label: label_of(&labels, &provider, &group),
                    id,
                    provider,
                    group,
                    role,
                    members,
                    pending,
                    waiting,
                },
            )
            .collect(),
        groups: known
            .into_iter()
            .filter(|(p, _)| usable(p))
            .map(|(provider, group)| Mappable {
                provider_name: provider_name(&state, &provider),
                label: label_of(&labels, &provider, &group),
                provider,
                group,
            })
            .collect(),
        providers,
        admin,
        encrypted,
        waiting,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Approve {
    /// These people (all their groups' rows here).
    #[serde(default)]
    users: Vec<Uuid>,
    /// Everyone this mapping would add.
    #[serde(default)]
    mapping: Option<Uuid>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Approved {
    approved: usize,
}

/// The most people one approval lets in: the workspace stays locked meanwhile, and the members'
/// devices then wrap the key to all of them in one message. A larger group takes a few clicks.
const MAX_APPROVE: usize = 1000;

/// An owner lets people a group would add into an encrypted workspace (or gives them the higher
/// role a group would). They become members, with the sources their groups give, in one
/// transaction, and the members' devices are asked to wrap the key to all of them in one pass
/// (`KeyWork`).
async fn approve_waiting(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(approve): Json<Approve>,
) -> Result<Json<Approved>, AuthError> {
    writable(&auth)?;
    owner_of(&state, &auth, ws).await?;
    if approve.users.len() > MAX_APPROVE {
        return Err(AuthError::bad(
            "too_many",
            format!("approve at most {MAX_APPROVE} people at once"),
        ));
    }
    let mut tries = 0u64;
    let people = loop {
        match approve_once(&state, auth.user, ws, &approve).await {
            // A deadlock, or someone's account deleted meanwhile: try again (they're gone).
            Err(error) if tries < 3 && (retryable(&error) || violates_key(&error)) => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50 * tries)).await;
            }
            done => break done?,
        }
    };
    crate::members::notify_members(&state, people.clone()).await;
    // Their groups are applied again after this, in case one changed while they were approved.
    let mut tx = state.db().as_system().await.map_err(internal)?;
    sqlx::query(
        "INSERT INTO groups_pending (user_id) SELECT unnest($1::uuid[]) ON CONFLICT DO NOTHING",
    )
    .bind(&people)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    kick_pending(&state);
    // One pass: a member's device that may share gets every one of them as waiting for the key.
    crate::sync::keywork::nudge(&state, ws).await;
    tracing::info!(%ws, approved = people.len(), by = %auth.user, "people from groups approved");
    Ok(Json(Approved {
        approved: people.len(),
    }))
}

/// A foreign key's violation (someone's account deleted while they were approved).
fn violates_key(error: &AuthError) -> bool {
    matches!(error, AuthError::Internal(e)
        if e.downcast_ref::<sqlx::Error>().and_then(|e| match e {
            sqlx::Error::Database(db) => db.code().map(|c| c == "23503"),
            _ => None,
        }) == Some(true))
}

async fn approve_once(
    state: &AppState,
    by: UserId,
    ws: Uuid,
    approve: &Approve,
) -> Result<Vec<Uuid>, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // Still an owner, of a workspace not being deleted, now that it's locked: approving gives
    // the key.
    lock_as_owner(&mut tx, ws, by, false).await?;
    let mut rows: Vec<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT w.user_id, w.mapping_id, w.role, m.provider || ':' || m.group_name
         FROM members_waiting w JOIN group_mappings m ON m.id = w.mapping_id
         WHERE w.workspace_id = $1 AND NOT m.removing
           AND (w.user_id = ANY($2) OR w.mapping_id = $3)
         ORDER BY w.since, w.user_id",
    )
    .bind(ws)
    .bind(&approve.users)
    .bind(approve.mapping)
    .fetch_all(&mut *tx)
    .await?;
    let mut people: Vec<Uuid> = Vec::new();
    for r in &rows {
        if !people.contains(&r.0) && people.len() < MAX_APPROVE {
            people.push(r.0);
        }
    }
    rows.retain(|r| people.contains(&r.0));
    for person in &people {
        let mine: Vec<&(Uuid, Uuid, String, String)> =
            rows.iter().filter(|r| r.0 == *person).collect();
        let Some(top) = mine.iter().max_by_key(|r| rank(&r.2)) else {
            continue;
        };
        let added = sqlx::query(
            "INSERT INTO workspace_members (workspace_id, user_id, role)
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(ws)
        .bind(person)
        .bind(&top.2)
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 1 {
            sqlx::query("DELETE FROM workspace_guests WHERE workspace_id = $1 AND user_id = $2")
                .bind(ws)
                .bind(person)
                .execute(&mut *tx)
                .await?;
        }
        for r in &mine {
            // For a member already, the raise their group would give.
            sqlx::query(
                "INSERT INTO member_sources (workspace_id, user_id, mapping_id, role)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (workspace_id, user_id, mapping_id) WHERE mapping_id IS NOT NULL
                 DO UPDATE SET role = excluded.role",
            )
            .bind(ws)
            .bind(person)
            .bind(r.1)
            .bind(&r.2)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("DELETE FROM members_waiting WHERE workspace_id = $1 AND user_id = $2")
            .bind(ws)
            .bind(person)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO membership_events (workspace_id, user_id, change, role, source, by_user)
             VALUES ($1, $2, 'approved', $3, $4, $5)",
        )
        .bind(ws)
        .bind(person)
        .bind(&top.2)
        .bind(&top.3)
        .bind(by.as_uuid())
        .execute(&mut *tx)
        .await?;
        settle(&mut tx, ws, *person, &top.3).await?;
    }
    // The pages their groups share in it (DRU-16), all their trees locked at once.
    crate::share_groups::settle_people(&mut tx, Some(&[ws]), &people).await?;
    tx.commit().await.map_err(internal)?;
    Ok(people)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewMapping {
    provider: String,
    group: String,
    role: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Made {
    id: Uuid,
}

async fn add_mapping(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(new): Json<NewMapping>,
) -> Result<Json<Made>, AuthError> {
    writable(&auth)?;
    owner_of(&state, &auth, ws).await?;
    group_provider(&state, &new.provider)?;
    let group = clean_group(&new.group)
        .ok_or_else(|| AuthError::bad("bad_group", "a group's name is 1 to 256 characters"))?;
    let role = role_name(&new.role)?;
    let group = &resolve_group(&state, &new.provider, group).await?;
    if !may_map(&state, auth.user, &new.provider, group).await? {
        return Err(AuthError::Forbidden(
            "group_not_opened",
            "a server admin hasn't opened that group to you",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // Locked, so the count below holds while this one is added.
    lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let (count, exists): (i64, bool) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE NOT removing),
                coalesce(bool_or(provider = $2 AND group_name = $3), false)
         FROM group_mappings WHERE workspace_id = $1",
    )
    .bind(ws)
    .bind(&new.provider)
    .bind(group)
    .fetch_one(&mut *tx)
    .await?;
    if count >= MAX_MAPPINGS && !exists {
        return Err(AuthError::bad(
            "too_many",
            format!("a workspace can map at most {MAX_MAPPINGS} groups"),
        ));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO group_mappings (id, workspace_id, provider, group_name, role, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (workspace_id, provider, group_name) DO UPDATE
             SET role = excluded.role, removing = false, version = group_mappings.version + 1
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(ws)
    .bind(&new.provider)
    .bind(group)
    .bind(role)
    .bind(auth.user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(%ws, provider = new.provider, group, role, "group mapped");
    kick(&state);
    Ok(Json(Made { id }))
}

#[derive(Debug, Deserialize)]
struct RoleChange {
    role: String,
}

async fn change_mapping(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
    Json(change): Json<RoleChange>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner_of(&state, &auth, ws).await?;
    let role = role_name(&change.role)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let mapping: Option<(String, String)> = sqlx::query_as(
        "SELECT provider, group_name FROM group_mappings
         WHERE id = $1 AND workspace_id = $2 AND NOT removing",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await?;
    let (provider, group) = mapping.ok_or(AuthError::NotFound)?;
    // As when adding it: an admin's mapping of a group not opened to this owner stays the
    // admin's to change.
    if !may_map(&state, auth.user, &provider, &group).await? {
        return Err(AuthError::Forbidden(
            "group_not_opened",
            "a server admin hasn't opened that group to you",
        ));
    }
    lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let changed = sqlx::query(
        "UPDATE group_mappings SET role = $3, version = version + 1
         WHERE id = $1 AND workspace_id = $2 AND NOT removing",
    )
    .bind(id)
    .bind(ws)
    .bind(role)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    if changed.rows_affected() == 0 {
        return Err(AuthError::NotFound);
    }
    kick(&state);
    Ok(())
}

async fn remove_mapping(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner_of(&state, &auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let changed = sqlx::query(
        "UPDATE group_mappings SET removing = true, version = version + 1
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    if changed.rows_affected() == 0 {
        return Err(AuthError::NotFound);
    }
    tracing::info!(%ws, mapping = %id, "group mapping removed");
    kick(&state);
    Ok(())
}

#[derive(Debug, Deserialize)]
struct Keep {
    keep: bool,
}

/// An owner keeps someone who has a role through a group even if they leave it (a direct
/// source at their present role), or stops keeping them (their groups alone decide).
async fn keep_member(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, user)): Path<(Uuid, Uuid)>,
    Json(keep): Json<Keep>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner_of(&state, &auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
         FOR NO KEY UPDATE",
    )
    .bind(ws)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let role = role.ok_or(AuthError::NotFound)?;
    let mapped = mapped_roles(&mut tx, ws, user).await?;
    if mapped.is_empty() {
        return Err(AuthError::bad(
            "not_from_group",
            "they're a member directly, not through a group",
        ));
    }
    set_direct(&mut tx, ws, user, keep.keep.then_some(role.as_str())).await?;
    let settled = settle(&mut tx, ws, user, "").await?;
    tx.commit().await.map_err(internal)?;
    if settled.changed {
        crate::members::notify_member(&state, UserId::from_uuid(user)).await;
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    at: i64,
    user: Option<Uuid>,
    name: String,
    change: String,
    role: Option<String>,
    /// The provider's name and the group, when a mapping did it.
    provider_name: String,
    group: String,
    /// Who approved them (`approved`).
    by: String,
}

/// A source as events keep it, "provider:group".
fn split_source(source: &str) -> (String, String) {
    let (p, g) = source.split_once(':').unwrap_or(("", ""));
    (p.to_owned(), g.to_owned())
}

type EventRow = (
    OffsetDateTime,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    String,
    Option<String>,
);

#[derive(Debug, Deserialize)]
struct EventsQuery {
    before: Option<i64>,
}

async fn events(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Query(q): Query<EventsQuery>,
) -> Result<Json<Vec<Event>>, AuthError> {
    owner_of(&state, &auth, ws).await?;
    let before = q
        .before
        .and_then(|ms| OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok())
        .unwrap_or_else(OffsetDateTime::now_utc);
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT e.at, e.user_id, u.display_name, u.email, e.change, e.role, e.source,
                coalesce(nullif(b.display_name, ''), b.email)
             FROM membership_events e LEFT JOIN users u ON u.id = e.user_id
             LEFT JOIN users b ON b.id = e.by_user
             WHERE e.workspace_id = $1 AND e.at < $2 ORDER BY e.at DESC, e.id DESC LIMIT 50",
    )
    .bind(ws)
    .bind(before)
    .fetch_all(&mut *tx)
    .await?;
    let pairs: Vec<(String, String)> = rows.iter().map(|r| split_source(&r.6)).collect();
    let labels = labels(&mut tx, &pairs).await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|(at, user, name, email, change, role, source, by)| {
                let (provider, group) = split_source(&source);
                Event {
                    at: ms(at),
                    user,
                    name: match (name, email) {
                        (Some(n), _) if !n.is_empty() => n,
                        (_, Some(e)) => e,
                        _ => String::new(),
                    },
                    change,
                    role,
                    provider_name: if provider.is_empty() {
                        String::new()
                    } else {
                        provider_name(&state, &provider)
                    },
                    group: label_of(&labels, &provider, &group),
                    by: by.unwrap_or_default(),
                }
            })
            .collect(),
    ))
}

// ---------------------------------------------------------------------------------------------
// The admins' page

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdminStatus {
    admin: bool,
}

async fn admin_status(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<AdminStatus>, AuthError> {
    Ok(Json(AdminStatus {
        admin: is_admin(&state, auth.user).await?,
    }))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderInfo {
    id: String,
    name: String,
    /// Groups are read again on a schedule, not only at sign-in.
    refreshes: bool,
    minutes: u32,
    admin_groups: Vec<String>,
    /// It pushes accounts and groups by SCIM.
    scim: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    user: Uuid,
    name: String,
    email: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceRole {
    workspace: Uuid,
    name: String,
    role: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupInfo {
    provider: String,
    group: String,
    /// Its name: a SCIM group's is kept apart from its ID.
    label: String,
    /// How many accounts are in it, as last read.
    people: i64,
    /// Whom it's opened to.
    opened_to: Vec<Person>,
    /// Where it's mapped.
    mapped_in: Vec<WorkspaceRole>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupsView {
    providers: Vec<ProviderInfo>,
    groups: Vec<GroupInfo>,
    /// More groups match than are listed.
    more: bool,
}

#[derive(Debug, Deserialize)]
struct GroupsQuery {
    q: Option<String>,
}

const GROUPS_PAGE: i64 = 200;

async fn admin_groups(
    State(state): State<AppState>,
    auth: Authenticated,
    Query(q): Query<GroupsQuery>,
) -> Result<Json<GroupsView>, AuthError> {
    admin(&state, &auth).await?;
    let search = q.q.as_deref().unwrap_or("").trim();
    let pattern = format!(
        "%{}%",
        search
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    // Groups people have, and groups opened or mapped that nobody has yet (group_mappings has
    // row-level security, so all of it is read as the system). Without a search, only groups in
    // use (opened, mapped, shared with, or named in the config): a directory gives everyone their
    // groups for every app, most of them nothing to Drusite.
    let mut tx = state.db().as_system().await.map_err(internal)?;
    // A SCIM provider's groups are the ones it pushed (by ID, named by their display name), not
    // those in its tokens.
    let scim: Vec<String> = state
        .config()
        .auth
        .oidc
        .iter()
        .filter(|(_, c)| c.enabled && c.scim)
        .map(|(id, _)| id.clone())
        .collect();
    let (named_providers, named_groups) = configured_groups(&state);
    let mut rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT x.provider, x.g, coalesce(min(sg.display_name), x.g), sum(n)::bigint FROM (
             SELECT provider, g, 1 AS n, false AS used FROM oidc_identities, unnest(groups) AS g
                 WHERE NOT (provider = ANY($3))
             UNION ALL SELECT m.provider, m.group_id::text, 1, false FROM scim_group_members m
                 JOIN scim_users u ON u.provider = m.provider AND u.id = m.member_id
                 WHERE u.active
             UNION ALL SELECT provider, id::text, 0, false FROM scim_groups
             UNION ALL SELECT provider, group_name, 0, true FROM idp_group_grants
             UNION ALL SELECT provider, group_name, 0, true FROM group_mappings WHERE NOT removing
             UNION ALL SELECT provider, group_name, 0, true FROM share_groups
                 WHERE kind = 'directory'
         ) x LEFT JOIN scim_groups sg ON sg.provider = x.provider AND sg.id::text = x.g
         WHERE coalesce(sg.display_name, x.g) ILIKE $1
         GROUP BY x.provider, x.g
         HAVING $4 OR bool_or(x.used) OR (x.provider, coalesce(min(sg.display_name), x.g))
             IN (SELECT * FROM unnest($5::text[], $6::text[]))
         ORDER BY sum(n) DESC, 3 LIMIT $2",
    )
    .bind(&pattern)
    .bind(GROUPS_PAGE + 1)
    .bind(&scim)
    .bind(!search.is_empty())
    .bind(&named_providers)
    .bind(&named_groups)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let more = rows.len() > usize::try_from(GROUPS_PAGE).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(GROUPS_PAGE).unwrap_or(usize::MAX));
    let providers: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let names: Vec<String> = rows.iter().map(|r| r.1.clone()).collect();

    let grants: Vec<(String, String, Uuid, String, String)> = sqlx::query_as(
        "SELECT g.provider, g.group_name, u.id, u.display_name, u.email
         FROM idp_group_grants g JOIN users u ON u.id = g.user_id
         WHERE (g.provider, g.group_name) IN (SELECT * FROM unnest($1::text[], $2::text[]))
         ORDER BY u.email",
    )
    .bind(&providers)
    .bind(&names)
    .fetch_all(state.db().pool())
    .await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let mapped: Vec<(String, String, Uuid, String)> = sqlx::query_as(
        "SELECT provider, group_name, workspace_id, role FROM group_mappings
         WHERE NOT removing
           AND (provider, group_name) IN (SELECT * FROM unnest($1::text[], $2::text[]))",
    )
    .bind(&providers)
    .bind(&names)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let mut workspace_names: BTreeMap<Uuid, String> = BTreeMap::new();
    // shortcut: a name lives in its workspace's document, so each is a load; at most one per
    // workspace mapping a listed group. Keep names in a column if this page grows slow.
    for (_, _, ws, _) in &mapped {
        if !workspace_names.contains_key(ws) {
            workspace_names.insert(
                *ws,
                crate::members::system_workspace_name(&state, *ws).await,
            );
        }
    }

    let oidc = &state.config().auth.oidc;
    let mut list: Vec<ProviderInfo> = oidc
        .iter()
        .filter(|(_, c)| c.reads_groups())
        .map(|(id, c)| ProviderInfo {
            id: id.clone(),
            name: c.display_name.clone(),
            refreshes: c.refreshes_groups(),
            minutes: c.refresh_groups_minutes,
            admin_groups: c.admin_groups.clone(),
            scim: c.scim,
        })
        .collect();
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(GroupsView {
        providers: list,
        groups: rows
            .into_iter()
            .map(|(provider, group, label, people)| GroupInfo {
                opened_to: grants
                    .iter()
                    .filter(|g| g.0 == provider && g.1 == group)
                    .map(|g| Person {
                        user: g.2,
                        name: g.3.clone(),
                        email: g.4.clone(),
                    })
                    .collect(),
                mapped_in: mapped
                    .iter()
                    .filter(|m| m.0 == provider && m.1 == group)
                    .map(|m| WorkspaceRole {
                        workspace: m.2,
                        name: workspace_names.get(&m.2).cloned().unwrap_or_default(),
                        role: m.3.clone(),
                    })
                    .collect(),
                provider,
                group,
                label,
                people,
            })
            .collect(),
        more,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    provider: String,
    group: String,
    /// Opening: the person, by their email.
    #[serde(default)]
    email: Option<String>,
    /// Closing: the person, by their ID.
    #[serde(default)]
    user: Option<Uuid>,
}

async fn add_grant(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(grant): Json<Grant>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    admin(&state, &auth).await?;
    group_provider(&state, &grant.provider)?;
    let group = clean_group(&grant.group)
        .ok_or_else(|| AuthError::bad("bad_group", "a group's name is 1 to 256 characters"))?;
    let group = &resolve_group(&state, &grant.provider, group).await?;
    let email = grant.email.as_deref().unwrap_or("").trim();
    let person = crate::auth::users_by_email(&state, email)
        .await?
        .ok_or_else(|| AuthError::bad("no_account", "nobody on this server has that email"))?;
    sqlx::query(
        "INSERT INTO idp_group_grants (provider, group_name, user_id, granted_by)
         VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
    )
    .bind(&grant.provider)
    .bind(group)
    .bind(person.as_uuid())
    .bind(auth.user.as_uuid())
    .execute(state.db().pool())
    .await?;
    tracing::info!(provider = grant.provider, group, user = %person, by = %auth.user, "group opened");
    Ok(())
}

/// Closing a group to someone stops them mapping it; mappings they made stay (owners of those
/// workspaces remove them).
async fn remove_grant(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(grant): Json<Grant>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    admin(&state, &auth).await?;
    let user = grant
        .user
        .ok_or_else(|| AuthError::bad("bad_request", "say whom to close it to"))?;
    sqlx::query(
        "DELETE FROM idp_group_grants WHERE provider = $1 AND group_name = $2 AND user_id = $3",
    )
    .bind(&grant.provider)
    .bind(&grant.group)
    .bind(user)
    .execute(state.db().pool())
    .await?;
    Ok(())
}

/// Marks every mapping of (provider, group) as being removed, and closes it to everyone. The
/// worker then takes away what it gave.
pub(crate) async fn forget_in(
    conn: &mut PgConnection,
    provider: &str,
    group: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE group_mappings SET removing = true, version = version + 1
         WHERE provider = $1 AND group_name = $2",
    )
    .bind(provider)
    .bind(group)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM idp_group_grants WHERE provider = $1 AND group_name = $2")
        .bind(provider)
        .bind(group)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Mappings and grants of the group named `name` (made from the groups claim, before SCIM was
/// turned on) follow the group a SCIM push just made, `key`, and are applied again.
pub(crate) async fn rekey_in(
    conn: &mut PgConnection,
    provider: &str,
    name: &str,
    key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE group_mappings m SET group_name = $3, version = version + 1
         WHERE m.provider = $1 AND m.group_name = $2
           AND NOT EXISTS (SELECT 1 FROM group_mappings o
                           WHERE o.workspace_id = m.workspace_id AND o.provider = $1
                             AND o.group_name = $3)",
    )
    .bind(provider)
    .bind(name)
    .bind(key)
    .execute(&mut *conn)
    .await?;
    // Groups pages are shared with (DRU-16), unless this workspace shares with the pushed one
    // already. Everyone in them has their groups applied again: the push may leave some out.
    sqlx::query(
        "WITH followed AS (
             UPDATE share_groups s SET group_name = $3
             WHERE s.kind = 'directory' AND s.provider = $1 AND s.group_name = $2
               AND NOT EXISTS (SELECT 1 FROM share_groups o
                               WHERE o.workspace_id = s.workspace_id AND o.kind = 'directory'
                                 AND o.provider = $1 AND o.group_name = $3)
             RETURNING s.id)
         INSERT INTO groups_pending (user_id)
         SELECT DISTINCT m.user_id FROM share_group_members m JOIN followed f ON f.id = m.group_id
         ON CONFLICT DO NOTHING",
    )
    .bind(provider)
    .bind(name)
    .bind(key)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE idp_group_grants g SET group_name = $3
         WHERE g.provider = $1 AND g.group_name = $2
           AND NOT EXISTS (SELECT 1 FROM idp_group_grants o
                           WHERE o.provider = $1 AND o.group_name = $3 AND o.user_id = g.user_id)",
    )
    .bind(provider)
    .bind(name)
    .bind(key)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Takes a group out of every workspace that maps it, and closes it to everyone: for a group
/// deleted at the provider, or one that should never have been mapped.
async fn forget_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((provider, group)): Path<(String, String)>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    admin(&state, &auth).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    forget_in(&mut tx, &provider, &group).await?;
    tx.commit().await.map_err(internal)?;
    tracing::info!(provider, group, by = %auth.user, "group taken out of every workspace");
    kick(&state);
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct IdentityReport {
    provider: String,
    provider_name: String,
    groups: Vec<String>,
    /// When the groups were last read; null if never.
    read_at: Option<i64>,
    /// `present`, `missing` (the provider sent no groups claim), `overage` (too many to send,
    /// and they couldn't be fetched) or `unknown` (not read since this version).
    claim: String,
    /// Groups are read again on a schedule for this account.
    refreshes: bool,
    next_read: Option<i64>,
    error: Option<String>,
    failed_at: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AccountReport {
    user: Uuid,
    name: String,
    email: String,
    admin: bool,
    identities: Vec<IdentityReport>,
    /// The workspaces their groups give them a role in.
    roles: Vec<WorkspaceRole>,
}

#[derive(Debug, Deserialize)]
struct AccountQuery {
    email: String,
}

type IdentityRow = (
    String,
    Vec<String>,
    Option<OffsetDateTime>,
    String,
    bool,
    Option<OffsetDateTime>,
    Option<String>,
    Option<OffsetDateTime>,
);

async fn admin_account(
    State(state): State<AppState>,
    auth: Authenticated,
    Query(q): Query<AccountQuery>,
) -> Result<Json<AccountReport>, AuthError> {
    admin(&state, &auth).await?;
    let user = crate::auth::users_by_email(&state, q.email.trim())
        .await?
        .ok_or(AuthError::NotFound)?;
    report(&state, user).await.map(Json)
}

async fn report(state: &AppState, user: UserId) -> Result<AccountReport, AuthError> {
    let (name, email): (String, String) =
        sqlx::query_as("SELECT display_name, email FROM users WHERE id = $1")
            .bind(user.as_uuid())
            .fetch_one(state.db().pool())
            .await?;
    let rows: Vec<IdentityRow> = sqlx::query_as(
        "SELECT provider, groups, groups_read_at, groups_claim, refresh_sealed IS NOT NULL,
                refresh_due_at, refresh_error, refresh_failed_at
         FROM oidc_identities WHERE user_id = $1 ORDER BY provider",
    )
    .bind(user.as_uuid())
    .fetch_all(state.db().pool())
    .await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let roles: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (s.workspace_id) s.workspace_id, m.role
         FROM member_sources s JOIN workspace_members m
           ON m.workspace_id = s.workspace_id AND m.user_id = s.user_id
         WHERE s.user_id = $1 AND s.mapping_id IS NOT NULL",
    )
    .bind(user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    let mut with_names = Vec::new();
    for (ws, role) in roles {
        with_names.push(WorkspaceRole {
            workspace: ws,
            name: crate::members::system_workspace_name(state, ws).await,
            role,
        });
    }
    Ok(AccountReport {
        user: *user.as_uuid(),
        name,
        email,
        admin: is_admin(state, user).await?,
        identities: rows
            .into_iter()
            .map(
                |(provider, groups, read_at, claim, refreshes, due, error, failed)| {
                    IdentityReport {
                        provider_name: provider_name(state, &provider),
                        provider,
                        groups,
                        read_at: read_at.map(ms),
                        claim,
                        refreshes,
                        next_read: due.map(ms),
                        error,
                        failed_at: failed.map(ms),
                    }
                },
            )
            .collect(),
        roles: with_names,
    })
}

/// Reads someone's groups again now, rather than at their next scheduled read.
async fn admin_refresh_account(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(user): Path<Uuid>,
) -> Result<Json<AccountReport>, AuthError> {
    writable(&auth)?;
    admin(&state, &auth).await?;
    crate::auth::refresh_user(&state, user)
        .await
        .map_err(internal)?;
    apply_user(&state, user).await?;
    report(&state, UserId::from_uuid(user)).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_rank_and_groups_are_checked() {
        assert!(rank("owner") > rank("editor") && rank("editor") > rank("viewer"));
        assert_eq!(rank("guest"), 0);
        assert_eq!(clean_group("  eng  "), Some("eng"));
        assert_eq!(clean_group(""), None);
        assert_eq!(clean_group("a\nb"), None);
        assert_eq!(clean_group(&"x".repeat(257)), None);
        assert_eq!(
            clean_group("/Org/Team A"),
            Some("/Org/Team A"),
            "Keycloak's full paths are kept as sent"
        );
    }
}
