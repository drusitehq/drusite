// SPDX-License-Identifier: AGPL-3.0-or-later

//! A meeting's page: three tabs, Summary, Notes and Transcript, each a
//! [`BlockKind::MeetingSection`] holding the blocks after it indented one deeper.
//!
//! [`blank`] is a new meeting's page. Each recording goes at the end of the Transcript tab
//! ([`add_audio`]), and its transcript right under it ([`fill_transcript`]): transcribing a
//! recording again replaces only its own lines. [`fill_summary`] replaces the Summary tab, when
//! the person asks for a summary. The Notes tab, which is the person's own, is never touched. A
//! tab that was deleted comes back at the end. ([`fill`], both at once, is how meetings were
//! made before 0.7.4.)
//!
//! [`columns`] are the meetings database's properties, and the functions after it write a
//! meeting's row: its status and progress, duration, attendees and event. [`upgrade`] turns a
//! meetings database made before 0.7.4 (all text) into these types.

use drusite_model::{Block, BlockKind, HeadingLevel, Marks, MeetingPart, Span};

use crate::merge::{Wanted, apply};
use crate::{Page, Result};

/// What a summary says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub paragraphs: Vec<String>,
    pub decisions: Vec<String>,
    pub actions: Vec<String>,
}

/// One turn of the transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Seconds from the start of the recording; none when the model gave no times.
    pub at: Option<f64>,
    pub speaker: Option<String>,
    pub text: String,
}

/// What goes into a meeting's page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Content {
    pub summary: Summary,
    pub transcript: Vec<Line>,
    /// "Transcribed by X · Summarised by Y".
    pub footer: Option<String>,
    /// Said in the Summary tab instead of a summary (no speech was heard, say).
    pub message: Option<String>,
}

fn section(part: MeetingPart) -> Wanted {
    Wanted {
        style: None,
        id: None,
        kind: BlockKind::MeetingSection { part },
        indent: 0,
        spans: Vec::new(),
    }
}

fn block(kind: BlockKind, spans: Vec<Span>) -> Wanted {
    Wanted {
        style: None,
        id: None,
        kind,
        indent: 1,
        spans,
    }
}

fn para(text: &str) -> Wanted {
    block(BlockKind::Paragraph, vec![Span::plain(text)])
}

/// `mm:ss`, or `h:mm:ss` from an hour on.
pub fn clock(seconds: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = seconds.max(0.0).round() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// A new meeting's tabs: an empty Summary, a line to write notes on, and an empty Transcript.
pub fn blank() -> Vec<Wanted> {
    vec![
        section(MeetingPart::Summary),
        para(""),
        section(MeetingPart::Notes),
        para(""),
        section(MeetingPart::Transcript),
        para(""),
    ]
}

fn summary_blocks(content: &Content) -> Vec<Wanted> {
    let mut out = Vec::new();
    if let Some(m) = &content.message {
        out.push(para(m));
    }
    let s = &content.summary;
    for p in &s.paragraphs {
        out.push(para(p));
    }
    let heading = |t: &str| {
        block(
            BlockKind::Heading {
                level: HeadingLevel::H3,
            },
            vec![Span::plain(t)],
        )
    };
    if !s.decisions.is_empty() {
        out.push(heading("Decisions"));
        out.extend(
            s.decisions
                .iter()
                .map(|d| block(BlockKind::Bulleted, vec![Span::plain(d)])),
        );
    }
    if !s.actions.is_empty() {
        out.push(heading("Action items"));
        out.extend(
            s.actions
                .iter()
                .map(|a| block(BlockKind::Todo { checked: false }, vec![Span::plain(a)])),
        );
    }
    if let Some(f) = &content.footer {
        out.push(block(
            BlockKind::Paragraph,
            vec![Span {
                text: f.clone(),
                marks: Marks {
                    italic: true,
                    ..Marks::default()
                },
            }],
        ));
    }
    if out.is_empty() {
        out.push(para(""));
    }
    out
}

fn transcript_blocks(content: &Content) -> Vec<Wanted> {
    let mut out: Vec<Wanted> = content
        .transcript
        .iter()
        .filter(|l| !l.text.trim().is_empty())
        .map(|l| {
            let mut spans = Vec::new();
            if let Some(at) = l.at {
                spans.push(Span {
                    text: clock(at),
                    marks: Marks {
                        code: true,
                        ..Marks::default()
                    },
                });
                spans.push(Span::plain(" "));
            }
            if let Some(who) = &l.speaker {
                spans.push(Span {
                    text: who.clone(),
                    marks: Marks {
                        bold: true,
                        ..Marks::default()
                    },
                });
                spans.push(Span::plain(": "));
            }
            spans.push(Span::plain(l.text.trim()));
            block(BlockKind::Paragraph, spans)
        })
        .collect();
    if out.is_empty() {
        out.push(para(""));
    }
    out
}

/// The blocks of each tab, by where they are in `blocks`: `(part, header index, children)`.
fn tabs(blocks: &[Block]) -> Vec<(MeetingPart, usize, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        if let BlockKind::MeetingSection { part } = b.kind {
            let mut end = i + 1;
            while end < blocks.len() && blocks[end].indent > b.indent {
                end += 1;
            }
            out.push((part, i, i + 1..end));
        }
    }
    out
}

fn keep(b: &Block) -> Wanted {
    Wanted {
        style: None,
        id: Some(b.id),
        kind: b.kind.clone(),
        indent: b.indent,
        spans: b.spans.clone(),
    }
}

/// Puts `content` in the Summary and Transcript tabs of `page`. The audio blocks at the top of
/// the transcript stay; the Notes tab and anything outside the tabs stay as they are.
pub fn fill(page: &mut Page, content: &Content) -> Result<()> {
    let blocks = page.blocks()?;
    let found = tabs(&blocks);
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut done = [false; 3];
    let mut i = 0;
    while i < blocks.len() {
        let Some((part, _, children)) = found.iter().find(|(_, at, _)| *at == i) else {
            wanted.push(keep(&blocks[i]));
            i += 1;
            continue;
        };
        wanted.push(keep(&blocks[i]));
        let slot = MeetingPart::ALL.iter().position(|p| p == part).unwrap_or(0);
        if done[slot] {
            // A second tab of the same kind: left as it is.
            wanted.extend(blocks[children.clone()].iter().map(keep));
        } else {
            done[slot] = true;
            match part {
                MeetingPart::Notes => wanted.extend(blocks[children.clone()].iter().map(keep)),
                MeetingPart::Summary => wanted.extend(summary_blocks(content)),
                MeetingPart::Transcript => {
                    wanted.extend(
                        blocks[children.clone()]
                            .iter()
                            .filter(|b| {
                                b.indent == 1 && matches!(b.kind, BlockKind::Attachment { .. })
                            })
                            .map(keep),
                    );
                    wanted.extend(transcript_blocks(content));
                }
            }
        }
        i = children.end;
    }
    for (slot, part) in MeetingPart::ALL.into_iter().enumerate() {
        if done[slot] {
            continue;
        }
        wanted.push(section(part));
        match part {
            MeetingPart::Summary => wanted.extend(summary_blocks(content)),
            MeetingPart::Notes => wanted.push(para("")),
            MeetingPart::Transcript => wanted.extend(transcript_blocks(content)),
        }
    }
    apply(page, &wanted)
}

/// What was written in the Notes tab, as plain text, for the summary to go by.
pub fn notes(page: &Page) -> Result<String> {
    let blocks = page.blocks()?;
    Ok(tabs(&blocks)
        .into_iter()
        .filter(|(p, _, _)| *p == MeetingPart::Notes)
        .flat_map(|(_, _, children)| blocks[children].iter().map(Block::text).collect::<Vec<_>>())
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Adds a recording at the end of the Transcript tab (or of a new Transcript tab, if there's
/// none), where its transcript will go under it. An empty line left alone in the tab goes: the
/// audio takes its place.
pub fn add_audio(page: &mut Page, audio: BlockKind) -> Result<()> {
    let blocks = page.blocks()?;
    let found = tabs(&blocks);
    let mut wanted: Vec<Wanted> = blocks.iter().map(keep).collect();
    let audio = block(audio, Vec::new());
    match found.iter().find(|(p, _, _)| *p == MeetingPart::Transcript) {
        Some((_, _, children)) => {
            let only_empty = children.len() == 1
                && blocks[children.start].text().is_empty()
                && blocks[children.start].kind == BlockKind::Paragraph;
            if only_empty {
                wanted[children.start] = audio;
            } else {
                wanted.insert(children.end, audio);
            }
        }
        None => {
            wanted.push(section(MeetingPart::Transcript));
            wanted.push(audio);
        }
    }
    apply(page, &wanted)
}

fn is_audio(b: &Block) -> bool {
    matches!(&b.kind, BlockKind::Attachment { mime, .. } if mime.starts_with("audio/") || mime.starts_with("video/"))
}

fn blob_of(b: &Block) -> Option<&str> {
    match &b.kind {
        BlockKind::Attachment { blob, .. } => Some(blob),
        _ => None,
    }
}

fn italic(text: &str) -> Wanted {
    block(
        BlockKind::Paragraph,
        vec![Span {
            text: text.to_owned(),
            marks: Marks {
                italic: true,
                ..Marks::default()
            },
        }],
    )
}

/// What one recording's transcription gives its place in the Transcript tab.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Transcript {
    pub lines: Vec<Line>,
    /// "Transcribed by X".
    pub footer: Option<String>,
    /// Said instead of a transcript (no speech was heard, say).
    pub message: Option<String>,
}

fn transcript_part(t: &Transcript) -> Vec<Wanted> {
    let mut out = Vec::new();
    if let Some(m) = &t.message {
        out.push(para(m));
    }
    out.extend(
        transcript_blocks(&Content {
            transcript: t.lines.clone(),
            ..Content::default()
        })
        .into_iter()
        .filter(|w| !w.spans.iter().all(|s| s.text.is_empty())),
    );
    if let Some(f) = &t.footer {
        out.push(italic(f));
    }
    out
}

/// Puts a recording's transcript under it in the Transcript tab, in place of what was there
/// (the lines up to the next recording). A recording that isn't in the tab any more (deleted
/// while it was transcribed) has its transcript put at the end of the tab.
pub fn fill_transcript(page: &mut Page, blob: &str, t: &Transcript) -> Result<()> {
    let blocks = page.blocks()?;
    let found = tabs(&blocks);
    let mut wanted: Vec<Wanted> = Vec::new();
    let new = transcript_part(t);
    let tab = found.iter().find(|(p, _, _)| *p == MeetingPart::Transcript);
    let Some((_, _, children)) = tab else {
        wanted.extend(blocks.iter().map(keep));
        wanted.push(section(MeetingPart::Transcript));
        wanted.extend(new);
        return apply(page, &wanted);
    };
    let at = children
        .clone()
        .find(|&i| blocks[i].indent == 1 && blob_of(&blocks[i]) == Some(blob));
    let mut i = 0;
    while i < blocks.len() {
        wanted.push(keep(&blocks[i]));
        if Some(i) == at {
            // Its old lines, up to the next recording or the end of the tab, go.
            let mut j = i + 1;
            while j < children.end && !(blocks[j].indent == 1 && is_audio(&blocks[j])) {
                j += 1;
            }
            wanted.extend(new.clone());
            i = j;
            continue;
        }
        if at.is_none() && i + 1 == children.end {
            // Under nothing: at the end, an empty line there giving way.
            if blocks[i].kind == BlockKind::Paragraph && blocks[i].text().is_empty() {
                wanted.pop();
            }
            wanted.extend(new.clone());
        }
        i += 1;
    }
    apply(page, &wanted)
}

/// Puts a summary in the Summary tab, in place of what was there (a summary made before, or the
/// person's edits to it). `footer` is "Summarized by Y"; `message` is said instead of a summary.
pub fn fill_summary(
    page: &mut Page,
    summary: &Summary,
    footer: Option<String>,
    message: Option<String>,
) -> Result<()> {
    let blocks = page.blocks()?;
    let found = tabs(&blocks);
    let new = summary_blocks(&Content {
        summary: summary.clone(),
        footer,
        message,
        ..Content::default()
    });
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut done = false;
    let mut i = 0;
    while i < blocks.len() {
        if !done
            && let Some((_, _, children)) = found
                .iter()
                .find(|(p, at, _)| *at == i && *p == MeetingPart::Summary)
        {
            wanted.push(keep(&blocks[i]));
            wanted.extend(new.clone());
            done = true;
            i = children.end;
            continue;
        }
        wanted.push(keep(&blocks[i]));
        i += 1;
    }
    if !done {
        // The Summary tab comes first, as on a new meeting.
        let first = found.first().map_or(wanted.len(), |(_, at, _)| *at);
        let mut head = vec![section(MeetingPart::Summary)];
        head.extend(new);
        wanted.splice(first..first, head);
    }
    apply(page, &wanted)
}

/// The text of a tab's blocks, one line each, without empty ones.
fn tab_text(page: &Page, part: MeetingPart) -> Result<String> {
    let blocks = page.blocks()?;
    Ok(tabs(&blocks)
        .into_iter()
        .filter(|(p, _, _)| *p == part)
        .flat_map(|(_, _, children)| {
            blocks[children]
                .iter()
                .filter(|b| !matches!(b.kind, BlockKind::Attachment { .. }))
                .filter(|b| {
                    // The "Transcribed by" lines are the app's, not the meeting's.
                    !(b.spans.len() == 1
                        && b.spans[0].marks.italic
                        && b.text().starts_with("Transcribed by "))
                })
                .map(Block::text)
                .collect::<Vec<_>>()
        })
        .filter(|t| !t.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The Transcript tab's words, for a summary to go by.
pub fn transcript(page: &Page) -> Result<String> {
    tab_text(page, MeetingPart::Transcript)
}

/// Whether the Summary tab has anything written in it.
pub fn has_summary(page: &Page) -> Result<bool> {
    Ok(!tab_text(page, MeetingPart::Summary)?.is_empty())
}

/// Whether a recording in the Transcript tab has a transcript under it already.
pub fn transcribed(page: &Page, blob: &str) -> Result<bool> {
    let blocks = page.blocks()?;
    for (part, _, children) in tabs(&blocks) {
        if part != MeetingPart::Transcript {
            continue;
        }
        let Some(at) = children
            .clone()
            .find(|&i| blocks[i].indent == 1 && blob_of(&blocks[i]) == Some(blob))
        else {
            continue;
        };
        return Ok(blocks[at + 1..children.end]
            .iter()
            .take_while(|b| !(b.indent == 1 && is_audio(b)))
            .any(|b| !b.text().trim().is_empty()));
    }
    Ok(false)
}

/// The recordings in the Transcript tab, in order: `(blob, name, mime)`.
pub fn recordings(page: &Page) -> Result<Vec<(String, String, String)>> {
    let blocks = page.blocks()?;
    Ok(tabs(&blocks)
        .into_iter()
        .filter(|(p, _, _)| *p == MeetingPart::Transcript)
        .flat_map(|(_, _, children)| {
            blocks[children]
                .iter()
                .filter(|b| is_audio(b))
                .filter_map(|b| match &b.kind {
                    BlockKind::Attachment {
                        blob, name, mime, ..
                    } => Some((blob.clone(), name.clone(), mime.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .collect())
}

// ---- The meetings database's row ----

use drusite_model::PageId;
use drusite_model::database::{
    NumberFormat, Person, PropertyDef, PropertyKind, SelectOption, Value,
};
use drusite_model::meeting::{
    ATTENDEES_COLUMN, CALL_COLUMN, DURATION_COLUMN, EVENT_COLUMN, PROGRESS_PROPERTY,
    STATUS_CHOICES, STATUS_COLUMN, status_of,
};

use crate::Workspace;

/// The Status column's choices, with their fixed IDs.
pub fn status_options() -> Vec<SelectOption> {
    STATUS_CHOICES
        .iter()
        .enumerate()
        .map(|(i, (id, name, color, group))| SelectOption {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            color: *color,
            group: Some(*group),
            #[allow(clippy::cast_precision_loss)]
            position: i as f64,
        })
        .collect()
}

fn column(id: &str, name: &str, kind: PropertyKind, position: f64) -> PropertyDef {
    PropertyDef {
        id: id.to_owned(),
        name: name.to_owned(),
        options: if matches!(kind, PropertyKind::Status) {
            status_options()
        } else {
            Vec::new()
        },
        kind,
        position,
        description: None,
    }
}

/// The meetings database's properties after its title and date: Attendees, Duration, Status and
/// Event (fixed IDs, which the apps and the server find them by).
pub fn columns() -> Vec<PropertyDef> {
    vec![
        column(ATTENDEES_COLUMN, "Attendees", PropertyKind::People, 2.0),
        column(
            DURATION_COLUMN,
            "Duration",
            PropertyKind::Number {
                format: NumberFormat::Duration,
            },
            3.0,
        ),
        column(STATUS_COLUMN, "Status", PropertyKind::Status, 4.0),
        column(EVENT_COLUMN, "Event", PropertyKind::Url, 5.0),
    ]
}

/// What a property of the meetings database should be, by its ID.
fn wanted(id: &str) -> Option<PropertyDef> {
    columns().into_iter().find(|c| c.id == id)
}

/// Turns a meetings database made before 0.7.4, whose Attendees, Duration, Status and Event are
/// text, into their types, each row's value read over: names and addresses become people, `42
/// min` a number of seconds, the status's words its choice (and the page's progress), and the
/// event's `Title · https://…` its link. Properties renamed or added by the person stay as they
/// are; one of these deleted isn't brought back. Every device can run it at once: they write the
/// same. Returns whether anything changed.
pub fn upgrade(w: &mut Workspace, db: PageId) -> Result<bool> {
    let schema = w.schema(db)?;
    let mut changed = false;
    for old in &schema.properties {
        let Some(mut new) = wanted(&old.id) else {
            continue;
        };
        if !matches!(old.kind, PropertyKind::Text) {
            // Typed already: only the status's own choices are made sure of.
            if old.id == STATUS_COLUMN && matches!(old.kind, PropertyKind::Status) {
                for o in status_options() {
                    if !old.options.iter().any(|x| x.id == o.id) {
                        w.put_option(db, STATUS_COLUMN, &o)?;
                        changed = true;
                    }
                }
            }
            continue;
        }
        // The person's name and place for it stay.
        new.name.clone_from(&old.name);
        new.position = old.position;
        new.description.clone_from(&old.description);
        let mut values = Vec::new();
        for row in w.rows(db)? {
            if let Some(Value::Text(t)) = w.row(row, &schema)?.values.remove(&old.id) {
                values.push((row, t));
            }
        }
        w.put_property(db, &new)?;
        for (row, text) in values {
            match old.id.as_str() {
                ATTENDEES_COLUMN => {
                    let people = drusite_model::meeting::people_from_text(&text);
                    w.set_value(
                        row,
                        ATTENDEES_COLUMN,
                        (!people.is_empty()).then_some(&Value::People(people)),
                    )?;
                }
                DURATION_COLUMN => {
                    let seconds = drusite_model::meeting::seconds_from_words(&text);
                    w.set_value(row, DURATION_COLUMN, seconds.map(Value::Number).as_ref())?;
                }
                STATUS_COLUMN => {
                    set_progress_on(w, row, Some(&text))?;
                }
                EVENT_COLUMN => {
                    let link = text
                        .split_whitespace()
                        .find(|w| w.starts_with("https://") || w.starts_with("http://"))
                        .map(|l| Value::Url(l.to_owned()));
                    w.set_value(row, EVENT_COLUMN, link.as_ref())?;
                }
                _ => {}
            }
        }
        changed = true;
    }
    Ok(changed)
}

/// The meetings database a row is in, upgraded first if it's from before 0.7.4.
fn database(w: &mut Workspace, page: PageId) -> Result<Option<PageId>> {
    let Some(db) = w.database_of(page) else {
        return Ok(None);
    };
    let schema = w.schema(db)?;
    if schema
        .property(STATUS_COLUMN)
        .is_some_and(|p| matches!(p.kind, PropertyKind::Text))
    {
        upgrade(w, db)?;
    }
    Ok(Some(db))
}

fn kind_of(w: &Workspace, db: PageId, id: &str) -> Result<Option<PropertyKind>> {
    Ok(w.schema(db)?.property(id).map(|p| p.kind.clone()))
}

fn set_progress_on(w: &mut Workspace, page: PageId, progress: Option<&str>) -> Result<()> {
    let progress = progress.map(str::trim).filter(|p| !p.is_empty());
    let status = status_of(progress);
    w.set_value(page, STATUS_COLUMN, Some(&Value::Status(status.to_owned())))?;
    // The words are worth keeping only while it runs, or when it failed.
    let keep = drusite_model::meeting::is_working(status)
        || status == drusite_model::meeting::status::FAILED;
    let text = progress
        .filter(|_| keep)
        .map(|p| drusite_model::PropertyValue::Text(p.chars().take(300).collect()));
    w.set_property(page, PROGRESS_PROPERTY, text.as_ref())
}

/// Writes what a meeting is doing: its row's Status (the choice its words say) and the page's
/// progress (the words, while something runs or when it failed). `None` is nothing going on.
/// Nothing is written for a page that isn't a row of a database with a Status.
pub fn set_progress(w: &mut Workspace, page: PageId, progress: Option<&str>) -> Result<()> {
    let Some(db) = database(w, page)? else {
        return Ok(());
    };
    match kind_of(w, db, STATUS_COLUMN)? {
        Some(PropertyKind::Status) => set_progress_on(w, page, progress),
        _ => Ok(()),
    }
}

/// What a meeting is doing, in words: its progress, else its status's name.
pub fn progress(w: &Workspace, page: PageId) -> Result<Option<String>> {
    let words = w
        .properties(page)?
        .into_iter()
        .find(|p| p.name == PROGRESS_PROPERTY)
        .and_then(|p| match p.value {
            drusite_model::PropertyValue::Text(t) => Some(t),
            _ => None,
        });
    Ok(words)
}

/// Sets how long a meeting's recordings are, in seconds.
pub fn set_duration(w: &mut Workspace, page: PageId, seconds: f64) -> Result<()> {
    let Some(db) = database(w, page)? else {
        return Ok(());
    };
    if seconds <= 0.0 {
        return Ok(());
    }
    match kind_of(w, db, DURATION_COLUMN)? {
        Some(PropertyKind::Number { .. }) => {
            w.set_value(page, DURATION_COLUMN, Some(&Value::Number(seconds.round())))
        }
        _ => Ok(()),
    }
}

/// A meeting's attendees.
pub fn attendees(w: &Workspace, page: PageId) -> Result<Vec<Person>> {
    let Some(db) = w.database_of(page) else {
        return Ok(Vec::new());
    };
    let schema = w.schema(db)?;
    Ok(
        match w.row(page, &schema)?.values.remove(ATTENDEES_COLUMN) {
            Some(Value::People(p)) => p,
            _ => Vec::new(),
        },
    )
}

/// Sets a meeting's attendees (as its calendar event lists them).
pub fn set_attendees(w: &mut Workspace, page: PageId, people: &[Person]) -> Result<()> {
    let Some(db) = database(w, page)? else {
        return Ok(());
    };
    if !matches!(
        kind_of(w, db, ATTENDEES_COLUMN)?,
        Some(PropertyKind::People)
    ) {
        return Ok(());
    }
    let value = (!people.is_empty()).then(|| Value::People(people.to_vec()));
    w.set_value(page, ATTENDEES_COLUMN, value.as_ref())
}

/// The names a summary heard, as attendees: only when there are none yet (a calendar's list is
/// better than names heard).
pub fn heard_attendees(w: &mut Workspace, page: PageId, names: &[String]) -> Result<()> {
    if names.is_empty() || !attendees(w, page)?.is_empty() {
        return Ok(());
    }
    let mut people: Vec<Person> = Vec::new();
    for n in names {
        if let Some(p) = drusite_model::meeting::person(Some(n), None)
            && !people.iter().any(|o| o.id == p.id)
        {
            people.push(p);
        }
    }
    set_attendees(w, page, &people)
}

/// Sets a meeting's event: its link, and its video call when that's another address (the Video
/// call column is made the first time it's needed).
pub fn set_event(
    w: &mut Workspace,
    page: PageId,
    link: Option<&str>,
    call: Option<&str>,
) -> Result<()> {
    let Some(db) = database(w, page)? else {
        return Ok(());
    };
    let link = link.or(call);
    let call = call.filter(|c| Some(*c) != link);
    let schema = w.schema(db)?;
    let last = schema
        .properties
        .iter()
        .map(|p| p.position)
        .fold(0.0, f64::max);
    if schema.property(EVENT_COLUMN).is_none() {
        w.put_property(
            db,
            &column(EVENT_COLUMN, "Event", PropertyKind::Url, last + 1.0),
        )?;
    }
    if call.is_some() && schema.property(CALL_COLUMN).is_none() {
        w.put_property(
            db,
            &column(CALL_COLUMN, "Video call", PropertyKind::Url, last + 2.0),
        )?;
    }
    if matches!(kind_of(w, db, EVENT_COLUMN)?, Some(PropertyKind::Url)) {
        w.set_value(
            page,
            EVENT_COLUMN,
            link.map(|l| Value::Url(l.to_owned())).as_ref(),
        )?;
    }
    if let Some(c) = call
        && matches!(kind_of(w, db, CALL_COLUMN)?, Some(PropertyKind::Url))
    {
        w.set_value(page, CALL_COLUMN, Some(&Value::Url(c.to_owned())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn page_with(wanted: &[Wanted]) -> Page {
        let mut page = Page::create().unwrap();
        apply(&mut page, wanted).unwrap();
        page
    }

    fn shape(page: &Page) -> Vec<(String, u8, String)> {
        page.blocks()
            .unwrap()
            .iter()
            .map(|b| {
                let kind = match &b.kind {
                    BlockKind::MeetingSection { part } => format!("tab:{}", part.name()),
                    other => other.name().to_owned(),
                };
                (kind, b.indent, b.text())
            })
            .collect()
    }

    #[test]
    fn a_summary_and_transcript_fill_their_tabs_and_notes_stay() {
        let mut page = page_with(&blank());
        add_audio(
            &mut page,
            BlockKind::Attachment {
                blob: "a".repeat(64),
                name: "meeting.m4a".into(),
                mime: "audio/mp4".into(),
                size: 1000,
                sealed: None,
            },
        )
        .unwrap();
        // Notes written during the meeting.
        let mut blocks: Vec<Wanted> = page.blocks().unwrap().iter().map(keep).collect();
        let notes_line = blocks
            .iter()
            .position(|w| {
                matches!(
                    w.kind,
                    BlockKind::MeetingSection {
                        part: MeetingPart::Notes
                    }
                )
            })
            .unwrap()
            + 1;
        blocks[notes_line].spans = vec![Span::plain("Ask about the budget")];
        apply(&mut page, &blocks).unwrap();
        assert_eq!(notes(&page).unwrap(), "Ask about the budget");

        let content = Content {
            summary: Summary {
                paragraphs: vec!["The team reviewed Q1.".into()],
                decisions: vec!["Hire two people.".into()],
                actions: vec!["Sam: send the draft by Friday".into()],
            },
            transcript: vec![
                Line {
                    at: Some(0.0),
                    speaker: Some("Speaker 1".into()),
                    text: "Shall we start?".into(),
                },
                Line {
                    at: Some(3723.0),
                    speaker: None,
                    text: "Done.".into(),
                },
            ],
            footer: Some("Transcribed by W · Summarised by C".into()),
            message: None,
        };
        fill(&mut page, &content).unwrap();
        let s = shape(&page);
        let texts: Vec<(&str, u8, &str)> = s
            .iter()
            .map(|(k, i, t)| (k.as_str(), *i, t.as_str()))
            .collect();
        assert_eq!(
            texts,
            [
                ("tab:summary", 0, ""),
                ("paragraph", 1, "The team reviewed Q1."),
                ("heading", 1, "Decisions"),
                ("bulleted", 1, "Hire two people."),
                ("heading", 1, "Action items"),
                ("todo", 1, "Sam: send the draft by Friday"),
                ("paragraph", 1, "Transcribed by W · Summarised by C"),
                ("tab:notes", 0, ""),
                ("paragraph", 1, "Ask about the budget"),
                ("tab:transcript", 0, ""),
                ("attachment", 1, ""),
                ("paragraph", 1, "00:00 Speaker 1: Shall we start?"),
                ("paragraph", 1, "1:02:03 Done."),
            ]
        );
        // Filled again (summarised again): the same shape, the notes still there.
        fill(&mut page, &content).unwrap();
        assert_eq!(shape(&page), s);
    }

    #[test]
    fn deleted_tabs_come_back_at_the_end() {
        let mut page = page_with(&[para("Something else")]);
        fill(
            &mut page,
            &Content {
                message: Some("No speech was heard.".into()),
                ..Content::default()
            },
        )
        .unwrap();
        let kinds: Vec<String> = shape(&page).into_iter().map(|(k, _, _)| k).collect();
        assert_eq!(
            kinds,
            [
                "paragraph",
                "tab:summary",
                "paragraph",
                "tab:notes",
                "paragraph",
                "tab:transcript",
                "paragraph"
            ]
        );
    }

    fn audio(blob: &str) -> BlockKind {
        BlockKind::Attachment {
            blob: blob.into(),
            name: format!("{blob}.m4a"),
            mime: "audio/mp4".into(),
            size: 10,
            sealed: None,
        }
    }

    fn said(text: &str) -> Transcript {
        Transcript {
            lines: vec![Line {
                at: None,
                speaker: None,
                text: text.into(),
            }],
            footer: Some("Transcribed by W".into()),
            message: None,
        }
    }

    #[test]
    fn each_recording_keeps_its_own_transcript() {
        let mut page = page_with(&blank());
        add_audio(&mut page, audio("one")).unwrap();
        fill_transcript(&mut page, "one", &said("First part.")).unwrap();
        add_audio(&mut page, audio("two")).unwrap();
        fill_transcript(&mut page, "two", &said("Second part.")).unwrap();
        // The first transcribed again: only its lines change.
        fill_transcript(&mut page, "one", &said("First, again.")).unwrap();
        let s = shape(&page);
        let tail: Vec<(&str, &str)> = s
            .iter()
            .skip_while(|(k, _, _)| k != "tab:transcript")
            .map(|(k, _, t)| (k.as_str(), t.as_str()))
            .collect();
        assert_eq!(
            tail,
            [
                ("tab:transcript", ""),
                ("attachment", ""),
                ("paragraph", "First, again."),
                ("paragraph", "Transcribed by W"),
                ("attachment", ""),
                ("paragraph", "Second part."),
                ("paragraph", "Transcribed by W"),
            ]
        );
        assert_eq!(transcript(&page).unwrap(), "First, again.\nSecond part.");
        assert_eq!(recordings(&page).unwrap().len(), 2);
        // The summary is left alone by transcripts.
        assert!(!has_summary(&page).unwrap());
    }

    #[test]
    fn a_summary_replaces_only_the_summary() {
        let mut page = page_with(&blank());
        add_audio(&mut page, audio("one")).unwrap();
        fill_transcript(&mut page, "one", &said("We agreed.")).unwrap();
        let summary = Summary {
            paragraphs: vec!["They agreed.".into()],
            decisions: vec![],
            actions: vec!["Send it".into()],
        };
        fill_summary(&mut page, &summary, Some("Summarized by C".into()), None).unwrap();
        fill_summary(&mut page, &summary, Some("Summarized by C".into()), None).unwrap();
        assert!(has_summary(&page).unwrap());
        let kinds: Vec<(String, String)> =
            shape(&page).into_iter().map(|(k, _, t)| (k, t)).collect();
        assert_eq!(
            kinds
                .iter()
                .map(|(k, t)| format!("{k}:{t}"))
                .collect::<Vec<_>>(),
            [
                "tab:summary:",
                "paragraph:They agreed.",
                "heading:Action items",
                "todo:Send it",
                "paragraph:Summarized by C",
                "tab:notes:",
                "paragraph:",
                "tab:transcript:",
                "attachment:",
                "paragraph:We agreed.",
                "paragraph:Transcribed by W",
            ]
        );
    }

    #[test]
    fn a_transcript_with_its_recording_gone_goes_at_the_end() {
        let mut page = page_with(&blank());
        fill_transcript(&mut page, "gone", &said("Still here.")).unwrap();
        assert_eq!(transcript(&page).unwrap(), "Still here.");
        let last = shape(&page).pop().unwrap();
        assert_eq!(last.2, "Transcribed by W");
    }

    #[test]
    fn an_old_meetings_database_is_upgraded() {
        use drusite_model::database::{PropertyKind, Value};
        use drusite_model::meeting::{self as m, status};
        let mut w = Workspace::create().unwrap();
        let (db, _) = w.create_database(None, "Meetings", false).unwrap();
        let db = db.id();
        for (i, (id, name)) in [
            (m::ATTENDEES_COLUMN, "Attendees"),
            (m::DURATION_COLUMN, "Duration"),
            (m::STATUS_COLUMN, "Status"),
            (m::EVENT_COLUMN, "Event"),
        ]
        .into_iter()
        .enumerate()
        {
            w.put_property(
                db,
                &PropertyDef {
                    id: id.into(),
                    name: name.into(),
                    kind: PropertyKind::Text,
                    options: vec![],
                    #[allow(clippy::cast_precision_loss)]
                    position: i as f64 + 2.0,
                    description: None,
                },
            )
            .unwrap();
        }
        let row = w
            .create_page_of(Some(db), "Standup", drusite_model::PageKind::Page, &[])
            .unwrap()
            .id();
        let text = |s: &str| Some(Value::Text(s.into()));
        w.set_value(
            row,
            m::ATTENDEES_COLUMN,
            text("Ada, bo@example.org").as_ref(),
        )
        .unwrap();
        w.set_value(row, m::DURATION_COLUMN, text("42 min").as_ref())
            .unwrap();
        w.set_value(
            row,
            m::STATUS_COLUMN,
            text("Transcribing: part 2 of 3").as_ref(),
        )
        .unwrap();
        w.set_value(
            row,
            m::EVENT_COLUMN,
            text("Standup · https://call.example.org/x").as_ref(),
        )
        .unwrap();

        assert!(upgrade(&mut w, db).unwrap());
        assert!(!upgrade(&mut w, db).unwrap());
        let schema = w.schema(db).unwrap();
        let values = w.row(row, &schema).unwrap().values;
        match &values[m::ATTENDEES_COLUMN] {
            Value::People(p) => {
                assert_eq!(p.len(), 2);
                assert_eq!(p[1].email.as_deref(), Some("bo@example.org"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(values[m::DURATION_COLUMN], Value::Number(2520.0));
        assert_eq!(
            values[m::STATUS_COLUMN],
            Value::Status(status::TRANSCRIBING.into())
        );
        assert_eq!(
            values[m::EVENT_COLUMN],
            Value::Url("https://call.example.org/x".into())
        );
        assert_eq!(
            progress(&w, row).unwrap().as_deref(),
            Some("Transcribing: part 2 of 3")
        );
        // Done: the progress words go, the status stays.
        set_progress(&mut w, row, Some("Done")).unwrap();
        let values = w.row(row, &w.schema(db).unwrap()).unwrap().values;
        assert_eq!(values[m::STATUS_COLUMN], Value::Status(status::DONE.into()));
        assert_eq!(progress(&w, row).unwrap(), None);
        // Names heard don't replace the people there.
        heard_attendees(&mut w, row, &["Someone".into()]).unwrap();
        assert_eq!(attendees(&w, row).unwrap().len(), 2);
        set_duration(&mut w, row, 61.4).unwrap();
        let values = w.row(row, &w.schema(db).unwrap()).unwrap().values;
        assert_eq!(values[m::DURATION_COLUMN], Value::Number(61.0));
    }
}
