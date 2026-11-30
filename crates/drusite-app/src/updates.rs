// SPDX-License-Identifier: AGPL-3.0-or-later

//! Check for Updates, on the app's side: the check itself is the core's
//! (`drusite_core::release`); installing is Tauri's updater, on desktops.
//!
//! An update is the release's `latest.json`, which lists each platform's bundle and its minisign
//! signature. The updater refuses any bundle whose signature isn't made by the key whose public
//! half is built into the app (`updater-key.pub`, read by build.rs). A build without that file
//! can't update itself: it offers the download instead.

#[cfg(desktop)]
use drusite_core::api::Event;
use drusite_core::api::{ApiError, ErrorCode, Response};
use drusite_core::release;
use tauri::AppHandle;

/// The updater's public key, when this build has one.
const PUBKEY: Option<&str> = option_env!("DRUSITE_UPDATER_PUBKEY");

/// Whether this install can update itself: a desktop build with the key, installed in a way the
/// updater can replace (on Linux, an AppImage, .deb or .rpm; not the Arch package, which pacman
/// updates, nor a binary run from anywhere else).
fn self_update() -> bool {
    if !cfg!(desktop) || PUBKEY.is_none_or(str::is_empty) {
        return false;
    }
    replaceable()
}

#[cfg(target_os = "linux")]
fn replaceable() -> bool {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    std::env::var_os("APPIMAGE").is_some()
        || matches!(bundle_type(), Some(BundleType::Deb | BundleType::Rpm))
}

#[cfg(not(target_os = "linux"))]
fn replaceable() -> bool {
    true
}

pub(crate) async fn check(prereleases: bool) -> Result<Response, ApiError> {
    Ok(Response::UpdateCheck {
        check: release::check(prereleases, self_update()).await?,
    })
}

#[cfg(desktop)]
fn failed(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        ErrorCode::Account,
        format!("The update didn't install: {e}"),
    )
}

#[cfg(desktop)]
pub(crate) async fn install(handle: &AppHandle, version: &str) -> Result<Response, ApiError> {
    use tauri_plugin_updater::UpdaterExt;

    let Some(pubkey) = PUBKEY.filter(|k| !k.is_empty()) else {
        return Err(ApiError::new(
            ErrorCode::Unsupported,
            "This build of Drusite can't update itself. Download the update instead.",
        ));
    };
    if release::Version::parse(version).is_none() {
        return Err(ApiError::new(ErrorCode::Invalid, "not a version"));
    }
    drusite_core::release::tls();
    // The release the check chose, whatever the newest is: its own manifest.
    let manifest = format!(
        "https://github.com/{}/releases/download/v{version}/latest.json",
        release::REPO
    );
    let url = manifest.parse().map_err(failed)?;
    let updater = handle
        .updater_builder()
        .pubkey(pubkey)
        .endpoints(vec![url])
        .map_err(failed)?
        // Its own version decides, not "newer than this app" by the plugin's rules alone: the
        // check already chose it.
        .version_comparator(|current, remote| remote.version > current)
        .build()
        .map_err(failed)?;
    let Some(update) = updater.check().await.map_err(failed)? else {
        return Err(failed("that version isn't newer than this one"));
    };
    let progress = handle.clone();
    let mut downloaded: u64 = 0;
    update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                crate::emit(
                    &progress,
                    Event::UpdateProgress {
                        downloaded: u32::try_from(downloaded).unwrap_or(u32::MAX),
                        total: total.and_then(|t| u32::try_from(t).ok()),
                    },
                );
            },
            || {},
        )
        .await
        .map_err(|e| {
            // The updater says plainly when a signature is wrong; say what it means.
            let text = e.to_string();
            if text.to_lowercase().contains("signature") {
                ApiError::new(
                    ErrorCode::Account,
                    "This update isn't signed by Drusite's release key, so it wasn't installed.",
                )
            } else {
                failed(text)
            }
        })?;
    // Everything the app keeps is saved as it's made (the store writes each change, and
    // unsynced changes wait in it), so restarting loses nothing. The window's size and place are
    // saved first, so the new version opens where this one was.
    crate::window::save(handle);
    handle.restart();
}

#[cfg(mobile)]
pub(crate) async fn install(_: &AppHandle, _: &str) -> Result<Response, ApiError> {
    Err(ApiError::new(
        ErrorCode::Unsupported,
        "Phones update from the release page or the store they came from.",
    ))
}

/// Opens a release page or file in the system's browser (an APK on Android downloads and
/// installs from there).
pub(crate) fn open_link(handle: &AppHandle, url: &str) -> Result<Response, ApiError> {
    use tauri_plugin_drusite::DrusiteExt;
    if !release::is_release_link(url) {
        return Err(ApiError::new(
            ErrorCode::Invalid,
            "not a Drusite release link",
        ));
    }
    let url = url::Url::parse(url).map_err(|e| ApiError::new(ErrorCode::Invalid, e.to_string()))?;
    handle
        .drusite()
        .open_link(&url)
        .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?;
    Ok(Response::Done)
}
