// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who can reach a page that isn't for the whole workspace: private pages, pages shared with
//! some members, and pages shared with guests from outside.
//!
//! Such a page is listed in a **tree** document of its own (with the pages inside it) instead
//! of the workspace document, so a member who can't see it never receives even its title. The
//! tree's ID is its top page's. `page_access` says who has a tree: people by name, or every
//! member (for a workspace page that's also shared with guests). The server checks it on every
//! subscription, and Postgres again through row-level security.

use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use drusite_crdt::Workspace;
use drusite_model::{PageId, UserId, WorkspaceId};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};
use crate::policy::Role;
use crate::sync::store;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/workspaces/{ws}/trees", get(list_trees))
        .route(
            "/api/v1/workspaces/{ws}/unknown-documents",
            post(unknown_documents),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/access",
            get(page_access).patch(set_everyone),
        )
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/access/{user}",
            patch(set_person).delete(remove_person),
        )
        .route("/api/v1/workspaces/{ws}/pages/{page}/move", post(move_page))
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/move-sealed",
            post(crate::e2ee_moves::move_sealed),
        )
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// Whether `ws` lets pages be shared with guests: its owners' setting, and the server's.
pub(crate) async fn guests_allowed(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
) -> Result<bool, AuthError> {
    if !state.config().workspaces.guests {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT allow_guests FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(&mut *conn)
        .await
        .map_err(internal)
}

/// Records `user` as a guest of `ws`.
pub(crate) async fn add_guest(
    conn: &mut PgConnection,
    ws: Uuid,
    user: Uuid,
) -> Result<(), AuthError> {
    sqlx::query(
        "INSERT INTO workspace_guests (workspace_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// Where a page of a workspace is.
struct Place {
    /// The server has the page.
    known: bool,
    /// The tree it's listed in: its own tree document's ID, or `None` for the workspace's.
    tree: Option<Uuid>,
}

/// Where `page` is in `ws`. A page, or a tree, of another workspace isn't found: a role in one
/// workspace says nothing about another's pages. (A page the server doesn't have yet is taken
/// for one of the workspace's own.)
async fn place(conn: &mut PgConnection, ws: Uuid, page: Uuid) -> Result<Place, AuthError> {
    let row: Option<(Uuid, String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT d.workspace_id, d.kind, d.tree_id, t.workspace_id
         FROM documents d LEFT JOIN documents t ON t.id = d.tree_id WHERE d.id = $1",
    )
    .bind(page)
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    let Some((of, kind, tree, tree_of)) = row else {
        return Ok(Place {
            known: false,
            tree: None,
        });
    };
    if of != ws || tree_of.is_some_and(|t| t != ws) {
        return Err(AuthError::NotFound);
    }
    Ok(Place {
        known: true,
        tree: if kind == "tree" { Some(page) } else { tree },
    })
}

/// The tree `page` of `ws` is listed in, `None` for the workspace's own; not found for a page of
/// another workspace. Every route that takes a workspace and a page asks this.
pub(crate) async fn tree_in(
    conn: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
) -> Result<Option<Uuid>, AuthError> {
    Ok(place(conn, ws, page).await?.tree)
}

/// Gives `user` the tree `page` is in, as `role` (`editor` or `viewer`; an owner's invitation
/// role counts as editor). A page still in the workspace tree has to be moved to a tree of its
/// own first (the apps do that before sharing it with someone outside); for a member that's not
/// needed: they already see it.
pub(crate) async fn grant(
    conn: &mut PgConnection,
    ws: Uuid,
    page: Uuid,
    user: Uuid,
    role: &str,
) -> Result<(), AuthError> {
    let role = if role == "viewer" { "viewer" } else { "editor" };
    let Some(tree) = tree_in(conn, ws, page).await? else {
        return Ok(());
    };
    // Held in the workspace while this is written, so a removal under way can't miss it.
    crate::share_groups::lock_members(conn, Some(&[ws]), &[user])
        .await
        .map_err(internal)?;
    crate::share_groups::lock_trees(conn, &[tree])
        .await
        .map_err(internal)?;
    sqlx::query(
        "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role)
         VALUES ($1, $2, $3, $4, $4)
         ON CONFLICT (tree_id, user_id) WHERE user_id IS NOT NULL
         DO UPDATE SET direct_role = excluded.direct_role",
    )
    .bind(tree)
    .bind(ws)
    .bind(user)
    .bind(role)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    // A group may give more.
    crate::share_groups::settle(conn, tree, user)
        .await
        .map_err(internal)?;
    Ok(())
}

/// Whether `user` may share `page` with others: an owner or editor of the workspace for its pages,
/// or a member who can edit the page's tree. Guests can't, and nobody shares further than the
/// workspace allows. Returns the page's tree.
pub(crate) async fn may_share(
    conn: &mut PgConnection,
    user: UserId,
    ws: Uuid,
    page: Uuid,
) -> Result<Option<Uuid>, AuthError> {
    let place = place(conn, ws, page).await?;
    if !place.known {
        return Err(AuthError::NotFound);
    }
    let role = member_role(conn, user, ws).await?;
    let ok = match (role, place.tree) {
        (None, _) => {
            return Err(AuthError::Forbidden(
                "may_not_share",
                "guests can't share pages",
            ));
        }
        (Some(role), None) => matches!(role, Role::Owner | Role::Editor),
        (Some(_), Some(tree)) => {
            let mine: Option<String> = sqlx::query_scalar(
                "SELECT role FROM page_access WHERE tree_id = $1 AND user_id = $2",
            )
            .bind(tree)
            .bind(user.as_uuid())
            .fetch_optional(&mut *conn)
            .await
            .map_err(internal)?;
            mine.as_deref() == Some("editor")
        }
    };
    if ok {
        Ok(place.tree)
    } else {
        Err(AuthError::Forbidden(
            "may_not_share",
            "only people who can edit this page can share it",
        ))
    }
}

/// [`may_share`], with the page's tree (if it has one) locked first, in the transaction that then
/// changes who has the page: the answer holds until it's done. Memberships are locked before
/// (see [`crate::share_groups::lock_members`]).
pub(crate) async fn lock_shared(
    conn: &mut PgConnection,
    user: UserId,
    ws: Uuid,
    page: Uuid,
) -> Result<Option<Uuid>, AuthError> {
    let tree = tree_in(conn, ws, page).await?;
    if let Some(t) = tree {
        crate::share_groups::lock_trees(conn, &[t])
            .await
            .map_err(internal)?;
    }
    let now = may_share(conn, user, ws, page).await?;
    if now != tree {
        return Err(AuthError::bad(
            "page_moved",
            "this page was just moved: try again",
        ));
    }
    Ok(tree)
}

/// [`may_share`], in a transaction of its own: an early answer, before any lock.
pub(crate) async fn check_may_share(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    page: Uuid,
) -> Result<(), AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    may_share(&mut tx, user, ws, page).await?;
    tx.commit().await.map_err(internal)
}

/// Everyone who can reach the tree `page` is in hears that it changed (it was shared, or taken
/// away), so their devices sync it, or drop it.
pub(crate) async fn changed(state: &AppState, ws: Uuid, page: Uuid) {
    let people: Result<Vec<Uuid>, AuthError> = async {
        let mut tx = state.db().as_system().await.map_err(internal)?;
        let tree = tree_in(&mut tx, ws, page).await?;
        let people: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM page_access WHERE tree_id = $1 AND user_id IS NOT NULL
             UNION SELECT user_id FROM workspace_members WHERE workspace_id = $2",
        )
        .bind(tree)
        .bind(ws)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        tx.commit().await.map_err(internal)?;
        Ok(people)
    }
    .await;
    crate::members::notify_members(state, people.unwrap_or_default()).await;
}

/// Whether `ws` is end-to-end encrypted.
pub(crate) async fn is_encrypted(state: &AppState, ws: Uuid) -> Result<bool, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let encrypted: bool = sqlx::query_scalar(
        "SELECT coalesce((SELECT encryption = 'encrypted' FROM workspaces WHERE id = $1), false)",
    )
    .bind(ws)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(encrypted)
}

/// `user`'s role in `ws`, if a member. A workspace its owner deleted is nobody's, until it's
/// restored.
pub(crate) async fn member_role(
    conn: &mut PgConnection,
    user: UserId,
    ws: Uuid,
) -> Result<Option<Role>, AuthError> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT m.role FROM workspace_members m JOIN workspaces w ON w.id = m.workspace_id
         WHERE m.workspace_id = $1 AND m.user_id = $2 AND w.deleting_at IS NULL",
    )
    .bind(ws)
    .bind(user.as_uuid())
    .fetch_optional(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(role.and_then(|r| r.parse().ok()))
}

/// The asker's role in the workspace, if a member; whether they're a guest.
pub(crate) async fn standing(
    state: &AppState,
    user: UserId,
    ws: Uuid,
) -> Result<(Option<Role>, bool), AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let role = member_role(&mut tx, user, ws).await?;
    let guest: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_guests g JOIN workspaces w ON w.id = g.workspace_id
                        WHERE g.workspace_id = $1 AND g.user_id = $2 AND w.deleting_at IS NULL)",
    )
    .bind(ws)
    .bind(user.as_uuid())
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    if role.is_none() && !guest {
        return Err(AuthError::NotFound);
    }
    Ok((role, guest))
}

/// A person's role in a tree, as the system sees it: through a row naming them, or as a member
/// when the tree is shared with everyone.
pub(crate) async fn tree_role(
    conn: &mut PgConnection,
    tree: Uuid,
    user: UserId,
    member: bool,
) -> Result<Option<String>, AuthError> {
    let rows: Vec<(Option<Uuid>, String)> =
        sqlx::query_as("SELECT user_id, role FROM page_access WHERE tree_id = $1")
            .bind(tree)
            .fetch_all(&mut *conn)
            .await
            .map_err(internal)?;
    let mine = rows
        .iter()
        .find(|(u, _)| *u == Some(*user.as_uuid()))
        .map(|(_, r)| r.clone());
    let everyone = rows
        .iter()
        .find(|(u, _)| u.is_none())
        .map(|(_, r)| r.clone());
    Ok(match (mine, everyone.filter(|_| member)) {
        (Some(a), Some(b)) => Some(if a == "editor" || b == "editor" {
            "editor".into()
        } else {
            "viewer".into()
        }),
        (a, b) => a.or(b),
    })
}

/// A restricted tree, as `GET …/trees` lists it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TreeAccess {
    id: Uuid,
    role: String,
    private: bool,
    everyone: bool,
}

/// The most documents one question names.
const MAX_ASKED: usize = 5000;

#[derive(Debug, Deserialize)]
struct Asked {
    docs: Vec<Uuid>,
}

#[derive(Debug, Serialize)]
struct Unknown {
    unknown: Vec<Uuid>,
}

/// Which of the documents a device names this server doesn't have at all, for anyone. A device
/// asks before deleting pages it isn't listed for any more: ones taken away from this person are
/// still here, while ones the server lost (its data is gone, or restored from an older backup)
/// aren't, and the device sends those back.
async fn unknown_documents(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(asked): Json<Asked>,
) -> Result<Json<Unknown>, AuthError> {
    standing(&state, auth.user, ws).await?;
    if asked.docs.len() > MAX_ASKED {
        return Err(AuthError::bad("too_many", "ask about fewer documents"));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let unknown = sqlx::query_scalar(
        "SELECT a.id FROM unnest($1::uuid[]) AS a(id)
         WHERE NOT EXISTS (SELECT 1 FROM documents d WHERE d.id = a.id)",
    )
    .bind(&asked.docs)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(Unknown { unknown }))
}

/// The restricted trees of `ws` the asker can reach. Devices keep exactly these.
async fn list_trees(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Vec<TreeAccess>>, AuthError> {
    let (role, _) = standing(&state, auth.user, ws).await?;
    let member = role.is_some();
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let trees: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT a.tree_id FROM page_access a JOIN documents d ON d.id = a.tree_id
         WHERE a.workspace_id = $1 AND d.kind = 'tree'
           AND (a.user_id = $2 OR (a.user_id IS NULL AND $3))",
    )
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(member)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let mut out = Vec::new();
    for tree in trees {
        let Some(r) = tree_role(&mut tx, tree, auth.user, member).await? else {
            continue;
        };
        let rows: Vec<Option<Uuid>> =
            sqlx::query_scalar("SELECT user_id FROM page_access WHERE tree_id = $1")
                .bind(tree)
                .fetch_all(&mut *tx)
                .await
                .map_err(internal)?;
        out.push(TreeAccess {
            id: tree,
            role: r,
            private: rows.len() == 1 && rows[0] == Some(*auth.user.as_uuid()),
            everyone: rows.iter().any(Option::is_none),
        });
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(out))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    user: Uuid,
    name: String,
    email: String,
    role: String,
    guest: bool,
    you: bool,
    /// Shared with them directly (otherwise only through groups).
    direct: bool,
    /// The groups that give it them, by name.
    through: Vec<String>,
}

/// A group a page is shared with.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GroupShare {
    id: Uuid,
    name: String,
    kind: String,
    role: String,
    /// How many of the workspace's members it gives the page to.
    members: i64,
    /// A directory group's sign-in provider, by name.
    provider_name: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PageAccess {
    /// The restricted tree it's in; `null` for a page every member sees.
    tree: Option<Uuid>,
    /// Every member has it, and how (`editor`, `viewer`), or not (`null`).
    everyone: Option<String>,
    people: Vec<Person>,
    /// The groups it's shared with (DRU-16).
    groups: Vec<GroupShare>,
    /// Only the asker has it.
    private: bool,
    /// The asker may share it and change who has it.
    can_share: bool,
    /// The workspace lets pages be shared with guests.
    guests_allowed: bool,
}

/// A row of who has a tree: the person (none for everyone), role, name, email, guest, and
/// whether it was shared with them directly.
type AccessRow = (
    Option<Uuid>,
    String,
    Option<String>,
    Option<String>,
    bool,
    bool,
);

/// Who has a page.
async fn page_access(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<PageAccess>, AuthError> {
    let (role, _) = standing(&state, auth.user, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let tree = tree_in(&mut tx, ws, page).await?;
    let mut groups = Vec::new();
    let (everyone, people, can_share) = match tree {
        None => {
            if role.is_none() {
                return Err(AuthError::NotFound);
            }
            (
                Some("editor".to_owned()),
                Vec::new(),
                matches!(role, Some(Role::Owner | Role::Editor)),
            )
        }
        Some(t) => {
            let mine = tree_role(&mut tx, t, auth.user, role.is_some()).await?;
            if mine.is_none() {
                return Err(AuthError::NotFound);
            }
            let rows: Vec<AccessRow> = sqlx::query_as(
                "SELECT a.user_id, a.role, u.display_name, u.email,
                        EXISTS (SELECT 1 FROM workspace_guests g WHERE g.workspace_id = a.workspace_id AND g.user_id = a.user_id),
                        a.direct_role IS NOT NULL
                 FROM page_access a LEFT JOIN users u ON u.id = a.user_id
                 WHERE a.tree_id = $1 ORDER BY a.added_at",
            )
            .bind(t)
            .fetch_all(&mut *tx)
            .await
            .map_err(internal)?;
            let everyone = rows.iter().find(|r| r.0.is_none()).map(|r| r.1.clone());
            let via = crate::share_groups::through(&mut tx, t)
                .await
                .map_err(internal)?;
            groups = crate::share_groups::tree_groups(&mut tx, t)
                .await
                .map_err(internal)?
                .into_iter()
                .map(|(id, name, kind, role, members, provider)| GroupShare {
                    provider_name: provider.map(|p| {
                        state
                            .config()
                            .auth
                            .oidc
                            .get(&p)
                            .map_or(p, |c| c.display_name.clone())
                    }),
                    id,
                    name,
                    kind,
                    role,
                    members,
                })
                .collect();
            let people = rows
                .into_iter()
                .filter_map(|(u, r, name, email, guest, direct)| {
                    let u = u?;
                    let email = email.unwrap_or_default();
                    Some(Person {
                        direct,
                        through: via
                            .iter()
                            .filter(|(p, _)| *p == u)
                            .map(|(_, g)| g.clone())
                            .collect(),
                        you: u == *auth.user.as_uuid(),
                        name: name
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| email.split('@').next().unwrap_or("").to_owned()),
                        user: u,
                        email,
                        role: r,
                        guest,
                    })
                })
                .collect();
            (
                everyone,
                people,
                mine.as_deref() == Some("editor") && role.is_some(),
            )
        }
    };
    let guests_allowed = guests_allowed(&state, &mut tx, ws).await?;
    tx.commit().await.map_err(internal)?;
    let private = tree.is_some() && everyone.is_none() && people.len() == 1 && people[0].you;
    Ok(Json(PageAccess {
        tree,
        everyone,
        people,
        groups,
        private,
        can_share,
        guests_allowed,
    }))
}

#[derive(Debug, Deserialize)]
struct EveryoneChange {
    /// `editor`, `viewer`, or `null` for only the people listed.
    everyone: Option<String>,
}

/// Whether every member has a page (and how), or only the people listed. A page every member
/// has with nobody else listed goes back to the workspace's own tree.
async fn set_everyone(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(change): Json<EveryoneChange>,
) -> Result<Json<PageAccess>, AuthError> {
    writable(&auth)?;
    let (role, _) = standing(&state, auth.user, ws).await?;
    if !matches!(role, Some(Role::Owner | Role::Editor)) {
        return Err(AuthError::Forbidden(
            "may_not_share",
            "only members who can edit can change this",
        ));
    }
    let wanted = match change.everyone.as_deref() {
        None => None,
        Some("editor") => Some("editor"),
        Some("viewer") => Some("viewer"),
        Some(_) => return Err(AuthError::bad("bad_role", "everyone can edit or view")),
    };
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let tree = match tree_in(&mut tx, ws, page).await? {
        Some(t) => t,
        None if wanted.is_some() => {
            tx.commit().await.map_err(internal)?;
            return page_access(State(state), auth, Path((ws, page))).await;
        }
        None => {
            tx.commit().await.map_err(internal)?;
            // Restricting a workspace page: into a tree of its own, with the asker in it.
            move_to(
                &state,
                auth.user,
                ws,
                page,
                Target::NewTree { everyone: None },
            )
            .await?;
            return page_access(State(state), auth, Path((ws, page))).await;
        }
    };
    // Everyone's row changes under the tree's lock, as people's do.
    crate::share_groups::lock_trees(&mut tx, &[tree])
        .await
        .map_err(internal)?;
    let mine = tree_role(&mut tx, tree, auth.user, true).await?;
    if mine.as_deref() != Some("editor") {
        return Err(AuthError::Forbidden(
            "may_not_share",
            "only people who can edit this page can share it",
        ));
    }
    let narrowed = sqlx::query("DELETE FROM page_access WHERE tree_id = $1 AND user_id IS NULL")
        .bind(tree)
        .execute(&mut *tx)
        .await
        .map_err(internal)?
        .rows_affected()
        > 0
        && wanted.is_none();
    if narrowed {
        // Members lost it: in an encrypted workspace, its key is replaced.
        crate::sync::keywork::tree_rotation_due(&mut tx, tree)
            .await
            .map_err(internal)?;
    }
    if let Some(r) = wanted {
        sqlx::query("INSERT INTO page_access (tree_id, workspace_id, user_id, role, added_by) VALUES ($1, $2, NULL, $3, $4)")
            .bind(tree)
            .bind(ws)
            .bind(r)
            .bind(auth.user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    changed(&state, ws, page).await;
    page_access(State(state), auth, Path((ws, page))).await
}

#[derive(Debug, Deserialize)]
struct PersonChange {
    role: String,
}

/// Whether `user` may be given a page of `ws` by their ID: a member, or a guest already, while the
/// workspace allows guests. (Someone new is invited by email, which they accept.) A guest who has
/// the page can be brought down to viewing it even once guests are off.
async fn may_have(
    state: &AppState,
    conn: &mut PgConnection,
    ws: Uuid,
    tree: Option<Uuid>,
    user: Uuid,
    role: &str,
) -> Result<(), AuthError> {
    let (member, guest, has): (bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM workspace_members WHERE workspace_id = $1 AND user_id = $2),
                EXISTS (SELECT 1 FROM workspace_guests WHERE workspace_id = $1 AND user_id = $2),
                EXISTS (SELECT 1 FROM page_access WHERE tree_id = $3 AND user_id = $2)",
    )
    .bind(ws)
    .bind(user)
    .bind(tree)
    .fetch_one(&mut *conn)
    .await
    .map_err(internal)?;
    if member || (has && role == "viewer") {
        return Ok(());
    }
    if !guests_allowed(state, conn, ws).await? {
        return Err(crate::members::guests_off());
    }
    if guest || has {
        return Ok(());
    }
    Err(AuthError::bad(
        "not_member",
        "they aren't in this workspace: invite them by email to share this page with them",
    ))
}

async fn set_person(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page, user)): Path<(Uuid, Uuid, Uuid)>,
    Json(change): Json<PersonChange>,
) -> Result<Json<PageAccess>, AuthError> {
    writable(&auth)?;
    let (role, _) = standing(&state, auth.user, ws).await?;
    role.ok_or(AuthError::Forbidden(
        "may_not_share",
        "guests can't share pages",
    ))?;
    check_may_share(&state, auth.user, ws, page).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    crate::share_groups::lock_members(&mut tx, Some(&[ws]), &[*auth.user.as_uuid(), user])
        .await
        .map_err(internal)?;
    let tree = lock_shared(&mut tx, auth.user, ws, page).await?;
    may_have(&state, &mut tx, ws, tree, user, &change.role).await?;
    grant(&mut tx, ws, page, user, &change.role).await?;
    tx.commit().await.map_err(internal)?;
    changed(&state, ws, page).await;
    crate::members::notify_member(&state, UserId::from_uuid(user)).await;
    page_access(State(state), auth, Path((ws, page))).await
}

/// Takes a page away from someone (or, for themselves, gives it up). Their devices drop it the
/// next time they connect.
async fn remove_person(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page, user)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AuthError> {
    writable(&auth)?;
    let (role, _) = standing(&state, auth.user, ws).await?;
    let leaving = user == *auth.user.as_uuid();
    if !leaving {
        role.ok_or(AuthError::Forbidden(
            "may_not_share",
            "guests can't share pages",
        ))?;
        check_may_share(&state, auth.user, ws, page).await?;
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let tree = if leaving {
        let tree = tree_in(&mut tx, ws, page).await?;
        if let Some(t) = tree {
            crate::share_groups::lock_trees(&mut tx, &[t])
                .await
                .map_err(internal)?;
        }
        tree
    } else {
        lock_shared(&mut tx, auth.user, ws, page).await?
    }
    .ok_or(AuthError::NotFound)?;
    let had: Option<bool> = sqlx::query_scalar(
        "SELECT direct_role IS NOT NULL FROM page_access WHERE tree_id = $1 AND user_id = $2",
    )
    .bind(tree)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let Some(had_direct) = had else {
        // Nothing to take away: no key to replace, and nobody to tell. Someone giving up a page
        // they don't have learns nothing about it.
        return if leaving {
            Err(AuthError::NotFound)
        } else {
            Ok(Json(serde_json::json!({})))
        };
    };
    sqlx::query("UPDATE page_access SET direct_role = NULL WHERE tree_id = $1 AND user_id = $2")
        .bind(tree)
        .bind(user)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    let still = crate::share_groups::settle(&mut tx, tree, user)
        .await
        .map_err(internal)?;
    if still.role.is_some() && !had_direct {
        // Only a group gives it them: the group decides. (Someone also shared with by name
        // loses that, and keeps what the group gives.)
        return Err(AuthError::bad(
            "shared_through_group",
            "this page is shared with a group they're in: take the group off the page, or them \
             out of the group",
        ));
    }
    // In an encrypted workspace, the tree's key is replaced so they can't read what's written
    // from now on (docs/phase11.md §5.5).
    crate::sync::keywork::tree_rotation_due(&mut tx, tree)
        .await
        .map_err(internal)?;
    // A guest with nothing left in the workspace isn't its guest any more.
    sqlx::query(
        "DELETE FROM workspace_guests g WHERE g.workspace_id = $1 AND g.user_id = $2
           AND NOT EXISTS (SELECT 1 FROM page_access a WHERE a.workspace_id = $1 AND a.user_id = $2)",
    )
    .bind(ws)
    .bind(user)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    changed(&state, ws, page).await;
    crate::members::notify_member(&state, UserId::from_uuid(user)).await;
    Ok(Json(serde_json::json!({})))
}

#[derive(Debug, Deserialize)]
struct MoveRequest {
    /// `private` (a tree of the asker's own) or `workspace` (every member's).
    to: String,
}

async fn move_page(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(req): Json<MoveRequest>,
) -> Result<Json<PageAccess>, AuthError> {
    writable(&auth)?;
    let target = match req.to.as_str() {
        "private" => Target::NewTree { everyone: None },
        "workspace" => Target::Workspace,
        _ => {
            return Err(AuthError::bad(
                "bad_target",
                "a page moves to private or workspace",
            ));
        }
    };
    move_to(&state, auth.user, ws, page, target).await?;
    page_access(State(state), auth, Path((ws, page))).await
}

fn writable(auth: &Authenticated) -> Result<(), AuthError> {
    if auth.can_write() {
        Ok(())
    } else {
        Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change notes",
        ))
    }
}

/// Where a page moves.
pub(crate) enum Target {
    /// Every member's: the workspace's own tree.
    Workspace,
    /// A new restricted tree, with the asker in it (and every member, as `everyone`, if set).
    NewTree { everyone: Option<&'static str> },
}

/// Takes back the unused invitations to pages that just became private: whoever moved them there
/// says again who may have them.
pub(crate) async fn revoke_page_invites(
    conn: &mut PgConnection,
    ws: Uuid,
    pages: &[Uuid],
) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE workspace_invites SET revoked_at = now()
         WHERE workspace_id = $1 AND page_id = ANY($2) AND used_at IS NULL AND revoked_at IS NULL",
    )
    .bind(ws)
    .bind(pages)
    .execute(&mut *conn)
    .await
    .map_err(internal)?;
    Ok(())
}

/// A move that lists a page from somewhere else.
fn not_with_the_page() -> AuthError {
    AuthError::bad("bad_move", "a page in the move isn't with the page")
}

/// Moves a page, with its subpages, between the workspace's own tree and a restricted tree, as
/// `user`, in one transaction: the entries move between the two documents (the server edits
/// them as it does for publishing), the page documents are listed under the new tree, and the
/// new tree is shared with `user`. Everyone who could reach either side hears of it. Returns
/// the tree the page is in now.
pub(crate) async fn move_to(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    page: Uuid,
    target: Target,
) -> Result<Option<Uuid>, AuthError> {
    let (role, _) = standing(state, user, ws).await?;
    if is_encrypted(state, ws).await? {
        // The server can't edit an encrypted workspace's documents: the device moves the page
        // itself (`move-sealed`).
        return Err(AuthError::bad(
            "encrypted_move",
            "this workspace is end-to-end encrypted: your device moves pages in it",
        ));
    }
    if !matches!(role, Some(Role::Owner | Role::Editor)) {
        return Err(AuthError::Forbidden(
            "may_not_move",
            "only members who can edit can move pages",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let from = tree_in(&mut tx, ws, page).await?;
    if let Some(t) = from {
        let mine = tree_role(&mut tx, t, user, true).await?;
        if mine.as_deref() != Some("editor") {
            return Err(AuthError::Forbidden(
                "may_not_move",
                "only people who can edit this page can move it",
            ));
        }
    }
    let main = store::load(state, &mut tx, ws)
        .await
        .map_err(internal)?
        .ok_or(AuthError::NotFound)?;
    let mut doc = Workspace::load_all(&main.parts()).map_err(internal)?;
    let main_before = doc.version();
    let mut from_before = None;
    if let Some(t) = from {
        let opened = store::load(state, &mut tx, t)
            .await
            .map_err(internal)?
            .ok_or(AuthError::NotFound)?;
        doc.attach_tree(WorkspaceId::from_uuid(t), &opened.parts())
            .map_err(internal)?;
        from_before = Some(
            doc.tree_version(WorkspaceId::from_uuid(t))
                .map_err(internal)?,
        );
    }
    let pid = PageId::from_uuid(page);
    let (to, made) = match &target {
        Target::Workspace => (None, None),
        Target::NewTree { .. } => {
            let t = doc.create_tree().map_err(internal)?;
            (Some(t), Some(t))
        }
    };
    let moved = doc
        .move_to_tree(pid, to)
        .map_err(|e| AuthError::bad("cannot_move", e.to_string()))?;
    if moved.is_empty() {
        tx.commit().await.map_err(internal)?;
        return Ok(from);
    }
    let pages: Vec<Uuid> = moved.iter().map(|p| *p.as_uuid()).collect();
    if matches!(target, Target::NewTree { everyone: None }) {
        // Before any document is locked: joining takes an invitation's row first too.
        revoke_page_invites(&mut tx, ws, &pages).await?;
    }
    // The workspace document, and the tree it came from, as updates.
    let main_update = doc.export_updates(&main_before).map_err(internal)?;
    store::append_in(state, &mut tx, user, ws, ws, &main_update, None)
        .await
        .map_err(internal)?;
    // The workspace document is locked from here on, so no other move comes between. Which pages
    // move is read from the tree, and editors write that: a page listed under this one that isn't
    // really with it (someone's private page, another workspace's) would change hands.
    let elsewhere: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM documents WHERE id = ANY($1)
             AND NOT (workspace_id = $2 AND kind = 'page' AND tree_id IS NOT DISTINCT FROM $3))",
    )
    .bind(&pages)
    .bind(ws)
    .bind(from)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if elsewhere {
        return Err(not_with_the_page());
    }
    if let (Some(t), Some(before)) = (from, from_before) {
        let tid = WorkspaceId::from_uuid(t);
        let update = doc.tree_export_updates(tid, &before).map_err(internal)?;
        store::append_in(state, &mut tx, user, t, ws, &update, None)
            .await
            .map_err(internal)?;
    }
    // A new tree: made, and shared with the person who made it.
    if let (Some(t), Target::NewTree { everyone }) = (made, &target) {
        let snapshot = doc.tree_export_snapshot(t).map_err(internal)?;
        sqlx::query(
            "INSERT INTO documents (id, workspace_id, kind, created_by) VALUES ($1, $2, 'tree', $3)",
        )
        .bind(t.as_uuid())
        .bind(ws)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        store::append_in(state, &mut tx, user, *t.as_uuid(), ws, &snapshot, None)
            .await
            .map_err(internal)?;
        sqlx::query(
            "INSERT INTO page_access (tree_id, workspace_id, user_id, role, direct_role, added_by)
             VALUES ($1, $2, $3, 'editor', 'editor', $3)",
        )
        .bind(t.as_uuid())
        .bind(ws)
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if let Some(r) = everyone {
            sqlx::query(
                "INSERT INTO page_access (tree_id, workspace_id, user_id, role, added_by) VALUES ($1, $2, NULL, $3, $4)",
            )
            .bind(t.as_uuid())
            .bind(ws)
            .bind(*r)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    // Where each page's document is listed now. (One the server doesn't have yet is listed when it
    // comes.)
    let now = to.map(|t| *t.as_uuid());
    sqlx::query(
        "UPDATE documents SET tree_id = $2
         WHERE id = ANY($1) AND workspace_id = $3 AND kind = 'page'
           AND tree_id IS NOT DISTINCT FROM $4",
    )
    .bind(&pages)
    .bind(now)
    .bind(ws)
    .bind(from)
    .execute(&mut *tx)
    .await
    .map_err(internal)?;
    // Who could reach it before or after hears of it.
    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_members WHERE workspace_id = $1
         UNION SELECT user_id FROM page_access WHERE workspace_id = $1 AND user_id IS NOT NULL",
    )
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    crate::members::notify_members(state, people).await;
    tracing::info!(%ws, %page, pages = moved.len(), "moved between trees");
    Ok(now)
}
