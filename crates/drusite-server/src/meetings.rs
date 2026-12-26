// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meeting notes, made on the server: a recording (an attachment of the workspace) becomes a
//! transcript and a summary in the meeting's page, with the models the person chose from the
//! server's or their account's. It runs as a job, so the app can close and the phone can lock;
//! every node runs a few at once ([`Lane`]), one for each person, and a job a node dropped (a crash)
//! is taken up again once its lock runs out. Each part's words are kept as they come, so it
//! picks up where it stopped.
//!
//! - `POST /api/v1/workspaces/{ws}/meetings/{page}/transcribe`
//!   `{blob, name, mime, transcription, summaries?, language}`: transcribes a recording (again),
//!   its transcript going under it in the Transcript tab. With `summaries` (apps before 0.7.4),
//!   it's summarised after.
//! - `POST /api/v1/workspaces/{ws}/meetings/{page}/summarize` `{summaries}`: writes the Summary
//!   tab from the meeting's transcript and notes, when the person asks.
//! - `DELETE …/transcribe`: stops what runs for the meeting.
//! - `GET /api/v1/workspaces/{ws}/meetings/{page}`: where the newest job is.
//!
//! Progress is written into the meeting's row (its Status column), so every device sees it as
//! it syncs. What was sent to which provider is recorded in the audit log, without the text.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use drusite_ai::AiError;
use drusite_ai::meeting::{self, Line, MeetingError, Recording, Summary};
use drusite_crdt::meeting as layout;
use drusite_crdt::{Page, SettingValue, Workspace};
use drusite_model::database::Value;
use drusite_model::meeting::{DURATION_COLUMN, SealedLine, SealedNotes, TITLE_PREFIX};
use drusite_model::{BlockKind, PageId, UserId, WorkspaceId};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Notify;
use uuid::Uuid;

use crate::ai::refs::{ModelRef, Place};
use crate::ai::{self, Feature, Resolved, Unusable};
use crate::app::AppState;
use crate::ask::AskError;
use crate::ask::audit::{self, Call};
use crate::attachments::{NOT_READY, Read};
use crate::auth::Authenticated;
use crate::files::{For, Found};
use crate::policy::Role;
use crate::storage::Apart;
use crate::sync::store;

/// The setting holding extra instructions for summaries, synced with the workspace.
pub const SUMMARY_INSTRUCTIONS_SETTING: &str = "meetings.instructions";
/// How long a running job is held before another node may take it up. It's held again well before.
const LOCK: Duration = Duration::from_secs(15 * 60);
/// How often a running job is looked at, for whether it was stopped.
const CHECK: Duration = Duration::from_secs(3);
/// How often recordings nothing needs any more are looked for, and how long one may wait for the
/// request that uses it.
const SWEEP: Duration = Duration::from_secs(5 * 60);
const UNUSED_MINUTES: i32 = 60;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Start {
    blob: String,
    name: String,
    mime: String,
    transcription: String,
    /// Apps before 0.7.4: summarise after transcribing.
    #[serde(default)]
    summaries: Option<String>,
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
    let summaries = body
        .summaries
        .as_deref()
        .map(|s| model(s, "summary"))
        .transpose()?;
    let language = body
        .language
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
        .filter(|l| l.len() <= 8 && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-'));
    let Some(blob) = crate::storage::BlobId::parse(&body.blob) else {
        return Err(AskError::Invalid("That isn't a recording.".into()));
    };
    if !encrypted {
        // One they may have, as if they downloaded it: naming it isn't enough.
        match crate::files::find(&state, ws, &blob, For::Person(auth.user)).await? {
            Found::File(..) => {}
            Found::Missing => {
                return Err(AskError::Unavailable(
                    "not_synced",
                    "The recording hasn't reached the server yet. Try again once it's uploaded."
                        .into(),
                ));
            }
            Found::Later => {
                return Err(AskError::Unavailable("not_ready", NOT_READY.into()));
            }
        }
    }
    let mut tx = state.db().as_user(auth.user).await?;
    for (r, feature) in [
        (Some(&transcription), Feature::Transcription),
        (summaries.as_ref(), Feature::Summaries),
    ] {
        let Some(r) = r else { continue };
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
    // A newer request for the same recording replaces the one running for it.
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'cancelled', updated_at = now()
         WHERE page_id = $1 AND kind = 'transcribe' AND blob = $2
           AND state IN ('queued', 'running')",
    )
    .bind(page)
    .bind(blob.as_str())
    .execute(&mut *tx)
    .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO meeting_jobs (id, workspace_id, user_id, page_id, blob, name, mime,
             transcription, summaries, language, sealed, readable, notes, instructions,
             kind, then_summarize)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 'transcribe', $15)",
    )
    .bind(id)
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(page)
    .bind(blob.as_str())
    .bind(body.name.chars().take(200).collect::<String>())
    .bind(body.mime.chars().take(100).collect::<String>())
    .bind(transcription.to_string())
    .bind(
        summaries
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
    )
    .bind(language)
    .bind(encrypted)
    .bind(readable.as_ref().map(|r| r.as_str().to_owned()))
    .bind(body.notes.filter(|_| encrypted))
    .bind(body.instructions.filter(|_| encrypted))
    .bind(summaries.is_some())
    .execute(&mut *tx)
    .await?;
    // Only a recording this person sent, for this job alone.
    if let Some(r) = &readable {
        let theirs = sqlx::query(
            "UPDATE meeting_recordings SET job_id = $1
             WHERE address = $2 AND workspace_id = $3 AND user_id = $4 AND job_id IS NULL
               AND NOT among_files",
        )
        .bind(id)
        .bind(r.as_str())
        .bind(ws)
        .bind(auth.user.as_uuid())
        .execute(&mut *tx)
        .await?;
        if theirs.rows_affected() == 0 {
            return Err(AskError::Invalid(
                "The recording isn't on the server any more. Transcribe it again.".into(),
            ));
        }
    }
    tx.commit().await?;
    sweep_soon(&state);
    if encrypted {
        let _ = set_progress(&state, id, "Waiting to transcribe").await;
    } else {
        let _ = set_status(&state, auth.user, ws, page, "Waiting to transcribe").await;
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": id }))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summarize {
    summaries: String,
    /// In an end-to-end encrypted workspace, with the opt-in: what the device read from the
    /// page, which the server can't.
    #[serde(default)]
    transcript: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    instructions: Option<String>,
}

/// `POST …/meetings/{page}/summarize`: a summary from the meeting's transcript and notes.
async fn summarize(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, page)): Path<(Uuid, Uuid)>,
    Json(body): Json<Summarize>,
) -> Result<(StatusCode, Json<serde_json::Value>), AskError> {
    writer(&state, &auth, ws).await?;
    let encrypted = crate::access::is_encrypted(&state, ws)
        .await
        .map_err(|_| AskError::NotFound)?;
    if encrypted {
        crate::ask::opted::opted_in(&state, ws).await?;
    }
    let summaries = model(&body.summaries, "summary")?;
    let mut tx = state.db().as_user(auth.user).await?;
    if let Err(e) = ai::resolve(&state, &mut tx, auth.user, &summaries, Feature::Summaries).await? {
        return Err(unusable(&summaries, &e, Feature::Summaries));
    }
    if encrypted {
        let empty = |s: &Option<String>| s.as_deref().is_none_or(|t| t.trim().is_empty());
        if empty(&body.transcript) && empty(&body.notes) {
            return Err(AskError::Invalid(NOTHING_TO_SUMMARIZE.into()));
        }
    } else {
        let doc = store::load(&state, &mut tx, page).await?;
        let Some(doc) = doc.filter(|d| d.workspace == ws && d.kind == "page") else {
            return Err(AskError::Unavailable(
                "not_synced",
                "The meeting's page hasn't reached the server yet. Try again in a moment.".into(),
            ));
        };
        let p = Page::load_all(&doc.parts()).map_err(|e| AskError::Internal(e.into()))?;
        let words =
            layout::transcript(&p).unwrap_or_default() + &layout::notes(&p).unwrap_or_default();
        if words.trim().is_empty() {
            return Err(AskError::Invalid(NOTHING_TO_SUMMARIZE.into()));
        }
    }
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'cancelled', updated_at = now()
         WHERE page_id = $1 AND kind = 'summarize' AND state IN ('queued', 'running')",
    )
    .bind(page)
    .execute(&mut *tx)
    .await?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO meeting_jobs (id, workspace_id, user_id, page_id, blob, name, mime,
             transcription, summaries, sealed, notes, instructions, transcript, kind,
             then_summarize)
         VALUES ($1, $2, $3, $4, '', '', '', '', $5, $6, $7, $8, $9, 'summarize', false)",
    )
    .bind(id)
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(page)
    .bind(summaries.to_string())
    .bind(encrypted)
    .bind(body.notes.filter(|_| encrypted))
    .bind(body.instructions.filter(|_| encrypted))
    .bind(body.transcript.filter(|_| encrypted))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    sweep_soon(&state);
    if encrypted {
        let _ = set_progress(&state, id, "Summarizing…").await;
    } else {
        let _ = set_status(&state, auth.user, ws, page, "Summarizing…").await;
    }
    Ok((StatusCode::ACCEPTED, Json(json!({ "job": id }))))
}

/// Said when a meeting has neither a transcript nor notes.
pub const NOTHING_TO_SUMMARIZE: &str =
    "There's nothing to summarize yet: transcribe a recording or write some notes first.";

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
    sweep_soon(&state);
    let encrypted = crate::access::is_encrypted(&state, ws)
        .await
        .unwrap_or(false);
    if stopped > 0 && !encrypted {
        settle(&state, auth.user, ws, page).await;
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
        .route(
            "/api/v1/workspaces/{ws}/meetings/{page}/summarize",
            post(summarize),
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
/// ends, or when none asks for it. Kept apart from the workspace's files, under a name of its own.
async fn put_recording(
    State(state): State<AppState>,
    auth: Authenticated,
    Path((ws, _page)): Path<(Uuid, Uuid)>,
    body: axum::body::Bytes,
) -> Result<Json<serde_json::Value>, AskError> {
    writer(&state, &auth, ws).await?;
    crate::ask::opted::opted_in(&state, ws).await?;
    let address =
        crate::storage::BlobId::random().map_err(|e| AskError::Internal(anyhow::anyhow!("{e}")))?;
    // Known before it's stored, so it's found and deleted whatever happens next.
    let mut tx = state.db().as_user(auth.user).await?;
    sqlx::query(
        "INSERT INTO meeting_recordings (id, workspace_id, user_id, address)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(Uuid::now_v7())
    .bind(ws)
    .bind(auth.user.as_uuid())
    .bind(address.as_str())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    state
        .blobs()
        .put_apart(
            WorkspaceId::from_uuid(ws),
            Apart::Recording,
            &address,
            &body,
        )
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
             notes = NULL, instructions = NULL, transcript = NULL, updated_at = now()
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
    let cleared = async {
        let mut tx = state.db().as_system().await?;
        sqlx::query(
            "UPDATE meeting_jobs SET readable = NULL, notes = NULL, instructions = NULL, transcript = NULL
             WHERE id = $1",
        )
        .bind(job.id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        delete_recordings(state, Some(job.id)).await?;
        // One an older server took, while servers are upgraded one at a time, has no row.
        if sealed.among_files
            && let Some(address) = crate::storage::BlobId::parse(&sealed.readable)
        {
            crate::attachments::delete_unused(state, WorkspaceId::from_uuid(job.ws), &address)
                .await?;
        }
        anyhow::Ok(())
    }
    .await;
    if let Err(error) = cleared {
        // The sweep tries again.
        tracing::warn!(
            error = format!("{error:#}"),
            "a meeting's readable recording wasn't deleted"
        );
    }
}

/// Deletes the readable recordings nothing needs any more: their job ended, was stopped or is
/// gone, or none ever asked for them. Returns how many. Run now and then by any node.
pub async fn sweep_recordings(state: &AppState) -> anyhow::Result<usize> {
    let mut all = 0;
    loop {
        let n = delete_recordings(state, None).await?;
        all += n;
        if n == 0 {
            return Ok(all);
        }
    }
}

/// One batch of [`sweep_recordings`], or the recordings of `job`, which is over.
async fn delete_recordings(state: &AppState, job: Option<Uuid>) -> anyhow::Result<usize> {
    let mut tx = state.db().as_system().await?;
    let over: Vec<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT r.id, r.workspace_id, r.address, r.among_files FROM meeting_recordings r
         WHERE CASE WHEN $1::uuid IS NOT NULL THEN r.job_id = $1
                    WHEN r.job_id IS NULL THEN r.created_at < now() - make_interval(mins => $2)
                    ELSE NOT EXISTS (SELECT 1 FROM meeting_jobs j
                                     WHERE j.id = r.job_id AND j.state IN ('queued', 'running'))
               END
         ORDER BY r.created_at LIMIT 100 FOR UPDATE SKIP LOCKED",
    )
    .bind(job)
    .bind(UNUSED_MINUTES)
    .fetch_all(&mut *tx)
    .await?;
    let mut deleted = 0;
    for (id, ws, address, among_files) in &over {
        let ws = WorkspaceId::from_uuid(*ws);
        let gone = match crate::storage::BlobId::parse(address) {
            Some(a) if *among_files => crate::attachments::delete_unused(state, ws, &a).await,
            Some(a) => state
                .blobs()
                .delete_apart(ws, Apart::Recording, &a)
                .await
                .map_err(Into::into),
            None => Ok(()),
        };
        // The row stays until the recording is gone, so it's tried again.
        if let Err(error) = gone {
            tracing::warn!(
                error = format!("{error:#}"),
                "a meeting's recording wasn't deleted"
            );
            continue;
        }
        sqlx::query("DELETE FROM meeting_recordings WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        deleted += 1;
    }
    tx.commit().await?;
    Ok(deleted)
}

/// Sweeps now, beside the request: a job was stopped or replaced.
fn sweep_soon(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = sweep_recordings(&state).await {
            tracing::warn!(
                error = format!("{error:#}"),
                "deleting meetings' recordings"
            );
        }
    });
}

/// Whether the server may still read what a sealed job was sent: an owner may have turned that
/// off since, or this server's own setting may have changed. Why not, in words, if it may not.
async fn refused(state: &AppState, job: &Job) -> anyhow::Result<Option<String>> {
    if job.sealed.is_none() {
        return Ok(None);
    }
    match crate::ask::opted::opted_in(state, job.ws).await {
        Ok(()) => Ok(None),
        Err(AskError::Unavailable(_, why) | AskError::Invalid(why)) => Ok(Some(why)),
        Err(e) => Err(e.into()),
    }
}

/// [`refused`], before what the job was sent goes to a provider.
async fn may_read(state: &AppState, job: &Job) -> Result<(), String> {
    match refused(state, job).await {
        Ok(None) => Ok(()),
        Ok(Some(why)) => Err(why),
        Err(e) => Err(e.to_string()),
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

/// Writes where the meeting is up to into its row's Status and its page's progress. A page
/// that isn't a row of the meetings database has no Status, and that's fine.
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
        layout::set_progress(w, id, Some(&text))?;
        Ok(())
    })
    .await;
    if let Err(error) = &result {
        tracing::warn!(error = format!("{error:#}"), "writing a meeting's status");
    }
    result
}

/// After a stop: the status the page's contents say (Done with a summary, Transcribed with a
/// transcript, else Not started).
async fn settle(state: &AppState, user: UserId, ws: Uuid, page: Uuid) {
    let found = async {
        let mut tx = state.db().as_user(user).await?;
        let doc = store::load(state, &mut tx, page).await?;
        tx.commit().await?;
        let Some(doc) = doc else {
            return anyhow::Ok(None);
        };
        let p = Page::load_all(&doc.parts())?;
        Ok(Some(if layout::has_summary(&p)? {
            "Done"
        } else if !layout::transcript(&p)?.is_empty() {
            "Transcribed"
        } else {
            "Stopped"
        }))
    }
    .await;
    if let Ok(Some(words)) = found {
        let _ = set_status(state, user, ws, page, words).await;
    }
}

// ---- The worker ----

/// Jobs don't all wait in one line: one on someone's own provider takes as long as that provider
/// likes, so it only ever holds up others like it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    /// On this server's providers alone.
    Server,
    /// A recording transcribed with someone's own provider: it's in memory all the while.
    OwnRecording,
    /// A summary by someone's own provider: little more than a connection that waits.
    OwnSummary,
}

impl Lane {
    const ALL: [Self; 3] = [Self::Server, Self::OwnRecording, Self::OwnSummary];

    /// The jobs `j` of this lane, in SQL.
    const fn jobs(self) -> &'static str {
        match self {
            Self::Server => {
                "NOT (j.transcription LIKE 'account:%' OR j.summaries LIKE 'account:%')"
            }
            Self::OwnRecording => {
                "(j.transcription LIKE 'account:%' OR j.summaries LIKE 'account:%')
                 AND j.kind = 'transcribe'"
            }
            Self::OwnSummary => "j.summaries LIKE 'account:%' AND j.kind = 'summarize'",
        }
    }
}

/// How many jobs one server runs at once. Up to four recordings are in memory at a time, each up to
/// `[attachments] max_bytes`.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub server: usize,
    pub own_recordings: usize,
    pub own_summaries: usize,
    /// How long someone's own provider may take over a recording while others wait for the place:
    /// then it's put back, to go on from the part it was at. Twice as long each time, since what a
    /// sealed job had done is lost.
    pub turn: Duration,
    /// How long a job is held at a time: when a node drops it, another waits that long.
    pub lock: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            server: 2,
            own_recordings: 2,
            own_summaries: 16,
            turn: Duration::from_secs(10 * 60),
            lock: LOCK,
        }
    }
}

impl Limits {
    const fn of(&self, lane: Lane) -> usize {
        match lane {
            Lane::Server => self.server,
            Lane::OwnRecording => self.own_recordings,
            Lane::OwnSummary => self.own_summaries,
        }
    }
}

#[derive(Debug, Clone)]
struct Job {
    id: Uuid,
    /// This server, as `runner` names it.
    runner: Uuid,
    /// How long it's held at a time.
    lock: Duration,
    /// Told when its turn is over.
    over: Arc<Notify>,
    /// The turns it has had before.
    turns: i32,
    ws: Uuid,
    user: UserId,
    page: Uuid,
    blob: String,
    name: String,
    mime: String,
    transcription: String,
    summaries: String,
    language: Option<String>,
    /// `transcribe` or `summarize`.
    kind: String,
    /// A transcribe job that summarises after (apps before 0.7.4).
    then_summarize: bool,
    /// In an end-to-end encrypted workspace: what the device sent for it.
    sealed: Option<SealedJob>,
}

#[derive(Debug, Clone)]
struct SealedJob {
    readable: String,
    /// The recording is among the workspace's files, where older servers put it.
    among_files: bool,
    notes: String,
    instructions: Option<String>,
    /// A summarize job's transcript.
    transcript: String,
}

#[derive(sqlx::FromRow)]
struct JobRow {
    id: Uuid,
    workspace_id: Uuid,
    user_id: Uuid,
    page_id: Uuid,
    blob: String,
    name: String,
    mime: String,
    transcription: String,
    summaries: String,
    language: Option<String>,
    sealed: bool,
    readable: Option<String>,
    among_files: bool,
    notes: Option<String>,
    instructions: Option<String>,
    kind: String,
    then_summarize: bool,
    transcript: Option<String>,
    turns: i32,
}

/// The jobs `j` that could run now: waiting, or dropped by a node, and of nobody who has one
/// running.
const READY: &str = "(j.state = 'queued' OR (j.state = 'running' AND j.locked_until < now()))
     AND NOT EXISTS (SELECT 1 FROM meeting_jobs r
                     WHERE r.user_id = j.user_id AND r.state = 'running' AND r.id <> j.id
                       AND r.locked_until >= now())";

/// Takes the oldest job of a lane that's ready; first those that had fewer turns, and those of
/// whoever had the fewest done lately, so one account's many meetings don't hold up everyone else's.
async fn claim(
    state: &AppState,
    lane: Lane,
    runner: Uuid,
    lock: Duration,
) -> anyhow::Result<Option<Job>> {
    let mut tx = state.db().as_system().await?;
    // One node at a time, so that two can't each take one of the same person's.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('drusite meeting jobs', 0))")
        .execute(&mut *tx)
        .await?;
    let row: Option<JobRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, workspace_id, user_id, page_id, blob, name, mime, transcription, summaries,
             language, sealed, readable, notes, instructions, kind, then_summarize, transcript,
             turns, NOT EXISTS (SELECT 1 FROM meeting_recordings r
                         WHERE r.job_id = j.id AND NOT r.among_files) AS among_files
         FROM meeting_jobs j
         WHERE {READY} AND {}
         ORDER BY turns,
             (SELECT count(*) FROM meeting_jobs d
              WHERE d.user_id = j.user_id AND d.state NOT IN ('queued', 'running')
                AND d.updated_at > now() - interval '1 hour'),
             created_at
         LIMIT 1 FOR UPDATE SKIP LOCKED",
        lane.jobs()
    )))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let id = row.id;
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'running', runner = $3, updated_at = now(),
             locked_until = now() + make_interval(secs => $2)
         WHERE id = $1",
    )
    .bind(id)
    .bind(lock.as_secs_f64())
    .bind(runner)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(Job {
        id,
        runner,
        lock,
        over: Arc::default(),
        turns: row.turns,
        ws: row.workspace_id,
        user: UserId::from_uuid(row.user_id),
        page: row.page_id,
        blob: row.blob,
        name: row.name,
        mime: row.mime,
        transcription: row.transcription,
        summaries: row.summaries,
        language: row.language,
        kind: row.kind,
        then_summarize: row.then_summarize,
        sealed: row.sealed.then(|| SealedJob {
            readable: row.readable.unwrap_or_default(),
            among_files: row.among_files,
            notes: row.notes.unwrap_or_default(),
            instructions: row.instructions,
            transcript: row.transcript.unwrap_or_default(),
        }),
    }))
}

/// Whether the job is still this node's to run: not stopped, and not taken up by another node, which
/// happens when this one was cut off for longer than the lock.
async fn still_ours(state: &AppState, job: &Job) -> anyhow::Result<bool> {
    let mut tx = state.db().as_system().await?;
    let ours = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM meeting_jobs
                        WHERE id = $1 AND state = 'running' AND runner = $2)",
    )
    .bind(job.id)
    .bind(job.runner)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ours)
}

async fn finish_job(state: &AppState, job: &Job, outcome: &str, error: Option<&str>) {
    let result = async {
        let mut tx = state.db().as_system().await?;
        sqlx::query(
            "UPDATE meeting_jobs SET state = $2, error = $3, updated_at = now(), locked_until = NULL
             WHERE id = $1 AND state = 'running' AND runner = $4",
        )
        .bind(job.id)
        .bind(outcome)
        .bind(error)
        .bind(job.runner)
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

/// Puts jobs `runner` is running back to wait: `job`, whose turn is over, or all, when the server
/// stops, so that another needn't wait for their locks to run out.
async fn put_back(state: &AppState, runner: Uuid, job: Option<Uuid>) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    sqlx::query(
        "UPDATE meeting_jobs SET state = 'queued', runner = NULL, locked_until = NULL,
             turns = turns + CASE WHEN $2::uuid IS NULL THEN 0 ELSE 1 END, updated_at = now()
         WHERE runner = $1 AND state = 'running' AND ($2 IS NULL OR id = $2)",
    )
    .bind(runner)
    .bind(job)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Keeps a running job this node's, so that no other takes it up as dropped.
async fn hold(state: &AppState, job: &Job) -> anyhow::Result<()> {
    let mut tx = state.db().as_system().await?;
    sqlx::query(
        "UPDATE meeting_jobs SET locked_until = now() + make_interval(secs => $2)
         WHERE id = $1 AND state = 'running' AND runner = $3",
    )
    .bind(job.id)
    .bind(job.lock.as_secs_f64())
    .bind(job.runner)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// What [`run`] says of a job that was stopped, or taken up by another node; and of one whose turn
/// is over.
const STOPPED: &str = "stopped";
const TURN_OVER: &str = "turn over";

/// Waits until the job is stopped, its turn is over, or the server may no longer read what it was
/// sent, holding it meanwhile: a summary can take longer than its lock. Says which, as [`run`] does.
async fn stopped(state: &AppState, job: &Job) -> String {
    let renew = job.lock / 5;
    let mut held = tokio::time::Instant::now();
    loop {
        tokio::select! {
            () = tokio::time::sleep(CHECK.min(renew)) => {}
            () = job.over.notified() => return TURN_OVER.to_owned(),
        }
        if held.elapsed() >= renew {
            match hold(state, job).await {
                Ok(()) => held = tokio::time::Instant::now(),
                Err(error) => {
                    tracing::warn!(error = format!("{error:#}"), "holding a meeting job");
                }
            }
        }
        if let Ok(false) = still_ours(state, job).await {
            return STOPPED.to_owned();
        }
        if let Ok(Some(why)) = refused(state, job).await {
            return why;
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
             locked_until = now() + make_interval(secs => $2)
         WHERE id = $1 AND state = 'running' AND runner = $3",
    )
    .bind(job.id)
    .bind(job.lock.as_secs_f64())
    .bind(job.runner)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// What a provider's failure is called for a sealed job, which keeps none of the provider's own
/// words: they may quote what it was sent.
fn kind_of_failure(e: &AiError) -> &'static str {
    match e {
        AiError::Network(_) => "the provider couldn't be reached",
        AiError::Unauthorized(_) => "the provider didn't accept the key",
        AiError::NotFound(_) => "the provider doesn't have that model",
        AiError::RateLimited(_) => "the provider is limiting requests; try again in a minute",
        AiError::Refused { status: 413, .. } => "the provider said the request was too big",
        AiError::Refused { status: 500.., .. } => "the provider had a problem",
        AiError::Refused { .. } => "the provider refused the request",
        AiError::Malformed(_) => "the provider answered in a way Drusite didn't expect",
        AiError::Unsupported(_) => "the provider can't do that",
        AiError::Invalid(_) => "the request wasn't one the provider takes",
    }
}

/// A failure in words for the Status column.
fn failure(job: &Job, e: &MeetingError) -> String {
    if job.sealed.is_some()
        && let MeetingError::Part { index, error } = e
    {
        return format!(
            "Failed: part {} of the recording failed: {}",
            index + 1,
            kind_of_failure(error)
        );
    }
    let text = e.to_string();
    let text: String = text.chars().take(300).collect();
    format!("Failed: {text}")
}

/// The words said when nothing was heard.
pub const NOTHING_HEARD: &str = "No speech was heard in this recording. Check that the right microphone is \
     chosen and not muted, then record again.";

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

/// The recording of a job in a standard workspace, if the person may still have it now.
async fn recording(state: &AppState, job: &Job) -> Result<Vec<u8>, String> {
    let blob = crate::storage::BlobId::parse(&job.blob)
        .ok_or_else(|| "The recording didn't arrive.".to_owned())?;
    // Being encrypted since it was asked for: the server reads nothing of it any more.
    if crate::access::is_encrypted(state, job.ws)
        .await
        .map_err(|e| format!("The recording couldn't be read: {e}"))?
    {
        return Err("The recording isn't on the server any more.".to_owned());
    }
    // Just after an update the server may still be going through the workspace's pages.
    for _ in 0..60 {
        match crate::attachments::read(state, For::Person(job.user), job.ws, &blob)
            .await
            .map_err(|e| format!("The recording couldn't be read: {e}"))?
        {
            Read::File(bytes) => return Ok(bytes.to_vec()),
            Read::Missing => return Err("The recording isn't on the server any more.".to_owned()),
            Read::Later => tokio::time::sleep(Duration::from_secs(2)).await,
        }
    }
    Err(NOT_READY.to_owned())
}

/// Runs one job to the end: a recording transcribed (and summarised after, for apps before
/// 0.7.4), or a meeting summarised; written into the page.
async fn run(state: &AppState, job: &Job) -> Result<(), String> {
    may_read(state, job).await?;
    if job.kind == "summarize" {
        return run_summary(state, job, None, None).await;
    }
    let transcriber = resolved(state, job, &job.transcription, Feature::Transcription).await?;
    let audio = match &job.sealed {
        Some(sealed) => {
            let address = crate::storage::BlobId::parse(&sealed.readable)
                .ok_or_else(|| "The recording didn't arrive.".to_owned())?;
            let ws = WorkspaceId::from_uuid(job.ws);
            let found = if sealed.among_files {
                state.blobs().get_sealed(ws, &address).await
            } else {
                state
                    .blobs()
                    .get_apart(ws, Apart::Recording, &address)
                    .await
            };
            found
                .map(|b| b.to_vec())
                .map_err(|e| format!("The recording couldn't be read: {e}"))?
        }
        None => recording(state, job).await?,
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
        why = stopped(state, job) => return Err(why),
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
            return Err(failure(job, &e));
        }
    };
    let silent = transcribed.silent || transcribed.lines.is_empty();
    let transcript = layout::Transcript {
        lines: transcribed
            .lines
            .iter()
            .map(|l| layout::Line {
                at: l.at,
                speaker: l.speaker.clone(),
                text: l.text.clone(),
            })
            .collect(),
        footer: Some(format!("Transcribed by {}", transcriber.name)),
        message: silent.then(|| NOTHING_HEARD.to_owned()),
    };
    // A sealed job for an app before 0.7.4 has one result, transcript and summary together.
    let together = job.sealed.is_some() && job.then_summarize && !silent;
    if !together {
        deliver_transcript(state, job, &transcript, transcribed.seconds)
            .await
            .map_err(|e| format!("Failed: the transcript couldn't be saved: {e}"))?;
    }
    if job.then_summarize && !silent {
        let text = meeting::as_text(&transcribed.lines);
        let with = together.then_some((transcript, transcribed.seconds));
        return run_summary(state, job, Some(text), with).await;
    }
    Ok(())
}

/// Summarises a meeting from its transcript (the one just made, else the page's) and notes.
/// `with` is a transcript to deliver together with the summary.
async fn run_summary(
    state: &AppState,
    job: &Job,
    just: Option<String>,
    with: Option<(layout::Transcript, f64)>,
) -> Result<(), String> {
    // Again: transcribing, before this, may have taken a while.
    may_read(state, job).await?;
    let summariser = resolved(state, job, &job.summaries, Feature::Summaries).await?;
    progress(state, job, "Summarizing…").await;
    let (transcript, notes, extra) = match &job.sealed {
        Some(sealed) => (
            just.unwrap_or_else(|| sealed.transcript.clone()),
            sealed.notes.clone(),
            sealed.instructions.clone(),
        ),
        None => {
            let page = page_now(state, job).await.map_err(|e| e.to_string())?;
            (
                just.unwrap_or_else(|| layout::transcript(&page).unwrap_or_default()),
                layout::notes(&page).unwrap_or_default(),
                instructions(state, job).await,
            )
        }
    };
    if transcript.trim().is_empty() && notes.trim().is_empty() {
        return Err(format!("Failed: {NOTHING_TO_SUMMARIZE}"));
    }
    let size = transcript.len() + notes.len();
    let call = audit_begin(state, job, "summary", &summariser, 1, size).await;
    let summary = tokio::select! {
        r = meeting::summarise(&summariser.provider, &summariser.model, summariser.max_tokens, &transcript, &notes, extra.as_deref()) => r,
        why = stopped(state, job) => return Err(why),
    };
    let summary = match summary {
        Ok(s) => {
            audit_finish(state, call, "ok").await;
            s
        }
        Err(e) => {
            audit_finish(state, call, audit::outcome_of(&e)).await;
            return Err(if job.sealed.is_some() {
                format!("Failed: the summary model failed: {}", kind_of_failure(&e))
            } else {
                format!("Failed: the summary model failed: {e}")
            });
        }
    };
    deliver_summary(
        state,
        job,
        &summary,
        format!("Summarized by {}", summariser.name),
        with,
    )
    .await
    .map_err(|e| format!("Failed: the summary couldn't be saved: {e}"))
}

/// A recording's transcript: into the page, or for a sealed job, sealed for the person's
/// device.
async fn deliver_transcript(
    state: &AppState,
    job: &Job,
    t: &layout::Transcript,
    seconds: f64,
) -> anyhow::Result<()> {
    if job.sealed.is_none() {
        return write_transcript(state, job, t, seconds).await;
    }
    let notes = SealedNotes {
        transcript: t
            .lines
            .iter()
            .map(|l| SealedLine {
                at: l.at,
                speaker: l.speaker.clone(),
                text: l.text.clone(),
            })
            .collect(),
        footer: t.footer.clone(),
        message: t.message.clone(),
        seconds,
        part: Some("transcript".into()),
        blob: Some(job.blob.clone()),
        ..SealedNotes::default()
    };
    seal_result(state, job, &notes).await
}

/// A summary: into the page, or for a sealed job, sealed for the person's device.
async fn deliver_summary(
    state: &AppState,
    job: &Job,
    summary: &Summary,
    footer: String,
    with: Option<(layout::Transcript, f64)>,
) -> anyhow::Result<()> {
    if job.sealed.is_none() {
        return write_summary(state, job, summary, footer).await;
    }
    if let Some((t, seconds)) = with {
        // Both at once, as apps before 0.7.4 read it.
        let notes = SealedNotes {
            transcript: t
                .lines
                .iter()
                .map(|l| SealedLine {
                    at: l.at,
                    speaker: l.speaker.clone(),
                    text: l.text.clone(),
                })
                .collect(),
            paragraphs: summary.paragraphs.clone(),
            decisions: summary.decisions.clone(),
            actions: summary.actions.clone(),
            footer: Some(format!("{} · {footer}", t.footer.unwrap_or_default())),
            title: summary.title.clone(),
            attendees: summary.attendees.clone(),
            seconds,
            ..SealedNotes::default()
        };
        return seal_result(state, job, &notes).await;
    }
    let notes = SealedNotes {
        paragraphs: summary.paragraphs.clone(),
        decisions: summary.decisions.clone(),
        actions: summary.actions.clone(),
        footer: Some(footer),
        title: summary.title.clone(),
        attendees: summary.attendees.clone(),
        part: Some("summary".into()),
        ..SealedNotes::default()
    };
    seal_result(state, job, &notes).await
}

async fn page_now(state: &AppState, job: &Job) -> anyhow::Result<Page> {
    let mut tx = state.db().as_user(job.user).await?;
    let doc = store::load(state, &mut tx, job.page)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no page"))?;
    tx.commit().await?;
    Ok(Page::load_all(&doc.parts())?)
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

/// Puts a recording's transcript under it, and counts it in the Duration the first time; the
/// Status says Transcribed (Done, when there's a summary already, or one comes after).
async fn write_transcript(
    state: &AppState,
    job: &Job,
    t: &layout::Transcript,
    seconds: f64,
) -> anyhow::Result<()> {
    let before = page_now(state, job).await?;
    let again = layout::transcribed(&before, &job.blob)?;
    let summarised = layout::has_summary(&before)?;
    let t = t.clone();
    let blob = job.blob.clone();
    edit_page(state, job.user, job.ws, job.page, move |p| {
        layout::fill_transcript(p, &blob, &t)?;
        Ok(())
    })
    .await?;
    let id = PageId::from_uuid(job.page);
    let words = if summarised && !job.then_summarize {
        "Done"
    } else {
        "Transcribed"
    };
    edit_workspace(state, job.user, job.ws, move |w| {
        if !again {
            let so_far = w
                .database_of(id)
                .and_then(|db| w.schema(db).ok())
                .and_then(|s| w.row(id, &s).ok())
                .and_then(|mut r| r.values.remove(DURATION_COLUMN))
                .and_then(|v| match v {
                    Value::Number(n) => Some(n),
                    _ => None,
                })
                .unwrap_or(0.0);
            layout::set_duration(w, id, so_far + seconds)?;
        }
        layout::set_progress(w, id, Some(words))?;
        Ok(())
    })
    .await
}

/// Puts a summary in the Summary tab, the title (unless renamed) and the attendees (when there
/// are none) from it; the Status says Done.
async fn write_summary(
    state: &AppState,
    job: &Job,
    summary: &Summary,
    footer: String,
) -> anyhow::Result<()> {
    let s = layout::Summary {
        paragraphs: summary.paragraphs.clone(),
        decisions: summary.decisions.clone(),
        actions: summary.actions.clone(),
    };
    edit_page(state, job.user, job.ws, job.page, move |p| {
        layout::fill_summary(p, &s, Some(footer), None)?;
        Ok(())
    })
    .await?;
    let id = PageId::from_uuid(job.page);
    let title = summary.title.clone();
    let heard = summary.attendees.clone();
    edit_workspace(state, job.user, job.ws, move |w| {
        if let Some(t) = title.filter(|t| !t.trim().is_empty())
            && w.title(id)?.starts_with(TITLE_PREFIX)
        {
            w.set_title(id, t.trim())?;
        }
        layout::heard_attendees(w, id, &heard)?;
        layout::set_progress(w, id, Some("Done"))?;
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

/// Runs a job this node has taken, and records how it ended.
async fn run_to_end(state: &AppState, job: &Job) {
    let outcome = run(state, job).await;
    if matches!(&outcome, Err(e) if e == TURN_OVER) {
        // It goes on later, from what it was sent and the parts that are done.
        progress(state, job, "Waiting to transcribe").await;
        if let Err(error) = put_back(state, job.runner, Some(job.id)).await {
            tracing::warn!(error = format!("{error:#}"), "putting a meeting job back");
        }
        return;
    }
    // Another node has it: what it was sent is that one's to delete.
    if matches!(still_ours(state, job).await, Ok(false)) && !is_over(state, job.id).await {
        return;
    }
    // The readable copy goes before the job says it's over, so nobody sees a finished job whose
    // readable recording or notes are still kept.
    forget_readable(state, job).await;
    match outcome {
        Ok(()) => finish_job(state, job, "done", None).await,
        Err(e) if e == STOPPED => {}
        Err(e) => {
            // The Status reads "Failed" from the words.
            let e = if e.starts_with("Failed") {
                e
            } else {
                format!("Failed: {e}")
            };
            progress(state, job, &e).await;
            finish_job(state, job, "failed", Some(&e)).await;
        }
    }
}

/// Whether a job has ended, or was stopped.
async fn is_over(state: &AppState, id: Uuid) -> bool {
    let found = async {
        let mut tx = state.db().as_system().await?;
        let over: Option<bool> = sqlx::query_scalar(
            "SELECT state NOT IN ('queued', 'running') FROM meeting_jobs WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        anyhow::Ok(over.unwrap_or(true))
    };
    found.await.unwrap_or(false)
}

/// Whether someone's job waits for a place in `lane`.
async fn waiting(state: &AppState, lane: Lane) -> anyhow::Result<bool> {
    let mut tx = state.db().as_system().await?;
    let any = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (SELECT 1 FROM meeting_jobs j WHERE {READY} AND {})",
        lane.jobs()
    )))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(any)
}

/// A job under way on this node.
struct Running {
    lane: Lane,
    since: tokio::time::Instant,
    /// How long it may take while others wait.
    turn: Duration,
    over: Arc<Notify>,
}

/// This node's meeting jobs.
#[derive(Debug)]
pub struct Worker {
    state: AppState,
    runner: Uuid,
    task: tokio::task::JoinHandle<()>,
}

impl Worker {
    /// Stops at once, as a crash would: another node takes its jobs up when their locks run out.
    pub fn abort(&self) {
        self.task.abort();
    }

    /// Stops, and lets another node (or this one, started again) go on with its jobs now.
    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
        if let Err(error) = put_back(&self.state, self.runner, None).await {
            tracing::warn!(error = format!("{error:#}"), "putting meeting jobs back");
        }
    }
}

/// Runs meeting jobs until the server stops. Every node runs some.
pub fn spawn_worker(state: AppState) -> Worker {
    spawn_worker_with(state, Limits::default())
}

/// [`spawn_worker`], with other limits.
pub fn spawn_worker_with(state: AppState, limits: Limits) -> Worker {
    let runner = Uuid::now_v7();
    Worker {
        state: state.clone(),
        runner,
        task: tokio::spawn(work(state, limits, runner)),
    }
}

async fn work(state: AppState, limits: Limits, runner: Uuid) {
    let mut swept: Option<tokio::time::Instant> = None;
    // Dropped with this task, which ends them.
    let mut jobs = tokio::task::JoinSet::new();
    let mut running: std::collections::HashMap<tokio::task::Id, Running> =
        std::collections::HashMap::new();
    loop {
        if swept.is_none_or(|at| at.elapsed() >= SWEEP) {
            swept = Some(tokio::time::Instant::now());
            sweep_soon(&state);
        }
        let mut pause = Duration::from_secs(2);
        for lane in Lane::ALL {
            let taken = |running: &std::collections::HashMap<_, Running>| {
                running.values().filter(|r| r.lane == lane).count()
            };
            let result = async {
                while taken(&running) < limits.of(lane) {
                    let Some(job) = claim(&state, lane, runner, limits.lock).await? else {
                        return Ok(());
                    };
                    let over = Arc::clone(&job.over);
                    let turn = limits.turn * (1 << job.turns.clamp(0, 6));
                    let task = {
                        let state = state.clone();
                        jobs.spawn(async move { run_to_end(&state, &job).await })
                    };
                    let since = tokio::time::Instant::now();
                    running.insert(
                        task.id(),
                        Running {
                            lane,
                            since,
                            turn,
                            over,
                        },
                    );
                }
                // Full: whoever has been at it longest makes room, once they've had their turn.
                if lane == Lane::OwnRecording
                    && let Some(longest) = running
                        .values()
                        .filter(|r| r.lane == lane && r.since.elapsed() >= r.turn)
                        .min_by_key(|r| r.since)
                    && waiting(&state, lane).await?
                {
                    longest.over.notify_one();
                }
                anyhow::Ok(())
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(error = format!("{error:#}"), "taking a meeting job");
                pause = Duration::from_secs(10);
            }
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => {}
            Some(ended) = jobs.join_next_with_id() => {
                let id = match ended {
                    Ok((id, ())) => id,
                    Err(error) => {
                        tracing::error!(%error, "a meeting job broke off");
                        error.id()
                    }
                };
                running.remove(&id);
            }
        }
    }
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
