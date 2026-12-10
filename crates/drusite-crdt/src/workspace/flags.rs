// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two of a page's switches, kept as keys of its entry in the workspace document (as its icon
//! and its template mark are), so they sync and merge like the rest of the page's facts. An app
//! from before them ignores both.
//!
//! - **Locked**: "Lock page" (or database, or canvas), as in Notion. It's a guard against
//!   changing a page by accident, not a permission: anyone who can edit the page can unlock it.
//!   The apps show a locked page read-only, and agents leave it alone.
//! - **Expand in sidebar**: whether opening a page inside this one opens this one's row in the
//!   sidebar to show it. A page without its own choice takes its parent's, so a choice made on a
//!   page holds for everything inside it, pages made later included; the default is on.
//!   Choosing on a page clears the choices made inside it, so the new one holds for all of them
//!   (a page inside can choose differently afterwards).

use drusite_model::PageId;
use loro::{LoroValue, ValueOrContainer};

use super::Workspace;
use crate::{Result, attrs};

/// The tree entry key marking a page as locked: `true`, or absent.
pub(super) const LOCKED: &str = "locked";
/// The tree entry key holding a page's own "Expand in sidebar" choice: `true`, `false`, or absent
/// to take its parent's.
pub(super) const EXPAND: &str = "expand";

/// A page's own "Expand in sidebar" choice in its entry, if it made one.
pub(super) fn read_expand(meta: &loro::LoroMap) -> Option<bool> {
    match meta.get(EXPAND) {
        Some(ValueOrContainer::Value(LoroValue::Bool(b))) => Some(b),
        _ => None,
    }
}

impl Workspace {
    /// Whether a page is locked.
    pub fn locked(&self, id: PageId) -> Result<bool> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(attrs::get_bool(&meta, LOCKED))
        })
    }

    /// Locks a page, or unlocks it; nothing changes when it's so already. Last writer wins.
    pub fn set_locked(&mut self, id: PageId, on: bool) -> Result<()> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if attrs::get_bool(&meta, LOCKED) == on {
                return Ok(());
            }
            if on {
                meta.insert(LOCKED, true)?;
            } else {
                meta.delete(LOCKED)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// A page's own "Expand in sidebar" choice, if it made one (see [`Workspace::expands`]).
    pub fn expand_choice(&self, id: PageId) -> Result<Option<bool>> {
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            Ok(read_expand(&meta))
        })
    }

    /// Whether opening a page inside `id` opens `id`'s row in the sidebar: its own choice, else
    /// the nearest one above it, else yes.
    pub fn expands(&self, id: PageId) -> Result<bool> {
        let mut at = Some(id);
        while let Some(page) = at {
            if let Some(choice) = self.expand_choice(page)? {
                return Ok(choice);
            }
            at = self.parent(page)?;
        }
        Ok(true)
    }

    /// Makes "Expand in sidebar" `on` for a page and everything inside it: the page's own choice
    /// becomes `on`, and the pages inside lose theirs, so they take it from this one (as do pages
    /// made inside it later). Nothing changes when it's so already.
    pub fn set_expands(&mut self, id: PageId, on: bool) -> Result<()> {
        self.guard.run(|| {
            let slot = self.slot(id)?;
            let node = self.node(id)?;
            let tree = self.tree_for(id)?;
            let mut changed = false;
            let meta = tree.get_meta(node)?;
            if read_expand(&meta) != Some(on) {
                meta.insert(EXPAND, on)?;
                changed = true;
            }
            for inside in self.descendants(slot, node) {
                let meta = tree.get_meta(self.node(inside)?)?;
                if read_expand(&meta).is_some() {
                    meta.delete(EXPAND)?;
                    changed = true;
                }
            }
            if changed {
                self.commit_all();
            }
            Ok(())
        })
    }
}
