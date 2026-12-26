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
//! Only one device may do this, or it's done twice, and it must not move what someone may still be
//! adding to. So it's the device that wrote the first of the two, right after its own text
//! ([`Page::part_clashes`]). The other can't know whether that one is there: it waits a little, and
//! if nothing came moves its own text out instead ([`Page::part_waiting`]). The same answer twice
//! waits too, as one of them may still be being typed; then the later one goes, whoever does it, so
//! two devices can't each give up theirs for the other's.

use std::collections::{HashMap, HashSet};

use drusite_model::{Block, BlockId, BlockKind, Span, table};
use loro::cursor::Side;
use loro::{ID, VersionVector};
use serde::{Deserialize, Serialize};

use super::clash::{Place, Started, Written, joined};
use super::{Page, Patch, marks_of, utf16_len};
use crate::{MARKER, Result};

/// A longer block isn't looked at: nobody wrote it in one go.
const LONGEST: usize = 20_000;

/// The most of a line, in letters, that's repeated: a label, a short sentence. In two copies of a
/// paragraph, finding what's different is work.
const SHORT: usize = 160;

/// How many blocks above are looked at for the same answer from a third device.
const NEAR: usize = 8;

/// The message of a change that repeated part of a line.
pub(super) const COPY: &str = "copy";
/// The message of a change that wrote again what someone had written elsewhere: then `peer:time`.
pub(super) const MOVED: &str = "moved:";

/// More clashes than this in what came in at once are left as they are.
const MOST: usize = 200;

/// What the writer of each change had when making it.
#[derive(Default)]
struct Known {
    /// The change a letter is of, by the change's first operation, and whether that repeated a
    /// line's beginning ([`COPY`]).
    change: HashMap<ID, Option<(ID, bool)>>,
    had: HashMap<ID, VersionVector>,
}

#[derive(Clone)]
pub(super) struct Letter {
    pub(super) ch: char,
    pub(super) id: ID,
    /// Where it is in its block's text, in UTF-16 code units.
    pub(super) at: usize,
}

impl Letter {
    pub(super) fn end(&self) -> usize {
        self.at + self.ch.len_utf16()
    }
}

/// One of the two devices whose texts clash: its last letters in the line, before it heard of the
/// other's.
struct Writer(Vec<ID>);

/// Two letters side by side whose writers hadn't heard of each other: a clash to look at again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Pair {
    first: (u64, i32),
    second: (u64, i32),
}

impl Pair {
    const fn of(x: ID, y: ID) -> Self {
        Self {
            first: (x.peer, x.counter),
            second: (y.peer, y.counter),
        }
    }

    const fn first(self) -> ID {
        ID::new(self.first.0, self.first.1)
    }

    const fn second(self) -> ID {
        ID::new(self.second.0, self.second.1)
    }
}

/// What [`Page::part_clashes`] did, and what it left for later.
#[derive(Debug, Default)]
pub struct Parted {
    pub patch: Patch,
    pub waiting: Vec<Pair>,
}

/// What this device may do about a clash.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// It wrote the first text: it parts them now.
    First,
    /// It waited, and nothing came: it does what's left to do.
    Waited { first_is_mine: bool },
}

/// What to do about a clash.
enum Fix {
    /// Not yet.
    Wait,
    /// Both wrote the same: the second goes.
    Same { own: Vec<(usize, usize)> },
    /// The first writer's line ends after its text, and the second's starts anew.
    Split {
        at: usize,
        /// How the first line goes on, and how the second starts.
        after: Vec<Span>,
        before: Vec<Span>,
        /// What one of the two wrote in the other's part of the line.
        gone: Vec<(usize, usize)>,
        block: bool,
        home: BlockId,
        clash: Option<Clash>,
    },
    /// Both stay in the line, with a space between them if there's none (`at`).
    Space {
        at: Option<usize>,
        clash: Option<Place>,
    },
    /// The second writer's line, moved after the first's.
    Move {
        own: Vec<(usize, usize)>,
        at: usize,
        line: Vec<Part>,
        /// Whether the line is a block's whole text, so its copy is a block too.
        block: bool,
        /// The block it was written in, if that's another one now: its kind is the copy's.
        home: BlockId,
        clash: Option<Clash>,
    },
}

/// Part of a line, and whether it's a copy of what's in the other line too.
type Part = (bool, Vec<Span>);

/// Which two answers a moved line makes, for someone to look at; none where nobody has to choose.
enum Clash {
    /// The two lines.
    Lines { first: String, second: String },
    /// What each wrote at the end of a long line.
    End { first: String },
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
        // Unknown (it can't be) counts as seen: then nothing is done.
        self.change_of(known, a)
            .and_then(|(c, _)| known.had.get(&c))
            .is_none_or(|had| had.includes_id(b))
    }

    pub(super) fn knew(&self, a: ID, b: ID) -> bool {
        self.saw(&mut Known::default(), a, b)
    }

    fn change_of(&self, known: &mut Known, a: ID) -> Option<(ID, bool)> {
        let doc = &self.inner.doc;
        *known.change.entry(a).or_insert_with(|| {
            let change = doc.get_change(a)?;
            if let std::collections::hash_map::Entry::Vacant(e) = known.had.entry(change.id) {
                e.insert(doc.frontiers_to_vv(&change.deps)?);
            }
            Some((change.id, change.message.as_deref() == Some(COPY)))
        })
    }

    /// Whether `a` was written when parting two answers: the beginning or the end of the line, which
    /// everyone had, once more. Nobody typed it, so it clashes with nothing.
    fn copied(&self, known: &mut Known, a: ID) -> bool {
        self.change_of(known, a).is_some_and(|(_, copy)| copy)
    }

    /// Does `f`, with what it writes marked as copied.
    fn copying<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.labelled(COPY.to_owned(), f)
    }

    /// Does `f`, with what it writes marked as `by`'s. Where that isn't known it's marked as no
    /// writer's, so that it doesn't pass for this device's own.
    pub(super) fn moving<T>(
        &mut self,
        by: Option<Written>,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let Written { peer, at } = by.unwrap_or(Written { peer: 0, at: 0 });
        self.labelled(format!("{MOVED}{peer}:{at}"), f)
    }

    pub(super) fn labelled<T>(
        &mut self,
        label: String,
        f: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let label = self.inner.label.replace(label);
        let done = f(self);
        self.inner.label = label;
        done
    }

    pub(super) fn letters(&self, block: BlockId) -> Option<Vec<Letter>> {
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

    /// The operation that started a block.
    pub(super) fn marker_id(&self, block: BlockId) -> Option<ID> {
        let at = self.inner.layout.marker_pos(block)?;
        self.inner.body().get_cursor(at, Side::Middle)?.id
    }

    /// The writer of `x`: what it wrote last in the line without having heard of `y`.
    fn writer(&self, known: &mut Known, line: &[Letter], x: ID, y: ID) -> Writer {
        let mut last: Vec<ID> = vec![x];
        for l in line {
            if !self.copied(known, l.id) && self.saw(known, l.id, x) && !self.saw(known, l.id, y) {
                match last.iter_mut().find(|i| i.peer == l.id.peer) {
                    Some(i) => i.counter = i.counter.max(l.id.counter),
                    None => last.push(l.id),
                }
            }
        }
        Writer(last)
    }

    fn had(&self, known: &mut Known, who: &Writer, id: ID) -> bool {
        self.copied(known, id) || who.0.iter().any(|&l| self.saw(known, l, id))
    }

    /// The block `who` was writing in: `block`, or the one before it that `who` knew, where the
    /// other writer started a new block just before what `who` wrote.
    fn home(&self, known: &mut Known, who: &Writer, block: BlockId) -> BlockId {
        let inner = &self.inner;
        let mut at = Some(block);
        while let Some(b) = at {
            let marker = self.marker_id(b);
            if marker.is_some_and(|m| self.had(known, who, m)) {
                return b;
            }
            at = inner.layout.body_prev(b);
        }
        block
    }

    /// After changes from elsewhere were imported: puts what two devices wrote in the same place
    /// of a line on lines of their own, where it's this device's to do, and says what may be later.
    /// `before` is the version before the import, `updated` and `removed` what it did, `mine`
    /// whether a writer was this device.
    pub fn part_clashes(
        &mut self,
        before: &VersionVector,
        updated: &[BlockId],
        removed: &[BlockId],
        mine: impl Fn(u64) -> bool,
    ) -> Result<Parted> {
        let mut patch = Patch::default();
        if self.is_poisoned() {
            return Ok(Parted::default());
        }
        if !self.made_apart(before) {
            return Ok(Parted {
                patch,
                waiting: Vec::new(),
            });
        }
        if self.has_clashes() {
            patch = self.drop_bare(before, &mine)?;
        }
        if !removed.is_empty() {
            patch = joined(patch, self.put_back(before, updated, removed, &mine)?);
        }
        if self.has_clashes() {
            let back = self.keep_chosen(before, &mine)?;
            patch = joined(patch, back);
        }
        let mut todo = updated.to_vec();
        todo.extend(&patch.updated);
        let mut waiting = Vec::new();
        let done = self.part(todo, false, |x, y| {
            // Seen before, and left as it is or another device's to do.
            if before.includes_id(x) && before.includes_id(y) {
                None
            } else if mine(x.peer) {
                Some(Turn::First)
            } else {
                if mine(y.peer) {
                    waiting.push(Pair::of(x, y));
                }
                None
            }
        })?;
        waiting.extend(done.waiting);
        waiting.dedup();
        Ok(Parted {
            patch: joined(patch, done.patch),
            waiting,
        })
    }

    /// A little later: parts the clashes in `waiting` that are still there.
    pub fn part_waiting(&mut self, waiting: &[Pair], mine: impl Fn(u64) -> bool) -> Result<Patch> {
        if self.is_poisoned() {
            return Ok(Patch::default());
        }
        let firsts: HashSet<ID> = waiting.iter().map(|p| p.first()).collect();
        let seconds: HashSet<ID> = waiting.iter().map(|p| p.second()).collect();
        let blocks: Vec<BlockId> = self
            .order()
            .into_iter()
            .filter(|&b| {
                let letters = self.letters(b).unwrap_or_default();
                letters
                    .iter()
                    .any(|l| firsts.contains(&l.id) || seconds.contains(&l.id))
            })
            .collect();
        let done = self.part(blocks, true, |x, y| {
            // By either: the first may have grown since, and either may have been one of three.
            (firsts.contains(&x) || seconds.contains(&y)).then(|| Turn::Waited {
                first_is_mine: mine(x.peer),
            })
        })?;
        Ok(done.patch)
    }

    /// Goes through the clashes in `todo` that `turn` has something done about.
    fn part(
        &mut self,
        mut todo: Vec<BlockId>,
        from_end: bool,
        mut turn: impl FnMut(ID, ID) -> Option<Turn>,
    ) -> Result<Parted> {
        let mut patch = Patch::default();
        let mut waiting = Vec::new();
        let mut known = Known::default();
        let mut seen = HashSet::new();
        for _ in 0..MOST {
            let Some(&block) = todo.last() else { break };
            let Some((pair, fix, by)) =
                self.next_fix(&mut known, &mut seen, block, from_end, &mut turn)?
            else {
                todo.pop();
                continue;
            };
            if matches!(fix, Fix::Wait) {
                waiting.push(pair);
                continue;
            }
            patch.updated.push(block);
            let quiet = matches!(
                &fix,
                Fix::Split { clash: None, .. } | Fix::Move { clash: None, .. }
            );
            // The other line's block, if it got one, and what's to remember.
            let (new, place, bare) = match fix {
                Fix::Wait => continue,
                Fix::Same { own } => {
                    self.take_out(block, &own)?;
                    (None, None, None)
                }
                Fix::Space { at, clash } => {
                    if let Some(at) = at {
                        self.insert_text(block, at, " ")?;
                    }
                    (None, clash, None)
                }
                Fix::Split {
                    at,
                    after,
                    before,
                    gone,
                    block: whole,
                    home,
                    clash,
                } => {
                    let (left, right): (Vec<_>, Vec<_>) = gone.into_iter().partition(|r| r.1 <= at);
                    let length = |spans: &[Span]| utf16_len(&plain(spans));
                    if whole {
                        let like = self.block(home)?;
                        let new = self.copying(|page| {
                            let (new, _) = page.split(block, at, like.kind)?;
                            page.set_look(new, like.style)?;
                            page.write(block, at, &after)?;
                            page.write(new, 0, &before)?;
                            Ok(new)
                        })?;
                        let start = length(&before);
                        let right: Vec<_> = right
                            .iter()
                            .map(|r| (r.0 - at + start, r.1 - at + start))
                            .collect();
                        self.take_out(new, &right)?;
                        self.take_out(block, &left)?;
                        let place = Some(match clash {
                            Some(Clash::End { first }) => Place::End {
                                block,
                                a: first,
                                b: new,
                            },
                            _ => Place::Blocks { a: block, b: new },
                        });
                        (Some(new), place, Some(plain(&before)))
                    } else {
                        let mut line = after;
                        line.push(Span::plain("\n"));
                        line.extend(before);
                        self.copying(|page| page.write(block, at, &line))?;
                        let start = length(&line);
                        let right: Vec<_> =
                            right.iter().map(|r| (r.0 + start, r.1 + start)).collect();
                        self.take_out(block, &right)?;
                        self.take_out(block, &left)?;
                        let place = clash.and_then(|c| match c {
                            Clash::Lines { first, second } => Some(Place::Within {
                                block,
                                a: first,
                                between: "\n".into(),
                                b: second,
                            }),
                            Clash::End { .. } => None,
                        });
                        (None, place, None)
                    }
                }
                Fix::Move {
                    own,
                    at,
                    line,
                    block: whole,
                    home,
                    clash,
                } => {
                    let made = if whole {
                        let like = self.block(home)?;
                        let new = self.copying(|page| {
                            let (new, _) = page.split(block, at, like.kind)?;
                            page.set_look(new, like.style)?;
                            Ok(new)
                        })?;
                        self.write_parts(new, 0, &line, by[1])?;
                        let place = Some(match clash {
                            Some(Clash::End { first }) => Place::End {
                                block,
                                a: first,
                                b: new,
                            },
                            _ => Place::Blocks { a: block, b: new },
                        });
                        (Some(new), place, None)
                    } else {
                        let mut line = line;
                        line.insert(0, (true, vec![Span::plain("\n")]));
                        self.write_parts(block, at, &line, by[1])?;
                        let place = clash.and_then(|c| match c {
                            Clash::Lines { first, second } => Some(Place::Within {
                                block,
                                a: first,
                                between: "\n".into(),
                                b: second,
                            }),
                            Clash::End { .. } => None,
                        });
                        (None, place, None)
                    };
                    self.take_out(block, &own)?;
                    made
                }
            };
            if let Some(place) = place {
                self.remember_clash(place, by, bare, quiet)?;
            }
            patch = joined(patch, self.drop_emptied(block)?);
            if let Some(new) = new {
                patch.updated.push(new);
                patch.order_changed = true;
                // There may be a third writer's after it.
                todo.push(new);
            }
        }
        patch.updated.sort_unstable();
        patch.updated.dedup();
        Ok(Parted { patch, waiting })
    }

    /// What whoever made the changes since `before` had when making them.
    fn heard(&self, before: &VersionVector) -> VersionVector {
        let mut had = VersionVector::default();
        let doc = &self.inner.doc;
        for span in doc.oplog_vv().sub_iter(before) {
            let last = ID::new(span.peer, span.counter.end - 1);
            if let Some(vv) = doc.frontiers_to_vv(&last.into()) {
                had.merge(&vv);
            }
        }
        had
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
        let they_had = self.heard(before);
        let was = self.fork_at(before)?;
        let mut gone: Vec<BlockId> = removed.to_vec();
        gone.sort_by_key(|&b| std::cmp::Reverse(was.inner.layout.body_at(b)));
        gone.dedup();
        for block in gone {
            let Some(letters) = was.letters(block).filter(|l| !l.is_empty()) else {
                continue;
            };
            let there: HashSet<ID> = letters.iter().map(|l| l.id).collect();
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
            // A line that was tidied away as having no answer (`drop_bare`): this is one. It gets the
            // beginning it had, and no other, whatever the record says.
            let began = |s: &Started| {
                letters
                    .iter()
                    .map(|l| l.ch)
                    .take(s.start.chars().count())
                    .eq(s.start.chars())
            };
            if let Some(line) = was.started_for(block).filter(began) {
                self.copying(|page| page.write(new, 0, &[Span::plain(line.start.clone())]))?;
                let who = [line.by, self.last_writer(new)];
                let place = Place::Blocks { a: line.a, b: new };
                self.remember_clash(place, who, Some(line.start), line.quiet)?;
            }
            patch.updated.extend(p.updated);
            patch.order_changed = true;
        }
        patch.updated.sort_unstable();
        patch.updated.dedup();
        Ok(patch)
    }

    /// Writes parts of a line, those that are copies marked as such, and the rest as `by`'s.
    fn write_parts(
        &mut self,
        block: BlockId,
        at: usize,
        parts: &[Part],
        by: Option<Written>,
    ) -> Result<()> {
        let mut at = at;
        for (copy, spans) in parts {
            if *copy {
                self.copying(|page| page.write(block, at, spans))?;
            } else {
                self.moving(by, |page| page.write(block, at, spans))?;
            }
            at += utf16_len(&plain(spans));
        }
        Ok(())
    }

    /// Deletes ranges of a block's text, given first to last.
    fn take_out(&mut self, block: BlockId, ranges: &[(usize, usize)]) -> Result<()> {
        for &(start, end) in ranges.iter().rev() {
            self.delete_text(block, start, end - start)?;
        }
        Ok(())
    }

    /// Writes `spans` in a block, formatted as they are and not as what's around them.
    pub(super) fn write(&mut self, block: BlockId, at: usize, spans: &[Span]) -> Result<()> {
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

    /// The first clash in `block` that `turn` has something done about, and who wrote the two.
    /// `seen` is those it was told of already.
    #[allow(clippy::type_complexity)]
    fn next_fix(
        &self,
        known: &mut Known,
        seen: &mut HashSet<(ID, ID)>,
        block: BlockId,
        from_end: bool,
        mut turn: impl FnMut(ID, ID) -> Option<Turn>,
    ) -> Result<Option<(Pair, Fix, [Option<Written>; 2])>> {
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
        let clashes: Vec<(usize, ID, ID)> = (1..letters.len())
            .map(|i| (i, letters[i - 1].id, letters[i].id))
            .filter(|&(i, x, y)| {
                x.peer != y.peer
                    && !self.saw(known, x, y)
                    && !self.saw(known, y, x)
                    && !lines.ends(letters[i - 1].ch)
                    && !lines.ends(letters[i].ch)
                    && !self.copied(known, x)
                    && !self.copied(known, y)
            })
            .collect();
        // What was waited for is done from the end: a device that moves its text out must have
        // what comes after it on a line of its own by then.
        let order: Vec<usize> = if from_end {
            (0..clashes.len()).rev().collect()
        } else {
            (0..clashes.len()).collect()
        };
        for n in order {
            let (i, x, y) = clashes[n];
            if seen.contains(&(x, y)) {
                continue;
            }
            let first = self.writer(known, &letters, x, y);
            let second = self.writer(known, &letters, y, x);
            // One before with the same two writers does it all.
            let mut done = false;
            for &(_, a, b) in &clashes[..n] {
                done |= self.had(known, &second, a)
                    && !self.had(known, &first, a)
                    && self.had(known, &first, b)
                    && !self.had(known, &second, b);
            }
            if done {
                continue;
            }
            let Some(turn) = turn(x, y) else { continue };
            seen.insert((x, y));
            if let Some(fix) =
                self.fix(known, &content, lines, &letters, i, &first, &second, turn)?
            {
                let last = |w: &Writer| w.0.iter().map(|&id| self.written(id)).max_by_key(|w| w.at);
                return Ok(Some((Pair::of(x, y), fix, [last(&first), last(&second)])));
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
        turn: Turn,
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
        let same = home == content.id && only_here && one.trim() == two.trim();

        // How the second writer's line started: that may be in another block by now.
        let mut head = Vec::new();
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
            let spans = self.block(home)?.spans;
            for (a, b) in ranges(&there, |j| j >= from && knew[j]) {
                head.extend(cut(&spans, a, b));
            }
        }
        // What's after the clash in the line that was the home's isn't how it started.
        let home_len = head.len();
        for (a, b) in ranges(letters, |j| (start..i).contains(&j) && had[j].1) {
            head.extend(cut(&content.spans, a, b));
        }
        let before = plain(&head[..home_len]) + &text(start..i, BOTH);
        let after = text(i..end, BOTH);
        let sentences = lines.sentences && only_here;
        let long = before.chars().count() + after.chars().count() > SHORT;
        let mut alone = (before.trim().is_empty() && !lines.code)
            || (sentences && ends_sentence(&before))
            || (only_here && long);

        // The second writer's whole line.
        let mut whole_line: Vec<Part> = vec![(true, head.clone())];
        for j in i..end {
            if had[j].1 {
                let copy = had[j] == BOTH;
                let letter = cut(&content.spans, letters[j].at, letters[j].end());
                match whole_line.last_mut() {
                    Some((c, spans)) if *c == copy => add_spans(spans, letter),
                    _ => whole_line.push((copy, letter)),
                }
            }
        }
        let read = |line: &[Part]| -> String { line.iter().map(|(_, s)| plain(s)).collect() };
        let there = same || {
            let line = if alone && after.trim().is_empty() {
                two.trim().to_owned()
            } else {
                read(&whole_line)
            };
            self.is_there(known, content, &letters[start..i], second, &line, home)?
        };
        if there {
            return Ok(Some(match turn {
                Turn::First => Fix::Wait,
                Turn::Waited { .. } => Fix::Same { own },
            }));
        }

        if alone && !after.trim().is_empty() {
            let whole = sentences && ends_sentence(&one) && ends_sentence(&two);
            if long && only_here || whole {
                let spaced =
                    one.ends_with(char::is_whitespace) || two.starts_with(char::is_whitespace);
                return Ok(Some(Fix::Space {
                    at: (!spaced).then_some(letters[i].at),
                    // Two sentences are no question: the text has both.
                    clash: (!whole).then(|| Place::Within {
                        block: content.id,
                        a: one.trim_end().to_owned(),
                        between: format!(
                            "{}{}{}",
                            &one[one.trim_end().len()..],
                            if spaced { "" } else { " " },
                            &two[..two.len() - two.trim_start().len()]
                        ),
                        b: two.trim_start().to_owned(),
                    }),
                }));
            }
            alone = false;
        }
        // Where the line was empty, or a sentence was finished, what each added stands by itself.
        // Otherwise one of the two is probably right.
        let asked = !(before.trim().is_empty() && after.trim().is_empty())
            && !(alone && sentences && ends_sentence(&before));
        let blocks = lines.blocks && start == 0 && end == letters.len();

        if matches!(
            turn,
            Turn::First
                | Turn::Waited {
                    first_is_mine: true
                }
        ) {
            let at = letters[i - 1].end();
            let mut gone = Vec::new();
            let (mut goes_on, mut starts) = (Vec::new(), Vec::new());
            if alone {
                // The space after the sentence isn't how a line starts.
                if !before.is_empty() {
                    gone.extend(ranges(letters, |j| {
                        (i..end).contains(&j) && letters[i..=j].iter().all(|l| l.ch.is_whitespace())
                    }));
                }
            } else {
                for (a, b) in ranges(letters, |j| (i..end).contains(&j) && had[j].0) {
                    goes_on.extend(cut(&content.spans, a, b));
                }
                starts = head;
                gone.extend(ranges(letters, |j| {
                    ((start..i).contains(&j) && had[j] == SECOND)
                        || ((i..end).contains(&j) && had[j] == FIRST)
                }));
            }
            let clash = asked.then(|| {
                if alone {
                    return Clash::End { first: one.clone() };
                }
                let mine = |j: &usize| had[*j] != SECOND;
                let first: String = (start..i).filter(mine).map(|j| letters[j].ch).collect();
                let rest: String = (i..end)
                    .filter(|&j| had[j] != FIRST)
                    .map(|j| letters[j].ch)
                    .collect();
                Clash::Lines {
                    first: first + &plain(&goes_on),
                    second: plain(&starts) + &rest,
                }
            });
            return Ok(Some(Fix::Split {
                at,
                after: goes_on,
                before: starts,
                gone,
                block: blocks,
                home,
                clash,
            }));
        }

        let mut line = whole_line;
        if alone {
            let mut added = Vec::new();
            for &(a, b) in &own {
                added.extend(cut(&content.spans, a, b));
            }
            if !before.is_empty() {
                trim_start(&mut added);
            }
            line = vec![(false, added)];
        }
        // Right after the second writer's own text, where nobody else is writing, unless the line
        // goes on after it.
        let last = (start..end).rev().find(|&j| had[j] == SECOND).unwrap_or(i);
        let goes_on = (last + 1..end).any(|j| had[j].0);
        let upto = if goes_on { end - 1 } else { last };
        let at = letters[upto].end();
        let clash = asked.then(|| {
            if alone {
                return Clash::End { first: one.clone() };
            }
            Clash::Lines {
                first: (start..=upto)
                    .filter(|&j| had[j] != SECOND)
                    .map(|j| letters[j].ch)
                    .collect(),
                second: read(&line),
            }
        });
        Ok(Some(Fix::Move {
            own,
            at,
            line,
            block: blocks,
            home,
            clash,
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

/// Adds spans at the end, as one with the last where they're formatted alike.
fn add_spans(to: &mut Vec<Span>, spans: Vec<Span>) {
    for s in spans {
        match to.last_mut() {
            Some(last) if last.marks == s.marks => last.text.push_str(&s.text),
            _ => to.push(s),
        }
    }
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
pub(super) fn cut(spans: &[Span], start: usize, end: usize) -> Vec<Span> {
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
