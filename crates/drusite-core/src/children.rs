// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pages inside pages, and the lines that show them.
//!
//! A subpage lives in the sidebar under its parent. Nothing puts a line for it in the parent's
//! text: not making it (from the sidebar, the slash menu, an agent, another device), not moving
//! it, not opening the parent. A line showing a page ([`BlockKind::Page`]) is a link someone put
//! there (Link to page, an import that had one, or an earlier version), and deleting it deletes
//! only the link. Before 0.6.0, Drusite added such lines by itself; they stay as ordinary links.
//!
//! An inline database is different: its block ([`BlockKind::Database`]) is where it shows, so
//! it's part of the parent's text. Made without its block, it gets one at the end of the
//! parent; moved to another page, its block goes with it.

use drusite_model::{BlockId, BlockKind, PageId};

use crate::api::{ApiError, ErrorCode, Event};
use crate::engine::Core;

impl Core {
    /// Puts the block of `child`, an inline database, at the end of `parent`'s text, unless it
    /// has one. Anything else gets no block.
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
            // The parent's text hasn't come from the server yet: the device that made the
            // database placed it.
            Err(e) if e.code == ErrorCode::UnknownPage => Ok(()),
            other => other,
        }
    }

    /// Takes the block of `child`, an inline database, out of `parent`'s text (it moved
    /// elsewhere). Lines linking to a page stay: they're links, and still open it.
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

    /// A page was moved from `old` to `new`: an inline database's block goes with it.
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

    /// Which of the open workspace's documents this device may change on its own, for what's done
    /// to many pages at once: the workspace's own (`None`) as [`Self::may_edit`] says, and the
    /// restricted trees this person is an editor of. The server refuses the rest.
    pub(crate) fn may_change(
        &self,
    ) -> Result<impl Fn(Option<drusite_model::WorkspaceId>) -> bool + use<>, ApiError> {
        let own = self.may_edit()? && !self.workspace.is_guest();
        let trees: std::collections::HashSet<drusite_model::WorkspaceId> = self
            .store
            .tree_access()?
            .into_iter()
            .filter(|t| t.role == "editor")
            .map(|t| t.id)
            .collect();
        Ok(
            move |tree: Option<drusite_model::WorkspaceId>| {
                tree.map_or(own, |t| trees.contains(&t))
            },
        )
    }
}

/// How many blocks a preview of a page shows at most.
const PEEK_BLOCKS: usize = 12;

impl Core {
    /// A page's title, for a mention of it: `None` for a page that isn't here.
    pub(crate) fn mention_title(&self, page: PageId) -> Option<String> {
        self.workspace.title(page).ok()
    }

    /// The first blocks of a page, each as one plain span with mentions as titles: from block
    /// `from` on, for a link to that block, when the page still has it.
    pub(crate) fn peek_page(
        &self,
        page: PageId,
        from: Option<BlockId>,
    ) -> Result<Vec<drusite_model::Block>, ApiError> {
        self.workspace.title(page)?;
        let blocks = match self.open.get(&page) {
            Some(open) => open.page.blocks()?,
            None => self.store.load_page(page)?.0.blocks()?,
        };
        let start = from
            .and_then(|from| blocks.iter().position(|b| b.id == from))
            .unwrap_or(0);
        Ok(blocks
            .into_iter()
            .skip(start)
            .take(PEEK_BLOCKS)
            .map(|b| {
                let text = b.text_with(|p| self.mention_title(p));
                // A table's preview is its text, cells and rows apart.
                let kind = match b.kind {
                    BlockKind::Table { .. } => BlockKind::Paragraph,
                    ref k => k.clone(),
                };
                drusite_model::Block {
                    kind,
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
                BlockKind::Attachment { .. }
                    | BlockKind::CanvasText { .. }
                    | BlockKind::Table { .. }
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
        // What's left is a mention of the new page, so the text doesn't vanish without a trace.
        // A code block shows no mentions: that one becomes a paragraph.
        touched.extend(
            open.page
                .insert_text(block, 0, drusite_model::MENTION_STR)?
                .updated,
        );
        touched.extend(
            open.page
                .format(
                    block,
                    0,
                    1,
                    &drusite_model::Mark::Link {
                        href: format!("{}{id}", drusite_model::PAGE_LINK),
                    },
                    true,
                )?
                .updated,
        );
        if matches!(head.kind, BlockKind::Code { .. }) {
            touched.extend(open.page.set_kind(block, &BlockKind::Paragraph)?.updated);
        }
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
