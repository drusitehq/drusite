// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meetings: a database whose rows are meetings, each a page with Summary, Notes and Transcript
//! tabs. The apps and the server find its columns by these IDs.

use serde::{Deserialize, Serialize};

/// What the server made of a meeting in an end-to-end encrypted workspace, sealed to the person's
/// account key for their device to write into the page (docs/phase11.md §6).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedNotes {
    pub transcript: Vec<SealedLine>,
    pub paragraphs: Vec<String>,
    pub decisions: Vec<String>,
    pub actions: Vec<String>,
    /// "Transcribed by X · Summarised by Y".
    pub footer: Option<String>,
    /// Said in the Summary tab instead of a summary.
    pub message: Option<String>,
    pub title: Option<String>,
    pub attendees: Vec<String>,
    pub seconds: f64,
    /// Why there's no summary, if the summary model failed.
    pub failed: Option<String>,
}

/// One turn of a sealed transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SealedLine {
    pub at: Option<f64>,
    pub speaker: Option<String>,
    pub text: String,
}

/// The setting naming the meetings database (a page ID), synced with the workspace.
pub const MEETINGS_PARENT_SETTING: &str = "meetings.parent";

/// The database's name when it's made.
pub const MEETINGS_TITLE: &str = "Meetings";

/// When it took place (with the time).
pub const DATE_COLUMN: &str = "date";
/// Who was there, as names: the summary fills it in from the names it heard.
pub const ATTENDEES_COLUMN: &str = "attendees";
/// How long the recording is, in words (`42 min`).
pub const DURATION_COLUMN: &str = "duration";
/// Where it's up to: Recording, Uploading, Transcribing: part 3 of 7, Summarising, Done, or
/// Failed: and why.
pub const STATUS_COLUMN: &str = "status";

/// The calendar event a meeting is for, by its title: the column apps show it in.
pub const EVENT_COLUMN: &str = "event";

/// The page property that ties a meeting's page to its calendar event (the event's ID, as the
/// server lists it), so opening the event again opens the same page.
pub const EVENT_PROPERTY: &str = "Calendar event";

/// A new meeting's title before the summary suggests one: `Meeting, 28 Nov 2026, 14:05`.
pub const TITLE_PREFIX: &str = "Meeting, ";

/// A duration in words: `45 s`, `42 min`, `1 h 05 min`.
pub fn duration_words(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = seconds.max(0.0).round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        let m = (s + 30) / 60;
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_in_words() {
        assert_eq!(duration_words(12.4), "12 s");
        assert_eq!(duration_words(2520.0), "42 min");
        assert_eq!(duration_words(3900.0), "1 h 05 min");
    }
}
