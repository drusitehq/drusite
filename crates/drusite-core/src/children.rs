// SPDX-License-Identifier: AGPL-3.0-or-later

//! Where a subpage sits in its parent's text, as in Notion.
//!
//! A page made inside another (from the sidebar, the slash menu, an agent) shows in its parent's
//! text as a block: a line with its icon and title that opens it ([`BlockKind::Page`]), or, for
//! an inline database, the database itself ([`BlockKind::Database`]). Its place in the sidebar
//! and its block go together:
//!
//! - **Making** a subpage puts its block at the end of the parent's text, unless whoever made
//!   it places the block itself (the slash menu turns the line it's on into it).
//! - **Moving** a subpage to another page takes its block out of the old parent and puts one at
//!   the end of the new parent. Moving it among its siblings changes nothing in the text.
//! - **Opening** a page adds a block for any subpage without one: subpages made before blocks
//!   existed, by an older version, or whose block an agent's edit left out. So a page and its
//!   sidebar entry agree from the first time it's opened, with nothing to migrate.
//! - **Trashing** a subpage leaves its block, which shows the page is in the trash; restoring the
//!   page brings it back where it was. Deleting the block in the editor trashes the subpage
//!   (the UI does that, so undo restores it), as in Notion.
//!
//! Journal entries never get blocks: the journal lists them. Nor do the pages under the journal's
//! or the meetings' parent page, which the sidebar groups, nor a database's rows (its views show
//! them) or a canvas's pages (it shows them as shapes).

use drusite_model::{BlockId, BlockKind, PageId};

use crate::api::{ApiError, ErrorCode, Event};
use crate::engine::Core;

impl Core {
    /// Puts a block for `child` at the end of `parent`'s text, unless it has one or shouldn't.
    pub(crate) fn place_subpage(
        &mut self,
        parent: Option<PageId>,
        child: PageId,
    ) -> Result<(), ApiError> {
        let Some(parent) = parent else {
            return Ok(());
        };
        if !self.workspace.shows_subpages(parent)? {
            return Ok(());
        }
        let Some(kind) = self.workspace.subpage_block(child)? else {
            return Ok(());
        };
        match self.change_page(parent, |page| {
            page.show_subpage(kind)?;
            Ok(())
        }) {
            // The parent's text hasn't come from the server yet: it gets the block when it's
            // first opened here.
            Err(e) if e.code == ErrorCode::UnknownPage => Ok(()),
            other => other,
        }
    }

    /// Takes the blocks showing `child` out of `parent`'s text (it moved elsewhere).
    pub(crate) fn unplace_subpage(
        &mut self,
        parent: PageId,
        child: PageId,
    ) -> Result<(), ApiError> {
        if !self.workspace.shows_subpages(parent)? {
            return Ok(());
        }
        match self.change_page(parent, |page| {
            page.unshow_subpage(child)?;
            Ok(())
        }) {
            Err(e) if e.code == ErrorCode::UnknownPage => Ok(()),
            other => other,
        }
    }

    /// A page was moved from `old` to `new`: its block goes with it.
    pub(crate) fn subpage_moved(
        &mut self,
        page: PageId,
        old: Option<PageId>,
        new: Option<PageId>,
    ) -> Result<(), ApiError> {
        if old == new {
            return Ok(());
        }
        if let Some(old) = old {
            self.unplace_subpage(old, page)?;
        }
        self.place_subpage(new, page)
    }

    /// Whether this device may change the open workspace's pages on its own: always in a
    /// workspace only here, and as its owner or an editor on a server (not as a viewer, whose
    /// changes the server refuses, nor as a guest).
    pub(crate) fn may_edit(&self) -> Result<bool, ApiError> {
        let id = self.workspace.id().to_string();
        let role = self
            .store
            .account_workspaces()?
            .into_iter()
            .find(|(w, _, _)| *w == id)
            .map(|(_, _, role)| role);
        Ok(matches!(role.as_deref(), None | Some("owner" | "editor")))
    }

    /// Adds blocks for the subpages of an open page that have none, at the end of its text. An
    /// editor showing the page already hears of them.
    pub(crate) fn place_subpages(&mut self, page: PageId) -> Result<(), ApiError> {
        if !self.workspace.shows_subpages(page)? || !self.may_edit()? {
            return Ok(());
        }
        let children = self.workspace.children(page)?;
        if children.is_empty() {
            return Ok(());
        }
        let Some(open) = self.open.get(&page) else {
            return Ok(());
        };
        let there = open.page.shown_pages()?;
        let mut missing = Vec::new();
        for child in children {
            if !there.contains(&child)
                && let Some(kind) = self.workspace.subpage_block(child)?
            {
                missing.push(kind);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }
        let open = self.open.get_mut(&page).expect("checked above");
        let mut touched = Vec::new();
        for kind in missing {
            touched.extend(open.page.show_subpage(kind)?);
        }
        self.store.save_page(&open.page, &mut open.at)?;
        let patch = crate::engine::patch_for(&open.page, &touched, &[])?;
        if open.views > 0 && !patch.is_empty() {
            (self.events)(Event::PageChanged { page, patch });
        }
        self.changed(*page.as_uuid());
        Ok(())
    }
}

/// How many blocks a preview of a page shows at most.
const PEEK_BLOCKS: usize = 12;

impl Core {
    /// A page's title, for a mention of it: `None` for a page that isn't here.
    pub(crate) fn mention_title(&self, page: PageId) -> Option<String> {
        self.workspace.title(page).ok()
    }

    /// The first blocks of a page, each as one plain span with mentions as titles.
    pub(crate) fn peek_page(&self, page: PageId) -> Result<Vec<drusite_model::Block>, ApiError> {
        self.workspace.title(page)?;
        let blocks = match self.open.get(&page) {
            Some(open) => open.page.blocks()?,
            None => self.store.load_page(page)?.0.blocks()?,
        };
        Ok(blocks
            .into_iter()
            .take(PEEK_BLOCKS)
            .map(|b| {
                let text = b.text_with(|p| self.mention_title(p));
                drusite_model::Block {
                    spans: if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![drusite_model::Span::plain(text)]
                    },
                    ..b
                }
            })
            .collect())
    }

    /// Turns block `block` of open page `page` into a subpage: see
    /// [`crate::api::Command::TurnIntoPage`].
    pub(crate) fn turn_into_page(
        &mut self,
        page: PageId,
        block: BlockId,
    ) -> Result<crate::api::PageInfo, ApiError> {
        let open = self.open.get(&page).ok_or_else(|| {
            ApiError::new(ErrorCode::PageNotOpen, format!("page {page} isn't open"))
        })?;
        let blocks = open.page.blocks()?;
        let at = blocks
            .iter()
            .position(|b| b.id == block)
            .ok_or_else(|| ApiError::new(ErrorCode::Invalid, "that block isn't on the page"))?;
        let head = &blocks[at];
        if head.kind.is_textless()
            || matches!(
                head.kind,
                BlockKind::Attachment { .. } | BlockKind::CanvasText { .. }
            )
        {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "Only a block of text can become a page.",
            ));
        }
        let nested: Vec<drusite_model::Block> = blocks[at + 1..]
            .iter()
            .take_while(|b| b.indent > head.indent)
            .map(|b| drusite_model::Block {
                indent: b.indent - head.indent - 1,
                ..b.clone()
            })
            .collect();
        let title = head
            .text_with(|p| self.mention_title(p))
            .replace(['\n', '\r'], " ")
            .trim()
            .to_owned();
        let mut new = self.workspace.create_page(Some(page), &title)?;
        let id = new.id();
        if !nested.is_empty() {
            new.fill_from(&nested, str::to_owned)?;
        }
        // Subpages shown in what moves go with it, under the new page.
        let children = self.workspace.children(page)?;
        for shown in nested.iter().filter_map(|b| b.kind.shown_page()) {
            if children.contains(&shown) {
                let end = self.workspace.children(id)?.len();
                self.workspace.move_page(shown, Some(id), end)?;
            }
        }
        self.store.create_page(&new)?;
        self.save_workspace()?;

        let open = self.open.get_mut(&page).expect("checked above");
        let mut touched = vec![block];
        let mut removed = Vec::new();
        for b in &blocks[at + 1..at + 1 + nested.len()] {
            removed.extend(open.page.delete_block(b.id)?.removed);
        }
        let len = open.page.text_len(block)?;
        if len > 0 {
            touched.extend(open.page.delete_text(block, 0, len)?.updated);
        }
        touched.extend(
            open.page
                .set_kind(block, &BlockKind::Page { page: id })?
                .updated,
        );
        self.store.save_page(&open.page, &mut open.at)?;
        let patch = crate::engine::patch_for(&open.page, &touched, &removed)?;
        if !patch.is_empty() {
            (self.events)(Event::PageChanged { page, patch });
        }
        self.changed(*page.as_uuid());
        self.pages()?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "the new page vanished"))
    }
}
