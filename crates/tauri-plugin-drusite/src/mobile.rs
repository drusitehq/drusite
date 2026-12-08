// SPDX-License-Identifier: AGPL-3.0-or-later

//! Phones: the Swift and Kotlin halves of the plugin.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use drusite_core::auth::AuthError;
use drusite_dpop::Jwk;
use serde::{Deserialize, Serialize};
use tauri::Runtime;
use tauri::plugin::PluginHandle;
use url::Url;

use crate::{Error, Result};

/// The device key's alias in the platform key store.
const ALIAS: &str = "device";

#[derive(Serialize)]
struct AliasArgs<'a> {
    alias: &'a str,
}

#[derive(Serialize)]
struct SignArgs<'a> {
    alias: &'a str,
    /// Base64.
    message: String,
}

/// A key as the platform describes it: iOS gives the SEC1 point, Android x and y.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeKey {
    public_key: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

#[derive(Deserialize)]
struct Signature {
    /// Base64 DER.
    signature: String,
}

fn decode(text: &str) -> Result<Vec<u8>> {
    STANDARD
        .decode(text)
        .map_err(|e| Error::Platform(format!("the key store answered badly: {e}")))
}

/// The device key in the Secure Enclave, StrongBox or the TEE. The app only ever holds its
/// public half; signing is a call to the platform.
pub(crate) struct DeviceKey<R: Runtime> {
    handle: PluginHandle<R>,
    jwk: Jwk,
}

impl<R: Runtime> DeviceKey<R> {
    pub(crate) fn load(handle: PluginHandle<R>) -> Result<Self> {
        let key: NativeKey = handle.run_mobile_plugin("deviceKey", AliasArgs { alias: ALIAS })?;
        let jwk = match (&key.public_key, &key.x, &key.y) {
            (Some(point), _, _) => Jwk::from_sec1(&decode(point)?)?,
            (None, Some(x), Some(y)) => Jwk::from_xy(&decode(x)?, &decode(y)?)?,
            _ => {
                return Err(Error::Platform(
                    "the device key has no public key".to_owned(),
                ));
            }
        };
        Ok(Self { handle, jwk })
    }
}

impl<R: Runtime> drusite_core::auth::DeviceKey for DeviceKey<R> {
    fn jwk(&self) -> Jwk {
        self.jwk.clone()
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, AuthError> {
        let signed: Signature = self
            .handle
            .run_mobile_plugin(
                "sign",
                SignArgs {
                    alias: ALIAS,
                    message: STANDARD.encode(message),
                },
            )
            .map_err(|e| AuthError::Refused(format!("the device key didn't sign: {e}")))?;
        STANDARD
            .decode(signed.signature)
            .map_err(|_| AuthError::Malformed)
    }
}

#[cfg(target_os = "android")]
pub(crate) fn store_key<R: Runtime>(handle: &PluginHandle<R>) -> Result<drusite_core::StoreKey> {
    #[derive(Deserialize)]
    struct Key {
        /// Hex.
        key: String,
    }
    let key: Key = handle.run_mobile_plugin("storeKey", ())?;
    Ok(drusite_core::StoreKey::from_hex(&key.key)?)
}

pub(crate) fn device_name<R: Runtime>(handle: &PluginHandle<R>) -> String {
    #[derive(Deserialize)]
    struct Name {
        name: String,
    }
    handle
        .run_mobile_plugin::<Name>("deviceName", ())
        .map(|n| n.name)
        .unwrap_or_else(|_| std::env::consts::OS.to_owned())
}

#[derive(Serialize)]
struct LinkArgs<'a> {
    url: &'a str,
}

pub(crate) fn open_link<R: Runtime>(handle: &PluginHandle<R>, url: &Url) -> Result<()> {
    handle.run_mobile_plugin::<()>("openLink", LinkArgs { url: url.as_str() })?;
    Ok(())
}

#[derive(Serialize)]
struct AuthenticateArgs<'a> {
    url: &'a str,
    scheme: &'a str,
}

#[derive(Deserialize)]
struct Callback {
    url: Option<String>,
    cancelled: Option<bool>,
}

/// Opens `url` in the platform's sign-in browser and waits for its redirect to the app's scheme.
pub(crate) async fn authenticate<R: Runtime>(handle: PluginHandle<R>, url: &Url) -> Result<Url> {
    let url = url.to_string();
    // The platform call blocks until the browser comes back, so it waits off the async threads.
    let answer = tokio::task::spawn_blocking(move || {
        handle.run_mobile_plugin::<Callback>(
            "authenticate",
            AuthenticateArgs {
                url: &url,
                scheme: "app.drusite",
            },
        )
    })
    .await
    .map_err(|e| Error::Platform(e.to_string()))??;
    if answer.cancelled == Some(true) {
        return Err(Error::Cancelled);
    }
    let callback = answer
        .url
        .ok_or_else(|| Error::Platform("the browser came back with nothing".to_owned()))?;
    Url::parse(&callback).map_err(|e| Error::Platform(format!("odd redirect {callback}: {e}")))
}

pub(crate) fn cancel<R: Runtime>(handle: &PluginHandle<R>) {
    let _ = handle.run_mobile_plugin::<serde::de::IgnoredAny>("cancelAuthentication", ());
}

/// On Android 17 and later, asks for the local-network permission when `server` (a Drusite
/// server, or an AI provider's address) is on the local network, since connections there are
/// otherwise dropped without an error.
#[cfg(target_os = "android")]
pub(crate) async fn local_network<R: Runtime>(
    handle: &PluginHandle<R>,
    server: &str,
) -> Result<()> {
    #[derive(Deserialize)]
    struct Answer {
        granted: bool,
    }
    if !crate::on_local_network(server).await {
        return Ok(());
    }
    // One question at a time: Android answers only one of two requests for the same permission
    // made at once (an AI provider's models and its test are asked for together), and the
    // other would wait forever. The next one asks again only if the first wasn't answered.
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let handle = handle.clone();
    // The platform call blocks until the person answers, so it waits off the async threads.
    let answer: Answer = tokio::task::spawn_blocking(move || {
        let _one = ASKING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        handle.run_mobile_plugin("localNetwork", ())
    })
    .await
    .map_err(|e| Error::Platform(e.to_string()))??;
    if answer.granted {
        Ok(())
    } else {
        Err(Error::Platform(
            "Drusite needs the “local network” permission to reach an address on your network. \
             Allow it in Settings › Apps › Drusite › Permissions, then try again."
                .to_owned(),
        ))
    }
}

#[derive(Serialize)]
struct RecordArgs<'a> {
    /// Where to write the recording (an `.aac` file).
    path: &'a str,
}

/// Starts the platform's recorder. It asks for the microphone the first time, so the call
/// waits off the async threads.
pub(crate) async fn start_recording<R: Runtime>(
    handle: &PluginHandle<R>,
    path: &std::path::Path,
) -> Result<crate::record::Started> {
    let handle = handle.clone();
    let path = path.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || {
        handle
            .run_mobile_plugin::<crate::record::Started>(
                "startRecording",
                RecordArgs { path: &path },
            )
            .map_err(|e| Error::Platform(plain(&e)))
    })
    .await
    .map_err(|e| Error::Platform(e.to_string()))?
}

/// One of the recorder's calls that takes nothing.
pub(crate) fn recorder_call<R: Runtime, T: serde::de::DeserializeOwned>(
    handle: &PluginHandle<R>,
    command: &str,
) -> Result<T> {
    handle
        .run_mobile_plugin::<T>(command, ())
        .map_err(|e| Error::Platform(plain(&e)))
}

/// The platform's message, without the plugin's wrapping, for the person to read.
fn plain(e: &tauri::plugin::mobile::PluginInvokeError) -> String {
    match e {
        tauri::plugin::mobile::PluginInvokeError::InvokeRejected(r) => {
            r.message.clone().unwrap_or_else(|| e.to_string())
        }
        other => other.to_string(),
    }
}

// ---- Notifications (crate::notify) ----

#[derive(Deserialize)]
struct PermissionAnswer {
    permission: crate::notify::Permission,
}

pub(crate) fn notify_permission<R: Runtime>(handle: &PluginHandle<R>) -> crate::notify::Permission {
    handle
        .run_mobile_plugin::<PermissionAnswer>("notifyPermission", ())
        .map(|a| a.permission)
        .unwrap_or(crate::notify::Permission::Unsupported)
}

pub(crate) async fn request_notify_permission<R: Runtime>(
    handle: &PluginHandle<R>,
) -> crate::notify::Permission {
    handle
        .run_mobile_plugin_async::<PermissionAnswer>("requestNotifyPermission", ())
        .await
        .map(|a| a.permission)
        .unwrap_or(crate::notify::Permission::Unsupported)
}

#[derive(Serialize)]
struct Notes<'a> {
    notes: &'a [crate::notify::Note],
}

pub(crate) fn show_note<R: Runtime>(
    handle: &PluginHandle<R>,
    note: &crate::notify::Note,
) -> Result<()> {
    handle.run_mobile_plugin::<()>("showNote", note)?;
    Ok(())
}

pub(crate) fn withdraw_note<R: Runtime>(handle: &PluginHandle<R>, id: &str) {
    #[derive(Serialize)]
    struct Id<'a> {
        id: &'a str,
    }
    let _ = handle.run_mobile_plugin::<()>("withdrawNote", Id { id });
}

pub(crate) fn schedule_notes<R: Runtime>(
    handle: &PluginHandle<R>,
    notes: &[crate::notify::Note],
) -> Result<()> {
    handle.run_mobile_plugin::<()>("scheduleNotes", Notes { notes })?;
    Ok(())
}

pub(crate) fn take_clicks<R: Runtime>(handle: &PluginHandle<R>) -> Vec<crate::notify::Click> {
    #[derive(Deserialize)]
    struct Clicks {
        clicks: Vec<crate::notify::Click>,
    }
    handle
        .run_mobile_plugin::<Clicks>("takeClicks", ())
        .map(|c| c.clicks)
        .unwrap_or_default()
}
