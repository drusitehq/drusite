// SPDX-License-Identifier: AGPL-3.0-or-later

//! Sharing pages with a group (DRU-16, docs/using/workspaces.md).
//!
//! A page that isn't for the whole workspace (a tree, see `access`) can be shared with a group
//! as well as with people: a **directory** group at the sign-in provider (as mappings know it,
//! DRU-13 and DRU-14), or a **local** group made in the workspace by its owners. Someone who
//! joins the group gets the page; someone who leaves it loses it.
//!
//! - `page_access` stays the one thing every check reads (sync, row-level security, key work):
//!   each person's role in a tree. A group share (`page_group_access`) is settled into its
//!   members' rows: the highest of what was shared with them directly (`direct_role`) and what
//!   their groups give. So checking stays one indexed row, however large the group, and a
//!   change touches only the people it concerns.
//! - A share reaches the group's people **who are members of the workspace**. Groups are
//!   referenced by ID: renaming one, or a provider renaming its group, gives nobody anything.
//!   Deleting a group takes away exactly what it gave.
//! - In an encrypted workspace, keys stay wrapped per person: a person who gains the tree is on
//!   its access list (a member's device wraps it to them); losing it makes the tree's key due
//!   to rotate, once for the tree however many leave.
//! - Locks: a tree's (an advisory lock) after any person's and workspaces' (`groups`).

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::routing::{get, patch, put};
use axum::{Json, Router};
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::policy::Role;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/share-groups",
            get(list_groups).post(make_group),
        )
        .route(
            "/api/v1/workspaces/{ws}/share-groups/{id}",
            patch(rename_group).delete(delete_group),
        )
        .route(
            "/api/v1/workspaces/{ws}/share-groups/{id}/members",
            get(group_members),
        )
        .route(
            "/api/v1/workspaces/{ws}/share-groups/{id}/members/{user}",
            put(add_to_group).delete(remove_from_group),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/access/groups",
            put(share_with_group),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/access/groups/{id}",
            axum::routing::delete(unshare_group),
        )
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// The most local groups a workspace may have, and people a local group may have.
const MAX_GROUPS: i64 = 200;
const MAX_MEMBERS: i64 = 10_000;

// ---------------------------------------------------------------------------------------------
// Settling

/// Locks trees, in id order, after any person's and workspaces' locks.
pub(crate) async fn lock_trees(conn: &mut PgConnection, trees: &[Uuid]) -> Result<(), sqlx::Error> {
    let mut sorted = trees.to_vec();
    sorted.sort();
    sorted.dedup();
    for tree in sorted {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtextextended('drusite tree ' || $1::text, 0))",
        )
        .bind(tree)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// What [`settle`] left.
#[derive(Debug, Default, Clone)]
pub(crate) struct Settled {
    /// Their role in the tree now, if any.
    pub role: Option<String>,
    /// It changed.
    pub changed: bool,
}

fn higher(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if a == "editor" || b == "editor" {
            "editor".into()
        } else {
            "viewer".into()
        }),
        (a, b) => a.or(b),
    }
}

/// Brings `user`'s row of `tree` in line with what was shared with them directly and what their
/// groups give (only while they're a member of its workspace). Callers hold the tree's lock.
pub(crate) async fn settle(
    conn: &mut PgConnection,
    tree: Uuid,
    user: Uuid,
) -> Result<Settled, sqlx::Error> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT role, direct_role FROM page_access WHERE tree_id = $1 AND user_id = $2",
    )
    .bind(tree)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let via: Option<String> = sqlx::query_scalar::<_, Option<String>>(
        "SELECT CASE WHEN bool_or(a.role = 'editor') THEN 'editor' ELSE 'viewer' END
         FROM page_group_access a
         JOIN share_group_members m ON m.group_id = a.group_id
         JOIN workspace_members w ON w.workspace_id = a.workspace_id AND w.user_id = m.user_id
         WHERE a.tree_id = $1 AND m.user_id = $2
         HAVING count(*) > 0",
    )
    .bind(tree)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    let (before, direct) = match row {
        Some((role, direct)) => (Some(role), direct),
        None => (None, None),
    };
    let after = higher(direct, via);
    if after == before {
        return Ok(Settled {
            role: after,
            ..Settled::default()
        });
    }
    match &after {
        Some(role) => {
            // A row a group alone gives has no direct role (the trigger fills it otherwise).
            sqlx::query("SELECT set_config('drusite.group_settle', 'on', true)")
                .execute(&mut *conn)
                .await?;
            sqlx::query(
                "INSERT INTO page_access (tree_id, workspace_id, user_id, role)
                 SELECT $1, d.workspace_id, $2, $3 FROM documents d WHERE d.id = $1
                 ON CONFLICT (tree_id, user_id) WHERE user_id IS NOT NULL
                 DO UPDATE SET role = excluded.role",
            )
            .bind(tree)
            .bind(user)
            .bind(role)
            .execute(&mut *conn)
            .await?;
            sqlx::query("SELECT set_config('drusite.group_settle', 'off', true)")
                .execute(&mut *conn)
                .await?;
        }
        None => {
            sqlx::query("DELETE FROM page_access WHERE tree_id = $1 AND user_id = $2")
                .bind(tree)
                .bind(user)
                .execute(&mut *conn)
                .await?;
            // In an encrypted workspace, the tree's key is replaced: once, however many leave.
            crate::sync::keywork::tree_rotation_due(conn, tree)
                .await
                .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
        }
    }
    Ok(Settled {
        role: after,
        changed: true,
    })
}

/// Locks share groups' rows, in id order: after a person's and workspaces' locks, before trees'.
/// A change to a group's members and a change to what it's shared with then can't miss each
/// other.
pub(crate) async fn lock_groups(conn: &mut PgConnection, ids: &[Uuid]) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT id FROM share_groups WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE")
        .bind(ids)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Locks memberships against removal while a group gives their people trees: after workspaces'
/// and groups' locks, before trees' (the order a removal takes them). A removal under way
/// finishes first, and the trees are then settled without them.
pub(crate) async fn lock_members(
    conn: &mut PgConnection,
    workspaces: Option<&[Uuid]>,
    people: &[Uuid],
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT 1 FROM workspace_members
         WHERE user_id = ANY($1) AND ($2::uuid[] IS NULL OR workspace_id = ANY($2))
         ORDER BY workspace_id, user_id FOR KEY SHARE",
    )
    .bind(people)
    .bind(workspaces)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Settles, for each of `people`, every tree (in `workspaces`, or anywhere) that a group shares
/// and they might gain or lose: they joined or left a group, or a workspace. The trees are
/// locked once, in order. Returns the workspaces whose trees changed (to nudge their devices).
pub(crate) async fn settle_people(
    conn: &mut PgConnection,
    workspaces: Option<&[Uuid]>,
    people: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    // Nothing a group shares, and nothing a group gave: the usual case, one query.
    if concerned(conn, workspaces, people).await?.is_empty() {
        return Ok(Vec::new());
    }
    lock_members(conn, workspaces, people).await?;
    let pairs = concerned(conn, workspaces, people).await?;
    let trees: Vec<Uuid> = pairs.iter().map(|p| p.0).collect();
    lock_trees(conn, &trees).await?;
    let mut changed = BTreeSet::new();
    for (tree, user, ws) in pairs {
        if settle(conn, tree, user).await?.changed {
            changed.insert(ws);
        }
    }
    Ok(changed.into_iter().collect())
}

/// The trees (with person and workspace) that groups share with `people`, or that a group gave
/// them.
async fn concerned(
    conn: &mut PgConnection,
    workspaces: Option<&[Uuid]>,
    people: &[Uuid],
) -> Result<Vec<(Uuid, Uuid, Uuid)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT DISTINCT a.tree_id, m.user_id, a.workspace_id FROM page_group_access a
         JOIN share_group_members m ON m.group_id = a.group_id
         WHERE m.user_id = ANY($1) AND ($2::uuid[] IS NULL OR a.workspace_id = ANY($2))
         UNION
         SELECT p.tree_id, p.user_id, p.workspace_id FROM page_access p
         WHERE p.user_id = ANY($1) AND p.direct_role IS DISTINCT FROM p.role
           AND ($2::uuid[] IS NULL OR p.workspace_id = ANY($2))
         ORDER BY 1",
    )
    .bind(people)
    .bind(workspaces)
    .fetch_all(&mut *conn)
    .await
}

/// Settles everyone a group share of `tree` concerns: the group's members when it's shared or
/// its role changes, those who have the tree when it's taken off. Callers hold the group's and
/// the tree's locks.
async fn settle_group(
    conn: &mut PgConnection,
    tree: Uuid,
    group: Uuid,
    shared: bool,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let people: Vec<Uuid> = if shared {
        sqlx::query_scalar(
            "SELECT m.user_id FROM share_group_members m
             JOIN share_groups g ON g.id = m.group_id
             JOIN workspace_members w ON w.workspace_id = g.workspace_id AND w.user_id = m.user_id
             WHERE m.group_id = $1
             UNION SELECT p.user_id FROM page_access p
             JOIN share_group_members m ON m.user_id = p.user_id AND m.group_id = $1
             WHERE p.tree_id = $2",
        )
        .bind(group)
        .bind(tree)
        .fetch_all(&mut *conn)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT p.user_id FROM page_access p
             JOIN share_group_members m ON m.user_id = p.user_id AND m.group_id = $1
             WHERE p.tree_id = $2",
        )
        .bind(group)
        .bind(tree)
        .fetch_all(&mut *conn)
        .await?
    };
    let mut changed = Vec::new();
    for person in people {
        if settle(conn, tree, person).await?.changed {
            changed.push(person);
        }
    }
    Ok(changed)
}

/// Asks members' devices to share or replace keys of encrypted workspaces whose trees changed.
pub(crate) async fn nudge(state: &AppState, workspaces: &[Uuid]) {
    for ws in workspaces {
        crate::sync::keywork::nudge(state, *ws).await;
    }
}

// ---------------------------------------------------------------------------------------------
// Directory groups' members

/// Everyone the provider says is in its group `key` (as mappings know it): pushed by SCIM, or
/// read from tokens, as `groups::groups_of` counts them.
async fn directory_members(
    state: &AppState,
    conn: &mut PgConnection,
    provider: &str,
    key: &str,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let scim = state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(|c| c.scim);
    let pushing: bool = scim
        && sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM scim_groups WHERE provider = $1)")
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
    if pushing {
        sqlx::query_scalar(
            "SELECT u.user_id FROM scim_group_members m
             JOIN scim_users u ON u.provider = m.provider AND u.id = m.member_id
             WHERE m.provider = $1 AND m.group_id = $2::uuid AND u.active",
        )
        .bind(provider)
        .bind(key)
        .fetch_all(&mut *conn)
        .await
    } else {
        sqlx::query_scalar(
            "SELECT i.user_id FROM oidc_identities i WHERE i.provider = $1 AND i.groups @> ARRAY[$2]
               AND NOT EXISTS (SELECT 1 FROM scim_users u WHERE u.provider = i.provider
                                 AND u.user_id = i.user_id AND NOT u.active)",
        )
        .bind(provider)
        .bind(key)
        .fetch_all(&mut *conn)
        .await
    }
}

/// Brings `user`'s memberships of directory share groups in line with their groups (from
/// `groups::groups_of`), and settles the trees whose access that changes, with those of
/// `workspaces` (where their membership just changed). Called while their groups are applied,
/// after the person's and workspaces' locks. Returns the workspaces whose trees changed.
pub(crate) async fn sync_person(
    conn: &mut PgConnection,
    user: Uuid,
    providers: &[String],
    groups: &[String],
    workspaces: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error> {
    // The directory groups they're in or should be, locked before their members change.
    let involved: Vec<Uuid> = sqlx::query_scalar(
        "SELECT g.id FROM share_groups g WHERE g.kind = 'directory'
           AND ((g.provider, g.group_name) IN (SELECT * FROM unnest($2::text[], $3::text[]))
                OR EXISTS (SELECT 1 FROM share_group_members m
                           WHERE m.group_id = g.id AND m.user_id = $1))",
    )
    .bind(user)
    .bind(providers)
    .bind(groups)
    .fetch_all(&mut *conn)
    .await?;
    if involved.is_empty() {
        // In no directory group anyone shares with, and wasn't: only their new workspaces.
        if workspaces.is_empty() {
            return Ok(Vec::new());
        }
        return settle_people(conn, Some(workspaces), &[user]).await;
    }
    lock_groups(conn, &involved).await?;
    let left: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM share_group_members m USING share_groups g
         WHERE g.id = m.group_id AND g.kind = 'directory' AND m.user_id = $1
           AND (g.provider, g.group_name) NOT IN (SELECT * FROM unnest($2::text[], $3::text[]))
         RETURNING g.workspace_id",
    )
    .bind(user)
    .bind(providers)
    .bind(groups)
    .fetch_all(&mut *conn)
    .await?;
    let joined: Vec<Uuid> = sqlx::query_scalar(
        "INSERT INTO share_group_members (group_id, user_id)
         SELECT g.id, $1 FROM share_groups g
         WHERE g.kind = 'directory'
           AND (g.provider, g.group_name) IN (SELECT * FROM unnest($2::text[], $3::text[]))
         ON CONFLICT DO NOTHING
         RETURNING (SELECT workspace_id FROM share_groups WHERE id = group_id)",
    )
    .bind(user)
    .bind(providers)
    .bind(groups)
    .fetch_all(&mut *conn)
    .await?;
    let affected: BTreeSet<Uuid> = left
        .into_iter()
        .chain(joined)
        .chain(workspaces.iter().copied())
        .collect();
    if affected.is_empty() {
        return Ok(Vec::new());
    }
    let affected: Vec<Uuid> = affected.into_iter().collect();
    settle_people(conn, Some(&affected), &[user]).await
}

// ---------------------------------------------------------------------------------------------
// Who may do what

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

/// The asker's role in `ws`, as a member (guests don't share with groups).
async fn member_role(state: &AppState, auth: &Authenticated, ws: Uuid) -> Result<Role, AuthError> {
    match crate::access::standing(state, auth.user, ws).await? {
        (Some(role), _) => Ok(role),
        (None, _) => Err(AuthError::Forbidden(
            "may_not_share",
            "guests can't share pages",
        )),
    }
}

async fn owner(state: &AppState, auth: &Authenticated, ws: Uuid) -> Result<(), AuthError> {
    match member_role(state, auth, ws).await? {
        Role::Owner => Ok(()),
        _ => Err(AuthError::Forbidden(
            "not_owner",
            "only the workspace's owners can do that",
        )),
    }
}

// ---------------------------------------------------------------------------------------------
// The groups a workspace can share with

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupView {
    /// Its share group's ID; `None` for a directory group not shared with yet (sharing makes it).
    id: Option<Uuid>,
    kind: &'static str,
    /// A directory group: its provider and the group as mappings keep it.
    provider: Option<String>,
    group: Option<String>,
    provider_name: Option<String>,
    /// What it's called: a local group's name, a directory group's name.
    name: String,
    /// How many of the workspace's members are in it.
    members: i64,
}

/// The groups the asker can share this workspace's pages with: its local groups, and the
/// directory groups mapped in it, shared with in it already, or that the asker is in and are in
/// use on the server (a directory gives everyone their groups for every app).
async fn list_groups(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Vec<GroupView>>, AuthError> {
    member_role(&state, &auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    type Row = (
        Option<Uuid>,
        String,
        Option<String>,
        Option<String>,
        String,
        i64,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.id, g.kind, g.provider, g.group_name,
                coalesce(sg.display_name, g.group_name, g.name),
                (SELECT count(*) FROM share_group_members m
                 JOIN workspace_members w ON w.workspace_id = g.workspace_id AND w.user_id = m.user_id
                 WHERE m.group_id = g.id)
         FROM share_groups g
         LEFT JOIN scim_groups sg ON sg.provider = g.provider AND sg.id::text = g.group_name
         WHERE g.workspace_id = $1
         ORDER BY g.kind DESC, 5",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    // Directory groups not shared with yet: those mapped here, and the asker's own that are in
    // use (mapped, opened, shared with, or named in the config).
    let (providers, groups) = crate::groups::groups_of(&state, &mut tx, *auth.user.as_uuid())
        .await
        .map_err(internal)?;
    let (named_providers, named_groups) = crate::groups::configured_groups(&state);
    let more: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT x.provider, x.g, coalesce(sg.display_name, x.g) FROM (
             SELECT provider, group_name AS g FROM group_mappings
             WHERE workspace_id = $1 AND NOT removing
             UNION SELECT o.p, o.g FROM unnest($2::text[], $3::text[]) AS o(p, g)
             LEFT JOIN scim_groups og ON og.provider = o.p AND og.id::text = o.g
             WHERE EXISTS (SELECT 1 FROM group_mappings m
                           WHERE m.provider = o.p AND m.group_name = o.g AND NOT m.removing)
                OR EXISTS (SELECT 1 FROM idp_group_grants r
                           WHERE r.provider = o.p AND r.group_name = o.g)
                OR EXISTS (SELECT 1 FROM share_groups s
                           WHERE s.kind = 'directory' AND s.provider = o.p AND s.group_name = o.g)
                OR (o.p, coalesce(og.display_name, o.g))
                   IN (SELECT * FROM unnest($4::text[], $5::text[]))
         ) x
         LEFT JOIN scim_groups sg ON sg.provider = x.provider AND sg.id::text = x.g
         WHERE NOT EXISTS (SELECT 1 FROM share_groups s
                           WHERE s.workspace_id = $1 AND s.kind = 'directory'
                             AND s.provider = x.provider AND s.group_name = x.g)
         ORDER BY 3 LIMIT 200",
    )
    .bind(ws)
    .bind(&providers)
    .bind(&groups)
    .bind(&named_providers)
    .bind(&named_groups)
    .fetch_all(&mut *tx)
    .await?;
    let mut out: Vec<GroupView> = rows
        .into_iter()
        .map(|(id, kind, provider, group, name, members)| GroupView {
            provider_name: provider.as_deref().map(|p| provider_name(&state, p)),
            id,
            kind: if kind == "local" {
                "local"
            } else {
                "directory"
            },
            provider,
            group,
            name,
            members,
        })
        .collect();
    // How many of the workspace's members each is, in one query: pushed by SCIM for a provider
    // that pushes, read from tokens otherwise.
    let pushing: Vec<String> = sqlx::query_scalar("SELECT DISTINCT provider FROM scim_groups")
        .fetch_all(&mut *tx)
        .await?;
    let pushing: Vec<String> = pushing
        .into_iter()
        .filter(|p| state.config().auth.oidc.get(p).is_some_and(|c| c.scim))
        .collect();
    let (ps, gs): (Vec<String>, Vec<String>) =
        more.iter().map(|m| (m.0.clone(), m.1.clone())).unzip();
    let counts: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT x.provider, x.g, count(DISTINCT w.user_id)
         FROM unnest($1::text[], $2::text[]) AS x(provider, g)
         LEFT JOIN LATERAL (
             SELECT i.user_id FROM oidc_identities i
             WHERE i.provider = x.provider AND i.groups @> ARRAY[x.g]
               AND NOT (x.provider = ANY($4))
               AND NOT EXISTS (SELECT 1 FROM scim_users u WHERE u.provider = i.provider
                                 AND u.user_id = i.user_id AND NOT u.active)
             UNION
             SELECT u.user_id FROM scim_group_members m
             JOIN scim_users u ON u.provider = m.provider AND u.id = m.member_id
             WHERE x.provider = ANY($4) AND m.provider = x.provider
               AND m.group_id::text = x.g AND u.active
         ) p ON true
         LEFT JOIN workspace_members w ON w.workspace_id = $3 AND w.user_id = p.user_id
         GROUP BY x.provider, x.g",
    )
    .bind(&ps)
    .bind(&gs)
    .bind(ws)
    .bind(&pushing)
    .fetch_all(&mut *tx)
    .await?;
    for (provider, group, name) in more {
        let in_workspace = counts
            .iter()
            .find(|c| c.0 == provider && c.1 == group)
            .map_or(0, |c| c.2);
        out.push(GroupView {
            id: None,
            kind: "directory",
            provider_name: Some(provider_name(&state, &provider)),
            provider: Some(provider),
            group: Some(group),
            name,
            members: in_workspace,
        });
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

fn provider_name(state: &AppState, id: &str) -> String {
    state
        .config()
        .auth
        .oidc
        .get(id)
        .map_or_else(|| id.to_owned(), |c| c.display_name.clone())
}

#[derive(Debug, Deserialize)]
struct NewGroup {
    name: String,
}

#[derive(Debug, Serialize)]
struct Made {
    id: Uuid,
}

fn group_name(name: &str) -> Result<String, AuthError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(AuthError::bad(
            "bad_name",
            "a group's name is 1 to 100 characters",
        ));
    }
    Ok(name.to_owned())
}

/// An owner makes a local group.
async fn make_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(new): Json<NewGroup>,
) -> Result<Json<Made>, AuthError> {
    writable(&auth)?;
    owner(&state, &auth, ws).await?;
    let name = group_name(&new.name)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM share_groups WHERE workspace_id = $1 AND kind = 'local'",
    )
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    if count >= MAX_GROUPS {
        return Err(AuthError::bad(
            "too_many",
            format!("a workspace can have at most {MAX_GROUPS} groups of its own"),
        ));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO share_groups (id, workspace_id, kind, name, created_by)
         VALUES ($1, $2, 'local', $3, $4)",
    )
    .bind(id)
    .bind(ws)
    .bind(&name)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(Made { id }))
}

/// The local group `id` of `ws`, or not found.
async fn local_group(conn: &mut PgConnection, ws: Uuid, id: Uuid) -> Result<(), AuthError> {
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM share_groups
                        WHERE id = $1 AND workspace_id = $2 AND kind = 'local')",
    )
    .bind(id)
    .bind(ws)
    .fetch_one(&mut *conn)
    .await?;
    if found {
        Ok(())
    } else {
        Err(AuthError::NotFound)
    }
}

async fn rename_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
    Json(new): Json<NewGroup>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(&state, &auth, ws).await?;
    let name = group_name(&new.name)?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, false).await?;
    local_group(&mut tx, ws, id).await?;
    // A rename changes nothing about who has what: shares name the group by its ID.
    sqlx::query("UPDATE share_groups SET name = $2 WHERE id = $1")
        .bind(id)
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    tx.commit().await.map_err(internal)?;
    Ok(())
}

/// Deletes a group (local, or a directory group's share entry): what it gave goes, and nothing
/// else.
async fn delete_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<(), AuthError> {
    writable(&auth)?;
    owner(&state, &auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, false).await?;
    let found: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM share_groups WHERE id = $1 AND workspace_id = $2)",
    )
    .bind(id)
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    if !found {
        return Err(AuthError::NotFound);
    }
    lock_groups(&mut tx, &[id]).await?;
    // Who has which of its trees, among its members: only they can lose anything.
    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT p.tree_id, p.user_id FROM page_access p
         JOIN page_group_access a ON a.tree_id = p.tree_id AND a.group_id = $1
         JOIN share_group_members m ON m.group_id = $1 AND m.user_id = p.user_id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let trees: Vec<Uuid> = pairs.iter().map(|p| p.0).collect();
    lock_trees(&mut tx, &trees).await?;
    sqlx::query("DELETE FROM share_groups WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let mut told = BTreeSet::new();
    for (tree, person) in &pairs {
        if settle(&mut tx, *tree, *person).await?.changed {
            told.insert(*person);
        }
    }
    tx.commit().await.map_err(internal)?;
    crate::members::notify_members(&state, told.iter().copied().collect()).await;
    if !told.is_empty() {
        nudge(&state, &[ws]).await;
    }
    tracing::info!(%ws, group = %id, people = told.len(), "share group deleted");
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupMember {
    user: Uuid,
    name: String,
    email: String,
}

/// The workspace's members a group gives its pages to.
async fn group_members(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Vec<GroupMember>>, AuthError> {
    member_role(&state, &auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.email FROM share_group_members m
         JOIN share_groups g ON g.id = m.group_id
         JOIN workspace_members w ON w.workspace_id = g.workspace_id AND w.user_id = m.user_id
         JOIN users u ON u.id = m.user_id
         WHERE m.group_id = $1 AND g.workspace_id = $2
         ORDER BY u.display_name, u.email LIMIT 1000",
    )
    .bind(id)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|(user, name, email)| GroupMember { user, name, email })
            .collect(),
    ))
}

/// Puts a member in a local group, or takes them out; the pages it's shared with follow.
async fn local_membership(
    state: &AppState,
    auth: &Authenticated,
    ws: Uuid,
    id: Uuid,
    user: Uuid,
    join: bool,
) -> Result<(), AuthError> {
    writable(auth)?;
    owner(state, auth, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::groups::lock_as_owner(&mut tx, ws, auth.user, false).await?;
    local_group(&mut tx, ws, id).await?;
    lock_groups(&mut tx, &[id]).await?;
    // Held in the workspace while they're added, so a removal under way can't miss this.
    lock_members(&mut tx, Some(&[ws]), &[user]).await?;
    if join {
        let member: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2)",
        )
        .bind(ws)
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
        if !member {
            return Err(AuthError::bad(
                "not_member",
                "only the workspace's members can be in its groups",
            ));
        }
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM share_group_members WHERE group_id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        if count >= MAX_MEMBERS {
            return Err(AuthError::bad(
                "too_many",
                format!("a group can have at most {MAX_MEMBERS} people"),
            ));
        }
        sqlx::query(
            "INSERT INTO share_group_members (group_id, user_id) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM share_group_members WHERE group_id = $1 AND user_id = $2")
            .bind(id)
            .bind(user)
            .execute(&mut *tx)
            .await?;
    }
    let trees: Vec<Uuid> =
        sqlx::query_scalar("SELECT tree_id FROM page_group_access WHERE group_id = $1")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    lock_trees(&mut tx, &trees).await?;
    let mut changed = false;
    for tree in trees {
        changed |= settle(&mut tx, tree, user).await?.changed;
    }
    tx.commit().await.map_err(internal)?;
    if changed {
        crate::members::notify_member(state, UserId::from_uuid(user)).await;
        nudge(state, &[ws]).await;
    }
    Ok(())
}

async fn add_to_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id, user)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<(), AuthError> {
    local_membership(&state, &auth, ws, id, user, true).await
}

async fn remove_from_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, id, user)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<(), AuthError> {
    local_membership(&state, &auth, ws, id, user, false).await
}

// ---------------------------------------------------------------------------------------------
// Sharing a page with a group

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareWith {
    /// A share group of this workspace…
    #[serde(default)]
    id: Option<Uuid>,
    /// …or a directory group, by provider and the group as mappings keep it.
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    group: Option<String>,
    role: String,
}

/// The most directory groups a workspace shares with.
const MAX_DIRECTORY_GROUPS: i64 = 500;

/// The share group for a directory group in `ws`, made (with its members) if it's new.
async fn directory_group(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    provider: &str,
    key: &str,
    by: Uuid,
) -> Result<Uuid, AuthError> {
    if !state
        .config()
        .auth
        .oidc
        .get(provider)
        .is_some_and(crate::config::OidcProviderConfig::reads_groups)
    {
        return Err(AuthError::bad(
            "bad_provider",
            "there's no such sign-in provider, or it doesn't read groups",
        ));
    }
    let known: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM share_groups
         WHERE workspace_id = $1 AND kind = 'directory' AND provider = $2 AND group_name = $3",
    )
    .bind(ws)
    .bind(provider)
    .bind(key)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = known {
        return Ok(id);
    }
    crate::groups::lock_group_shares(conn, true).await?;
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM share_groups WHERE workspace_id = $1 AND kind = 'directory'",
    )
    .bind(ws)
    .fetch_one(&mut *conn)
    .await?;
    if count >= MAX_DIRECTORY_GROUPS {
        return Err(AuthError::bad(
            "too_many",
            format!("a workspace can share with at most {MAX_DIRECTORY_GROUPS} provider groups"),
        ));
    }
    let made: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO share_groups (id, workspace_id, kind, provider, group_name, created_by)
         VALUES ($1, $2, 'directory', $3, $4, $5)
         ON CONFLICT (workspace_id, provider, group_name) WHERE kind = 'directory' DO NOTHING
         RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(ws)
    .bind(provider)
    .bind(key)
    .bind(by)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = made {
        let people = directory_members(state, conn, provider, key).await?;
        sqlx::query(
            "INSERT INTO share_group_members (group_id, user_id)
             SELECT $1, unnest($2::uuid[]) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(&people)
        .execute(&mut *conn)
        .await?;
        return Ok(id);
    }
    Ok(sqlx::query_scalar(
        "SELECT id FROM share_groups
         WHERE workspace_id = $1 AND kind = 'directory' AND provider = $2 AND group_name = $3",
    )
    .bind(ws)
    .bind(provider)
    .bind(key)
    .fetch_one(&mut *conn)
    .await?)
}

/// Shares a page's tree with a group (or changes how). Everyone in it who is a member of the
/// workspace has it at once; anyone who joins the group later gets it.
async fn share_with_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(with): Json<ShareWith>,
) -> Result<Json<serde_json::Value>, AuthError> {
    writable(&auth)?;
    member_role(&state, &auth, ws).await?;
    crate::access::check_may_share(&state, auth.user, ws, page).await?;
    let wanted = match with.role.as_str() {
        "editor" => "editor",
        "viewer" => "viewer",
        _ => return Err(AuthError::bad("bad_role", "a group can edit or view")),
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let group = match (with.id, with.provider.as_deref(), with.group.as_deref()) {
        (Some(id), _, _) => {
            let found: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM share_groups WHERE id = $1 AND workspace_id = $2)",
            )
            .bind(id)
            .bind(ws)
            .fetch_one(&mut *tx)
            .await?;
            if !found {
                return Err(AuthError::NotFound);
            }
            id
        }
        (None, Some(provider), Some(key)) => {
            directory_group(&state, &mut tx, ws, provider, key, *auth.user.as_uuid()).await?
        }
        _ => return Err(AuthError::bad("bad_group", "say which group")),
    };
    lock_groups(&mut tx, &[group]).await?;
    let members: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM share_group_members WHERE group_id = $1")
            .bind(group)
            .fetch_all(&mut *tx)
            .await?;
    lock_members(&mut tx, Some(&[ws]), &members).await?;
    let tree = crate::access::lock_shared(&mut tx, auth.user, ws, page)
        .await?
        .ok_or_else(|| {
            AuthError::bad(
                "not_restricted",
                "every member has this page already: share it with some people first",
            )
        })?;
    sqlx::query(
        "INSERT INTO page_group_access (tree_id, workspace_id, group_id, role, added_by)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tree_id, group_id) DO UPDATE SET role = excluded.role",
    )
    .bind(tree)
    .bind(ws)
    .bind(group)
    .bind(wanted)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    let changed = settle_group(&mut tx, tree, group, true).await?;
    tx.commit().await.map_err(internal)?;
    crate::access::changed(&state, ws, page).await;
    nudge(&state, &[ws]).await;
    crate::members::notify_members(&state, changed.to_vec()).await;
    tracing::info!(%ws, %tree, %group, people = changed.len(), "page shared with a group");
    Ok(Json(serde_json::json!({ "id": group })))
}

/// Takes a group off a page: what it gave goes (someone it alone gave the page loses it, and in
/// an encrypted workspace the tree's key is replaced once).
async fn unshare_group(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page, id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AuthError> {
    writable(&auth)?;
    member_role(&state, &auth, ws).await?;
    crate::access::check_may_share(&state, auth.user, ws, page).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    lock_groups(&mut tx, &[id]).await?;
    let tree = crate::access::lock_shared(&mut tx, auth.user, ws, page)
        .await?
        .ok_or(AuthError::NotFound)?;
    let gone = sqlx::query("DELETE FROM page_group_access WHERE tree_id = $1 AND group_id = $2")
        .bind(tree)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(AuthError::NotFound);
    }
    let changed = settle_group(&mut tx, tree, id, false).await?;
    tx.commit().await.map_err(internal)?;
    crate::access::changed(&state, ws, page).await;
    nudge(&state, &[ws]).await;
    crate::members::notify_members(&state, changed.to_vec()).await;
    Ok(Json(serde_json::json!({})))
}

/// The groups a tree is shared with, for the Share dialog: (id, name, kind, role, members,
/// provider).
pub(crate) async fn tree_groups(
    conn: &mut PgConnection,
    tree: Uuid,
) -> Result<Vec<(Uuid, String, String, String, i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id, coalesce(sg.display_name, g.group_name, g.name), g.kind, a.role,
                (SELECT count(*) FROM share_group_members m
                 JOIN workspace_members w ON w.workspace_id = g.workspace_id AND w.user_id = m.user_id
                 WHERE m.group_id = g.id),
                g.provider
         FROM page_group_access a
         JOIN share_groups g ON g.id = a.group_id
         LEFT JOIN scim_groups sg ON sg.provider = g.provider AND sg.id::text = g.group_name
         WHERE a.tree_id = $1 ORDER BY a.added_at",
    )
    .bind(tree)
    .fetch_all(&mut *conn)
    .await
}

/// For each person who has `tree`, the groups that give it them (by name).
pub(crate) async fn through(
    conn: &mut PgConnection,
    tree: Uuid,
) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT m.user_id, coalesce(sg.display_name, g.group_name, g.name)
         FROM page_group_access a
         JOIN share_groups g ON g.id = a.group_id
         JOIN share_group_members m ON m.group_id = g.id
         LEFT JOIN scim_groups sg ON sg.provider = g.provider AND sg.id::text = g.group_name
         WHERE a.tree_id = $1",
    )
    .bind(tree)
    .fetch_all(&mut *conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_higher_role_wins() {
        assert_eq!(
            higher(Some("viewer".into()), Some("editor".into())).as_deref(),
            Some("editor")
        );
        assert_eq!(
            higher(None, Some("viewer".into())).as_deref(),
            Some("viewer")
        );
        assert_eq!(higher(None, None), None);
        assert!(group_name("  ").is_err());
        assert_eq!(group_name(" Design ").unwrap(), "Design");
    }
}
