// SPDX-License-Identifier: AGPL-3.0-or-later

//! Updates & analytics: how often a page is viewed, who viewed it (only those who allow it),
//! who made and last edited it, and a feed of what changed across a workspace.
//!
//! What's kept, and nothing more: a count per page per day (members' views, and the public
//! link's), and for each person who allows it, their last view of each page and a count. No log
//! of views, no address, no device. A person's "Show your view history" is per workspace; off,
//! their rows go at once. `[analytics] enabled = false` records nothing and deletes what was.

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use drusite_model::UserId;
use serde::{Deserialize, Serialize};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::app::AppState;
use crate::auth::{AuthError, Authenticated};

/// Who made a page, and when.
type CreatedRow = (Option<Uuid>, Option<String>, Option<String>, OffsetDateTime);
/// Who edited a page: the person, the kind of writer, and when last.
type EditedRow = (
    Option<Uuid>,
    Option<String>,
    Option<String>,
    String,
    OffsetDateTime,
);
/// A line of the updates feed: the page, then as `EditedRow`.
type FeedRow = (
    Uuid,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    String,
    OffsetDateTime,
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/workspaces/{ws}/views", post(record_views))
        .route(
            "/api/v1/workspaces/{ws}/pages/{page}/analytics",
            get(page_analytics),
        )
        .route(
            "/api/v1/workspaces/{ws}/view-history",
            get(get_view_history).put(set_view_history),
        )
        .route("/api/v1/workspaces/{ws}/updates", get(updates))
        .route(
            "/api/v1/workspaces/{ws}/analytics",
            get(get_counting).put(set_counting),
        )
}

/// Whether views are counted in `ws`: on in the server's config, and in the workspace (by
/// default on for a standard workspace, off for an end-to-end encrypted one).
async fn counting(state: &AppState, ws: Uuid) -> bool {
    if !state.config().analytics.enabled {
        return false;
    }
    let Ok(mut tx) = state.db().as_system().await else {
        return false;
    };
    let on: Option<bool> = sqlx::query_scalar(
        "SELECT coalesce(analytics, encryption <> 'encrypted') FROM workspaces WHERE id = $1",
    )
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await
    .ok()
    .flatten();
    let _ = tx.commit().await;
    on.unwrap_or(false)
}

#[derive(Debug, Serialize, Deserialize)]
struct Counting {
    enabled: bool,
}

/// `GET …/analytics`: whether this workspace counts views.
async fn get_counting(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<Counting>, AuthError> {
    standing(&state, auth.user, ws).await?;
    Ok(Json(Counting {
        enabled: counting(&state, ws).await,
    }))
}

/// `PUT …/analytics`: an owner turns counting views on or off for the workspace.
async fn set_counting(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<Counting>,
) -> Result<Json<Counting>, AuthError> {
    if standing(&state, auth.user, ws).await? != "owner" || !auth.can_write() {
        return Err(AuthError::Forbidden(
            "forbidden",
            "only the workspace's owners can change this",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    sqlx::query("UPDATE workspaces SET analytics = $2 WHERE id = $1")
        .bind(ws)
        .bind(body.enabled)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
    // Off: what was counted goes, as when the server turns it off.
    if !body.enabled {
        for table in ["page_view_days", "page_viewers"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE workspace_id = $1"
            )))
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(Counting {
        enabled: counting(&state, ws).await,
    }))
}

fn internal(e: impl std::fmt::Display) -> AuthError {
    AuthError::internal(anyhow::anyhow!("{e}"))
}

/// How far back a view queued on an offline device is still counted.
const LATE_DAYS: i64 = 7;

/// Whether `user` can read page `page` of `ws` (row-level security decides).
async fn readable(state: &AppState, user: UserId, ws: Uuid, page: Uuid) -> Result<bool, AuthError> {
    let mut tx = state.db().as_user(user).await.map_err(internal)?;
    let ok: bool = sqlx::query_scalar("SELECT drusite_doc_readable($1, $2)")
        .bind(page)
        .bind(ws)
        .fetch_one(&mut *tx)
        .await
        .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(ok)
}

/// The asker's role in `ws`, `guest`, or not found.
async fn standing(state: &AppState, user: UserId, ws: Uuid) -> Result<String, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let row: Option<String> = sqlx::query_scalar(
        "SELECT role FROM workspace_members WHERE workspace_id = $1 AND user_id = $2
         UNION ALL SELECT 'guest' FROM workspace_guests WHERE workspace_id = $1 AND user_id = $2
         LIMIT 1",
    )
    .bind(ws)
    .bind(user.as_uuid())
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    row.ok_or(AuthError::NotFound)
}

#[derive(Debug, Deserialize)]
struct ViewIn {
    page: Uuid,
    /// When, in Unix milliseconds (a device offline at the time sends it later).
    at: i64,
}

#[derive(Debug, Deserialize)]
struct Views {
    views: Vec<ViewIn>,
}

/// Views the device saw: each counted on its day, and, for someone who allows it, as their
/// last view. The device sends one per page per 30 minutes at most.
async fn record_views(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<Views>,
) -> Result<Json<serde_json::Value>, AuthError> {
    standing(&state, auth.user, ws).await?;
    if !counting(&state, ws).await {
        return Ok(Json(serde_json::json!({ "counted": 0 })));
    }
    let now = OffsetDateTime::now_utc();
    let oldest = now - time::Duration::days(LATE_DAYS);
    let shows = shows_views(&state, auth.user, ws).await?;
    let mut counted = 0;
    for v in body.views.iter().take(500) {
        let Ok(at) = OffsetDateTime::from_unix_timestamp_nanos(i128::from(v.at) * 1_000_000) else {
            continue;
        };
        if at < oldest || at > now + time::Duration::minutes(5) {
            continue;
        }
        if !readable(&state, auth.user, ws, v.page).await? {
            continue;
        }
        let mut tx = state.db().as_system().await.map_err(internal)?;
        sqlx::query(
            "INSERT INTO page_view_days (page_id, workspace_id, day, members) VALUES ($1, $2, $3, 1)
             ON CONFLICT (page_id, day) DO UPDATE SET members = page_view_days.members + 1
                 WHERE page_view_days.workspace_id = excluded.workspace_id",
        )
        .bind(v.page)
        .bind(ws)
        .bind(at.date())
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        if shows {
            sqlx::query(
                "INSERT INTO page_viewers (page_id, workspace_id, user_id, last_viewed) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (page_id, user_id) DO UPDATE
                     SET last_viewed = greatest(page_viewers.last_viewed, excluded.last_viewed),
                         views = page_viewers.views + 1",
            )
            .bind(v.page)
            .bind(ws)
            .bind(auth.user.as_uuid())
            .bind(at)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
        }
        tx.commit().await.map_err(internal)?;
        counted += 1;
    }
    Ok(Json(serde_json::json!({ "counted": counted })))
}

/// Counts a view of a published page through its public link: a number for the day, nothing
/// about the reader.
pub async fn public_view(state: &AppState, ws: Uuid, page: Uuid) {
    if !state.config().analytics.count_public_views || !counting(state, ws).await {
        return;
    }
    let counted = async {
        let mut tx = state.db().as_system().await?;
        // A copy a device sent names its own pages: only one of this workspace's is counted.
        sqlx::query(
            "INSERT INTO page_view_days (page_id, workspace_id, day, public)
             SELECT id, workspace_id, $3, 1 FROM documents WHERE id = $1 AND workspace_id = $2
             ON CONFLICT (page_id, day) DO UPDATE SET public = page_view_days.public + 1
                 WHERE page_view_days.workspace_id = excluded.workspace_id",
        )
        .bind(page)
        .bind(ws)
        .bind(OffsetDateTime::now_utc().date())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(())
    };
    if let Err(error) = counted.await {
        tracing::debug!(%error, "counting a public view");
    }
}

async fn shows_views(state: &AppState, user: UserId, ws: Uuid) -> Result<bool, AuthError> {
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let out: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM view_history_optout WHERE user_id = $1 AND workspace_id = $2)",
    )
    .bind(user.as_uuid())
    .bind(ws)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(out)
}

#[derive(Debug, Serialize, Deserialize)]
struct ViewHistory {
    show: bool,
}

async fn get_view_history(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<ViewHistory>, AuthError> {
    standing(&state, auth.user, ws).await?;
    Ok(Json(ViewHistory {
        show: shows_views(&state, auth.user, ws).await?,
    }))
}

/// "Show your view history": off, this person's view records in the workspace go at once.
async fn set_view_history(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Json(body): Json<ViewHistory>,
) -> Result<Json<ViewHistory>, AuthError> {
    standing(&state, auth.user, ws).await?;
    if !auth.can_write() {
        return Err(AuthError::Forbidden(
            "read_only",
            "this sign-in can't change your settings",
        ));
    }
    let mut tx = state.db().as_system().await.map_err(internal)?;
    if body.show {
        sqlx::query("DELETE FROM view_history_optout WHERE user_id = $1 AND workspace_id = $2")
            .bind(auth.user.as_uuid())
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    } else {
        sqlx::query(
            "INSERT INTO view_history_optout (user_id, workspace_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(auth.user.as_uuid())
        .bind(ws)
        .execute(&mut *tx)
        .await
        .map_err(internal)?;
        sqlx::query("DELETE FROM page_viewers WHERE user_id = $1 AND workspace_id = $2")
            .bind(auth.user.as_uuid())
            .bind(ws)
            .execute(&mut *tx)
            .await
            .map_err(internal)?;
    }
    tx.commit().await.map_err(internal)?;
    Ok(Json(ViewHistory { show: body.show }))
}

#[derive(Debug, Deserialize)]
struct Range {
    #[serde(default = "default_days")]
    days: i64,
}

const fn default_days() -> i64 {
    28
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    /// `yyyy-mm-dd`.
    day: String,
    members: i64,
    public: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Who {
    name: String,
    email: Option<String>,
    /// Unix milliseconds.
    at: i64,
    you: bool,
    /// An agent acting for them: its name.
    agent: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Analytics {
    enabled: bool,
    days: Vec<Day>,
    total: i64,
    public_total: i64,
    /// `null` for someone who may not see viewers (a viewer or a guest).
    viewers: Option<Vec<Who>>,
    created_by: Option<Who>,
    edited_by: Vec<Who>,
    show_views: bool,
    /// Nobody else can reach the page: the numbers are this person's own.
    only_you: bool,
}

fn ms(t: OffsetDateTime) -> i64 {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000).unwrap_or_default()
}

async fn page_analytics(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Query(range): Query<Range>,
) -> Result<Json<Analytics>, AuthError> {
    let role = standing(&state, auth.user, ws).await?;
    if !readable(&state, auth.user, ws, page).await? {
        return Err(AuthError::NotFound);
    }
    let days = range.days.clamp(1, 366);
    let show_views = shows_views(&state, auth.user, ws).await?;
    let mut tx = state.db().as_system().await.map_err(internal)?;
    let since: Date = (OffsetDateTime::now_utc() - time::Duration::days(days - 1)).date();
    let rows: Vec<(Date, i32, i32)> = sqlx::query_as(
        "SELECT day, members, public FROM page_view_days
         WHERE page_id = $1 AND day >= $2 AND workspace_id = $3 ORDER BY day",
    )
    .bind(page)
    .bind(since)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    let total = rows.iter().map(|r| i64::from(r.1)).sum();
    let public_total = rows.iter().map(|r| i64::from(r.2)).sum();
    let may_see_viewers = role == "owner" || role == "editor";
    let viewers = if may_see_viewers {
        let v: Vec<(Uuid, String, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT u.id, u.display_name, u.email, v.last_viewed FROM page_viewers v
             JOIN users u ON u.id = v.user_id
             WHERE v.page_id = $1 AND v.workspace_id = $2
               AND NOT EXISTS (SELECT 1 FROM view_history_optout o
                               WHERE o.user_id = v.user_id AND o.workspace_id = v.workspace_id)
             ORDER BY v.last_viewed DESC LIMIT 50",
        )
        .bind(page)
        .bind(ws)
        .fetch_all(&mut *tx)
        .await
        .map_err(internal)?;
        Some(
            v.into_iter()
                .map(|(id, name, email, at)| Who {
                    you: id == *auth.user.as_uuid(),
                    name: if name.is_empty() {
                        email.split('@').next().unwrap_or(&email).to_owned()
                    } else {
                        name
                    },
                    email: Some(email),
                    at: ms(at),
                    agent: None,
                })
                .collect(),
        )
    } else {
        None
    };
    let created: Option<CreatedRow> = sqlx::query_as(
        "SELECT d.created_by, u.display_name, u.email, d.created_at FROM documents d
         LEFT JOIN users u ON u.id = d.created_by WHERE d.id = $1",
    )
    .bind(page)
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?;
    let edited: Vec<EditedRow> = sqlx::query_as(
        "SELECT p.user_id, u.display_name, u.email, max(p.kind), max(p.last_seen) AS at
         FROM document_peers p LEFT JOIN users u ON u.id = p.user_id
         WHERE p.doc_id = $1
         GROUP BY p.user_id, u.display_name, u.email, (p.kind = 'agent')
         ORDER BY at DESC LIMIT 5",
    )
    .bind(page)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    // Whether anyone but this person can reach the page.
    let others: bool = sqlx::query_scalar(
        "SELECT CASE
             WHEN d.tree_id IS NULL AND d.kind <> 'tree' THEN
                 (SELECT count(*) FROM workspace_members m WHERE m.workspace_id = d.workspace_id) > 1
             ELSE
                 EXISTS (SELECT 1 FROM page_access a WHERE a.tree_id = coalesce(d.tree_id, d.id)
                         AND (a.user_id IS NULL OR a.user_id <> $2))
         END
         FROM documents d WHERE d.id = $1",
    )
    .bind(page)
    .bind(auth.user.as_uuid())
    .fetch_optional(&mut *tx)
    .await
    .map_err(internal)?
    .unwrap_or(false);
    tx.commit().await.map_err(internal)?;
    let name_of = |name: Option<String>, email: &Option<String>| -> String {
        name.filter(|n| !n.is_empty())
            .or_else(|| {
                email
                    .as_ref()
                    .map(|e| e.split('@').next().unwrap_or(e).to_owned())
            })
            .unwrap_or_else(|| "Deleted user".to_owned())
    };
    Ok(Json(Analytics {
        enabled: counting(&state, ws).await,
        days: rows
            .into_iter()
            .map(|(d, m, p)| Day {
                day: d.to_string(),
                members: i64::from(m),
                public: i64::from(p),
            })
            .collect(),
        total,
        public_total,
        viewers,
        created_by: created.map(|(id, name, email, at)| Who {
            you: id == Some(*auth.user.as_uuid()),
            name: name_of(name, &email),
            email,
            at: ms(at),
            agent: None,
        }),
        edited_by: edited
            .into_iter()
            .map(|(id, name, email, kind, at)| Who {
                you: id == Some(*auth.user.as_uuid()) && kind != "agent",
                name: name_of(name, &email),
                email,
                at: ms(at),
                agent: (kind == "agent").then(|| "An agent".to_owned()),
            })
            .collect(),
        show_views,
        only_you: !others,
    }))
}

#[derive(Debug, Deserialize)]
struct UpdatesQuery {
    /// Before this time (Unix milliseconds), for the next page of the feed.
    #[serde(default)]
    before: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    page: Uuid,
    who: Who,
    /// `edited` (by a person), `agent`, or `server` (a meeting job, publishing).
    kind: String,
}

/// What changed across the workspace, newest first: who last edited which page, among the
/// pages the asker can reach (titles come from the asker's own copy).
async fn updates(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
    Query(q): Query<UpdatesQuery>,
) -> Result<Json<Vec<Update>>, AuthError> {
    standing(&state, auth.user, ws).await?;
    let before = q
        .before
        .and_then(|b| OffsetDateTime::from_unix_timestamp_nanos(i128::from(b) * 1_000_000).ok())
        .unwrap_or_else(|| OffsetDateTime::now_utc() + time::Duration::minutes(1));
    // As the asker, so only pages they can reach are listed.
    let mut tx = state.db().as_user(auth.user).await.map_err(internal)?;
    let rows: Vec<FeedRow> = sqlx::query_as(
        "SELECT p.doc_id, p.user_id, u.display_name, u.email, p.kind, max(p.last_seen) AS at
         FROM document_peers p
         JOIN documents d ON d.id = p.doc_id AND d.kind = 'page'
         LEFT JOIN users u ON u.id = p.user_id
         WHERE p.workspace_id = $1 AND p.last_seen < $2
         GROUP BY p.doc_id, p.user_id, u.display_name, u.email, p.kind
         ORDER BY at DESC LIMIT 50",
    )
    .bind(ws)
    .bind(before)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|(page, id, name, email, kind, at)| Update {
                page,
                who: Who {
                    you: id == Some(*auth.user.as_uuid()) && kind == "app",
                    name: name
                        .filter(|n| !n.is_empty())
                        .or_else(|| {
                            email
                                .as_ref()
                                .map(|e| e.split('@').next().unwrap_or(e).to_owned())
                        })
                        .unwrap_or_else(|| "Deleted user".to_owned()),
                    email,
                    at: ms(at),
                    agent: (kind == "agent").then(|| "An agent".to_owned()),
                },
                kind: match kind.as_str() {
                    "app" => "edited".to_owned(),
                    other => other.to_owned(),
                },
            })
            .collect(),
    ))
}

/// Daily counts older than `[analytics] keep_days` go; everything goes when analytics is off.
pub async fn prune(state: &AppState) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    if state.config().analytics.enabled {
        sqlx::query(
            "DELETE FROM page_view_days WHERE day < (now() - make_interval(days => $1))::date",
        )
        .bind(i32::try_from(state.config().analytics.keep_days).unwrap_or(365))
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM page_view_days")
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM page_viewers")
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}
