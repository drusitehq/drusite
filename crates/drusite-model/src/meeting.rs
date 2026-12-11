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
    /// What it is, from servers since 1.6.4: `transcript` (one recording's, `blob`) or
    /// `summary`. None from servers before: both.
    #[serde(default)]
    pub part: Option<String>,
    /// The recording a transcript is of.
    #[serde(default)]
    pub blob: Option<String>,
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
/// Who was there: people, with their emails when the calendar gave them. Before 1.6.4 it was
/// text, names joined with commas; [`crate::database::PropertyKind::People`] since.
pub const ATTENDEES_COLUMN: &str = "attendees";
/// How long the recording is: a number of seconds shown as a duration (`42 min`). Text before
/// 1.6.4.
pub const DURATION_COLUMN: &str = "duration";
/// Where it's up to, a status (Not started, Recording, Transcribing…). Text before 1.6.4, when it
/// also held the progress; that is [`PROGRESS_PROPERTY`] now.
pub const STATUS_COLUMN: &str = "status";

/// The calendar event a meeting is for: a link to it in its calendar's app (or its video call,
/// when the calendar gives no link). The event's title as text before 1.6.4.
pub const EVENT_COLUMN: &str = "event";
/// The event's video call, when it has one besides its link.
pub const CALL_COLUMN: &str = "call";

/// The page property that ties a meeting's page to its calendar event (the event's ID, as the
/// server lists it), so opening the event again opens the same page.
pub const EVENT_PROPERTY: &str = "Calendar event";

/// The page property holding what a meeting is doing, in words: `Transcribing: part 3 of 7`,
/// `Failed: the model is busy`. The Status column says the same in one word.
pub const PROGRESS_PROPERTY: &str = "Meeting progress";

/// The Status column's choices. Their IDs are fixed, so every device and the server agree.
pub mod status {
    pub const NOT_STARTED: &str = "not-started";
    pub const RECORDING: &str = "recording";
    pub const TRANSCRIBING: &str = "transcribing";
    pub const TRANSCRIBED: &str = "transcribed";
    pub const SUMMARIZING: &str = "summarizing";
    pub const DONE: &str = "done";
    pub const FAILED: &str = "failed";
}

/// One of the Status column's choices: `(id, name, colour, group)`.
pub type StatusChoice = (
    &'static str,
    &'static str,
    crate::database::Color,
    crate::database::StatusGroup,
);

/// The Status column's choices, in order.
pub const STATUS_CHOICES: [StatusChoice; 7] = {
    use crate::database::{Color, StatusGroup};
    [
        (
            status::NOT_STARTED,
            "Not started",
            Color::Default,
            StatusGroup::ToDo,
        ),
        (status::FAILED, "Failed", Color::Orange, StatusGroup::ToDo),
        (
            status::RECORDING,
            "Recording",
            Color::Red,
            StatusGroup::InProgress,
        ),
        (
            status::TRANSCRIBING,
            "Transcribing",
            Color::Blue,
            StatusGroup::InProgress,
        ),
        (
            status::SUMMARIZING,
            "Summarizing",
            Color::Purple,
            StatusGroup::InProgress,
        ),
        (
            status::TRANSCRIBED,
            "Transcribed",
            Color::Gray,
            StatusGroup::Complete,
        ),
        (status::DONE, "Done", Color::Green, StatusGroup::Complete),
    ]
};

/// The Status choice for what a meeting is doing, in the words the apps and the server write:
/// `Recording`, `Saving the recording…`, `Transcribing: part 2 of 5`, `Summarising…`, `Done`,
/// `Failed: …`. `None` (nothing going on) is Not started.
pub fn status_of(progress: Option<&str>) -> &'static str {
    let Some(p) = progress.map(str::trim).filter(|p| !p.is_empty()) else {
        return status::NOT_STARTED;
    };
    let lower = p.to_ascii_lowercase();
    if lower.starts_with("failed") {
        status::FAILED
    } else if lower.starts_with("recording") {
        status::RECORDING
    } else if lower.starts_with("summaris") || lower.starts_with("summariz") {
        status::SUMMARIZING
    } else if lower.starts_with("transcribed") {
        status::TRANSCRIBED
    } else if lower == "done" || lower == "summarized" || lower == "summarised" {
        status::DONE
    } else if lower == "stopped" {
        status::NOT_STARTED
    } else {
        // Saving, uploading, waiting, transcribing.
        status::TRANSCRIBING
    }
}

/// Whether a Status choice means something is running (its progress is worth showing).
pub fn is_working(status: &str) -> bool {
    matches!(
        status,
        status::RECORDING | status::TRANSCRIBING | status::SUMMARIZING
    )
}

/// A person, from a name or an address as a calendar or a summary gives it: an address
/// becomes the email, and stands for the name too until a name is known (as Notion shows it).
pub fn person(name: Option<&str>, email: Option<&str>) -> Option<crate::database::Person> {
    let email = email
        .map(str::trim)
        .filter(|e| e.contains('@') && !e.contains(char::is_whitespace))
        .map(str::to_owned);
    let name = name.map(str::trim).filter(|n| !n.is_empty());
    // A name that is itself an address.
    let (name, email) = match (name, email) {
        (Some(n), None) if n.contains('@') && !n.contains(char::is_whitespace) => {
            (None, Some(n.to_owned()))
        }
        (n, e) => (n.map(str::to_owned), e),
    };
    let shown = name.clone().or_else(|| email.clone())?;
    Some(crate::database::Person {
        id: email.clone().unwrap_or_else(|| shown.clone()),
        name: shown,
        email,
        agent: false,
    })
}

/// The people in an Attendees text written before 1.6.4: `Ada, Sam <sam@x.org>, bo@y.org`.
pub fn people_from_text(text: &str) -> Vec<crate::database::Person> {
    let mut out: Vec<crate::database::Person> = Vec::new();
    for part in text.split([',', ';', '\n']) {
        let part = part.trim();
        let found = match part.split_once('<') {
            Some((name, rest)) => person(Some(name), Some(rest.trim_end_matches('>'))),
            None => person(Some(part), None),
        };
        if let Some(p) = found
            && !out.iter().any(|o| o.id.eq_ignore_ascii_case(&p.id))
        {
            out.push(p);
        }
    }
    out
}

/// Seconds, from a Duration written before 1.6.4 (`45 s`, `42 min`, `1 h 05 min`).
pub fn seconds_from_words(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut number: Option<f64> = None;
    let mut any = false;
    for word in text.split_whitespace() {
        if let Ok(n) = word.parse::<f64>() {
            number = Some(n);
            continue;
        }
        let n = number.take()?;
        total += n * match word.trim_end_matches('.') {
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600.0,
            "min" | "mins" | "m" | "minute" | "minutes" => 60.0,
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            _ => return None,
        };
        any = true;
    }
    (any && number.is_none()).then_some(total)
}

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

    #[test]
    fn old_durations_read_back() {
        for s in [12.0, 2520.0, 3900.0] {
            assert_eq!(seconds_from_words(&duration_words(s)), Some(s));
        }
        assert_eq!(seconds_from_words("soon"), None);
        assert_eq!(seconds_from_words("42"), None);
    }

    #[test]
    fn progress_becomes_a_status() {
        assert_eq!(status_of(None), status::NOT_STARTED);
        assert_eq!(status_of(Some("Recording")), status::RECORDING);
        assert_eq!(
            status_of(Some("Saving the recording…")),
            status::TRANSCRIBING
        );
        assert_eq!(
            status_of(Some("Transcribing: part 2 of 5")),
            status::TRANSCRIBING
        );
        assert_eq!(status_of(Some("Summarising…")), status::SUMMARIZING);
        assert_eq!(status_of(Some("Transcribed")), status::TRANSCRIBED);
        assert_eq!(status_of(Some("Done")), status::DONE);
        assert_eq!(status_of(Some("Failed: no audio")), status::FAILED);
    }

    #[test]
    fn attendees_text_becomes_people() {
        let p =
            people_from_text("Ada Lovelace, sam@example.org, Bo <bo@example.org>, sam@example.org");
        let ids: Vec<&str> = p.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["Ada Lovelace", "sam@example.org", "bo@example.org"]);
        assert_eq!(p[1].name, "sam@example.org");
        assert_eq!(p[2].name, "Bo");
        assert_eq!(p[2].email.as_deref(), Some("bo@example.org"));
    }
}
