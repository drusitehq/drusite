// SPDX-License-Identifier: AGPL-3.0-or-later

//! A meeting's page: three tabs, Summary, Notes and Transcript, each a
//! [`BlockKind::MeetingSection`] holding the blocks after it indented one deeper.
//!
//! [`blank`] is a new meeting's page. [`fill`] puts a summary and a transcript in: the Summary
//! and Transcript tabs are replaced (the audio stays at the top of the transcript), and the
//! Notes tab, which is the person's own, is never touched. A tab that was deleted comes back
//! at the end.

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
        id: None,
        kind: BlockKind::MeetingSection { part },
        indent: 0,
        spans: Vec::new(),
    }
}

fn block(kind: BlockKind, spans: Vec<Span>) -> Wanted {
    Wanted {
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

/// Adds the audio to the top of the Transcript tab (or a Transcript tab, if there's none).
pub fn add_audio(page: &mut Page, audio: BlockKind) -> Result<()> {
    let blocks = page.blocks()?;
    let found = tabs(&blocks);
    let mut wanted: Vec<Wanted> = blocks.iter().map(keep).collect();
    let audio = block(audio, Vec::new());
    match found.iter().find(|(p, _, _)| *p == MeetingPart::Transcript) {
        Some((_, at, children)) => {
            // An empty first line goes: the audio takes its place.
            let first = children.start;
            if children.len() == 1
                && blocks[first].text().is_empty()
                && blocks[first].kind == BlockKind::Paragraph
            {
                wanted.remove(first);
            }
            wanted.insert(at + 1, audio);
        }
        None => {
            wanted.push(section(MeetingPart::Transcript));
            wanted.push(audio);
        }
    }
    apply(page, &wanted)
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
}
