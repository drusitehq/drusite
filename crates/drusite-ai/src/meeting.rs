// SPDX-License-Identifier: AGPL-3.0-or-later

//! A meeting, from audio to notes: the recording cut into parts at pauses, each part
//! transcribed in turn (with the end of the part before as context, so names carry over), then
//! a summary written from the transcript and the person's own notes.
//!
//! The server runs this as a job, keeping each part's words as they come so a restart or a
//! retry picks up where it stopped; an app runs it for a model kept on its device.

use std::collections::BTreeMap;
use std::time::Duration;

use drusite_audio::{Part, Parts, part_seconds_for};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use crate::chat::{ChatEvent, ChatRequest, ChatStream, Message};
use crate::error::AiError;
use crate::provider::Provider;
use crate::thoughts::Thoughts;
use crate::transcribe::{TranscribeRequest, max_part_bytes};

/// One turn of what was said.
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct Line {
    /// Seconds from the start of the recording, when the model gave times.
    pub at: Option<f64>,
    pub speaker: Option<String>,
    pub text: String,
}

/// What the summary model wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    /// A short title, when the model suggests one.
    pub title: Option<String>,
    pub paragraphs: Vec<String>,
    pub decisions: Vec<String>,
    pub actions: Vec<String>,
    /// The names of the people heard.
    pub attendees: Vec<String>,
}

/// Why transcribing stopped.
#[derive(Debug, thiserror::Error)]
pub enum MeetingError {
    #[error("{0}")]
    Audio(String),
    /// A part failed after its retries; the parts before it are kept.
    #[error("Part {} of the recording failed: {error}", index + 1)]
    Part { index: usize, error: AiError },
}

/// How transcribing is going: part `index` is done, of about `total` (when the recording's
/// length is known), with its words.
pub type OnPart<'a> = dyn FnMut(usize, Option<usize>, &[Line]) + Send + 'a;

/// Tries a call up to three times, waiting longer each time, and longer still when the provider
/// says to slow down. A refused key or an unknown model isn't retried.
async fn with_retries<T, F, Fut>(mut call: F) -> Result<T, AiError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, AiError>>,
{
    let waits = [2u64, 8, 30];
    let mut last = None;
    for (i, wait) in std::iter::once(0).chain(waits).enumerate() {
        if i > 0 {
            let wait = if matches!(last, Some(AiError::RateLimited(_))) {
                wait.max(30)
            } else {
                wait
            };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        match call().await {
            Ok(v) => return Ok(v),
            Err(
                e @ (AiError::Unauthorized(_)
                | AiError::NotFound(_)
                | AiError::Unsupported(_)
                | AiError::Invalid(_)),
            ) => return Err(e),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| AiError::Malformed("no answer".to_owned())))
}

fn lines_of(part_start: f64, t: crate::Transcript) -> Vec<Line> {
    if t.segments.is_empty() {
        let text = t.text.trim();
        if text.is_empty() {
            return Vec::new();
        }
        return vec![Line {
            at: Some(part_start),
            speaker: None,
            text: text.to_owned(),
        }];
    }
    t.segments
        .into_iter()
        .map(|s| Line {
            at: Some(part_start + s.start),
            speaker: s.speaker,
            text: s.text,
        })
        .collect()
}

/// The tail of what was said, as context for the next part.
fn tail(lines: &[Line]) -> Option<String> {
    let text: String = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let chars: Vec<char> = text.chars().collect();
    let from = chars.len().saturating_sub(200);
    let t: String = chars[from..].iter().collect();
    (!t.trim().is_empty()).then(|| t.trim().to_owned())
}

/// Parts with their media type, as they're read.
type PartIter = Box<dyn Iterator<Item = Result<(Part, String, Option<usize>), String>> + Send>;

/// The audio as parts: decoded and cut where it can be, or whole when it can't be decoded but is
/// small enough to send as it is.
fn parts(
    audio: Vec<u8>,
    extension: Option<String>,
    mime: String,
    max_bytes: usize,
) -> Result<PartIter, String> {
    let size = audio.len();
    // Kept only if it could be sent whole: a long recording isn't in memory twice.
    let whole = (size <= max_bytes).then(|| audio.clone());
    match Parts::new(audio, extension.as_deref(), part_seconds_for(max_bytes)) {
        Ok(p) => {
            let total = p.estimated_parts();
            Ok(Box::new(p.map(move |r| {
                r.map(|p| (p, "audio/wav".to_owned(), total))
                    .map_err(|e| e.to_string())
            })))
        }
        Err(e) => {
            let Some(audio) = whole else {
                return Err(format!(
                    "{e}. It's too big to send whole ({} MB; up to {} MB).",
                    size / (1024 * 1024),
                    max_bytes / (1024 * 1024)
                ));
            };
            // Not readable here, but the provider may read it: send it whole.
            let whole = Part {
                index: 0,
                start: 0.0,
                seconds: 0.0,
                loudness: 1.0,
                wav: audio,
            };
            Ok(Box::new(std::iter::once(Ok((whole, mime, Some(1))))))
        }
    }
}

/// What a transcription run found.
#[derive(Debug, Clone, Default)]
pub struct Transcribed {
    pub lines: Vec<Line>,
    /// No part had any sound in it: a muted or wrong microphone.
    pub silent: bool,
    pub seconds: f64,
}

/// The audio to transcribe, and how.
pub struct Recording {
    pub audio: Vec<u8>,
    /// The file's extension (`m4a`, `webm`), to tell its format.
    pub extension: Option<String>,
    pub mime: String,
    pub language: Option<String>,
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("bytes", &self.audio.len())
            .field("extension", &self.extension)
            .finish_non_exhaustive()
    }
}

/// Transcribes a recording part by part. `done` holds the words of parts already transcribed
/// (by an earlier run), which aren't sent again; `on_part` hears each part's words as they come.
pub async fn transcribe(
    provider: &Provider,
    model: &str,
    recording: Recording,
    done: &BTreeMap<usize, Vec<Line>>,
    on_part: &mut OnPart<'_>,
) -> Result<Transcribed, MeetingError> {
    let max = max_part_bytes(provider.kind());
    let Recording {
        audio,
        extension,
        mime,
        language,
    } = recording;
    // Decoding is work for a CPU: it runs on a thread of its own, a part ahead.
    let (send, mut receive) = tokio::sync::mpsc::channel(1);
    let reader = std::thread::spawn(move || match parts(audio, extension, mime, max) {
        Ok(iter) => {
            for part in iter {
                let stop = part.is_err();
                if send.blocking_send(part).is_err() || stop {
                    return None;
                }
            }
            None
        }
        Err(e) => Some(e),
    });
    let mut out = Transcribed {
        silent: true,
        ..Transcribed::default()
    };
    let mut count = 0;
    while let Some(next) = receive.recv().await {
        let (part, mime, total) = next.map_err(MeetingError::Audio)?;
        count += 1;
        // Never fewer than have been seen.
        let total = total.map(|t| t.max(part.index + 1));
        out.seconds = part.start + part.seconds;
        if let Some(lines) = done.get(&part.index) {
            out.silent = false;
            out.lines.extend(lines.iter().cloned());
            on_part(part.index, total, lines);
            continue;
        }
        if part.silent() {
            on_part(part.index, total, &[]);
            continue;
        }
        out.silent = false;
        let request = TranscribeRequest {
            model: model.to_owned(),
            file_name: format!(
                "part-{}.{}",
                part.index + 1,
                if mime == "audio/wav" { "wav" } else { "audio" }
            ),
            mime: mime.clone(),
            audio: part.wav,
            language: language.clone(),
            prompt: tail(&out.lines),
        };
        let t = with_retries(|| provider.transcribe(&request))
            .await
            .map_err(|error| MeetingError::Part {
                index: part.index,
                error,
            })?;
        let lines = lines_of(part.start, t);
        on_part(part.index, total, &lines);
        out.lines.extend(lines);
    }
    if let Ok(Some(e)) = reader.join() {
        return Err(MeetingError::Audio(e));
    }
    let _ = count;
    Ok(out)
}

/// What the summary model is asked to write, as JSON.
#[derive(Default)]
struct Written {
    title: Option<String>,
    summary: Vec<String>,
    decisions: Vec<String>,
    actions: Vec<String>,
    attendees: Vec<String>,
}

impl Written {
    /// The fields of a JSON object that is a summary, read as forgivingly as models write them:
    /// a list or one string (split into paragraphs or lines), `null` for none, and anything else
    /// (an `id`, the prompt echoed back) left out.
    fn of(object: &serde_json::Map<String, Value>) -> Self {
        let title = match object.get("title") {
            Some(Value::String(t)) => Some(t.clone()),
            _ => None,
        };
        Self {
            title,
            summary: list(object.get("summary"), "\n\n"),
            decisions: list(object.get("decisions"), "\n"),
            actions: list(object.get("actions"), "\n"),
            attendees: list(object.get("attendees"), "\n"),
        }
    }

    fn is_empty(&self) -> bool {
        self.summary.iter().all(|p| p.trim().is_empty())
            && self.decisions.is_empty()
            && self.actions.is_empty()
    }
}

/// A field that should be a list of strings: a list (its strings), one string (split at
/// `split`, each piece's bullet taken off), or nothing.
fn list(value: Option<&Value>, split: &str) -> Vec<String> {
    let unbullet = |s: &str| {
        s.trim()
            .trim_start_matches(['-', '*', '•'])
            .trim()
            .to_owned()
    };
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.as_str())
            .map(unbullet)
            .collect(),
        Some(Value::String(s)) => s.split(split).map(unbullet).collect(),
        _ => Vec::new(),
    }
}
/// The most transcript sent at once; longer ones are summarised in pieces first.
const PIECE_CHARS: usize = 48_000;

fn system(extra: Option<&str>) -> String {
    let mut s = "You write meeting notes from a transcript and the note-taker's own notes. Use \
                 only what's in them: no names, dates or numbers that aren't there. Write in the \
                 language of the meeting. Answer with JSON only, of this shape:\n\
                 {\"title\": \"a short title, 3 to 8 words\", \"summary\": [\"a short paragraph\", \
                 …], \"decisions\": [\"a decision\", …], \"actions\": [\"Name: what, by when\", \
                 …], \"attendees\": [\"a name\", …]}\n\
                 Two to four summary paragraphs. Decisions and actions may be empty lists. Put a \
                 person's name first in an action when one was said. Attendees are names heard, \
                 never \"Speaker 1\"."
        .to_owned();
    if let Some(e) = extra.map(str::trim).filter(|e| !e.is_empty()) {
        s.push_str("\nAlso: ");
        s.push_str(e);
    }
    s
}

/// The longest one answer of the summary model may take: a slow model on someone's own computer
/// writes for minutes.
const ANSWER_TIME: Duration = Duration::from_secs(10 * 60);
/// The longest silence once it has started to write.
const ANSWER_IDLE: Duration = Duration::from_secs(90);
/// The longest a whole summary may take, every part of a long meeting and every retry included.
/// Others' meetings wait for it.
const SUMMARY_TIME: Duration = Duration::from_secs(30 * 60);

fn too_slow() -> AiError {
    AiError::Network("The summary model didn't answer in time.".to_owned())
}

/// A chat, collected into one answer, unless it takes too long.
async fn collect_in_time(
    chat: impl Future<Output = Result<ChatStream, AiError>>,
) -> Result<String, AiError> {
    let end = Instant::now() + ANSWER_TIME;
    let late = |_| too_slow();
    let mut stream = timeout_at(end, chat).await.map_err(late)??;
    let mut text = String::new();
    loop {
        // Before its first words a model may think quietly for a while.
        let wait = if text.is_empty() {
            end
        } else {
            end.min(Instant::now() + ANSWER_IDLE)
        };
        match timeout_at(wait, stream.next()).await.map_err(late)? {
            Some(Ok(ChatEvent::Text(t))) => text.push_str(&t),
            Some(Ok(ChatEvent::Done { .. })) => return Ok(text),
            Some(Err(e)) => return Err(e),
            None => {
                return Err(AiError::Malformed("the answer stopped partway".to_owned()));
            }
        }
    }
}

/// The transcript as plain lines, for the summary.
pub fn as_text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|l| match &l.speaker {
            Some(s) => format!("{s}: {}", l.text.trim()),
            None => l.text.trim().to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn pieces(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut piece = String::new();
    for line in text.lines() {
        if piece.len() + line.len() > PIECE_CHARS && !piece.is_empty() {
            out.push(std::mem::take(&mut piece));
        }
        piece.push_str(line);
        piece.push('\n');
    }
    if !piece.trim().is_empty() {
        out.push(piece);
    }
    out
}

async fn ask(
    provider: &Provider,
    model: &str,
    max_tokens: u32,
    system: String,
    user: String,
) -> Result<String, AiError> {
    let request = ChatRequest {
        model: model.to_owned(),
        system: Some(system),
        messages: vec![Message::user(user)],
        max_tokens,
        temperature: None,
    };
    let reply = with_retries(|| collect_in_time(provider.chat(&request))).await?;
    let mut thoughts = Thoughts::default();
    let mut text = thoughts.push(&reply);
    text.push_str(&thoughts.finish());
    Ok(text)
}

/// The summary in a reply, wherever the model put it: in a code fence, after a preamble, or
/// inside an object of its own (`{"id": …, "query": …, "response": {…}}`), even as a string of
/// JSON. None if the reply holds no object with a summary's fields.
fn parse(reply: &str) -> Option<Written> {
    let from = reply.find('{')?;
    let to = reply.rfind('}')?;
    let value: Value = serde_json::from_str(reply.get(from..=to)?).ok()?;
    find(&value, 0)
}

/// Whether a reply is JSON (or holds an object of it), rather than prose: then it's a summary in
/// a shape not read, to ask for again, never words to keep. A bare list or `null` is JSON too.
fn json_like(reply: &str) -> bool {
    let body = reply
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    reply.contains('{') || serde_json::from_str::<Value>(body).is_ok()
}

/// The first object in `value` (it, or one inside it, a few levels down) with a summary's
/// fields.
fn find(value: &Value, depth: u8) -> Option<Written> {
    const FIELDS: [&str; 4] = ["summary", "title", "decisions", "actions"];
    if depth > 3 {
        return None;
    }
    match value {
        Value::Object(object) if FIELDS.iter().any(|f| object.contains_key(*f)) => {
            let written = Written::of(object);
            // `{"summary": {…}}`: the summary is one level down.
            match object.get("summary") {
                Some(inner @ Value::Object(_)) if written.is_empty() => find(inner, depth + 1),
                _ => Some(written),
            }
        }
        Value::Object(object) => object.values().find_map(|v| find(v, depth + 1)),
        Value::Array(items) => items.iter().find_map(|v| find(v, depth + 1)),
        Value::String(s) if s.trim_start().starts_with('{') => parse(s).filter(|_| depth < 3),
        _ => None,
    }
}

fn clean(list: Vec<String>, max: usize) -> Vec<String> {
    list.into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .take(max)
        .collect()
}

/// Writes the summary, decisions, action items and attendees from the transcript and notes. It
/// ends within half an hour, whatever the provider does.
pub async fn summarise(
    provider: &Provider,
    model: &str,
    max_tokens: u32,
    transcript: &str,
    notes: &str,
    extra: Option<&str>,
) -> Result<Summary, AiError> {
    let writing = write_summary(provider, model, max_tokens, transcript, notes, extra);
    tokio::time::timeout(SUMMARY_TIME, writing)
        .await
        .unwrap_or_else(|_| Err(too_slow()))
}

async fn write_summary(
    provider: &Provider,
    model: &str,
    max_tokens: u32,
    transcript: &str,
    notes: &str,
    extra: Option<&str>,
) -> Result<Summary, AiError> {
    // A long meeting is summarised in pieces first, then from those.
    let parts = pieces(transcript);
    let source = if parts.len() > 1 {
        let mut notes_so_far = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            let piece = ask(
                provider,
                model,
                max_tokens,
                "Summarise this part of a meeting transcript as plain bullet points: what was \
                 discussed, decided and who agreed to do what. Only what's in it."
                    .to_owned(),
                format!("Part {} of {}:\n{p}", i + 1, parts.len()),
            )
            .await?;
            notes_so_far.push(piece);
        }
        format!(
            "(The transcript was long; these are notes on each part of it, in order.)\n\n{}",
            notes_so_far.join("\n\n")
        )
    } else {
        transcript.to_owned()
    };
    let mut user = format!("Transcript:\n{source}");
    if !notes.trim().is_empty() {
        user.push_str("\n\nThe note-taker's own notes:\n");
        user.push_str(notes.trim());
    }
    // A reply in JSON that isn't a summary (cut off, say, or in another shape) is asked for once
    // more: models vary from one answer to the next. Written into the page as it is, it would be
    // the raw JSON (DRU-25).
    let mut written = None;
    let mut reply = String::new();
    for _ in 0..2 {
        reply = ask(provider, model, max_tokens, system(extra), user.clone()).await?;
        written = parse(&reply).filter(|w| !w.is_empty());
        if written.is_some() || !json_like(&reply) {
            break;
        }
    }
    let written = match written {
        Some(w) => w,
        // A model that ignored the shape and wrote prose still wrote a summary.
        None if !json_like(&reply) => Written {
            summary: reply
                .split("\n\n")
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
            ..Written::default()
        },
        None => {
            return Err(AiError::Malformed(
                "its summary wasn't in the shape asked for, twice. Try again, or choose another \
                 model for summaries."
                    .to_owned(),
            ));
        }
    };
    Ok(Summary {
        title: written
            .title
            .map(|t| t.trim().trim_matches('"').to_owned())
            .filter(|t| !t.is_empty() && t.chars().count() <= 120),
        paragraphs: clean(written.summary, 8),
        decisions: clean(written.decisions, 30),
        actions: clean(written.actions, 50),
        attendees: clean(written.attendees, 30)
            .into_iter()
            .filter(|a| !a.to_ascii_lowercase().starts_with("speaker"))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use futures_util::stream;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_model_that_never_finishes_is_given_up_on() {
        let open = |s: ChatStream| async { Ok(s) };
        let said = |t: &str| Ok(ChatEvent::Text(t.to_owned()));
        let start = Instant::now();
        // It takes the request and says nothing.
        let quiet = collect_in_time(std::future::pending()).await;
        assert!(matches!(quiet, Err(AiError::Network(_))), "{quiet:?}");
        assert_eq!(start.elapsed(), ANSWER_TIME);
        let quiet = collect_in_time(open(stream::pending().boxed())).await;
        assert!(quiet.is_err());
        // It starts, then stops.
        let start = Instant::now();
        let stuck = stream::iter([said("We met")]).chain(stream::pending());
        assert!(collect_in_time(open(stuck.boxed())).await.is_err());
        assert_eq!(start.elapsed(), ANSWER_IDLE);
        // It goes on forever, a word at a time.
        let start = Instant::now();
        let endless = stream::unfold((), |()| async {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Some((Ok(ChatEvent::Text("and ".to_owned())), ()))
        });
        assert!(collect_in_time(open(endless.boxed())).await.is_err());
        assert_eq!(start.elapsed(), ANSWER_TIME);
        // A slow one that thinks for minutes and then writes is fine.
        let slow = stream::once(async {
            tokio::time::sleep(Duration::from_secs(8 * 60)).await;
            Ok(ChatEvent::Text("Notes".to_owned()))
        })
        .chain(stream::iter([Ok(ChatEvent::Done {
            stop: None,
            usage: crate::Usage::default(),
        })]));
        assert_eq!(collect_in_time(open(slow.boxed())).await.unwrap(), "Notes");
    }

    #[test]
    fn replies_are_read_wherever_the_json_is() {
        let w = parse(
            "Sure! ```json\n{\"title\": \"Q1 budget\", \"summary\": [\"We met.\"], \"actions\": [\"Sam: draft\"]}\n```",
        )
        .unwrap_or_default();
        assert_eq!(w.title.as_deref(), Some("Q1 budget"));
        assert_eq!(w.actions, ["Sam: draft"]);
        assert!(parse("no json here").is_none());
    }

    /// DRU-25: a reasoning model answered with the summary inside an object of its own, its
    /// summary one string, and the whole reply was written into the page as it was.
    #[test]
    fn a_summary_is_found_in_other_shapes_and_never_kept_as_json() {
        let w = parse(
            r#"{"id": "req-7", "query": "Summarize the meeting", "response": {"title": "Standup", "summary": "We shipped 0.11.3.\n\nNext is DRU-23.", "decisions": null, "actions": "- Sam: tag the release\n- Ana: review"}}"#,
        )
        .unwrap();
        assert_eq!(w.title.as_deref(), Some("Standup"));
        assert_eq!(w.summary, ["We shipped 0.11.3.", "Next is DRU-23."]);
        assert!(w.decisions.is_empty());
        assert_eq!(w.actions, ["Sam: tag the release", "Ana: review"]);
        // A summary as a string of JSON, inside another object.
        let w = parse(r#"{"id": 1, "output": "{\"summary\": [\"Short.\"]}"}"#).unwrap();
        assert_eq!(w.summary, ["Short."]);
        // One level down, under "summary".
        let w = parse(r#"{"summary": {"summary": ["Nested."], "title": "T"}}"#).unwrap();
        assert_eq!(w.summary, ["Nested."]);
        // An object with no summary in it, or one cut off, isn't one.
        assert!(parse(r#"{"id": "x", "query": "y"}"#).is_none());
        assert!(parse(r#"{"title": "Cut", "summary": ["We met and"#).is_none());
        assert!(parse(r#"{"id": "x"}"#).filter(|w| !w.is_empty()).is_none());
    }

    /// Any JSON is asked for again rather than kept as prose; only prose is kept as it is.
    #[test]
    fn json_of_any_shape_is_not_prose() {
        for reply in [
            r#"["We shipped it"]"#,
            "null",
            "42",
            "```json\n[\"a\"]\n```",
            r#"{"x": 1}"#,
        ] {
            assert!(json_like(reply), "{reply}");
        }
        for reply in ["We shipped it.\n\nNext: docs.", "Summary: [draft] done"] {
            assert!(!json_like(reply), "{reply}");
        }
    }

    #[test]
    fn long_transcripts_come_in_pieces_and_tails_carry_names() {
        let line = "Speaker 1: ".to_owned() + &"words ".repeat(100);
        let text = std::iter::repeat_n(line.as_str(), 200)
            .collect::<Vec<_>>()
            .join("\n");
        let p = pieces(&text);
        assert!(p.len() > 1);
        assert!(p.iter().all(|x| x.len() <= PIECE_CHARS + line.len() + 1));
        let lines = vec![Line {
            at: None,
            speaker: None,
            text: "We spoke to Anneliese Okonkwo-Barrington about it.".to_owned(),
        }];
        assert!(
            tail(&lines)
                .unwrap_or_default()
                .contains("Okonkwo-Barrington")
        );
        assert_eq!(
            as_text(&[Line {
                at: Some(1.0),
                speaker: Some("A".into()),
                text: " hi ".into()
            }]),
            "A: hi"
        );
    }
}
