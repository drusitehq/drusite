// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meeting notes, made on the server: a recording (an attachment of the workspace) becomes a
//! transcript and a summary in the meeting's page, with the models the person chose from the
//! server's or their account's. It runs as a job, so the app can close and the phone can lock;
//! every node runs a worker, `SKIP LOCKED` shares the jobs, and a job a node dropped (a restart)
//! is taken up again once its lock runs out. Each part's words are kept as they come, so it
//! picks up where it stopped.
//!
//! - `POST /api/v1/workspaces/{ws}/meetings/{page}/transcribe`
//!   `{blob, name, mime, transcription, summaries, language}`: starts (or restarts) it.
//! - `DELETE` the same: stops it.
//! - `GET /api/v1/workspaces/{ws}/meetings/{page}`: where the newest job is.
//!
//! Progress is written into the meeting's row (its Status column), so every device sees it as
//! it syncs. What was sent to which provider is recorded in the audit log, without the text.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use drusite_ai::meeting::{self, Line, MeetingError, Recording, Summary};
use drusite_crdt::meeting as layout;
use drusite_crdt::{Page, SettingValue, Workspace};
use drusite_model::database::Value;
use drusite_model::meeting::{
    ATTENDEES_COLUMN, DURATION_COLUMN, STATUS_COLUMN, SealedLine, SealedNotes, TITLE_PREFIX,
    duration_words,
};
use drusite_model::{BlockKind, PageId, UserId, WorkspaceId};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::ai::refs::{ModelRef, Place};
use crate::ai::{self, Feature, Resolved, Unusable};
use crate::app::AppState;
use crate::ask::AskError;
use crate::ask::audit::{self, Call};
use crate::auth::Authenticated;
use crate::policy::Role;
use crate::sync::store;

/// The setting holding extra instructions for summaries, synced with the workspace.
pub const SUMMARY_INSTRUCTIONS_SETTING: &str = "meetings.instructions";
/// How long a running job is held before another node may take it up.
const LOCK_MINUTES: i32 = 15;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    blob: String,
    name: String,
    mime: String,
    transcription: String,
    summaries: String,
    #[serde(default)]
    language: Option<String>,
    /// In an end-to-end encrypted workspace, with the opt-in (docs/phase11.md §6): the readable
    /// recording the device sent (`PUT …/recording`), the meeting's own notes and the summary
    /// instructions, which the server can't read from the workspace.
    #[serde(default)]
    recording: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

fn model(s: &str, what: &str) -> Result<ModelRef, AskError> {
    let r = ModelRef::parse(s)
        .ok_or_else(|| AskError::Invalid(format!("That isn't a {what} model.")))?;
    if r.place == Place::Device {
        return Err(AskError::Invalid(
            "A model on a device transcribes on that device, not on the server.".into(),
        ));
    }
    Ok(r)
}

fn unusable(r: &ModelRef, e: &Unusable, feature: Feature) -> AskError {
    AskError::Invalid(match (e, feature) {
        (Unusable::Wrong, Feature::Transcription) => format!(
            "{} doesn't take audio. Choose a transcription model.",
            r.model
        ),
        (Unusable::Wrong, _) => format!("{} isn't a chat model.", r.model),
        (Unusable::Broken(why), _) => format!("{} can't be used: {why}", r.model),
        _ => format!("{} isn't available any more.", r.model),
    })
}

async fn writer(state: &AppState, auth: &Authenticated, ws: Uuid) -> Result<(), AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let mut tx = state.db().as_user(auth.user).await?;
    let role = store::role(&mut tx, ws).await?;
    tx.commit().await?;
    match role {
        Some(Role::Owner | Role::Editor) => Ok(()),
        Some(_) => Err(AskError::Forbidden),
        None => Err(AskError::NotFound),
    }
}

async fn start(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(body): Json<Start>,
) -> Result<(StatusCode, Json<serde_json::Value>), AskError> {
    writer(&state, &auth, ws).await?;
    let encrypted = crate::access::is_encrypted(&state, ws)
        .await
        .map_err(|_| AskError::NotFound)?;
    if encrypted {
        crate::ask::opted::opted_in(&state, ws).await?;
    }
    let transcription = model(&body.transcription, "transcription")?;
    let summaries = model(&body.summaries, "summary")?;
    let language = body
        .language
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
        .filter(|l| l.len() <= 8 && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-'));
    let mut tx = state.db().as_user(auth.user).await?;
    for (r, feature) in [
        (&transcription, Feature::Transcription),
        (&summaries, Feature::Summaries),
    ] {
        if let Err(e) = ai::resolve(&state, &mut tx, auth.user, r, feature).await? {
            return Err(unusable(r, &e, feature));
        }
    }
    let readable = match &body.recording {
        Some(r) if encrypted => Some(
            crate::storage::BlobId::parse(r)
                .ok_or_else(|| AskError::Invalid("That isn't a recording.".into()))?,
        ),
        _ if encrypted => {
            return Err(AskError::Invalid(
                "In an end-to-end encrypted workspace the device sends the recording.".into(),
            ));
        }
        _ => None,
    };
    let opened = if encrypted {
        None
    } else {
        store::load(&state, &mut tx, page).await?
    };
    if !encrypted && !opened.is_some_and(|d| d.workspace == ws && d.kind == "page") {
        return Err(AskError::Unavailable(
            "not_synced",
            "The meeting's page hasn't reached the server yet. Try again in a moment.".into(),
        ));
    }
    let Some(blob) = crate::storage::BlobId::parse(&body.blob) else {
        return Err(AskError::Invalid("That isn't a recording.".into()));
    };
    if !encrypted
        && crate::attachments::find_blob(&state, &mut tx, ws, &blob)
            .await?
            .is_none()
    {
        return Err(AskError::Unavailable(
            "not_synced",
            "The recording hasn't reached the server yet. Try again once it's uploaded.".into(),
        ));
    }
    // A newer request replaces what was running for this page.
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'cancelled', updated_at = now()
         WHERE page_id = $1 AND state IN ('queued', 'running')",
    )
    .bind(page)
    .execute(&mut *tx)
    .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO meeting_jobs (id, workspace_id, user_id, page_id, blob, name, mime,
             transcription, summaries, language, sealed, readable, notes, instructions)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(page)
    .bind(blob.as_str())
    .bind(body.name.chars().take(200).collect::<String>())
    .bind(body.mime.chars().take(100).collect::<String>())
    .bind(transcription.to_string())
    .bind(summaries.to_string())
    .bind(language)
    .bind(encrypted)
    .bind(readable.as_ref().map(|r| r.as_str().to_owned()))
    .bind(body.notes.filter(|_| encrypted))
    .bind(body.instructions.filter(|_| encrypted))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if encrypted {
        let _ = set_progress(&state, id, "Waiting to transcribe").await;
    } else {
        let _ = set_status(&state, auth.user, ws, page, "Waiting to transcribe").await;
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": id }))))
}

async fn cancel(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AskError> {
    writer(&state, &auth, ws).await?;
    let mut tx = state.db().as_user(auth.user).await?;
    let stopped = sqlx::query(
        "UPDATE meeting_jobs SET state = 'cancelled', updated_at = now()
         WHERE page_id = $1 AND workspace_id = $2 AND state IN ('queued', 'running')",
    )
    .bind(page)
    .bind(ws)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    let encrypted = crate::access::is_encrypted(&state, ws)
        .await
        .unwrap_or(false);
    if stopped > 0 && !encrypted {
        let _ = set_status(&state, auth.user, ws, page, "Stopped").await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn status(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AskError> {
    let mut tx = state.db().as_user(auth.user).await?;
    crate::ask::require_reader(&state, &mut tx, auth.user, ws).await?;
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT state, error FROM meeting_jobs WHERE page_id = $1 AND workspace_id = $2
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(page)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(match row {
        Some((s, error)) => json!({ "state": s, "error": error }),
        None => json!({ "state": null, "error": null }),
    }))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/meetings/{page}/transcribe",
            post(start).delete(cancel),
        )
        .route("/api/v1/workspaces/{ws}/meetings/{page}", get(status))
        .route("/api/v1/workspaces/{ws}/meetings", get(sealed_jobs))
        .route(
            "/api/v1/workspaces/{ws}/meetings/{page}/result",
            axum::routing::delete(take_result),
        )
}

/// The readable recording's upload, which takes as long as its size needs (beside attachments,
/// outside the request timeout).
pub fn upload_routes(state: &AppState) -> Router<AppState> {
    let limit = usize::try_from(state.config().attachments.max_bytes).unwrap_or(usize::MAX);
    Router::new()
        .route(
            "/api/v1/workspaces/{ws}/meetings/{page}/recording",
            axum::routing::put(put_recording),
        )
        .layer(axum::extract::DefaultBodyLimit::max(limit))
}

// ---- In an end-to-end encrypted workspace, with the opt-in (docs/phase11.md §6) ----

/// `PUT …/meetings/{page}/recording`: the readable recording, for one job. Deleted when the job
/// ends.
async fn put_recording(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, _page)): Path<(Uuid, Uuid)>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, AskError> {
    writer(&state, &auth, ws).await?;
    crate::ask::opted::opted_in(&state, ws).await?;
    let address = state
        .blobs()
        .put_sealed(WorkspaceId::from_uuid(ws), &body)
        .await
        .map_err(|e| AskError::Internal(anyhow::anyhow!("{e}")))?;
    Ok(Json(json!({ "recording": address.as_str() })))
}

/// `GET …/meetings`: the asker's meeting jobs in an encrypted workspace that their device hasn't
/// taken yet: where each is up to, and what it made, sealed to their account key.
async fn sealed_jobs(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(ws): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AskError> {
    use base64::Engine as _;
    let b64 = |b: &Option<Vec<u8>>| {
        b.as_ref()
            .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
    };
    let mut tx = state.db().as_user(auth.user).await?;
    crate::ask::require_reader(&state, &mut tx, auth.user, ws).await?;
    type Row = (
        Uuid,
        Uuid,
        String,
        Option<String>,
        Option<String>,
        Option<i32>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, page_id, state, error, progress, result_version, result_key, result
         FROM meeting_jobs
         WHERE workspace_id = $1 AND user_id = $2 AND sealed AND NOT taken
         ORDER BY created_at",
    )
    .bind(ws)
    .bind(auth.user.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!(
        rows.into_iter()
            .map(
                |(id, page, st, error, progress, version, key, result)| json!({
                    "job": id,
                    "page": page,
                    "state": st,
                    "error": error,
                    "progress": progress,
                    "resultVersion": version,
                    "resultKey": b64(&key),
                    "result": b64(&result),
                })
            )
            .collect::<Vec<_>>()
    )))
}

/// `DELETE …/meetings/{page}/result`: the device wrote it into the page (or showed why it
/// failed); the server forgets it.
async fn take_result(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
) -> Result<Json<serde_json::Value>, AskError> {
    writer(&state, &auth, ws).await?;
    let mut tx = state.db().as_user(auth.user).await?;
    sqlx::query(
        "UPDATE meeting_jobs SET taken = true, result = NULL, result_key = NULL, updated_at = now()
         WHERE workspace_id = $1 AND page_id = $2 AND user_id = $3 AND sealed
           AND state IN ('done', 'failed', 'cancelled')",
    )
    .bind(ws)
    .bind(page)
    .bind(auth.user.as_uuid())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ "status": "ok" })))
}

/// Where a sealed job is up to, for the device to show.
async fn set_progress(state: &AppState, job: Uuid, text: &str) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    sqlx::query("UPDATE meeting_jobs SET progress = $2, updated_at = now() WHERE id = $1")
        .bind(job)
        .bind(text)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Where a job is up to: in the meeting's Status column, or for a sealed job, in its row.
async fn progress(state: &AppState, job: &Job, text: &str) {
    if job.sealed.is_some() {
        let _ = set_progress(state, job.id, text).await;
    } else {
        let _ = set_status(state, job.user, job.ws, job.page, text).await;
    }
}

/// What a sealed job made, sealed to the person's newest account key; the recording and the
/// notes it was sent are deleted.
async fn seal_result(state: &AppState, job: &Job, notes: &SealedNotes) -> anyhow::Result<()> {
    use drusite_e2ee::identity::EncryptionPublic;
    use drusite_e2ee::key::SymKey;
    use drusite_e2ee::rng::OsRandom;
    use drusite_e2ee::wrap::{WrapPurpose, result_context, wrap_key};
    let mut tx = state.db().as_system().await?;
    let (version, public): (i32, Vec<u8>) = sqlx::query_as(
        "SELECT version, encryption_public FROM e2ee_account_keys WHERE user_id = $1
         ORDER BY version DESC LIMIT 1",
    )
    .bind(job.user.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let v = u32::try_from(version)?;
    let to = EncryptionPublic::from_bytes(&public).map_err(|e| anyhow::anyhow!("{e}"))?;
    let key = SymKey::generate(&mut OsRandom).map_err(|e| anyhow::anyhow!("{e}"))?;
    let wrapped = wrap_key(
        &to,
        WrapPurpose::ResultToAccount,
        &result_context(job.id.as_bytes(), job.user.as_uuid().as_bytes(), v),
        &key,
        &mut OsRandom,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    let sealed = drusite_e2ee::file::seal_file(
        &key,
        job.ws.as_bytes(),
        &serde_json::to_vec(notes)?,
        &mut OsRandom,
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    sqlx::query(
        "UPDATE meeting_jobs SET result_version = $2, result_key = $3, result = $4,
             notes = NULL, instructions = NULL, updated_at = now()
         WHERE id = $1",
    )
    .bind(job.id)
    .bind(version)
    .bind(wrapped)
    .bind(sealed)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// A sealed job is over: its readable recording and notes go.
async fn forget_readable(state: &AppState, job: &Job) {
    let Some(sealed) = &job.sealed else { return };
    if let Some(address) = crate::storage::BlobId::parse(&sealed.readable)
        && let Err(e) = state
            .blobs()
            .delete(WorkspaceId::from_uuid(job.ws), &address)
            .await
    {
        tracing::warn!(error = %e, "a meeting's readable recording wasn't deleted");
    }
    if let Ok(mut tx) = state.db().as_system().await {
        let _ = sqlx::query(
            "UPDATE meeting_jobs SET readable = NULL, notes = NULL, instructions = NULL
             WHERE id = $1",
        )
        .bind(job.id)
        .execute(&mut *tx)
        .await;
        let _ = tx.commit().await;
    }
}

// ---- Writing into the workspace and the page, as the person ----

/// Changes the workspace document as `user`, through the same store as the devices' edits.
async fn edit_workspace(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    change: impl FnOnce(&mut Workspace) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut tx = state.db().as_user(user).await?;
    let doc = store::load(state, &mut tx, ws)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no workspace"))?;
    let mut w = Workspace::load_all(&doc.parts())?;
    let before = w.version();
    change(&mut w)?;
    let update = w.export_updates(&before)?;
    if w.version() != before {
        let (_, due) =
            store::append_in(state, &mut tx, user, ws, ws, &update, Some(Uuid::now_v7())).await?;
        tx.commit().await?;
        if due {
            state.hub().request_compaction(ws);
        }
    }
    Ok(())
}

/// Changes a page document as `user`.
async fn edit_page(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    page: Uuid,
    change: impl FnOnce(&mut Page) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut tx = state.db().as_user(user).await?;
    let doc = store::load(state, &mut tx, page)
        .await?
        .filter(|d| d.workspace == ws)
        .ok_or_else(|| anyhow::anyhow!("no page"))?;
    let mut p = Page::load_all(&doc.parts())?;
    let before = p.version();
    change(&mut p)?;
    if p.version() != before {
        let update = p.export_updates(&before)?;
        let (_, due) = store::append_in(
            state,
            &mut tx,
            user,
            page,
            ws,
            &update,
            Some(Uuid::now_v7()),
        )
        .await?;
        tx.commit().await?;
        if due {
            state.hub().request_compaction(page);
        }
    }
    Ok(())
}

/// Writes where the meeting is up to into its row's Status. A page that isn't a row of the
/// meetings database has no Status, and that's fine.
async fn set_status(
    state: &AppState,
    user: UserId,
    ws: Uuid,
    page: Uuid,
    text: &str,
) -> anyhow::Result<()> {
    let id = PageId::from_uuid(page);
    let text = text.to_owned();
    let result = edit_workspace(state, user, ws, move |w| {
        if w.database_of(id).is_some() {
            w.set_value(id, STATUS_COLUMN, Some(&Value::Text(text)))?;
        }
        Ok(())
    })
    .await;
    if let Err(error) = &result {
        tracing::warn!(error = format!("{error:#}"), "writing a meeting's status");
    }
    result
}

// ---- The worker ----

#[derive(Debug, Clone)]
struct Job {
    id: Uuid,
    ws: Uuid,
    user: UserId,
    page: Uuid,
    blob: String,
    name: String,
    mime: String,
    transcription: String,
    summaries: String,
    language: Option<String>,
    /// In an end-to-end encrypted workspace: what the device sent for it.
    sealed: Option<SealedJob>,
}

#[derive(Debug, Clone)]
struct SealedJob {
    readable: String,
    notes: String,
    instructions: Option<String>,
}

type JobRow = (
    Uuid,
    Uuid,
    Uuid,
    Uuid,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Takes the oldest waiting job, or one a node dropped.
async fn claim(state: &AppState) -> anyhow::Result<Option<Job>> {
    let mut tx = state.db().as_system().await?;
    let row: Option<JobRow> = sqlx::query_as(
        "SELECT id, workspace_id, user_id, page_id, blob, name, mime, transcription, summaries,
             language, sealed, readable, notes, instructions
         FROM meeting_jobs
         WHERE state = 'queued' OR (state = 'running' AND locked_until < now())
         ORDER BY created_at LIMIT 1 FOR UPDATE SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some((
        id,
        ws,
        user,
        page,
        blob,
        name,
        mime,
        transcription,
        summaries,
        language,
        sealed,
        readable,
        notes,
        instructions,
    )) = row
    else {
        return Ok(None);
    };
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'running', updated_at = now(),
             locked_until = now() + make_interval(mins => $2)
         WHERE id = $1",
    )
    .bind(id)
    .bind(LOCK_MINUTES)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(Job {
        id,
        ws,
        user: UserId::from_uuid(user),
        page,
        blob,
        name,
        mime,
        transcription,
        summaries,
        language,
        sealed: sealed.then(|| SealedJob {
            readable: readable.unwrap_or_default(),
            notes: notes.unwrap_or_default(),
            instructions,
        }),
    }))
}

async fn job_state(state: &AppState, id: Uuid) -> anyhow::Result<String> {
    let mut tx = state.db().as_system().await?;
    let s: String = sqlx::query_scalar("SELECT state FROM meeting_jobs WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(s)
}

async fn finish_job(state: &AppState, id: Uuid, outcome: &str, error: Option<&str>) {
    let result = async {
        let mut tx = state.db().as_system().await?;
        sqlx::query(
            "UPDATE meeting_jobs SET state = $2, error = $3, updated_at = now(), locked_until = NULL
             WHERE id = $1 AND state = 'running'",
        )
        .bind(id)
        .bind(outcome)
        .bind(error)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        anyhow::Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(error = format!("{error:#}"), "finishing a meeting job");
    }
}

/// Waits until the job is stopped (or taken by another node).
async fn stopped(state: &AppState, id: Uuid) {
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        match job_state(state, id).await {
            Ok(s) if s == "running" => {}
            Ok(_) => return,
            Err(_) => {}
        }
    }
}

fn part_context(page: Uuid, blob: &str, model: &str, part: usize) -> Vec<u8> {
    let mut c = b"drusite meeting part\0".to_vec();
    c.extend(page.as_bytes());
    c.extend(blob.as_bytes());
    c.push(0);
    c.extend(model.as_bytes());
    c.extend(&u32::try_from(part).unwrap_or(u32::MAX).to_be_bytes());
    c
}

/// The parts transcribed before, with this model, for this recording.
async fn parts_done(state: &AppState, job: &Job) -> anyhow::Result<BTreeMap<usize, Vec<Line>>> {
    let mut tx = state.db().as_user(job.user).await?;
    let rows: Vec<(i32, i32, Vec<u8>)> = sqlx::query_as(
        "SELECT part, key_version, lines FROM meeting_parts
         WHERE page_id = $1 AND blob = $2 AND model = $3",
    )
    .bind(job.page)
    .bind(&job.blob)
    .bind(&job.transcription)
    .fetch_all(&mut *tx)
    .await?;
    let mut out = BTreeMap::new();
    for (part, version, sealed) in rows {
        let key = state
            .keys()
            .version(
                &mut tx,
                WorkspaceId::from_uuid(job.ws),
                u32::try_from(version).unwrap_or(0),
            )
            .await?;
        let index = usize::try_from(part).unwrap_or(0);
        let plain = key.decrypt(
            &part_context(job.page, &job.blob, &job.transcription, index),
            &sealed,
        )?;
        out.insert(index, serde_json::from_slice(&plain)?);
    }
    tx.commit().await?;
    Ok(out)
}

async fn keep_part(
    state: &AppState,
    job: &Job,
    index: usize,
    lines: &[Line],
) -> anyhow::Result<()> {
    let mut tx = state.db().as_user(job.user).await?;
    let key = state
        .keys()
        .current(&mut tx, WorkspaceId::from_uuid(job.ws))
        .await?;
    let sealed = key.encrypt(
        &part_context(job.page, &job.blob, &job.transcription, index),
        &serde_json::to_vec(lines)?,
    )?;
    sqlx::query(
        "INSERT INTO meeting_parts (page_id, workspace_id, user_id, blob, model, part,
             key_version, lines)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (page_id, blob, model, part) DO UPDATE SET key_version = $7, lines = $8",
    )
    .bind(job.page)
    .bind(job.ws)
    .bind(job.user.as_uuid())
    .bind(&job.blob)
    .bind(&job.transcription)
    .bind(i32::try_from(index).unwrap_or(i32::MAX))
    .bind(i32::try_from(key.version()).unwrap_or(0))
    .bind(sealed)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE meeting_jobs SET updated_at = now(),
             locked_until = now() + make_interval(mins => $2)
         WHERE id = $1",
    )
    .bind(job.id)
    .bind(LOCK_MINUTES)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// A failure in words for the Status column.
fn failure(e: &MeetingError) -> String {
    let text = e.to_string();
    let text: String = text.chars().take(300).collect();
    format!("Failed: {text}")
}

/// What the meeting's page gets, from the transcript and summary.
fn content(
    lines: &[Line],
    summary: Option<&Summary>,
    message: Option<String>,
    footer: String,
) -> layout::Content {
    layout::Content {
        summary: summary
            .map(|s| layout::Summary {
                paragraphs: s.paragraphs.clone(),
                decisions: s.decisions.clone(),
                actions: s.actions.clone(),
            })
            .unwrap_or_default(),
        transcript: lines
            .iter()
            .map(|l| layout::Line {
                at: l.at,
                speaker: l.speaker.clone(),
                text: l.text.clone(),
            })
            .collect(),
        footer: Some(footer),
        message,
    }
}

/// The words said when nothing was heard.
pub const NOTHING_HEARD: &str = "No speech was heard in the recording. Check that the right \
     microphone is chosen and not muted, then record again. The recording is kept in the \
     Transcript tab.";

async fn resolved(
    state: &AppState,
    job: &Job,
    r: &str,
    feature: Feature,
) -> Result<Resolved, String> {
    let Some(r) = ModelRef::parse(r) else {
        return Err("the model isn't one any more".to_owned());
    };
    let mut tx = state
        .db()
        .as_user(job.user)
        .await
        .map_err(|e| e.to_string())?;
    let found = ai::resolve(state, &mut tx, job.user, &r, feature)
        .await
        .map_err(|e| e.to_string())?;
    let _ = tx.commit().await;
    found.map_err(|e| match unusable(&r, &e, feature) {
        AskError::Invalid(m) => m,
        other => other.to_string(),
    })
}

/// Runs one job to the end: transcribed, summarised and written into the page.
async fn run(state: &AppState, job: &Job) -> Result<(), String> {
    let transcriber = resolved(state, job, &job.transcription, Feature::Transcription).await?;
    let summariser = resolved(state, job, &job.summaries, Feature::Summaries).await?;
    let audio = match &job.sealed {
        Some(sealed) => {
            let address = crate::storage::BlobId::parse(&sealed.readable)
                .ok_or_else(|| "The recording didn't arrive.".to_owned())?;
            state
                .blobs()
                .get_sealed(WorkspaceId::from_uuid(job.ws), &address)
                .await
                .map(|b| b.to_vec())
                .map_err(|e| format!("The recording couldn't be read: {e}"))?
        }
        None => crate::attachments::read(state, job.user, job.ws, &job.blob)
            .await
            .map_err(|e| format!("The recording couldn't be read: {e}"))?
            .ok_or_else(|| "The recording isn't on the server any more.".to_owned())?,
    };
    let size = audio.len();
    // A sealed job keeps no parts: what it heard is kept nowhere but in its sealed result.
    let done = if job.sealed.is_some() {
        BTreeMap::new()
    } else {
        parts_done(state, job).await.map_err(|e| e.to_string())?
    };
    let extension = job
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| e.len() <= 5);

    // Each part as it's done: kept, and counted in the Status.
    let (send, mut receive) =
        tokio::sync::mpsc::unbounded_channel::<(usize, Option<usize>, Vec<Line>)>();
    let saver = {
        let state = state.clone();
        let job = job.clone();
        tokio::spawn(async move {
            while let Some((index, total, lines)) = receive.recv().await {
                if job.sealed.is_none()
                    && let Err(error) = keep_part(&state, &job, index, &lines).await
                {
                    tracing::warn!(error = format!("{error:#}"), "keeping a meeting part");
                }
                let next = index + 2;
                let text = match total {
                    Some(t) if next <= t => format!("Transcribing: part {next} of {t}"),
                    _ => "Transcribing…".to_owned(),
                };
                progress(&state, &job, &text).await;
            }
        })
    };
    progress(state, job, "Transcribing…").await;
    let call = audit_begin(state, job, "transcription", &transcriber, 1, size).await;
    let recording = Recording {
        audio,
        extension,
        mime: job.mime.clone(),
        language: job.language.clone(),
    };
    let mut on_part = move |index: usize, total: Option<usize>, lines: &[Line]| {
        let _ = send.send((index, total, lines.to_vec()));
    };
    let transcribed = tokio::select! {
        r = meeting::transcribe(&transcriber.provider, &transcriber.model, recording, &done, &mut on_part) => r,
        () = stopped(state, job.id) => return Err("stopped".to_owned()),
    };
    drop(on_part);
    let _ = saver.await;
    let transcribed = match transcribed {
        Ok(t) => {
            audit_finish(state, call, "ok").await;
            t
        }
        Err(e) => {
            if let MeetingError::Part { error, .. } = &e {
                audit_finish(state, call, audit::outcome_of(error)).await;
            } else {
                audit_finish(state, call, "audio").await;
            }
            return Err(failure(&e));
        }
    };

    let footer = format!(
        "Transcribed by {} · Summarised by {}",
        transcriber.name, summariser.name
    );
    let (summary, message) = if transcribed.silent || transcribed.lines.is_empty() {
        (None, Some(NOTHING_HEARD.to_owned()))
    } else {
        progress(state, job, "Summarising…").await;
        let (notes, extra) = match &job.sealed {
            Some(sealed) => (sealed.notes.clone(), sealed.instructions.clone()),
            None => (
                page_notes(state, job).await.unwrap_or_default(),
                instructions(state, job).await,
            ),
        };
        let text = meeting::as_text(&transcribed.lines);
        let call = audit_begin(state, job, "summary", &summariser, 1, text.len()).await;
        let summary = tokio::select! {
            r = meeting::summarise(&summariser.provider, &summariser.model, summariser.max_tokens, &text, &notes, extra.as_deref()) => r,
            () = stopped(state, job.id) => return Err("stopped".to_owned()),
        };
        match summary {
            Ok(s) => {
                audit_finish(state, call, "ok").await;
                (Some(s), None)
            }
            Err(e) => {
                audit_finish(state, call, audit::outcome_of(&e)).await;
                // The transcript is still worth having: it goes in, and the status says why
                // there's no summary.
                let filled = content(&transcribed.lines, None, None, footer.clone());
                let why = format!("Failed: the summary model failed: {e}");
                let _ = deliver(state, job, &filled, None, transcribed.seconds, Some(&why)).await;
                return Err(why);
            }
        }
    };
    let filled = content(&transcribed.lines, summary.as_ref(), message, footer);
    deliver(
        state,
        job,
        &filled,
        summary.as_ref(),
        transcribed.seconds,
        None,
    )
    .await
    .map_err(|e| format!("Failed: the notes couldn't be saved: {e}"))?;
    Ok(())
}

/// What the job made: into the page, or for a sealed job, sealed for the person's device.
async fn deliver(
    state: &AppState,
    job: &Job,
    filled: &layout::Content,
    summary: Option<&Summary>,
    seconds: f64,
    failed: Option<&str>,
) -> anyhow::Result<()> {
    if job.sealed.is_none() {
        return write_page(state, job, filled, summary, seconds).await;
    }
    let notes = SealedNotes {
        transcript: filled
            .transcript
            .iter()
            .map(|l| SealedLine {
                at: l.at,
                speaker: l.speaker.clone(),
                text: l.text.clone(),
            })
            .collect(),
        paragraphs: filled.summary.paragraphs.clone(),
        decisions: filled.summary.decisions.clone(),
        actions: filled.summary.actions.clone(),
        footer: filled.footer.clone(),
        message: filled.message.clone(),
        title: summary.and_then(|s| s.title.clone()),
        attendees: summary.map(|s| s.attendees.clone()).unwrap_or_default(),
        seconds,
        failed: failed.map(str::to_owned),
    };
    seal_result(state, job, &notes).await
}

async fn page_notes(state: &AppState, job: &Job) -> anyhow::Result<String> {
    let mut tx = state.db().as_user(job.user).await?;
    let doc = store::load(state, &mut tx, job.page)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no page"))?;
    tx.commit().await?;
    Ok(layout::notes(&Page::load_all(&doc.parts())?)?)
}

async fn instructions(state: &AppState, job: &Job) -> Option<String> {
    let mut tx = state.db().as_user(job.user).await.ok()?;
    let doc = store::load(state, &mut tx, job.ws).await.ok()??;
    let _ = tx.commit().await;
    Workspace::load_all(&doc.parts())
        .ok()?
        .settings()
        .ok()?
        .into_iter()
        .find_map(|(k, v)| match v {
            SettingValue::Text(t) if k == SUMMARY_INSTRUCTIONS_SETTING => Some(t),
            _ => None,
        })
}

/// Fills the page's tabs, and the row's title (unless renamed), attendees, duration and status.
async fn write_page(
    state: &AppState,
    job: &Job,
    filled: &layout::Content,
    summary: Option<&Summary>,
    seconds: f64,
) -> anyhow::Result<()> {
    let filled = filled.clone();
    edit_page(state, job.user, job.ws, job.page, move |p| {
        layout::fill(p, &filled)?;
        Ok(())
    })
    .await?;
    let id = PageId::from_uuid(job.page);
    let title = summary.and_then(|s| s.title.clone());
    let attendees = summary.map(|s| s.attendees.join(", ")).unwrap_or_default();
    edit_workspace(state, job.user, job.ws, move |w| {
        if let Some(t) = title
            && w.title(id)?.starts_with(TITLE_PREFIX)
        {
            w.set_title(id, &t)?;
        }
        if w.database_of(id).is_some() {
            if !attendees.is_empty() {
                w.set_value(id, ATTENDEES_COLUMN, Some(&Value::Text(attendees)))?;
            }
            if seconds > 0.0 {
                w.set_value(
                    id,
                    DURATION_COLUMN,
                    Some(&Value::Text(duration_words(seconds))),
                )?;
            }
            w.set_value(id, STATUS_COLUMN, Some(&Value::Text("Done".to_owned())))?;
        }
        Ok(())
    })
    .await
}

async fn audit_begin(
    state: &AppState,
    job: &Job,
    feature: &'static str,
    model: &Resolved,
    items: usize,
    chars: usize,
) -> Option<Uuid> {
    let mut tx = state.db().as_user(job.user).await.ok()?;
    let id = audit::begin(
        &mut tx,
        &Call {
            workspace: Some(job.ws),
            user: Some(*job.user.as_uuid()),
            feature,
            provider: &model.provider,
            model: &model.model,
            blocks: json!([[job.page, null]]),
            items,
            chars,
        },
    )
    .await
    .ok()?;
    tx.commit().await.ok()?;
    Some(id)
}

async fn audit_finish(state: &AppState, id: Option<Uuid>, outcome: &str) {
    if let Some(id) = id {
        audit::finish(state, id, outcome, None, None).await;
    }
}

/// Runs meeting jobs until the server stops. Every node runs one.
pub fn spawn_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match claim(&state).await {
                Ok(Some(job)) => {
                    let outcome = run(&state, &job).await;
                    // The readable copy goes before the job says it's over, so nobody sees a
                    // finished job whose readable recording or notes are still kept.
                    forget_readable(&state, &job).await;
                    match outcome {
                        Ok(()) => finish_job(&state, job.id, "done", None).await,
                        Err(e) if e == "stopped" => {}
                        Err(e) => {
                            progress(&state, &job, &e).await;
                            finish_job(&state, job.id, "failed", Some(&e)).await;
                        }
                    }
                }
                Ok(None) => tokio::time::sleep(Duration::from_secs(2)).await,
                Err(error) => {
                    tracing::warn!(error = format!("{error:#}"), "taking a meeting job");
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
    })
}

/// An audio attachment block for a recording.
pub fn audio_block(blob: &str, name: &str, mime: &str, size: u32) -> BlockKind {
    BlockKind::Attachment {
        blob: blob.to_owned(),
        name: name.to_owned(),
        mime: mime.to_owned(),
        size,
        sealed: None,
    }
}
