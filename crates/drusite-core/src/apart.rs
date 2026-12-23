// SPDX-License-Identifier: AGPL-3.0-or-later

//! What this device does about changes made while it and another device hadn't heard of each other.
//!
//! Nearly everything merges by itself (`drusite_crdt`). Here is what needs a decision:
//!
//! - **A page deleted there and written in here** comes back, and the person is told. Writing is
//!   more work than deleting again. Deleted for good, it's gone.
//! - **Two entries for one day**, from an app that made each its own page, or a Date changed to a
//!   day that had one: both stay, and [`Core::join_entries`] makes one of them when asked to.

use std::collections::HashMap;

use drusite_model::{PageId, PageKind, PropertyValue, journal};

use crate::api::{ApiError, ErrorCode, Event, KeptPage};
use crate::engine::Core;

fn invalid(message: &str) -> ApiError {
    ApiError::new(ErrorCode::Invalid, message)
}

impl Core {
    /// After changes from elsewhere: puts back the pages they deleted that hold writing from here
    /// which whoever deleted them can't have known of, because the server got it only later (or
    /// hasn't yet). `before` is what was deleted before the changes came in.
    pub(crate) fn keep_written(&mut self, before: &HashMap<PageId, i64>) -> Result<(), ApiError> {
        let mut gone = Vec::new();
        for (id, at) in self.workspace.deleted_pages()? {
            if !before.contains_key(&id) && self.store.written_after(&id.to_string(), at)? {
                gone.push((self.depth(id), id));
            }
        }
        if gone.is_empty() || !self.may_edit()? {
            return Ok(());
        }
        // A page before those under it, which come back with it.
        gone.sort_unstable();
        let mut pages = Vec::new();
        for (_, id) in gone {
            if self.workspace.is_trashed(id)? {
                self.workspace.restore_page(id)?;
                pages.push(KeptPage {
                    id,
                    title: self.workspace.title(id)?,
                });
            }
        }
        self.save_workspace()?;
        (self.events)(Event::PagesKept { pages });
        Ok(())
    }

    fn depth(&self, id: PageId) -> usize {
        let mut at = id;
        let mut depth = 0;
        while let Ok(Some(parent)) = self.workspace.parent(at) {
            at = parent;
            depth += 1;
        }
        depth
    }

    /// Adds copies of `blocks` at the end of a page, open or not.
    fn append_blocks(
        &mut self,
        id: PageId,
        blocks: &[drusite_model::Block],
    ) -> Result<(), ApiError> {
        if let Some(open) = self.open.get_mut(&id) {
            let added = open.page.append_from(blocks)?;
            self.store.save_page(&open.page, &mut open.at)?;
            let patch = crate::engine::patch_for(&open.page, &added, &[])?;
            (self.events)(Event::PageChanged { page: id, patch });
        } else {
            let (mut page, mut at) = self.store.load_page(id)?;
            self.own_peer(&id.to_string(), page.peer());
            page.append_from(blocks)?;
            self.store.save_page(&page, &mut at)?;
        }
        self.changed(*id.as_uuid());
        Ok(())
    }

    /// Makes one of a day's two entries: `from`'s blocks go to the end of `into`, with its subpages
    /// and the values `into` doesn't have, and `from` goes to the trash.
    pub(crate) fn join_entries(&mut self, into: PageId, from: PageId) -> Result<(), ApiError> {
        if into == from {
            return Err(invalid("that's the same entry"));
        }
        let pages = self.pages()?;
        let day = |id: PageId| {
            pages
                .iter()
                .find(|p| p.id == id && p.kind == PageKind::Journal && !p.template)
                .and_then(|p| p.properties.iter().find(|p| p.name == journal::DATE))
                .and_then(|p| match p.value {
                    PropertyValue::Date(d) => Some(d),
                    _ => None,
                })
        };
        match (day(into), day(from)) {
            (Some(a), Some(b)) if a == b => {}
            _ => return Err(invalid("those aren't two entries for one day")),
        }
        for id in [into, from] {
            if self.workspace.is_trashed(id)? {
                return Err(invalid("that entry is in the trash"));
            }
            if self.workspace.locked(id)? {
                return Err(invalid("that entry is locked"));
            }
        }
        let blocks = self.page_blocks(from)?;
        self.append_blocks(into, &blocks)?;
        for sub in pages.iter().filter(|p| p.parent == Some(from)) {
            if self.workspace.same_tree(sub.id, into)? {
                let last = pages.iter().filter(|p| p.parent == Some(into)).count();
                self.workspace.move_page(sub.id, Some(into), last)?;
            }
        }
        self.workspace.fill_entry(into, from)?;
        self.workspace.trash_page(from, crate::trash::now_ms())?;
        self.save_workspace()?;
        self.row_touched(into);
        Ok(())
    }
}
