// SPDX-License-Identifier: AGPL-3.0-or-later

//! What two devices answered differently, kept until someone looks.
//!
//! `page/apart` keeps both answers in the text, so nothing waits for anyone. Beside the text, in a
//! map of its own, the page remembers which lines those are, who wrote them and when, so the app can
//! say so and show them side by side. Being in the page, that syncs, also where the server can't
//! read. Not being in the text, it's not in search, in exports or on published pages, and an app
//! from before it doesn't see it.
//!
//! The records only point at the text. A line that has been deleted or made the same since is no
//! question any more, whatever its record says.
//!
//! **Two devices can choose differently**, not having heard of each other: each deletes what the
//! other kept, and both answers would be gone. So every device's choice has an entry of its own, and
//! one of them counts, the same everywhere ([`Page::choices`]). Whichever of the choosing devices
//! hears of the other first puts that answer back, so it waits for nobody
//! ([`Page::keep_chosen`]). When both do, the one's copy goes again.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;

use drusite_model::{Block, BlockId, BlockKind, Span};
use loro::{ID, LoroMap, LoroValue, VersionVector};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::apart::{COPY, Letter, cut};
use super::wrote::{Said, moved_from};
use super::{Page, Patch, utf16_len};
use crate::{Error, Result};

const CLASHES: &str = "clashes";

/// How the keys of choices start in that map. The other keys are records'.
const CHOICE: &str = "choice:";

/// The message of the change that takes back a choice.
pub(super) const BACK: &str = "back";

/// Who wrote an answer (a Loro peer), and when, in Unix seconds. In a page's records it's only
/// what someone wrote there: see `page/wrote`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Written {
    pub peer: u64,
    pub at: i64,
}

/// Where two answers are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "camelCase")]
pub(super) enum Place {
    /// Each is a block.
    Blocks { a: BlockId, b: BlockId },
    /// Both are in one block: `a`, then `between`, then `b`.
    Within {
        block: BlockId,
        a: String,
        between: String,
        b: String,
    },
    /// `a` ends a long line, and `b`, a block of its own, would end it instead.
    End {
        block: BlockId,
        a: String,
        b: BlockId,
    },
}

/// What a device chose for a question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Choice {
    /// The question's records.
    records: Vec<String>,
    /// `None` once it's taken back: it's a question again.
    answer: Option<String>,
    peer: u64,
    /// The writer's next operation at the time, so whether a version has the choice can be told.
    n: i32,
    /// One more than any choice for this question the device knew of. The highest counts, and of
    /// two that didn't know of each other, the higher peer's.
    turn: u32,
    /// The ones taken back that the device knew of (their peers and operations). One it didn't know
    /// of wrote the answers again, so it's a question after all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seen: Vec<(u64, i32)>,
    /// The block that was kept, and who wrote it, for a device that has deleted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line: Option<(Block, Option<Written>)>,
    /// In a block that stays one: the first letter of what was kept (its peer and counter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    letter: Option<(u64, i32)>,
    /// The answer was written again with this choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<Copied>,
    /// `peer` wrote this itself, as the page's changes show. Anyone can write that another chose,
    /// so without it nothing is deleted or written again for it.
    #[serde(skip)]
    theirs: bool,
}

/// An answer that was written again: the operations that did it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Copied {
    block: BlockId,
    /// The block was made for it.
    whole: bool,
    peer: u64,
    from: i32,
    to: i32,
}

/// The answer that counts, of the choices for one question; `None` while it's open.
fn counts(group: &[Choice]) -> Option<&String> {
    let first = group.first()?;
    let taken_back = group.iter().filter(|c| c.answer.is_none());
    let known = |c: &Choice| first.seen.contains(&(c.peer, c.n));
    first
        .answer
        .as_ref()
        .filter(|_| taken_back.into_iter().all(known))
}

impl Copied {
    fn has(&self, id: ID) -> bool {
        id.peer == self.peer && (self.from..self.to).contains(&id.counter)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    #[serde(flatten)]
    place: Place,
    by: [Option<Written>; 2],
    /// Block `b` was started for what someone else had written: how it read without that, and who
    /// started it (see [`Page::drop_bare`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bare: Option<(String, u64)>,
    /// Who wrote the lines, noted before a choice: when it's taken back, they're written again by
    /// whoever does that.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wrote: Vec<(BlockId, Written)>,
    /// Both stand by themselves, and nobody has to choose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    quiet: bool,
}

/// A line started for someone else's answer: the other one, and how it begins.
pub(super) struct Started {
    pub(super) a: BlockId,
    pub(super) by: Option<Written>,
    pub(super) start: String,
    pub(super) quiet: bool,
}

/// A line with more than one answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    /// The block it's in, or the first one.
    pub block: BlockId,
    /// Two or more, each different, in the page's order.
    pub answers: Vec<Answer>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub kind: BlockKind,
    /// The line as it reads with this answer.
    pub text: String,
    /// Who wrote it, where the page's changes show that.
    pub by: Option<Written>,
    /// Who it's said to be by. For an answer brought in from another entry of the day, that one's
    /// changes can show it.
    pub said: Said,
}

/// The most records, and the most choices, read of one page. Finding clashes stops at far fewer;
/// more than this were written by something else, and reading them must not hold up the app. The
/// first by their keys count, the same on every device.
const MOST_ENTRIES: usize = 5000;
/// The most text looked through for answers that share a block, in bytes.
const MOST_TEXT: usize = 64 << 20;
/// The most choices looked at for how the chosen line read.
const MOST_ASKED: usize = 4;
/// The most other lines of a question looked at for an answer.
const MOST_LINES: usize = 100;

/// `items` in groups: those with a key in common, also by way of others, together. The groups are
/// in the order of their first items, and so are the items in each.
fn together<T, K: Hash + Eq>(items: Vec<T>, keys: impl Fn(&T) -> Vec<K>) -> Vec<Vec<T>> {
    fn root(parents: &mut [usize], mut at: usize) -> usize {
        while parents[at] != at {
            parents[at] = parents[parents[at]];
            at = parents[at];
        }
        at
    }
    let mut parents: Vec<usize> = (0..items.len()).collect();
    let mut first: HashMap<K, usize> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        for key in keys(item) {
            let with = *first.entry(key).or_insert(i);
            let (a, b) = (root(&mut parents, i), root(&mut parents, with));
            parents[a.max(b)] = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<T>> = BTreeMap::new();
    for (i, item) in items.into_iter().enumerate() {
        groups.entry(root(&mut parents, i)).or_default().push(item);
    }
    groups.into_values().collect()
}

/// A question, as it's worked out: also its records' keys, and where each answer is.
struct Open {
    question: Question,
    keys: Vec<String>,
    spots: Vec<Spot>,
}

/// Where an answer is in a block, in UTF-16 code units, and who the records say wrote it.
struct Spot {
    block: BlockId,
    from: usize,
    to: usize,
    noted: Vec<Written>,
}

/// One of two answers that share a block: how the line reads with it, also where it may have had a
/// space more, and where it is.
struct Side {
    readings: Vec<String>,
    block: BlockId,
    from: usize,
    to: usize,
}

/// The two in one block, or at a long line's end.
const FIRST: &str = "a";
const SECOND: &str = "b";

impl Page {
    fn clash_map(&self) -> LoroMap {
        self.inner.doc.get_map(CLASHES)
    }

    fn entries<T: DeserializeOwned>(&self, choices: bool) -> BTreeMap<String, T> {
        let mut texts = BTreeMap::new();
        self.clash_map().for_each(|key, value| {
            if key.starts_with(CHOICE) == choices
                && let Some(LoroValue::String(s)) = value.into_value().ok()
            {
                texts.insert(key.to_owned(), s);
            }
        });
        texts
            .into_iter()
            .take(MOST_ENTRIES)
            // What a later version wrote in another way isn't shown.
            .filter_map(|(key, s)| Some((key, serde_json::from_str(&s).ok()?)))
            .collect()
    }

    fn records(&self) -> BTreeMap<String, Record> {
        self.entries(false)
    }

    /// The choices that were made, those for the same question together, and the one that counts
    /// first.
    fn choices(&self) -> Vec<Vec<Choice>> {
        let map = self.clash_map();
        let mut all: Vec<Choice> = self
            .entries::<Choice>(true)
            .into_iter()
            .map(|(key, choice)| Choice {
                theirs: map.get_last_editor(&key) == Some(choice.peer),
                ..choice
            })
            .collect();
        all.sort_by_key(|c| std::cmp::Reverse((c.turn, c.peer)));
        // One device may have known of an answer more than the other.
        together(all, |c| c.records.clone())
    }

    fn write_choice(&mut self, choice: &Choice) -> Result<()> {
        let first = choice.records.first().map_or("", String::as_str);
        let key = format!("{CHOICE}{}:{first}", choice.peer);
        self.write_entry(&key, Some(choice))
    }

    /// This device's next operation.
    fn next_op(&self) -> i32 {
        self.version().get(&self.peer()).copied().unwrap_or(0)
    }

    fn write_entry<T: Serialize>(&mut self, key: &str, entry: Option<&T>) -> Result<()> {
        let json = entry
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| Error::Invalid(e.to_string()))?;
        let inner = &mut self.inner;
        self.guard.run(|| {
            let map = inner.doc.get_map(CLASHES);
            match json {
                Some(json) => map.insert(key, json)?,
                None => map.delete(key)?,
            }
            inner.commit();
            Ok(())
        })
    }

    /// Whether the page remembers any clash, open or not: a cheap look before [`Self::questions`].
    pub fn has_clashes(&self) -> bool {
        !self.clash_map().is_empty()
    }

    pub(super) fn remember_clash(
        &mut self,
        place: Place,
        by: [Option<Written>; 2],
        bare: Option<String>,
        quiet: bool,
    ) -> Result<()> {
        let key = match &place {
            Place::Blocks { b, .. } | Place::End { b, .. } => b.to_string(),
            Place::Within { .. } => BlockId::new().to_string(),
        };
        let record = Record {
            place,
            by,
            bare: bare.map(|b| (b, self.peer())),
            wrote: Vec::new(),
            quiet,
        };
        self.write_entry(&key, Some(&record))
    }

    /// Remembers that two blocks answer the same thing differently (two entries for a day, made
    /// one).
    pub fn remember_blocks_clash(
        &mut self,
        a: BlockId,
        b: BlockId,
        by: [Option<Written>; 2],
    ) -> Result<()> {
        self.remember_clash(Place::Blocks { a, b }, by, None, false)
    }

    /// What `block` was started for, if it was for someone else's answer.
    pub(super) fn started_for(&self, block: BlockId) -> Option<Started> {
        self.records().into_values().find_map(|r| match r.place {
            Place::Blocks { a, b } if b == block => r.bare.map(|(start, _)| Started {
                a,
                by: r.by[0],
                start,
                quiet: r.quiet,
            }),
            _ => None,
        })
    }

    /// Both devices parted the same two answers at once: the one started a line for the other's
    /// text, and the other moved its text to a line of its own. The first is left without an
    /// answer, "Energy:", and goes. The device that started it does that, when it hears of it.
    ///
    /// A line someone empties, to answer it anew, stays: its answer isn't in another line.
    pub(super) fn drop_bare(
        &mut self,
        before: &VersionVector,
        mine: impl Fn(u64) -> bool,
    ) -> Result<Patch> {
        let mut patch = Patch::default();
        let mut was = None;
        for (line, others, by) in self.bare_lines()? {
            if !mine(by) {
                continue;
            }
            if was.is_none() {
                was = Some(self.fork_at(before)?);
            }
            let Some(was) = &was else { continue };
            let bare = text_of(self, line);
            if text_of(was, line) == bare {
                continue;
            }
            // It may have held the answers of two. Each is in another line now, or was the same as
            // one that is.
            let there: Vec<(Written, String)> =
                others.iter().flat_map(|o| self.typed_in(*o)).collect();
            let elsewhere =
                |(by, text): (&Written, &String)| there.iter().any(|(b, t)| b == by || t == text);
            if was.typed_in(line).iter().all(elsewhere) {
                patch = joined(patch, self.delete_block(line)?);
            }
        }
        Ok(patch)
    }

    /// This device has just taken an answer out of `line`: if that was a line made for one, and
    /// nothing is left in it, it goes.
    pub(super) fn drop_emptied(&mut self, line: BlockId) -> Result<Patch> {
        if self.bare_lines()?.iter().any(|(b, ..)| *b == line) {
            return self.delete_block(line);
        }
        Ok(Patch::default())
    }

    /// The lines that were started for an answer and have none: each with the question's other
    /// lines, and who started it. When it goes, its record stays, as that says the lines on either
    /// side of it are one question.
    #[allow(clippy::type_complexity)]
    fn bare_lines(&self) -> Result<Vec<(BlockId, Vec<BlockId>, u64)>> {
        let two = |r: &Record| match &r.place {
            Place::Blocks { a, b } | Place::End { block: a, b, .. } => Some([*a, *b]),
            Place::Within { .. } => None,
        };
        let pairs: Vec<([BlockId; 2], Record)> = self
            .records()
            .into_values()
            .filter_map(|r| Some((two(&r)?, r)))
            .collect();
        let mut out = Vec::new();
        // The lines of the same question, also by way of a third.
        for question in together(pairs, |(lines, _)| lines.to_vec()) {
            let lines: BTreeSet<BlockId> = question
                .iter()
                .flat_map(|(lines, _)| *lines)
                .filter(|l| self.position(*l).is_some())
                .collect();
            for ([_, b], r) in &question {
                let Some((bare, by)) = &r.bare else {
                    continue;
                };
                if !lines.contains(b) || self.block(*b)?.text() != *bare || !self.only_repeated(*b)
                {
                    continue;
                }
                let others = lines.iter().copied().filter(|l| l != b);
                let others: Vec<BlockId> = others.take(MOST_LINES).collect();
                if !others.is_empty() {
                    out.push((*b, others, *by));
                }
            }
        }
        Ok(out)
    }

    /// Whether all there is in a line was only repeated there when two answers were parted, so that
    /// nothing anyone wrote goes with it.
    fn only_repeated(&self, line: BlockId) -> bool {
        self.letters(line).is_some_and(|letters| {
            letters.iter().all(|l| {
                let change = self.inner.doc.get_change(l.id);
                change.is_some_and(|c| c.message.as_deref() == Some(COPY))
            })
        })
    }

    /// What each typed in a line, and when, without what was only repeated there when two answers
    /// were parted.
    fn typed_in(&self, line: BlockId) -> BTreeMap<Written, String> {
        let mut out: BTreeMap<Written, String> = BTreeMap::new();
        for l in self.letters(line).unwrap_or_default() {
            let change = self.inner.doc.get_change(l.id);
            if change.is_none_or(|c| c.message.as_deref() != Some(COPY)) {
                out.entry(self.written(l.id)).or_default().push(l.ch);
            }
        }
        out
    }

    /// Who wrote in a block last, and when, as the page says: whoever typed it, wherever it was
    /// moved or copied to since. It says where to look for who did (`page/wrote`), and isn't to be
    /// shown as it is.
    pub fn last_writer(&self, block: BlockId) -> Option<Written> {
        let letters = self.letters(block).unwrap_or_default();
        self.said_in(&letters).or_else(|| {
            let mut noted = self.records().into_values().flat_map(|r| r.wrote);
            noted.find_map(|(b, w)| (b == block).then_some(w))
        })
    }

    /// Who the change that wrote the latest of these letters says wrote them. `None` where it put
    /// back what had been there, or only repeated what everyone had.
    fn said_in(&self, letters: &[Letter]) -> Option<Written> {
        let doc = &self.inner.doc;
        let mut change: Option<loro::ChangeMeta> = None;
        let mut latest: Option<(u32, Option<Written>)> = None;
        for l in letters.iter().filter(|l| !l.ch.is_whitespace()) {
            let of = |c: &loro::ChangeMeta| {
                let at = usize::try_from(l.id.counter - c.id.counter);
                (c.id.peer == l.id.peer && at.is_ok_and(|at| at < c.len))
                    .then(|| u32::try_from(l.id.counter - c.id.counter).unwrap_or(0))
            };
            if change.as_ref().and_then(of).is_none() {
                change = doc.get_change(l.id);
            }
            let Some((c, at)) = change.as_ref().and_then(|c| Some((c, of(c)?))) else {
                continue;
            };
            let message = c.message.as_deref();
            let lamport = c.lamport + at;
            if message == Some(COPY) || latest.is_some_and(|(than, _)| than >= lamport) {
                continue;
            }
            let put_back = message.is_some_and(|m| m == BACK || m.starts_with("restore:"));
            latest = Some((lamport, (!put_back).then(|| self.written(l.id))));
        }
        latest?.1
    }

    pub(super) fn written(&self, id: ID) -> Written {
        let change = self.inner.doc.get_change(id);
        let moved = change
            .as_ref()
            .and_then(|c| moved_from(c.message.as_deref()));
        moved.unwrap_or(Written {
            peer: id.peer,
            at: change.map_or(0, |c| c.timestamp),
        })
    }

    /// The lines with more than one answer nobody has looked at yet, in the page's order.
    pub fn questions(&self) -> Result<Vec<Question>> {
        let mut writers = self.writers();
        let mut questions = Vec::new();
        for open in self.open_questions()? {
            let mut q = open.question;
            for (a, spot) in q.answers.iter_mut().zip(&open.spots) {
                if !writers.may_read(self.block_len(spot.block)) {
                    continue;
                }
                a.said.by = self.said_at(spot);
                if let Some((by, reading)) = writers.find(&a.said) {
                    a.by = Some(by);
                    a.text.clone_from(&a.said.readings[reading]);
                }
            }
            questions.push(q);
        }
        Ok(questions)
    }

    /// How long a block's text is, in letters.
    fn block_len(&self, block: BlockId) -> usize {
        let text = self.inner.layout.text_range(block);
        text.map_or(0, |(start, end)| end - start)
    }

    /// Who the page says wrote an answer: the changes its letters are from first, then the records.
    fn said_at(&self, spot: &Spot) -> Vec<Written> {
        let mut letters = self.letters(spot.block).unwrap_or_default();
        letters.retain(|l| (spot.from..spot.to).contains(&l.at));
        let mut by: Vec<Written> = Vec::new();
        for w in self.said_in(&letters).into_iter().chain(spot.noted.clone()) {
            if !by.contains(&w) {
                by.push(w);
            }
        }
        by
    }

    /// The questions somebody has chosen an answer for: which, by the question's ID.
    pub fn chosen(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for group in self.choices() {
            let Some(answer) = counts(&group) else {
                continue;
            };
            for key in group.iter().flat_map(|c| &c.records) {
                out.insert(key.clone(), answer.clone());
            }
        }
        out
    }

    /// The questions. Who wrote the answers isn't looked up yet.
    fn open_questions(&self) -> Result<Vec<Open>> {
        let mut out = Vec::new();
        let mut pairs: Vec<(String, [BlockId; 2], [Option<Written>; 2])> = Vec::new();
        let chosen = self.chosen();
        let mut looked_through = 0;
        let mut wrote_before: HashMap<BlockId, Written> = HashMap::new();
        for (key, r) in self.records() {
            for (b, w) in &r.wrote {
                wrote_before.entry(*b).or_insert(*w);
            }
            if r.quiet || chosen.contains_key(&key) {
                continue;
            }
            match &r.place {
                Place::Blocks { a, b } => pairs.push((key, [*a, *b], r.by)),
                place => {
                    let (Place::Within { block, .. }
                    | Place::End { block, .. }
                    | Place::Blocks { a: block, .. }) = place;
                    looked_through += self.block_len(*block);
                    if looked_through > MOST_TEXT {
                        continue;
                    }
                    let Some((block, sides)) = self.both_ways(place)? else {
                        continue;
                    };
                    let [first, second] = &sides;
                    if first.readings[0].trim() == second.readings[0].trim() {
                        continue;
                    }
                    let kind = self.block(block)?.kind;
                    let lines =
                        matches!(place, Place::Within { between, .. } if between.contains('\n'));
                    let mut answers = Vec::new();
                    let mut spots = Vec::new();
                    for ((id, side), by) in [FIRST, SECOND].into_iter().zip(sides).zip(r.by) {
                        answers.push(Answer {
                            id: id.to_owned(),
                            kind: kind.clone(),
                            text: side.readings[0].clone(),
                            by: None,
                            said: Said::of(side.readings, !lines),
                        });
                        spots.push(Spot {
                            block: side.block,
                            from: side.from,
                            to: side.to,
                            noted: by.into_iter().collect(),
                        });
                    }
                    out.push(Open {
                        question: Question {
                            id: key.clone(),
                            block,
                            answers,
                        },
                        keys: vec![key],
                        spots,
                    });
                }
            }
        }
        // Three devices' answers are pairs with a block in common: one question.
        for question in together(pairs, |(_, blocks, _)| blocks.to_vec()) {
            let mut keys = Vec::new();
            let mut who: BTreeMap<BlockId, Option<Written>> = BTreeMap::new();
            for (key, blocks, by) in question {
                keys.push(key);
                for (b, w) in blocks.into_iter().zip(by) {
                    let known = who.entry(b).or_insert(w);
                    *known = known.or(w);
                }
            }
            let mut there: Vec<(usize, Block, Option<Written>)> = Vec::new();
            for (b, w) in who {
                if let Some(at) = self.position(b) {
                    there.push((at, self.block(b)?, w));
                }
            }
            there.sort_by_key(|(at, ..)| *at);
            let mut texts = BTreeSet::new();
            there.retain(|(_, b, _)| texts.insert(b.text().trim().to_owned()));
            let [(_, first, _), _, ..] = there.as_slice() else {
                continue;
            };
            let block = first.id;
            let mut answers = Vec::new();
            let mut spots = Vec::new();
            for (_, b, by) in there {
                let text = b.text();
                answers.push(Answer {
                    id: b.id.to_string(),
                    by: None,
                    said: Said::of(vec![text.clone()], true),
                    text,
                    kind: b.kind,
                });
                spots.push(Spot {
                    block: b.id,
                    from: 0,
                    to: usize::MAX,
                    // Who wrote what's there now comes first: when it was parted, another's could
                    // have been there too.
                    noted: wrote_before
                        .get(&b.id)
                        .copied()
                        .into_iter()
                        .chain(by)
                        .collect(),
                });
            }
            keys.sort_unstable();
            out.push(Open {
                question: Question {
                    id: keys[0].clone(),
                    block,
                    answers,
                },
                keys,
                spots,
            });
        }
        out.sort_by_key(|o| (self.position(o.question.block), o.question.id.clone()));
        Ok(out)
    }

    /// The line with the one answer and with the other, for two that are in one block or share its
    /// beginning. `None` once the text isn't there as it was.
    fn both_ways(&self, place: &Place) -> Result<Option<(BlockId, [Side; 2])>> {
        Ok(match place {
            Place::Blocks { .. } => None,
            Place::Within {
                block,
                a,
                between,
                b,
            } => {
                let Some((text, start)) = self.find_in(*block, &format!("{a}{between}{b}"))? else {
                    return Ok(None);
                };
                let (before, rest) = text.split_at(start);
                let after = &rest[a.len() + between.len() + b.len()..];
                let side = |answer: &str, from: usize| {
                    let readings = if between.contains('\n') {
                        vec![answer.to_owned()]
                    } else {
                        // The space between the two may have been part of the one or the other.
                        vec![
                            format!("{before}{answer}{after}"),
                            format!("{before}{answer} {after}"),
                            format!("{before} {answer}{after}"),
                        ]
                    };
                    Side {
                        readings,
                        block: *block,
                        from,
                        to: from + utf16_len(answer),
                    }
                };
                let from = utf16_len(before);
                let second = from + utf16_len(a) + utf16_len(between);
                Some((*block, [side(a, from), side(b, second)]))
            }
            Place::End { block, a, b } => {
                let Some((text, start)) = self.find_in(*block, a)? else {
                    return Ok(None);
                };
                if self.position(*b).is_none() {
                    return Ok(None);
                }
                let before = &text[..start];
                let other = self.block(*b)?.text();
                let first = Side {
                    readings: vec![text.clone()],
                    block: *block,
                    from: utf16_len(before),
                    to: usize::MAX,
                };
                let second = Side {
                    readings: vec![format!("{before}{other}"), format!("{before} {other}")],
                    block: *b,
                    from: 0,
                    to: usize::MAX,
                };
                Some((*block, [first, second]))
            }
        })
    }

    /// Where the last `what` in a block's text starts, in bytes, and the text.
    fn find_in(&self, block: BlockId, what: &str) -> Result<Option<(String, usize)>> {
        if self.position(block).is_none() || what.is_empty() {
            return Ok(None);
        }
        let text = self.block(block)?.text();
        let at = text.rfind(what);
        Ok(at.map(|at| (text, at)))
    }

    /// Settles a question: `keep` is the answer that stays, and the others go; `None` keeps them
    /// all, as lines of the page like any other. Also gives the version just before, which is what
    /// [`Self::unsettle`] goes back to.
    pub fn settle(&mut self, question: &str, keep: Option<&str>) -> Result<(Patch, VersionVector)> {
        let Open {
            question: q,
            keys,
            spots,
        } = self
            .open_questions()?
            .into_iter()
            .find(|o| o.question.id == question)
            .ok_or_else(|| Error::Invalid("that's settled already".into()))?;
        if keep.is_some_and(|keep| !q.answers.iter().any(|a| a.id == keep)) {
            return Err(Error::Invalid("that isn't one of the answers".into()));
        }
        let mut records = self.records();
        let Some(keep) = keep else {
            let before = self.version();
            for key in keys {
                self.write_entry::<Record>(&key, None)?;
            }
            return Ok((Patch::default(), before));
        };
        let wrote: Vec<(BlockId, Written)> = q
            .answers
            .iter()
            .zip(&spots)
            .filter_map(|(a, spot)| Some((a.id.parse().ok()?, *self.said_at(spot).first()?)))
            .collect();
        if let Some(record) = records.get_mut(&keys[0])
            && record.wrote != wrote
        {
            record.wrote = wrote;
            let record = record.clone();
            self.write_entry(&keys[0], Some(&record))?;
        }
        let before = self.version();
        let earlier = self.choices_for(&keys);
        let mut choice = Choice {
            answer: Some(keep.to_owned()),
            peer: self.peer(),
            n: self.next_op(),
            turn: earlier
                .iter()
                .map(|c| c.turn)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
            seen: earlier
                .iter()
                .filter(|c| c.answer.is_none())
                .map(|c| (c.peer, c.n))
                .collect(),
            line: match keep.parse() {
                Ok(block) => Some((self.block(block)?, self.last_writer(block))),
                Err(_) => None,
            },
            letter: None,
            copy: None,
            theirs: true,
            records: keys,
        };
        let mut patch = Patch::default();
        for key in &choice.records {
            let Some(record) = records.remove(key) else {
                continue;
            };
            let p = match &record.place {
                Place::Blocks { a, b } => {
                    let mut p = Patch::default();
                    for gone in [a, b] {
                        if gone.to_string() != keep && self.position(*gone).is_some() {
                            p = joined(p, self.delete_block(*gone)?);
                        }
                    }
                    p
                }
                Place::Within {
                    block,
                    a,
                    between,
                    b,
                } => match self.find_in(*block, &format!("{a}{between}{b}"))? {
                    None => Patch::default(),
                    Some((text, start)) => {
                        let (from, gone) = if keep == FIRST {
                            (start + a.len(), format!("{between}{b}"))
                        } else {
                            (start, format!("{a}{between}"))
                        };
                        let p =
                            self.delete_text(*block, utf16_len(&text[..from]), utf16_len(&gone))?;
                        choice.letter = self.letter_at(*block, utf16_len(&text[..start]));
                        p
                    }
                },
                Place::End { block, a, b } => match self.find_in(*block, a)? {
                    None => Patch::default(),
                    Some((text, start)) if keep == FIRST => {
                        choice.letter = self.letter_at(*block, utf16_len(&text[..start]));
                        self.delete_block(*b)?
                    }
                    Some((text, start)) => {
                        let at = utf16_len(&text[..start]);
                        let spans = self.block(*b)?.spans;
                        let by = self.last_writer(*b);
                        self.delete_text(*block, at, utf16_len(a))?;
                        let from = self.next_op();
                        self.moving(by, |page| page.write(*block, at, &spans))?;
                        choice.letter = self.letter_at(*block, at);
                        choice.copy = Some(self.copy_since(*block, false, from));
                        let mut p = self.delete_block(*b)?;
                        p.updated.push(*block);
                        p
                    }
                },
            };
            patch = joined(patch, p);
        }
        self.write_choice(&choice)?;
        patch.updated.retain(|b| self.position(*b).is_some());
        Ok((patch, before))
    }

    /// What was chosen before for a question.
    fn choices_for(&self, records: &[String]) -> Vec<Choice> {
        let of_it = |c: &Choice| c.records.iter().any(|k| records.contains(k));
        let groups = self.choices().into_iter();
        groups.filter(|g| g.iter().any(of_it)).flatten().collect()
    }

    fn letter_at(&self, block: BlockId, at: usize) -> Option<(u64, i32)> {
        let letter = self.letters(block)?.into_iter().find(|l| l.at == at)?;
        Some((letter.id.peer, letter.id.counter))
    }

    /// What this device has written since its operation `from`.
    fn copy_since(&self, block: BlockId, whole: bool, from: i32) -> Copied {
        Copied {
            block,
            whole,
            peer: self.peer(),
            from,
            to: self.next_op(),
        }
    }

    /// Takes a choice back: `before` is what [`Self::settle`] gave, and `after` the version after it.
    pub fn unsettle(&mut self, before: &VersionVector, after: &VersionVector) -> Result<Patch> {
        let then = self.fork_at(after)?.choices().into_iter().flatten();
        let made: Vec<Choice> = then
            .filter(|c| !before.includes_id(ID::new(c.peer, c.n)))
            .collect();
        let of_it = |c: &Choice| {
            let mut records = made.iter().flat_map(|m| &m.records);
            records.any(|k| c.records.contains(k))
        };
        let groups = self.choices().into_iter();
        let groups: Vec<Vec<Choice>> = groups.filter(|g| g.iter().any(of_it)).collect();
        let mut patch = self.labelled(BACK.to_owned(), |page| page.revert_change(before, after))?;
        for group in groups {
            patch = joined(patch, self.ask_of_copies(&group)?);
            let mut records = all_records(&group);
            records.extend(
                group
                    .iter()
                    .filter_map(|c| Some(c.copy.as_ref()?.block.to_string())),
            );
            let known = self.records();
            records.retain(|k| known.contains_key(k));
            self.write_choice(&Choice {
                records,
                answer: None,
                peer: self.peer(),
                n: self.next_op(),
                turn: group[0].turn.saturating_add(1),
                seen: Vec::new(),
                line: None,
                letter: None,
                copy: None,
                theirs: true,
            })?;
        }
        Ok(patch)
    }

    /// A question that's open again: an answer that's only there as a copy is one of its answers, and
    /// a copy of one that's there too goes.
    fn ask_of_copies(&mut self, group: &[Choice]) -> Result<Patch> {
        let mut patch = Patch::default();
        let records = all_records(group);
        for c in group {
            let Some(copy) = c.copy.as_ref().filter(|c| c.whole) else {
                continue;
            };
            let known = self.records();
            if self.position(copy.block).is_none() || known.contains_key(&copy.block.to_string()) {
                continue;
            }
            let there = |b: &BlockId| *b != copy.block && self.position(*b).is_some();
            let written = c.answer.as_ref().and_then(|a| a.parse().ok());
            if written.is_some_and(|b| there(&b)) {
                patch = joined(patch, self.take_out_copy(c)?);
                continue;
            }
            let other = records.iter().find_map(|k| match known.get(k)?.place {
                Place::Blocks { a, b } => [a, b].into_iter().find(there),
                _ => None,
            });
            if let Some(other) = other {
                let by = [self.last_writer(other), self.last_writer(copy.block)];
                self.remember_blocks_clash(other, copy.block, by)?;
            }
        }
        Ok(patch)
    }

    /// Of the choices for `answer`, the first whose line or text is on the page: as it was written, or
    /// else a copy.
    fn holder<'a>(&self, group: &'a [Choice], answer: &str) -> Option<&'a Choice> {
        let same = |c: &&Choice| c.answer.as_deref() == Some(answer);
        let (copies, written): (Vec<_>, Vec<_>) =
            group.iter().filter(same).partition(|c| c.copy.is_some());
        written.into_iter().chain(copies).find(|c| self.holds(c))
    }

    fn holds(&self, c: &Choice) -> bool {
        if c.line.is_some() {
            return held(c).is_some_and(|b| self.position(b).is_some());
        }
        self.place_of(c)
            .is_some_and(|(block, _)| self.find_letter(block, c.letter).is_some())
    }

    /// Where a letter is now, if it's still in the block.
    fn find_letter(&self, block: BlockId, letter: Option<(u64, i32)>) -> Option<usize> {
        let (peer, counter) = letter?;
        let id = ID::new(peer, counter);
        self.letters(block)?
            .iter()
            .find(|l| l.id == id)
            .map(|l| l.at)
    }

    /// For an answer in a block that stays one: the block, and the answers with who wrote them.
    #[allow(clippy::type_complexity)]
    fn place_of(&self, c: &Choice) -> Option<(BlockId, [(String, Option<Written>); 2])> {
        let record = self.records().remove(c.records.first()?)?;
        let [x, y] = record.by;
        match record.place {
            Place::Within { block, a, b, .. } => Some((block, [(a, x), (b, y)])),
            Place::End { block, a, .. } => Some((block, [(a, x), (String::new(), y)])),
            Place::Blocks { .. } => None,
        }
    }

    /// After changes from elsewhere were imported: where devices had chosen differently, and so
    /// deleted each other's answers, leaves the one that counts, once. If it's gone, a device that
    /// chose puts it back.
    pub(super) fn keep_chosen(
        &mut self,
        before: &VersionVector,
        mine: impl Fn(u64) -> bool,
    ) -> Result<Patch> {
        let mut patch = Patch::default();
        let mut was = None;
        for group in self.choices() {
            let Some(answer) = counts(&group).cloned() else {
                patch = joined(patch, self.ask_of_copies(&group)?);
                continue;
            };
            let holder = self.holder(&group, &answer);
            for c in &group {
                let Some(copy) = &c.copy else { continue };
                if holder != Some(c) && !(copy.whole && copy.block.to_string() == answer) {
                    patch = joined(patch, self.take_out_copy(c)?);
                }
            }
            let differ = |c: &Choice| c.answer.as_ref().is_some_and(|a| *a != answer);
            let news = |c: &Choice| !before.includes_id(ID::new(c.peer, c.n));
            if !group.iter().any(differ) || !group.iter().any(news) {
                continue;
            }
            // Only a device that chose here itself puts anything right, and only in what it chose
            // between: the rest of the records can have been written by anyone, about any line.
            let Some(mine) = group.iter().find(|c| c.theirs && mine(c.peer)).cloned() else {
                continue;
            };
            let Some(asked) = self.before(ID::new(mine.peer, mine.n)) else {
                continue;
            };
            let lines = asked.lines_of(&mine);
            // Another's answer is still there if taking a choice back had written it again.
            for (line, _) in group.iter().filter_map(|c| c.line.as_ref()) {
                if line.id.to_string() != answer
                    && lines.contains(&line.id)
                    && self.position(line.id).is_some()
                    && self.block(line.id)?.text() == line.text()
                {
                    patch = joined(patch, self.delete_block(line.id)?);
                }
            }
            if holder.is_some() {
                continue;
            }
            if was.is_none() {
                was = Some(self.fork_at(before)?);
            }
            let Some(was) = &was else { continue };
            let had = was.holder(&group, &answer);
            // This device knew that it counts, and the line has been deleted since.
            if had.is_none() && counts(&was.choices_for(&all_records(&group))) == Some(&answer) {
                continue;
            }
            let had = had.filter(|c| c.theirs);
            let n = self.next_op();
            let done = if mine.line.is_some() {
                self.line_again(was, &group, &answer, &lines, had)?
            } else {
                self.text_again(was, &asked, &group, &answer, &mine, had)?
            };
            let Some((copy, letter, p)) = done else {
                continue;
            };
            patch = joined(patch, p);
            self.write_choice(&Choice {
                records: mine.records,
                peer: self.peer(),
                n,
                turn: group[0].turn.saturating_add(1),
                letter,
                copy: Some(copy),
                ..group[0].clone()
            })?;
        }
        Ok(patch)
    }

    /// The lines a choice was between, on a page as its device had it.
    fn lines_of(&self, c: &Choice) -> BTreeSet<BlockId> {
        let records = self.records();
        let of_it = c.records.iter().filter_map(|k| records.get(k));
        of_it
            .flat_map(|r| match r.place {
                Place::Blocks { a, b } => vec![a, b],
                _ => Vec::new(),
            })
            .collect()
    }

    /// The answer's line as someone who chose it had it: from the page's history, as what a choice
    /// says it read like is only what someone wrote.
    fn line_chosen(&self, group: &[Choice], answer: &str) -> Option<(Block, Option<Written>)> {
        let chose = group
            .iter()
            .filter(|c| c.theirs && c.answer.as_deref() == Some(answer));
        chose.take(MOST_ASKED).find_map(|c| {
            // What was written again was there once it had been; the rest, before the choice.
            let next = c.copy.as_ref().map_or(c.n, |copy| copy.to);
            let page = self.before(ID::new(c.peer, next))?;
            let block = page.block(held(c)?).ok()?;
            let by = page.last_writer(block.id);
            Some((block, by))
        })
    }

    /// Puts back the block that was chosen (as `had` had it, if any), where it was, or where one of
    /// `lines`, which it was chosen from, was.
    #[allow(clippy::type_complexity)]
    fn line_again(
        &mut self,
        was: &Self,
        group: &[Choice],
        answer: &str,
        lines: &BTreeSet<BlockId>,
        had: Option<&Choice>,
    ) -> Result<Option<(Copied, Option<(u64, i32)>, Patch)>> {
        let known = had.and_then(held).and_then(|b| {
            let block = was.block(b).ok()?;
            Some((block, was.last_writer(b)))
        });
        let Some((like, by)) = known.or_else(|| self.line_chosen(group, answer)) else {
            return Ok(None);
        };
        let chosen = had.into_iter().chain(group).filter_map(held);
        let mut spots = chosen.chain(lines.iter().copied());
        let order = was.order();
        let spot = spots.find_map(|b| was.position(b)).unwrap_or(order.len());
        let there = |b: &&BlockId| self.position(**b).is_some();
        // After the nearest line above that's still there, or before the nearest one below.
        let above = match order[..spot].iter().rev().find(there) {
            Some(above) => Some(*above),
            None => order[spot..]
                .iter()
                .find(there)
                .and_then(|below| self.block_before(*below)),
        };
        let from = self.next_op();
        let (new, patch) = self.insert_block_after(above, like.kind)?;
        self.moving(by, |page| page.write(new, 0, &like.spans))?;
        if like.indent > 0 {
            self.set_indent(new, like.indent)?;
        }
        self.set_look(new, like.style)?;
        Ok(Some((self.copy_since(new, true, from), None, patch)))
    }

    /// Puts back the text that was chosen, in a block that stays one. `asked` is the page as this
    /// device had it when it chose, `mine`.
    #[allow(clippy::type_complexity)]
    fn text_again(
        &mut self,
        was: &Self,
        asked: &Self,
        group: &[Choice],
        answer: &str,
        mine: &Choice,
        had: Option<&Choice>,
    ) -> Result<Option<(Copied, Option<(u64, i32)>, Patch)>> {
        let Some((block, [a, b])) = asked.place_of(mine) else {
            return Ok(None);
        };
        let (kept, by) = if answer == FIRST { a } else { b };
        let (Some(now), Some(then)) = (self.letters(block), was.letters(block)) else {
            return Ok(None);
        };
        if self.position(block).is_none() || kept.is_empty() {
            return Ok(None);
        }
        let spots = had.into_iter().chain(group.iter().filter(|c| c.theirs));
        let at = spots
            .filter_map(|c| was.find_letter(block, c.letter))
            .next();
        // After the letter that was before it, or the nearest one that's still there.
        let place = then
            .iter()
            .rev()
            .filter(|l| at.is_none_or(|at| l.at < at))
            .find_map(|l| now.iter().find(|n| n.id == l.id))
            .map_or(0, super::apart::Letter::end);
        let formatted = match at.filter(|_| had.is_some()) {
            Some(at) => cut(&was.block(block)?.spans, at, at + utf16_len(&kept)),
            None => Vec::new(),
        };
        let reads: String = formatted.iter().map(|s| s.text.as_str()).collect();
        let spans = if reads == kept {
            formatted
        } else {
            vec![Span::plain(kept)]
        };
        let from = self.next_op();
        self.moving(by, |page| page.write(block, place, &spans))?;
        let patch = Patch {
            updated: vec![block],
            ..Patch::default()
        };
        let letter = self.letter_at(block, place);
        Ok(Some((self.copy_since(block, false, from), letter, patch)))
    }

    /// Takes out an answer that was written again, unless someone who had it wrote in its line. What
    /// was only typed at the same place, before anyone knew of the copy, stays without it.
    fn take_out_copy(&mut self, c: &Choice) -> Result<Patch> {
        let mut patch = Patch::default();
        let Some(copy) = &c.copy else {
            return Ok(patch);
        };
        // A device says so of what it wrote itself, and of nothing else.
        if self.position(copy.block).is_none() || !c.theirs || copy.peer != c.peer {
            return Ok(patch);
        }
        let Some(letters) = self.letters(copy.block) else {
            return Ok(patch);
        };
        if copy.whole {
            let mut others = letters.iter().map(|l| l.id).filter(|&id| !copy.has(id));
            let made = ID::new(copy.peer, copy.from);
            if others.clone().next().is_none() {
                let marker = self.marker_id(copy.block);
                if marker.is_some_and(|id| copy.has(id)) {
                    return self.delete_block(copy.block);
                }
                return Ok(patch);
            }
            if others.any(|id| self.knew(id, made)) {
                return Ok(patch);
            }
        }
        for l in letters.iter().rev().filter(|l| copy.has(l.id)) {
            patch = joined(patch, self.delete_text(copy.block, l.at, l.end() - l.at)?);
        }
        Ok(patch)
    }
}

/// The block a choice's answer is in.
fn held(c: &Choice) -> Option<BlockId> {
    match &c.copy {
        Some(copy) => Some(copy.block),
        None => c.answer.as_ref()?.parse().ok(),
    }
}

/// A line's text, if it's there.
fn text_of(page: &Page, line: BlockId) -> String {
    let there = page.position(line).and_then(|_| page.block(line).ok());
    there.map(|b| b.text()).unwrap_or_default()
}

fn all_records(group: &[Choice]) -> Vec<String> {
    let all: BTreeSet<&String> = group.iter().flat_map(|c| &c.records).collect();
    all.into_iter().cloned().collect()
}

pub(super) fn joined(mut a: Patch, b: Patch) -> Patch {
    a.updated.extend(b.updated);
    a.removed.extend(b.removed);
    a.order_changed |= b.order_changed;
    a.updated.sort_unstable();
    a.updated.dedup();
    a.removed.sort_unstable();
    a.removed.dedup();
    a
}
