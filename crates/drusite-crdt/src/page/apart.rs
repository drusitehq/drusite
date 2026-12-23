// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two devices that each wrote in the same place of the same line.
//!
//! Loro keeps what both typed, one after the other. That's right for text in different places, but
//! not for two answers in one: `Energy: ` with 4 typed on one device and 3 on the other reads
//! `Energy: 43`, which nobody wrote. So a line like that becomes two, each as its device had it:
//! `Energy: 4` and `Energy: 3`. What isn't a clash stays as Loro merges it:
//!
//! - edits in different places of a line;
//! - the same answer on both, which is there once (from two of three devices, sometimes twice);
//! - whole sentences: where the line was empty, or after a finished sentence, what was added goes
//!   on a line of its own without repeating what's before it, and between two sentences both stay;
//! - a long line isn't repeated either: what was added at its end goes on a line of its own, and in
//!   its middle a space keeps the two apart.
//!
//! A line is a block, or a part of one between line breaks (in code, and in a table's cells).
//!
//! And what was typed in a block that was deleted elsewhere gets its block back, where Loro leaves it
//! at the end of the block before.
//!
//! Only one device may do this, or it's done twice. Every device sees the two texts in the same
//! order, so it's the device that wrote the second, and it moves only its own text: the other may
//! be writing on in the first, not having heard of any of this, and that has to stay in place.

use std::collections::HashMap;

use drusite_model::{Block, BlockId, BlockKind, Span, table};
use loro::cursor::Side;
use loro::{ID, VersionVector};

use super::{Page, Patch, marks_of, utf16_len};
use crate::{MARKER, Result};

/// A longer block isn't looked at: nobody wrote it in one go.
const LONGEST: usize = 20_000;

/// The most of a line, in letters, that's repeated: a label, a short sentence. In two copies of a
/// paragraph, finding what's different is work.
const SHORT: usize = 160;

/// How many blocks above are looked at for the same answer from a third device.
const NEAR: usize = 8;

/// More clashes than this in what came in at once are left as they are.
const MOST: usize = 200;

/// What the writer of each change had when making it.
#[derive(Default)]
struct Known {
    /// The change a letter is of, by the change's first operation.
    change: HashMap<ID, Option<ID>>,
    had: HashMap<ID, VersionVector>,
}

#[derive(Clone)]
struct Letter {
    ch: char,
    id: ID,
    /// Where it is in its block's text, in UTF-16 code units.
    at: usize,
}

impl Letter {
    fn end(&self) -> usize {
        self.at + self.ch.len_utf16()
    }
}

/// One of the two devices whose texts clash: its last letters in the line, before it heard of the
/// other's.
struct Writer(Vec<ID>);

/// What to do about a clash.
enum Fix {
    /// Both wrote the same: the second goes.
    Same { own: Vec<(usize, usize)> },
    /// Both stay in the line, with a space between them if there's none.
    Space { at: usize },
    /// The second writer's line, moved after the first's.
    Move {
        own: Vec<(usize, usize)>,
        at: usize,
        line: Vec<Span>,
        /// Whether the line is a block's whole text, so its copy is a block too.
        block: bool,
        /// The block it was written in, if that's another one now: its kind is the copy's.
        home: BlockId,
    },
}

impl Page {
    /// Whether the last changes, which came from elsewhere, were made without knowing all of
    /// `before`: only then can two have written in the same place at once.
    fn made_apart(&self, before: &VersionVector) -> bool {
        let doc = &self.inner.doc;
        doc.oplog_vv().sub_iter(before).any(|span| {
            doc.get_change(ID::new(span.peer, span.counter.start))
                .and_then(|c| doc.frontiers_to_vv(&c.deps))
                .is_none_or(|had| !had.includes_vv(before))
        })
    }

    /// Whether the writer of `a` had `b` when writing it.
    fn saw(&self, known: &mut Known, a: ID, b: ID) -> bool {
        if a.peer == b.peer {
            return b.counter <= a.counter;
        }
        let doc = &self.inner.doc;
        let change = *known.change.entry(a).or_insert_with(|| {
            let change = doc.get_change(a)?;
            if let std::collections::hash_map::Entry::Vacant(e) = known.had.entry(change.id) {
                e.insert(doc.frontiers_to_vv(&change.deps)?);
            }
            Some(change.id)
        });
        // Unknown (it can't be) counts as seen: then nothing is done.
        change
            .and_then(|c| known.had.get(&c))
            .is_none_or(|had| had.includes_id(b))
    }

    fn letters(&self, block: BlockId) -> Option<Vec<Letter>> {
        let inner = &self.inner;
        let (start, end) = inner.layout.text_range(block)?;
        if end - start > LONGEST {
            return None;
        }
        let body = inner.body();
        let text = body.slice(start, end).ok()?;
        let mut letters = Vec::new();
        let mut at = 0;
        for (i, ch) in text.chars().enumerate() {
            if ch == MARKER {
                continue;
            }
            let id = body.get_cursor(start + i, Side::Middle)?.id?;
            letters.push(Letter { ch, id, at });
            at += ch.len_utf16();
        }
        Some(letters)
    }

    /// The writer of `x`: what it wrote last in the line without having heard of `y`.
    fn writer(&self, known: &mut Known, line: &[Letter], x: ID, y: ID) -> Writer {
        let mut last: Vec<ID> = vec![x];
        for l in line {
            if self.saw(known, l.id, x) && !self.saw(known, l.id, y) {
                match last.iter_mut().find(|i| i.peer == l.id.peer) {
                    Some(i) => i.counter = i.counter.max(l.id.counter),
                    None => last.push(l.id),
                }
            }
        }
        Writer(last)
    }

    fn had(&self, known: &mut Known, who: &Writer, id: ID) -> bool {
        who.0.iter().any(|&l| self.saw(known, l, id))
    }

    /// The block `who` was writing in: `block`, or the one before it that `who` knew, where the
    /// other writer started a new block just before what `who` wrote.
    fn home(&self, known: &mut Known, who: &Writer, block: BlockId) -> BlockId {
        let inner = &self.inner;
        let mut at = Some(block);
        while let Some(b) = at {
            let marker = inner
                .layout
                .marker_pos(b)
                .and_then(|p| inner.body().get_cursor(p, Side::Middle))
                .and_then(|c| c.id);
            if marker.is_some_and(|m| self.had(known, who, m)) {
                return b;
            }
            at = inner.layout.body_prev(b);
        }
        block
    }

    /// After changes from elsewhere were imported: puts what two devices wrote in the same place
    /// of a line on lines of their own, where it's this device's to do. `before` is the version
    /// before the import, `updated` and `removed` what it did, `mine` whether a writer was this
    /// device.
    pub fn part_clashes(
        &mut self,
        before: &VersionVector,
        updated: &[BlockId],
        removed: &[BlockId],
        mine: impl Fn(u64) -> bool,
    ) -> Result<Patch> {
        let mut patch = Patch::default();
        if self.is_poisoned() || !self.made_apart(before) {
            return Ok(patch);
        }
        if !removed.is_empty() {
            patch = self.put_back(before, updated, removed, &mine)?;
        }
        let mut known = Known::default();
        let mut todo = updated.to_vec();
        todo.extend(&patch.updated);
        for _ in 0..MOST {
            let Some(&block) = todo.last() else { break };
            let Some(fix) = self.next_fix(&mut known, before, block, &mine)? else {
                todo.pop();
                continue;
            };
            patch.updated.push(block);
            match fix {
                Fix::Same { own } => self.take_out(block, &own)?,
                Fix::Space { at } => {
                    self.insert_text(block, at, " ")?;
                }
                Fix::Move {
                    own,
                    at,
                    line,
                    block: whole,
                    home,
                } => {
                    if whole {
                        let like = self.block(home)?;
                        let (new, p) = self.split(block, at, like.kind)?;
                        self.set_look(new, like.style)?;
                        self.write(new, 0, &line)?;
                        patch.updated.extend(p.updated);
                        patch.order_changed = true;
                        // There may be a third writer's after it.
                        todo.push(new);
                    } else {
                        let mut line = line;
                        line.insert(0, Span::plain("\n"));
                        self.write(block, at, &line)?;
                    }
                    self.take_out(block, &own)?;
                }
            }
        }
        patch.updated.sort_unstable();
        patch.updated.dedup();
        Ok(patch)
    }

    /// What this device wrote in a block that was deleted elsewhere meanwhile stays, as text at the
    /// end of the block before: "Top of the listFix the tap". It gets its block back.
    fn put_back(
        &mut self,
        before: &VersionVector,
        updated: &[BlockId],
        removed: &[BlockId],
        mine: impl Fn(u64) -> bool,
    ) -> Result<Patch> {
        let mut patch = Patch::default();
        // What whoever deleted it had.
        let mut they_had = VersionVector::default();
        let doc = &self.inner.doc;
        for span in doc.oplog_vv().sub_iter(before) {
            let last = ID::new(span.peer, span.counter.end - 1);
            if let Some(had) = doc.frontiers_to_vv(&last.into()) {
                they_had.merge(&had);
            }
        }
        let was = self.fork_at(before)?;
        let mut gone: Vec<BlockId> = removed.to_vec();
        gone.sort_by_key(|&b| std::cmp::Reverse(was.inner.layout.body_at(b)));
        gone.dedup();
        for block in gone {
            let Some(letters) = was.letters(block).filter(|l| !l.is_empty()) else {
                continue;
            };
            let there: std::collections::HashSet<ID> = letters.iter().map(|l| l.id).collect();
            let mut found = None;
            for &b in updated {
                let Some(now) = self.letters(b) else { continue };
                let left: Vec<usize> = (0..now.len())
                    .filter(|&i| there.contains(&now[i].id))
                    .collect();
                // The block was joined to the one before, not deleted: its text is in its place.
                if left.iter().any(|&i| they_had.includes_id(now[i].id)) {
                    break;
                }
                if let Some(&i) = left.iter().find(|&&i| mine(now[i].id.peer)) {
                    // At the start of an empty block it's not joined to anything.
                    found = (i > 0).then(|| (b, now[i].at));
                    break;
                }
            }
            let Some((b, at)) = found else { continue };
            let like = was.block(block)?;
            let (new, p) = self.split(b, at, like.kind)?;
            self.set_look(new, like.style)?;
            patch.updated.extend(p.updated);
            patch.order_changed = true;
        }
        patch.updated.sort_unstable();
        patch.updated.dedup();
        Ok(patch)
    }

    /// Deletes ranges of a block's text, given first to last.
    fn take_out(&mut self, block: BlockId, ranges: &[(usize, usize)]) -> Result<()> {
        for &(start, end) in ranges.iter().rev() {
            self.delete_text(block, start, end - start)?;
        }
        Ok(())
    }

    /// Writes `spans` in a block, formatted as they are and not as what's around them.
    fn write(&mut self, block: BlockId, at: usize, spans: &[Span]) -> Result<()> {
        let mut pos = at;
        for span in spans {
            self.insert_text(block, pos, &span.text)?;
            let end = pos + utf16_len(&span.text);
            let want = marks_of(&span.marks);
            let text = self.block(block)?.spans;
            for have in cut(&text, pos, end).iter().flat_map(|s| marks_of(&s.marks)) {
                if !want.iter().any(|w| w.key() == have.key()) {
                    self.format(block, pos, end, &have, false)?;
                }
            }
            for mark in &want {
                self.format(block, pos, end, mark, true)?;
            }
            pos = end;
        }
        Ok(())
    }

    /// The first clash in `block` that this device is to do something about.
    fn next_fix(
        &self,
        known: &mut Known,
        before: &VersionVector,
        block: BlockId,
        mine: impl Fn(u64) -> bool,
    ) -> Result<Option<Fix>> {
        // Removed since, by this or by what came in.
        if self.inner.layout.text_range(block).is_none() {
            return Ok(None);
        }
        let content = self.block(block)?;
        let Some(lines) = lines_of(&content.kind) else {
            return Ok(None);
        };
        let Some(letters) = self.letters(block) else {
            return Ok(None);
        };
        // The clashes before, by where they are: one with the same two writers did it all.
        let mut met: Vec<(ID, ID)> = Vec::new();
        for i in 1..letters.len() {
            let (x, y) = (letters[i - 1].id, letters[i].id);
            if x.peer == y.peer || self.saw(known, x, y) || self.saw(known, y, x) {
                continue;
            }
            if lines.ends(letters[i - 1].ch) || lines.ends(letters[i].ch) {
                continue;
            }
            met.push((x, y));
            // Seen before, and left as it is or another device's to do.
            if (before.includes_id(x) && before.includes_id(y)) || !mine(y.peer) {
                continue;
            }
            let first = self.writer(known, &letters, x, y);
            let second = self.writer(known, &letters, y, x);
            let mut done = false;
            for &(a, b) in &met[..met.len() - 1] {
                done |= self.had(known, &second, a)
                    && !self.had(known, &first, a)
                    && self.had(known, &first, b)
                    && !self.had(known, &second, b);
            }
            if done {
                continue;
            }
            if let Some(fix) = self.fix(known, &content, lines, &letters, i, &first, &second)? {
                return Ok(Some(fix));
            }
        }
        Ok(None)
    }

    /// Whether a third device gave the same answer: `line` is there already, from someone `who`
    /// hadn't heard of. Only what's before counts, in the line or in the blocks above. Everyone
    /// sees the same order, so of two alike the first stays, and never do both go.
    fn is_there(
        &self,
        known: &mut Known,
        content: &Block,
        before: &[Letter],
        who: &Writer,
        line: &str,
        home: BlockId,
    ) -> Result<bool> {
        let line = line.trim();
        let mut met: Vec<ID> = Vec::new();
        for l in before {
            if self.had(known, who, l.id) || met.iter().any(|&m| self.saw(known, m, l.id)) {
                continue;
            }
            let Some(&of) = who.0.first() else { break };
            let other = self.writer(known, before, l.id, of);
            met.extend(&other.0);
            let text: String = before
                .iter()
                .filter(|l| self.had(known, &other, l.id))
                .map(|l| l.ch)
                .collect();
            if text.trim() == line {
                return Ok(true);
            }
        }
        let kind = self.block(home)?.kind;
        let mut at = content.id;
        for _ in 0..NEAR {
            let Some(above) = self.inner.layout.display_prev(at) else {
                break;
            };
            at = above;
            let block = self.block(above)?;
            let Some(letters) = self.letters(above) else {
                break;
            };
            // One that `who` had already isn't an answer to the same question.
            if letters.iter().all(|l| self.had(known, who, l.id)) {
                break;
            }
            if block.kind == kind && block.text().trim() == line {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What to do about the clash between `letters[i - 1]` and `letters[i]`, if anything.
    #[allow(clippy::too_many_arguments)]
    fn fix(
        &self,
        known: &mut Known,
        content: &Block,
        lines: Lines,
        letters: &[Letter],
        i: usize,
        first: &Writer,
        second: &Writer,
    ) -> Result<Option<Fix>> {
        // (the first writer had it, the second had it)
        let had: Vec<(bool, bool)> = letters
            .iter()
            .map(|l| (self.had(known, first, l.id), self.had(known, second, l.id)))
            .collect();
        let ends = |j: usize| lines.ends(letters[j].ch) && had[j] == (true, true);
        let start = (0..i).rev().find(|&j| ends(j)).map_or(0, |j| j + 1);
        let end = (i..letters.len())
            .find(|&j| ends(j))
            .unwrap_or(letters.len());
        let text = |range: std::ops::Range<usize>, who: (bool, bool)| -> String {
            range
                .filter(|&j| had[j] == who)
                .map(|j| letters[j].ch)
                .collect()
        };
        const FIRST: (bool, bool) = (true, false);
        const SECOND: (bool, bool) = (false, true);
        const BOTH: (bool, bool) = (true, true);
        // A cell or a row added on one device isn't a line's text.
        if (start..end).any(|j| had[j] != BOTH && matches!(letters[j].ch, table::CELL | table::ROW))
        {
            return Ok(None);
        }
        let (one, two) = (text(start..end, FIRST), text(start..end, SECOND));
        if one.trim().is_empty() || two.trim().is_empty() {
            return Ok(None);
        }

        let home = self.home(known, second, content.id);
        let own = ranges(letters, |j| (start..end).contains(&j) && had[j] == SECOND);
        // Neither has written elsewhere in the line.
        let only_here = text(start..i, SECOND).is_empty() && text(i..end, FIRST).is_empty();
        if home == content.id && only_here && one.trim() == two.trim() {
            return Ok(Some(Fix::Same { own }));
        }

        // What the second writer's line was: what's before may be in another block by now.
        let mut line = Vec::new();
        if home != content.id
            && let Some(there) = self.letters(home)
        {
            let mut from = 0;
            let mut knew = Vec::new();
            for (j, l) in there.iter().enumerate() {
                knew.push(self.had(known, second, l.id));
                if knew[j] && lines.ends(l.ch) {
                    from = j + 1;
                }
            }
            for (a, b) in ranges(&there, |j| j >= from && knew[j]) {
                line.extend(cut(&self.block(home)?.spans, a, b));
            }
        }
        let before = plain(&line) + &text(start..i, BOTH);
        let after = text(i..end, BOTH);
        let sentences = lines.sentences && only_here;
        let long = before.chars().count() + after.chars().count() > SHORT;
        let mut alone = (before.trim().is_empty() && !lines.code)
            || (sentences && ends_sentence(&before))
            || (only_here && long);
        if alone && !after.trim().is_empty() {
            if long && only_here || sentences && ends_sentence(&one) && ends_sentence(&two) {
                let spaced =
                    one.ends_with(char::is_whitespace) || two.starts_with(char::is_whitespace);
                return Ok((!spaced).then(|| Fix::Space { at: letters[i].at }));
            }
            alone = false;
        }
        let theirs = if alone {
            line.clear();
            own.clone()
        } else {
            ranges(letters, |j| (start..end).contains(&j) && had[j].1)
        };
        for (a, b) in theirs {
            line.extend(cut(&content.spans, a, b));
        }
        if alone && !before.is_empty() {
            trim_start(&mut line);
        }

        if self.is_there(
            known,
            content,
            &letters[start..i],
            second,
            &plain(&line),
            home,
        )? {
            return Ok(Some(Fix::Same { own }));
        }

        // Right after the second writer's own text, where nobody else is writing, unless the line
        // goes on after it.
        let last = (start..end).rev().find(|&j| had[j] == SECOND).unwrap_or(i);
        let goes_on = (last + 1..end).any(|j| had[j].0);
        let at = letters[if goes_on { end - 1 } else { last }].end();
        Ok(Some(Fix::Move {
            own,
            at,
            line,
            block: lines.blocks && start == 0 && end == letters.len(),
            home,
        }))
    }
}

/// What a line is in a kind of block.
#[derive(Clone, Copy)]
struct Lines {
    /// A block can become two of its kind.
    blocks: bool,
    /// Its text is prose, so a finished sentence can stand by itself.
    sentences: bool,
    code: bool,
    table: bool,
}

impl Lines {
    fn ends(self, ch: char) -> bool {
        ch == '\n' || (self.table && matches!(ch, table::CELL | table::ROW))
    }
}

/// `None` for a block that doesn't show its text.
fn lines_of(kind: &BlockKind) -> Option<Lines> {
    let prose = Lines {
        blocks: true,
        sentences: true,
        code: false,
        table: false,
    };
    Some(match kind {
        BlockKind::Paragraph
        | BlockKind::Heading { .. }
        | BlockKind::Bulleted
        | BlockKind::Numbered
        | BlockKind::Todo { .. }
        | BlockKind::Quote
        | BlockKind::Callout { .. }
        | BlockKind::Toggle => prose,
        BlockKind::Equation => Lines {
            sentences: false,
            ..prose
        },
        BlockKind::Attachment { .. } | BlockKind::CanvasText { .. } => Lines {
            blocks: false,
            ..prose
        },
        BlockKind::Table { .. } => Lines {
            blocks: false,
            table: true,
            ..prose
        },
        BlockKind::Code { .. } => Lines {
            blocks: false,
            sentences: false,
            code: true,
            table: false,
        },
        BlockKind::Divider
        | BlockKind::Query { .. }
        | BlockKind::Database { .. }
        | BlockKind::MeetingSection { .. }
        | BlockKind::Canvas { .. }
        | BlockKind::Page { .. }
        | BlockKind::Column { .. } => return None,
    })
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .trim_end_matches(['"', '\'', ')', '”', '’', '»'])
        .ends_with(['.', '!', '?', '…', '。', '！', '？'])
}

fn plain(spans: &[Span]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

fn trim_start(spans: &mut Vec<Span>) {
    while let Some(s) = spans.first_mut() {
        s.text = s.text.trim_start().to_owned();
        if !s.text.is_empty() {
            break;
        }
        spans.remove(0);
    }
}

/// The letters that `wanted` picks, as ranges of the block's text.
fn ranges(letters: &[Letter], wanted: impl Fn(usize) -> bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (j, l) in letters.iter().enumerate().filter(|&(j, _)| wanted(j)) {
        match out.last_mut() {
            Some(r) if r.1 == l.at && j > 0 => r.1 = l.end(),
            _ => out.push((l.at, l.end())),
        }
    }
    out
}

/// The part of `spans` from `start` to `end`, in UTF-16 code units.
fn cut(spans: &[Span], start: usize, end: usize) -> Vec<Span> {
    let mut out = Vec::new();
    let mut at = 0;
    for s in spans {
        let mut text = String::new();
        for ch in s.text.chars() {
            if (start..end).contains(&at) {
                text.push(ch);
            }
            at += ch.len_utf16();
        }
        if !text.is_empty() {
            out.push(Span {
                text,
                marks: s.marks.clone(),
            });
        }
    }
    out
}
