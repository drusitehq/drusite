// SPDX-License-Identifier: AGPL-3.0-or-later

//! The same page made on two devices at once.
//!
//! A day of the journal is one page, whichever device writes in it first: each makes it with the same
//! ID and the same beginning ([`crate::Page::create_same`]), so the writing merges. Its entry in the
//! page tree can't be the same: Loro names a tree entry after its writer. So once the devices hear of
//! each other the page is listed twice. The entry that sorts first is the page's on every device, and
//! [`Workspace::merge_twins`] moves into it what only the other one has.
//!
//! The other entry can't be taken out. The device that made it may be away again, still writing
//! under it: a journal's next days would go with it. So it's put aside, under the page's own entry,
//! as a stand-in: no page's entry (an older app doesn't see it at all), but whatever turns up in it
//! later goes to the page. Two devices doing any of this at once write the same thing.

use drusite_model::PageId;
use loro::{LoroValue, TreeID, TreeParentId, ValueOrContainer};

use super::{TRASHED, Workspace};
use crate::{Result, attrs};

/// The tree entry key of a stand-in: the page it was an entry of.
pub(super) const STANDS_FOR: &str = "standsFor";

impl Workspace {
    /// Whether page `id` is listed, or ever was: an ID to be worked out alike on every device must
    /// not be one that was deleted.
    pub fn knew_page(&self, id: PageId) -> bool {
        let id = id.to_string();
        (0..=self.trees.len()).any(|slot| {
            let tree = self.tree_at(slot);
            tree.nodes().into_iter().any(|n| {
                tree.get_meta(n)
                    .ok()
                    .and_then(|m| attrs::get_str(&m, "page"))
                    .is_some_and(|p| p == id)
            })
        })
    }

    /// Gives page `into` the properties and row values that page `from` has and it doesn't.
    pub fn fill_entry(&mut self, into: PageId, from: PageId) -> Result<()> {
        let Some(have) = self.entry(from)? else {
            return Ok(());
        };
        self.guard.run(|| {
            let meta = self.tree_for(into)?.get_meta(self.node(into)?)?;
            for (key, value) in have.keys {
                if meta.get(&key).is_none() {
                    let value: LoroValue = serde_json::from_value(value)
                        .map_err(|e| crate::Error::Invalid(e.to_string()))?;
                    meta.insert(&key, value)?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Makes one entry of those that list the same page, and gives a page what turned up in its
    /// stand-ins. Whether it changed anything.
    pub fn merge_twins(&mut self) -> Result<bool> {
        let mut changed = false;
        for (slot, other, id) in std::mem::take(&mut self.twins) {
            changed |= self.empty_into(slot, other, id, true)?;
        }
        for (slot, other, id) in self.stand_ins.clone() {
            changed |= self.empty_into(slot, other, id, false)?;
        }
        if changed {
            self.reindex();
        }
        Ok(changed)
    }

    /// Moves what entry `other` holds to page `id`'s own. The `first` time, `other` was an entry of
    /// its own, and the page's values stay where both have one; from then on, it's a stand-in, and
    /// a value there is newer than the page's.
    fn empty_into(&self, slot: usize, other: TreeID, id: PageId, first: bool) -> Result<bool> {
        if self.slots.get(&id) != Some(&slot) {
            return Ok(false);
        }
        self.guard.run(|| {
            let tree = self.tree_at(slot);
            let own = self.node(id)?;
            let (kept, meta) = (tree.get_meta(own)?, tree.get_meta(other)?);
            let mut values: Vec<(String, LoroValue)> = Vec::new();
            meta.for_each(|k, v| {
                if let ValueOrContainer::Value(v) = v
                    && k != STANDS_FOR
                {
                    values.push((k.to_owned(), v));
                }
            });
            let children = tree.children(TreeParentId::Node(other)).unwrap_or_default();
            if values.is_empty() && children.is_empty() {
                return Ok(false);
            }
            values.sort_by(|a, b| a.0.cmp(&b.0));
            // In the trash on one device and written in on the other: it stays.
            if first && attrs::get_int(&meta, TRASHED) == 0 && attrs::get_int(&kept, TRASHED) != 0 {
                kept.delete(TRASHED)?;
            }
            for (key, value) in values {
                match key.as_str() {
                    "page" | "kind" => {}
                    // Made when the first of the two was.
                    "created" => {
                        let (a, b) = (attrs::get_int(&kept, &key), attrs::get_int(&meta, &key));
                        if a == 0 || b < a {
                            kept.insert(&key, b)?;
                        }
                    }
                    TRASHED if first => {}
                    _ if first && kept.get(&key).is_some() => {}
                    _ => {
                        kept.insert(&key, value)?;
                    }
                }
                meta.delete(&key)?;
            }
            if first {
                meta.insert(STANDS_FOR, id.to_string())?;
                tree.mov_to(other, TreeParentId::Node(own), 0)?;
            }
            for child in children {
                let at = tree.children_num(TreeParentId::Node(own)).unwrap_or(0);
                tree.mov_to(child, TreeParentId::Node(own), at)?;
            }
            self.commit_all();
            Ok(true)
        })
    }
}
