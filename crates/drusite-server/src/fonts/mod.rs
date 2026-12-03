// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fonts of a person's own (docs/using/fonts.md): the font files they install, and which font the
//! apps show each area in: the interface (sidebar, settings, menus), pages (everything in a page
//! but code) and code. Both belong to the account, so they follow it to every device.
//!
//! - `GET /api/v1/fonts`: the choices, the installed fonts and the limits.
//! - `PUT /api/v1/fonts/choices`: `{"interface", "pages", "code"}`, each `default`, `system`,
//!   `serif`, `mono` or `font:<family>` (an installed family).
//!
//! Apps of 1.3.3 knew body text, headings and code instead. The choices still carry `body` (the
//! same as `pages`) and `heading` (always `default`: headings follow the page), and a `PUT` of
//! `{"body", "heading", "code"}` sets pages and code and leaves the interface as it was.
//! - `POST /api/v1/fonts`: `{"fileName", "data"}` (base64) installs a font. It is checked first
//!   ([`check`]): its first bytes, its size, and that it unpacks and its tables parse.
//! - `GET /api/v1/fonts/{id}/file`: `{"hash", "data"}`, for a device to load and cache.
//! - `DELETE /api/v1/fonts/{id}`: removes it. Choices of a family no longer installed go back to
//!   the default.
//!
//! A file is kept in the blob store as attachments are, sealed with the account's data key
//! ([`crate::ai::accounts::AccountKeys`]) rather than a workspace's. The files go over the app's
//! JSON API, in base64, so every app reaches them the way it reaches the rest of the account.

pub mod check;
#[doc(hidden)]
pub mod testing;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::ai::accounts::key_owner;
use crate::app::AppState;
use crate::ask::AskError;
use crate::auth::Authenticated;
use crate::storage::BlobId;
use check::FontError;

/// The largest font file, in bytes. Most are well under 1 MB; a large CJK font in WOFF2 is a few.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
/// The most font files one account keeps (a family is often four: regular, italic, bold, both).
pub const MAX_FONTS: i64 = 40;
/// The request that carries the largest file, in base64 inside JSON.
const MAX_REQUEST: usize = MAX_BYTES / 3 * 4 + 64 * 1024;

/// The fonts built into the apps, as a choice names them.
const BUILT_IN: [&str; 4] = ["default", "system", "serif", "mono"];
/// What a choice of an installed family starts with.
const INSTALLED: &str = "font:";

/// The ordinary routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/fonts", get(overview))
        .route("/api/v1/fonts/choices", put(set_choices))
        .route("/api/v1/fonts/{id}", delete(remove))
        .route("/api/v1/fonts/{id}/file", get(file))
}

/// Installing: a file of up to [`MAX_BYTES`] on a slow network takes longer than an ordinary
/// request may, so it is bounded by size instead.
pub fn upload_routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/fonts", post(install))
        .layer(DefaultBodyLimit::max(MAX_REQUEST))
}

/// Which font each area shows in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    pub interface: String,
    pub pages: String,
    pub code: String,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            interface: "default".to_owned(),
            pages: "default".to_owned(),
            code: "default".to_owned(),
        }
    }
}

/// [`Choices`] as apps read them: by area, and as 1.3.3's apps read them, by kind of text.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChoicesView {
    interface: String,
    pages: String,
    code: String,
    /// For 1.3.3's apps: their body text is the page's.
    body: String,
    /// For 1.3.3's apps: headings follow the page.
    heading: &'static str,
}

impl From<Choices> for ChoicesView {
    fn from(c: Choices) -> Self {
        Self {
            body: c.pages.clone(),
            heading: "default",
            interface: c.interface,
            pages: c.pages,
            code: c.code,
        }
    }
}

/// A change of choices: by area, or as a 1.3.3 app sends it (`body`, `heading`, `code`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChoicesChange {
    interface: Option<String>,
    pages: Option<String>,
    body: Option<String>,
    code: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FontView {
    id: Uuid,
    family: String,
    file_name: String,
    format: String,
    weight: i16,
    italic: bool,
    size: i64,
    hash: String,
    /// RFC 3339.
    created_at: String,
}

type FontRow = (
    Uuid,
    String,
    String,
    String,
    i16,
    bool,
    i64,
    String,
    OffsetDateTime,
);

fn view(
    (id, family, file_name, format, weight, italic, size, hash, created_at): FontRow,
) -> FontView {
    FontView {
        id,
        family,
        file_name,
        format,
        weight,
        italic,
        size,
        hash,
        created_at: created_at
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default(),
    }
}

/// The columns a [`FontRow`] is read from.
macro_rules! font_columns {
    () => {
        "id, family, file_name, format, weight, italic, size, hash, created_at"
    };
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    max_bytes: usize,
    max_fonts: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    choices: ChoicesView,
    fonts: Vec<FontView>,
    limits: Limits,
}

async fn choices(conn: &mut sqlx::PgConnection, user: Uuid) -> Result<Choices, sqlx::Error> {
    let row: Option<(String, String, String)> =
        sqlx::query_as("SELECT interface, body, code FROM account_font_choices WHERE user_id = $1")
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(
        row.map_or_else(Choices::default, |(interface, pages, code)| Choices {
            interface,
            pages,
            code,
        }),
    )
}

/// `GET /api/v1/fonts`.
async fn overview(
    State(state): State<AppState>,
    auth: Authenticated,
) -> Result<Json<serde_json::Value>, AskError> {
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let choices = choices(&mut tx, user).await?;
    let fonts: Vec<FontRow> = sqlx::query_as(concat!(
        "SELECT ",
        font_columns!(),
        " FROM account_fonts WHERE user_id = $1 ORDER BY lower(family), weight, italic, created_at"
    ))
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(serde_json::to_value(Overview {
        choices: choices.into(),
        fonts: fonts.into_iter().map(view).collect(),
        limits: Limits {
            max_bytes: MAX_BYTES,
            max_fonts: MAX_FONTS,
        },
    })?))
}

/// Whether `choice` names a built-in font or a family in `families`.
fn valid_choice(choice: &str, families: &[String]) -> bool {
    BUILT_IN.contains(&choice)
        || choice
            .strip_prefix(INSTALLED)
            .is_some_and(|f| families.iter().any(|g| g == f))
}

/// `PUT /api/v1/fonts/choices`.
async fn set_choices(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(change): Json<ChoicesChange>,
) -> Result<Json<ChoicesView>, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let families: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT family FROM account_fonts WHERE user_id = $1")
            .bind(user)
            .fetch_all(&mut *tx)
            .await?;
    let before = choices(&mut tx, user).await?;
    let want = Choices {
        // A 1.3.3 app doesn't know the interface has a font of its own: it stays as it was.
        interface: change.interface.unwrap_or(before.interface),
        pages: change
            .pages
            .or(change.body)
            .ok_or_else(|| AskError::Invalid("missing the font for pages".to_owned()))?,
        code: change.code,
    };
    for c in [&want.interface, &want.pages, &want.code] {
        if !valid_choice(c, &families) {
            return Err(AskError::Invalid(format!(
                "{c:?} isn't a built-in font or one you've installed"
            )));
        }
    }
    sqlx::query(
        "INSERT INTO account_font_choices (user_id, interface, body, heading, code)
         VALUES ($1, $2, $3, 'default', $4)
         ON CONFLICT (user_id) DO UPDATE
         SET interface = excluded.interface, body = excluded.body, heading = 'default',
             code = excluded.code, updated_at = now()",
    )
    .bind(user)
    .bind(&want.interface)
    .bind(&want.pages)
    .bind(&want.code)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(want.into()))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Install {
    file_name: String,
    data: String,
}

/// A file's name fit to show: one line, no path, not too long.
fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut s: String = base.chars().filter(|c| !c.is_control()).take(120).collect();
    if s.trim().is_empty() {
        s = "font".to_owned();
    }
    s.trim().to_owned()
}

/// A family name fit to keep and show: one line, no quotes or backslashes (it ends up in CSS),
/// at most 100 characters.
pub fn clean_family(name: &str) -> Option<String> {
    let s: String = name
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '"' | '\'' | '\\' | ';' | '{' | '}' | '<' | '>')
        })
        .take(100)
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// The family to keep a font under: its own name for it, or its file's name without extension.
fn family_of(info: &check::FontInfo, file_name: &str) -> String {
    info.family
        .as_deref()
        .and_then(clean_family)
        .or_else(|| {
            let stem = file_name.rsplit_once('.').map_or(file_name, |(s, _)| s);
            clean_family(stem)
        })
        .unwrap_or_else(|| "Font".to_owned())
}

impl From<FontError> for AskError {
    fn from(e: FontError) -> Self {
        Self::Invalid(e.to_string())
    }
}

/// `POST /api/v1/fonts`.
async fn install(
    State(state): State<AppState>,
    auth: Authenticated,
    Json(req): Json<Install>,
) -> Result<(StatusCode, Json<serde_json::Value>), AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    // Refuse what's too large before decoding it.
    if req.data.len() > MAX_BYTES.div_ceil(3) * 4 + 4 {
        return Err(too_large());
    }
    let bytes = STANDARD
        .decode(req.data.trim())
        .map_err(|_| AskError::Invalid("the file isn't base64".to_owned()))?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    let info = check::check(&bytes)?;
    let file_name = clean_name(&req.file_name);
    let family = family_of(&info, &file_name);
    let hash = blake3::hash(&bytes).to_hex().to_string();
    let user = *auth.user.as_uuid();

    let mut tx = state.db().as_user(auth.user).await?;
    let existing: Option<FontRow> = sqlx::query_as(concat!(
        "SELECT ",
        font_columns!(),
        " FROM account_fonts WHERE user_id = $1 AND hash = $2"
    ))
    .bind(user)
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = existing {
        tx.commit().await?;
        return Ok((StatusCode::OK, Json(serde_json::to_value(view(row))?)));
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM account_fonts WHERE user_id = $1")
        .bind(user)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_FONTS {
        return Err(AskError::Limited(format!(
            "You can install up to {MAX_FONTS} font files. Remove one to add another."
        )));
    }
    let key = state
        .ai()
        .account_keys
        .data_key(state.keys().source(), &mut tx, user)
        .await
        .map_err(|e| AskError::Internal(e.into()))?;
    let address = state
        .blobs()
        .put(&key, &bytes)
        .await
        .map_err(|e| AskError::Internal(e.into()))?;
    let id = Uuid::now_v7();
    let row: FontRow = sqlx::query_as(concat!(
        "INSERT INTO account_fonts
             (id, user_id, family, file_name, format, weight, italic, size, hash, address, key_version)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         RETURNING ",
        font_columns!()
    ))
    .bind(id)
    .bind(user)
    .bind(&family)
    .bind(&file_name)
    .bind(info.format.name())
    .bind(i16::try_from(info.weight).unwrap_or(400))
    .bind(info.italic)
    .bind(i64::try_from(bytes.len()).unwrap_or(i64::MAX))
    .bind(&hash)
    .bind(address.as_str())
    .bind(i32::try_from(key.version()).unwrap_or(i32::MAX))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(serde_json::to_value(view(row))?)))
}

fn too_large() -> AskError {
    AskError::Invalid(format!(
        "The font file is too large: the most is {} MB.",
        MAX_BYTES / (1024 * 1024)
    ))
}

/// `GET /api/v1/fonts/{id}/file`.
async fn file(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AskError> {
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let row: Option<(String, String, i32)> = sqlx::query_as(
        "SELECT hash, address, key_version FROM account_fonts WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((hash, address, version)) = row else {
        return Err(AskError::NotFound);
    };
    let key = state
        .ai()
        .account_keys
        .data_key_version(
            state.keys().source(),
            &mut tx,
            user,
            u32::try_from(version).unwrap_or(0),
        )
        .await
        .map_err(|e| AskError::Internal(e.into()))?;
    tx.commit().await?;
    let address = BlobId::parse(&address)
        .ok_or_else(|| AskError::Internal(anyhow::anyhow!("bad font address")))?;
    let bytes = state
        .blobs()
        .get(&key, &address)
        .await
        .map_err(|e| AskError::Internal(e.into()))?;
    Ok(Json(serde_json::json!({
        "hash": hash,
        "data": STANDARD.encode(&bytes),
    })))
}

/// `DELETE /api/v1/fonts/{id}`.
async fn remove(
    State(state): State<AppState>,
    auth: Authenticated,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, AskError> {
    if !auth.can_write() {
        return Err(AskError::Forbidden);
    }
    let user = *auth.user.as_uuid();
    let mut tx = state.db().as_user(auth.user).await?;
    let gone: Option<(String, String)> = sqlx::query_as(
        "DELETE FROM account_fonts WHERE id = $1 AND user_id = $2 RETURNING family, address",
    )
    .bind(id)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((family, address)) = gone else {
        return Err(AskError::NotFound);
    };
    // The family may have other files still (its bold, its italic); when it hasn't, what showed
    // in it goes back to the default.
    let left: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account_fonts WHERE user_id = $1 AND family = $2)",
    )
    .bind(user)
    .bind(&family)
    .fetch_one(&mut *tx)
    .await?;
    if !left {
        let choice = format!("{INSTALLED}{family}");
        sqlx::query(
            "UPDATE account_font_choices SET
                 interface = CASE WHEN interface = $2 THEN 'default' ELSE interface END,
                 body = CASE WHEN body = $2 THEN 'default' ELSE body END,
                 code = CASE WHEN code = $2 THEN 'default' ELSE code END,
                 updated_at = now()
             WHERE user_id = $1 AND $2 IN (interface, body, code)",
        )
        .bind(user)
        .bind(&choice)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    // The file itself. Its row is gone, so nothing can find it again even if this fails.
    if let Some(address) = BlobId::parse(&address)
        && let Err(e) = state.blobs().delete(key_owner(user), &address).await
    {
        tracing::warn!(error = %e, "couldn't delete a removed font's file");
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_built_in_or_installed() {
        let families = vec!["Inter".to_owned()];
        for ok in ["default", "system", "serif", "mono", "font:Inter"] {
            assert!(valid_choice(ok, &families), "{ok}");
        }
        for bad in [
            "",
            "Inter",
            "font:",
            "font:Roboto",
            "font:inter",
            "comic sans",
        ] {
            assert!(!valid_choice(bad, &families), "{bad}");
        }
    }

    #[test]
    fn family_names_are_safe_in_css() {
        assert_eq!(
            clean_family("  Inter  Display "),
            Some("Inter Display".to_owned())
        );
        assert_eq!(
            clean_family("Evil\"; } body { color: red"),
            Some("Evil body color: red".to_owned())
        );
        assert_eq!(clean_family("\u{0}\n"), None);
        assert_eq!(clean_family(&"x".repeat(500)).map(|s| s.len()), Some(100));
    }

    #[test]
    fn a_font_without_a_name_is_called_after_its_file() {
        let info = check::FontInfo {
            format: check::Format::Woff2,
            family: None,
            weight: 400,
            italic: false,
        };
        assert_eq!(family_of(&info, "Lato-Bold.woff2"), "Lato-Bold");
        assert_eq!(clean_name("C:\\fonts\\a.ttf"), "a.ttf");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
    }

    #[test]
    fn the_request_limit_holds_the_largest_file() {
        assert!(MAX_REQUEST > MAX_BYTES.div_ceil(3) * 4 + 100);
    }
}
