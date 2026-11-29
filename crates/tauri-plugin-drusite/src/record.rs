// SPDX-License-Identifier: AGPL-3.0-or-later

//! What every platform's meeting recorder reports, in the same shape: the Swift and Kotlin
//! halves answer with these as JSON, and the desktop recorder fills them in directly.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// A recording that has started.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    /// The microphone's name, for "No sound from …".
    pub device: String,
    /// Whether the computer's sound is being recorded too.
    pub computer_sound: bool,
    /// Something to tell the person that didn't stop the recording, such as the computer's
    /// sound not being allowed.
    #[serde(default)]
    pub problem: Option<String>,
}

/// How a recording is going.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Whether anything is recording.
    pub recording: bool,
    /// Seconds recorded, pauses left out.
    pub seconds: f64,
    /// How loud it is now, 0 to 1.
    pub level: f32,
    pub paused: bool,
    /// Paused by the system rather than the person: a phone call on iOS.
    #[serde(default)]
    pub interrupted: bool,
    /// Stopped from outside the app (the notification's Stop on Android): the app should
    /// finish it.
    #[serde(default)]
    pub stopped: bool,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub problem: Option<String>,
}

/// A recording that has stopped, complete on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub path: PathBuf,
    pub seconds: f64,
}

/// The kind of file this platform records: Ogg Opus on desktops, AAC (ADTS) on phones, both
/// about 11–15 MB an hour of speech. Both are streams written as they go, so a recording cut
/// short by a crash reads up to where it stopped.
pub const fn extension() -> &'static str {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        "aac"
    } else {
        "ogg"
    }
}

/// The MIME type for [`extension`].
pub const fn mime() -> &'static str {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        "audio/aac"
    } else {
        "audio/ogg"
    }
}
