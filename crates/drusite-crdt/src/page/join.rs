// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two pages that are about the same thing (a day's two entries), side by side and made one.
//!
//! They mostly start from the same template, or two versions of it, so adding one below the other
//! has every heading twice. Here they're lined up first: a line both have is there once, one that
//! only one has goes where it was, and a line they answered differently has both answers, which
//! the page remembers as a clash (`page/clash`) for someone to choose.

use drusite_model::{Block, BlockId, BlockKind};

use super::clash::Written;
use super::{Page, Patch, utf16_len};
use crate::Result;

/// More lines than this between two that are the same aren't compared with each other.
const MOST: usize = 200;

/// A line of two pages: where it is in the one, the other, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub a: Option<usize>,
    pub b: Option<usize>,
    /// Both have it, and it's the same, but for a tick.
    pub same: bool,
}

/// A block's kind without what's in it that can differ: a tick.
fn kind_of(block: &Block) -> BlockKind {
    match &block.kind {
        BlockKind::Todo { .. } => BlockKind::Todo { checked: false },
        k => k.clone(),
    }
}

/// Whether two lines answer the same thing: one of them hasn't been filled in, or both start with
/// the same label.
fn alike(a: &Block, b: &Block) -> bool {
    if kind_of(a) != kind_of(b) || matches!(a.kind, BlockKind::Heading { .. }) {
        return false;
    }
    let (a, b) = (a.text(), b.text());
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() || b.is_empty() || a.starts_with(b) || b.starts_with(a) {
        return true;
    }
    let shared: usize = a
        .chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum();
    let shared = &a[..shared];
    if shared.contains(':') || shared.contains('：') {
        return true;
    }
    // Most of the shorter one, up to a word's end: a sentence changed at its end.
    let words = shared.rfind(char::is_whitespace).unwrap_or(0);
    words * 2 >= a.len().min(b.len()) && words > 0
}

/// Two pages' blocks, line by line.
pub fn rows(a: &[Block], b: &[Block]) -> Vec<Row> {
    let same = |x: &Block, y: &Block| {
        kind_of(x) == kind_of(y) && x.spans == y.spans && x.indent == y.indent
    };
    let mut out = Vec::new();
    let mut both = |i: Option<usize>, j: Option<usize>, same| {
        out.push(Row { a: i, b: j, same });
    };
    // What's the same first, and then, between those, what's alike.
    let (mut i, mut j) = (0, 0);
    let mut anchors = in_order(a, b, |x, y| same(x, y) && !x.text().trim().is_empty());
    anchors.push((a.len(), b.len()));
    for (ai, bj) in anchors {
        let (left, right) = (&a[i..ai], &b[j..bj]);
        let mut pairs = in_order(left, right, |x, y| same(x, y) || alike(x, y));
        pairs.push((left.len(), right.len()));
        let (mut x, mut y) = (0, 0);
        for (px, py) in pairs {
            // What only one has stays in its section: up to the first new heading of either, then
            // from there on.
            let (hx, hy) = (heading(left, x, px), heading(right, y, py));
            (x..hx).for_each(|n| both(Some(i + n), None, false));
            (y..hy).for_each(|n| both(None, Some(j + n), false));
            (hx..px).for_each(|n| both(Some(i + n), None, false));
            (hy..py).for_each(|n| both(None, Some(j + n), false));
            if px < left.len() {
                both(Some(i + px), Some(j + py), same(&left[px], &right[py]));
            }
            (x, y) = (px + 1, py + 1);
        }
        if ai < a.len() {
            both(Some(ai), Some(bj), true);
        }
        (i, j) = (ai + 1, bj + 1);
    }
    out
}

/// Where the first heading from `from` on is, before `to`; `to` if there's none.
fn heading(blocks: &[Block], from: usize, to: usize) -> usize {
    (from..to)
        .find(|&n| matches!(blocks[n].kind, BlockKind::Heading { .. }))
        .unwrap_or(to)
}

/// The most pairs for which `fits` holds that are in the same order in both.
fn in_order(
    a: &[Block],
    b: &[Block],
    fits: impl Fn(&Block, &Block) -> bool,
) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    // The same beginning is quick, and two long pages mostly have it.
    let head = a.iter().zip(b).take_while(|(x, y)| fits(x, y)).count();
    found.extend((0..head).map(|n| (n, n)));
    let (ra, rb) = (&a[head..], &b[head..]);
    let (ra, rb) = (&ra[..ra.len().min(MOST)], &rb[..rb.len().min(MOST)]);
    // How many pairs there are from here on.
    let mut best = vec![vec![0_u32; rb.len() + 1]; ra.len() + 1];
    let fit: Vec<Vec<bool>> = ra
        .iter()
        .map(|x| rb.iter().map(|y| fits(x, y)).collect())
        .collect();
    for i in (0..ra.len()).rev() {
        for j in (0..rb.len()).rev() {
            best[i][j] = best[i + 1][j].max(best[i][j + 1]);
            if fit[i][j] {
                best[i][j] = best[i][j].max(best[i + 1][j + 1] + 1);
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < ra.len() && j < rb.len() {
        if fit[i][j] && best[i][j] == best[i + 1][j + 1] + 1 {
            found.push((head + i, head + j));
            (i, j) = (i + 1, j + 1);
        } else if best[i + 1][j] >= best[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    found
}

impl Page {
    /// Brings another page's blocks into this one, line by line (see the module). `wrote` says who
    /// wrote a block of the other's.
    pub fn join_in(
        &mut self,
        other: &[Block],
        wrote: impl Fn(BlockId) -> Option<Written>,
    ) -> Result<Patch> {
        let own = self.blocks()?;
        let mut patch = Patch::default();
        let mut last: Option<BlockId> = None;
        for row in rows(&own, other) {
            let (a, b) = (row.a.map(|i| &own[i]), row.b.map(|j| &other[j]));
            match (a, b) {
                (Some(a), None) => last = Some(a.id),
                (Some(a), Some(b)) => {
                    last = Some(a.id);
                    let ticked = matches!(a.kind, BlockKind::Todo { checked: false })
                        && matches!(b.kind, BlockKind::Todo { checked: true });
                    if ticked {
                        self.set_kind(a.id, &b.kind)?;
                        patch.updated.push(a.id);
                    }
                    let (here, there) = (a.text(), b.text());
                    if row.same || here.trim().starts_with(there.trim()) {
                        continue;
                    }
                    if there.trim().starts_with(here.trim()) {
                        // Not filled in here.
                        self.delete_text(a.id, 0, utf16_len(&here))?;
                        self.moving(wrote(b.id), |page| page.write(a.id, 0, &b.spans))?;
                        patch.updated.push(a.id);
                        continue;
                    }
                    let by = [self.last_writer(a.id), wrote(b.id)];
                    let new = self.moving(wrote(b.id), |page| page.copy_after(last, b))?;
                    self.remember_blocks_clash(a.id, new, by)?;
                    patch.updated.push(new);
                    patch.order_changed = true;
                    last = Some(new);
                }
                (None, Some(b)) => {
                    // An empty line of the other's says nothing.
                    if b.text().trim().is_empty() && matches!(b.kind, BlockKind::Paragraph) {
                        continue;
                    }
                    let new = self.moving(wrote(b.id), |page| page.copy_after(last, b))?;
                    patch.updated.push(new);
                    patch.order_changed = true;
                    last = Some(new);
                }
                (None, None) => {}
            }
        }
        Ok(patch)
    }

    fn copy_after(&mut self, after: Option<BlockId>, block: &Block) -> Result<BlockId> {
        let (new, _) = self.insert_block_after(after, block.kind.clone())?;
        self.write(new, 0, &block.spans)?;
        if block.indent > 0 {
            self.set_indent(new, block.indent)?;
        }
        self.set_look(new, block.style)?;
        Ok(new)
    }
}
