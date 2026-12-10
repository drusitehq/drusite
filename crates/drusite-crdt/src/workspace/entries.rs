// SPDX-License-Identifier: AGPL-3.0-or-later

//! A journal entry's title is its day ("Tuesday, 8 December 2026"): the name the person finds the
//! entry by, so it's kept, not typed. Renaming an entry is refused, and when its day changes
//! (its Date) the title follows. A template in the journal's database isn't an entry (see
//! `templates`), so it keeps whatever name it's given. The app's core and the agents' tools both
//! follow these rules.

use drusite_model::{PageId, PageKind};

use super::Workspace;
use crate::{Error, Result};

impl Workspace {
    /// The title a page must have, when it isn't the person's to choose: a journal entry's, its
    /// day's. `None` for every other page.
    pub fn fixed_title(&self, page: PageId) -> Result<Option<String>> {
        // Cheap for the pages that aren't entries, which is nearly every page a cell is set on.
        if self.kind(page)? != PageKind::Journal {
            return Ok(None);
        }
        let Some(node) = self.pages()?.into_iter().find(|n| n.id == page) else {
            return Ok(None);
        };
        Ok(self.entry_day(&node).map(|day| day.title()))
    }

    /// Refuses `title` for a page whose title is fixed (a journal entry), unless it's that title.
    pub fn may_rename(&self, page: PageId, title: &str) -> Result<()> {
        match self.fixed_title(page)? {
            Some(fixed) if fixed != title.trim() => Err(Error::Invalid(format!(
                "a journal entry is named after its day (\"{fixed}\"): change its Date to move it \
                 to another day"
            ))),
            _ => Ok(()),
        }
    }

    /// Gives a journal entry its day's title if it has another, after its Date changed; nothing
    /// for other pages. Whether it changed anything. (Entries renamed before this rule keep their
    /// names until their day changes: nothing renames them behind the person's back.)
    pub fn keep_entry_title(&mut self, page: PageId) -> Result<bool> {
        let Some(fixed) = self.fixed_title(page)? else {
            return Ok(false);
        };
        if self.title(page)? == fixed {
            return Ok(false);
        }
        self.set_title(page, &fixed)?;
        Ok(true)
    }
}
