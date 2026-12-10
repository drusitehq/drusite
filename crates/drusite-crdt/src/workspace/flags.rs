// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's switches, kept as keys of its entry in the workspace document (as its icon and its
//! template mark are), so they sync and merge like the rest of the page's facts. An app from
//! before them ignores them.
//!
//! - **Locked**: "Lock page" (or database, or canvas), as in Notion. It's a guard against
//!   changing a page by accident, not a permission: anyone who can edit the page can unlock it.
//!   The apps show a locked page read-only, and agents leave it alone.

use drusite_model::PageId;

use super::Workspace;
use crate::{Result, attrs};

/// The tree entry key marking a page as locked: `true`, or absent.
pub(super) const LOCKED: &str = "locked";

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
}
