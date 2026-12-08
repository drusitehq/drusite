// SPDX-License-Identifier: AGPL-3.0-or-later

//! Notifications, the system's own on every platform: meeting reminders (with Join and
//! transcribe, Transcribe only, Join only and Snooze) and requests from new devices.
//!
//! - **macOS**: `UNUserNotificationCenter` (the app must run from its bundle; `cargo run` has none,
//!   and gets none).
//! - **Linux**: the desktop's notification server (`org.freedesktop.Notifications` over D-Bus,
//!   with zbus, which the keyring already uses).
//! - **Windows**: toast notifications, under the app's ID (`app.drusite`, which the installer's
//!   shortcut carries).
//! - **iOS** and **Android**: the plugin's Swift and Kotlin halves, which also schedule meeting
//!   reminders with the system ahead of time ([`Drusite::schedule_notes`]), so they come with the
//!   app closed. No push service (APNs, FCM): Drusite is self-hosted.
//!
//! A click comes back as a [`Click`]: on desktops to the handler given to
//! [`Drusite::on_note_click`], on phones from [`Drusite::take_clicks`] (a tap that starts the app
//! is kept until the UI asks).

use serde::{Deserialize, Serialize};

/// A notification to show now, or (on phones) at `at`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    /// Showing another with the same ID replaces it.
    pub id: String,
    /// "meeting" (with the meeting's buttons), "meeting-nolink" (an event without a call: no
    /// Join), or "approval".
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Given back with a click.
    #[serde(default)]
    pub data: String,
    /// When to show it, in milliseconds since 1970: phones schedule it; `None` is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
}

/// A click on a notification, or on one of its buttons.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Click {
    pub id: String,
    pub kind: String,
    /// "open" (the notification itself), "dismiss", or a button's [`ACTIONS`] ID.
    pub action: String,
    pub data: String,
}

/// Whether the app may notify.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Granted,
    Denied,
    /// Not asked yet.
    Prompt,
    /// This system shows none (no notification server, or the app isn't bundled).
    Unsupported,
}

/// A meeting reminder's buttons, by ID and label. Snooze is the platform's own: it shows the
/// reminder again five minutes later without the app.
pub const ACTIONS: &[(&str, &str)] = &[
    ("join-transcribe", "Join and transcribe"),
    ("transcribe", "Transcribe only"),
    ("join", "Join only"),
    ("snooze", "Snooze 5 minutes"),
];

/// The buttons of a reminder for an event without a call link.
pub const ACTIONS_NO_LINK: &[(&str, &str)] =
    &[("transcribe", "Transcribe"), ("snooze", "Snooze 5 minutes")];

/// The buttons a kind of notification has.
pub fn actions(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "meeting" => ACTIONS,
        "meeting-nolink" => ACTIONS_NO_LINK,
        _ => &[],
    }
}

/// How long Snooze waits.
pub const SNOOZE_MS: i64 = 5 * 60 * 1000;
