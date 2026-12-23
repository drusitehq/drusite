// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two devices that each began writing in the same empty block.
//!
//! What's typed at the same place at once is all kept, one after the other. In the middle of a
//! sentence that's right. But where the block was empty (a new day of the journal, the last line of
//! a page) it makes one line of two that have nothing to do with each other: "Rain all
//! morning.Dinner with Sam." Those become two blocks.
//!
//! Only one device may do that, or the block is split twice. Every device sees the same two runs of
//! text side by side, each by its own writer (Loro peer), so the device that wrote the run of the
//! higher peer does it, whenever it first sees both.

use drusite_model::BlockId;
use loro::cursor::Side;
use loro::{Frontiers, ID, VersionVector};

use super::{Page, Patch};
use crate::{MARKER, Result};

/// A longer block isn't looked at: nobody wrote it in one go.
const LONGEST: usize = 20_000;

/// Letters one writer wrote in a row.
struct Run {
    /// Where it starts and ends in the block's text, in UTF-16 code units.
    start: usize,
    end: usize,
    /// Its first letter.
    first: ID,
    /// Everything its writer had when writing that.
    seen: VersionVector,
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

    fn runs(&self, block: BlockId) -> Vec<Run> {
        let inner = &self.inner;
        let Some((start, end)) = inner.layout.text_range(block) else {
            return Vec::new();
        };
        if end - start > LONGEST {
            return Vec::new();
        }
        let body = inner.body();
        let Ok(text) = body.slice(start, end) else {
            return Vec::new();
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut at = 0;
        for (i, ch) in text.chars().enumerate() {
            let next = at + if ch == MARKER { 0 } else { ch.len_utf16() };
            let Some(id) = body.get_cursor(start + i, Side::Middle).and_then(|c| c.id) else {
                return Vec::new();
            };
            match runs.last_mut() {
                Some(r) if r.first.peer == id.peer => r.end = next,
                _ => {
                    let seen = inner
                        .doc
                        .frontiers_to_vv(&Frontiers::from(id))
                        .unwrap_or_default();
                    runs.push(Run {
                        start: at,
                        end: next,
                        first: id,
                        seen,
                    });
                }
            }
            at = next;
        }
        runs
    }

    /// After changes from elsewhere were imported: splits the blocks that two devices each began
    /// while empty, where it's this device's to do. `before` is the version before the import,
    /// `mine` whether a writer was this device.
    pub fn part_beginnings(
        &mut self,
        before: &VersionVector,
        updated: &[BlockId],
        mine: impl Fn(u64) -> bool,
    ) -> Result<Patch> {
        let mut patch = Patch::default();
        if self.is_poisoned() || !self.made_apart(before) {
            return Ok(patch);
        }
        let apart = |a: &Run, b: &Run| !a.seen.includes_id(b.first) && !b.seen.includes_id(a.first);
        for &block in updated {
            // From the end, so the places before stay right.
            let runs = self.runs(block);
            for i in (1..runs.len()).rev() {
                let (left, right) = runs.split_at(i);
                let (l, r) = (&left[i - 1], &right[0]);
                if !left.iter().all(|a| right.iter().all(|b| apart(a, b))) {
                    continue;
                }
                let own = if l.first.peer > r.first.peer { l } else { r };
                if !mine(own.first.peer) {
                    continue;
                }
                debug_assert!(l.end == r.start);
                let kind = self.block(block)?.kind;
                let (_, p) = self.split(block, r.start, kind)?;
                patch.updated.extend(p.updated);
                patch.order_changed = true;
            }
        }
        patch.updated.sort_unstable();
        patch.updated.dedup();
        Ok(patch)
    }
}
