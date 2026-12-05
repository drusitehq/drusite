// SPDX-License-Identifier: AGPL-3.0-or-later

//! Which subpages are part of their parent's text: only inline databases, whose block is where
//! they show. A subpage or a full-page database gets no line of its own; a line linking to a
//! page is something someone put there. The app's core and the agents' tools both follow these
//! rules (see `drusite_core::children` for the whole story).

use drusite_model::{BlockId, BlockKind, PageId, PageKind, journal, meeting};

use crate::workspace::SettingValue;
use crate::{Page, Result, Workspace};

impl Workspace {
    /// Whether `parent`'s text holds its inline databases' blocks: a page or a journal entry does,
    /// unless the journal's or the meetings' pages go under it (the sidebar groups those). A
    /// database's subpages are its rows, and a canvas's are on the canvas.
    pub fn shows_subpages(&self, parent: PageId) -> Result<bool> {
        if !matches!(self.kind(parent)?, PageKind::Page | PageKind::Journal) {
            return Ok(false);
        }
        let id = parent.to_string();
        Ok(!self.settings()?.into_iter().any(|(key, value)| {
            (key == journal::JOURNAL_PARENT_SETTING || key == meeting::MEETINGS_PARENT_SETTING)
                && value == SettingValue::Text(id.clone())
        }))
    }

    /// The block that shows `child` in its parent's text: the database itself for an inline
    /// database. `None` for anything else, which shows in the sidebar and gets no line.
    pub fn subpage_block(&self, child: PageId) -> Result<Option<BlockKind>> {
        Ok(match self.kind(child)? {
            PageKind::Database if self.is_inline(child)? => Some(BlockKind::Database {
                database: child,
                view: None,
            }),
            _ => None,
        })
    }
}

impl Page {
    /// The pages this page's blocks show (links to pages, inline databases, canvases).
    pub fn shown_pages(&self) -> Result<Vec<PageId>> {
        Ok(self
            .blocks()?
            .iter()
            .filter_map(|b| b.kind.shown_page())
            .collect())
    }

    /// Adds `kind` (a block showing a page) at the end of the text, at the top level, unless a
    /// block shows that page already. It goes before a last empty line, which stays last for
    /// typing on. Returns the blocks it changed: none when there was one already.
    pub fn show_subpage(&mut self, kind: BlockKind) -> Result<Vec<BlockId>> {
        let blocks = self.blocks()?;
        if let Some(page) = kind.shown_page()
            && blocks.iter().any(|b| b.kind.shown_page() == Some(page))
        {
            return Ok(Vec::new());
        }
        let last = blocks.last();
        let empty_last = last.is_some_and(|b| {
            b.kind == BlockKind::Paragraph
                && b.indent == 0
                && b.spans.iter().all(|s| s.text.is_empty())
        });
        let after = if empty_last {
            blocks.len().checked_sub(2).map(|i| blocks[i].id)
        } else {
            last.map(|b| b.id)
        };
        let (new, patch) = self.insert_block_after(after, kind)?;
        let mut changed = patch.updated;
        if self.block(new)?.indent != 0 {
            changed.extend(self.set_indent(new, 0)?.updated);
        }
        Ok(changed)
    }

    /// Takes out the blocks of inline database `page`. Lines linking to it stay. Returns the
    /// blocks it took out.
    pub fn unshow_subpage(&mut self, page: PageId) -> Result<Vec<BlockId>> {
        let mut removed = Vec::new();
        for b in self.blocks()? {
            if matches!(b.kind, BlockKind::Database { database, .. } if database == page) {
                removed.extend(self.delete_block(b.id)?.removed);
            }
        }
        Ok(removed)
    }
}
