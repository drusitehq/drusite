// SPDX-License-Identifier: AGPL-3.0-or-later

//! What this device does about changes made while it and another device hadn't heard of each other.
//!
//! Nearly everything merges by itself (`drusite_crdt`). Here is what needs a decision:
//!
//! - **A page deleted there and written in here** comes back, and the person is told. Writing is
//!   more work than deleting again. Deleted for good, it's gone.
//! - **Two entries for one day**, from an app that made each its own page, or a Date changed to a
//!   day that had one: both stay, side by side when asked for ([`Core::compare_entries`]), and
//!   [`Core::join_entries`] makes one of them.
//! - **A line answered differently** (`drusite_crdt`'s `page/clash`) has both answers until someone
//!   chooses ([`Core::settle_clash`]).

use std::collections::HashMap;

use drusite_model::{Block, BlockKind, PageId, PageKind, PropertyValue, journal};

use crate::api::{
    ApiError, Clash, ClashAnswer, ComparedLine, ErrorCode, Event, KeptPage, SettledClash,
};
use crate::engine::Core;
use crate::history::{BlockStatus, DiffSpan, VersionBlock, highlight, shown};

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

    /// See [`crate::api::Command::PageClashes`].
    pub(crate) fn page_clashes(&mut self, id: PageId) -> Result<Vec<Clash>, ApiError> {
        let (questions, headings) = self.with_page(id, |_, page| {
            if !page.has_clashes() {
                return Ok((Vec::new(), HashMap::new()));
            }
            let questions = page.questions()?;
            let mut under = None;
            let mut headings = HashMap::new();
            for b in page.blocks()? {
                headings.insert(b.id, under.clone());
                if matches!(b.kind, BlockKind::Heading { .. }) {
                    under = Some(b.plain_text()).filter(|t| !t.trim().is_empty());
                }
            }
            Ok((questions, headings))
        })?;
        if questions.is_empty() {
            return Ok(Vec::new());
        }
        // An answer brought in from another entry of the day has that one's writer.
        let mut docs = vec![id.to_string()];
        docs.extend(self.other_entries(id)?);
        let authors = self.authors(&docs);
        Ok(questions
            .into_iter()
            .map(|q| {
                let texts: Vec<String> = q.answers.iter().map(|a| a.text.clone()).collect();
                Clash {
                    under: headings.get(&q.block).cloned().flatten(),
                    id: q.id,
                    block: q.block,
                    answers: q
                        .answers
                        .into_iter()
                        .enumerate()
                        .map(|(i, a)| ClashAnswer {
                            spans: highlight(&a.text, &texts[usize::from(i == 0)]),
                            id: a.id,
                            kind: a.kind,
                            author: a.by.and_then(|w| authors.get(&w.peer).cloned()),
                            at: a.by.map_or(0.0, |w| w.at as f64),
                        })
                        .collect(),
                }
            })
            .collect())
    }

    pub(crate) fn settled_clashes(&mut self, id: PageId) -> Result<Vec<SettledClash>, ApiError> {
        self.with_page(id, |_, page| {
            let chosen = page.chosen().into_iter();
            Ok(chosen.map(|(id, keep)| SettledClash { id, keep }).collect())
        })
    }

    /// Entries for the same day as `id` that are in the trash: it was made of them.
    fn other_entries(&self, id: PageId) -> Result<Vec<String>, ApiError> {
        if self.workspace.kind(id)? != PageKind::Journal {
            return Ok(Vec::new());
        }
        let title = self.workspace.title(id)?;
        Ok(self
            .workspace
            .deleted_pages()?
            .into_keys()
            .filter(|&p| p != id && self.workspace.title(p).is_ok_and(|t| t == title))
            .map(|p| p.to_string())
            .collect())
    }

    pub(crate) fn settle_clash(
        &mut self,
        id: PageId,
        clash: &str,
        keep: Option<&str>,
    ) -> Result<String, ApiError> {
        self.workspace.title(id)?;
        let mut undo = String::new();
        self.change_page(id, |page| {
            let (_, before) = page.settle(clash, keep)?;
            undo = crate::history::encode_id(&before, &page.version());
            Ok(())
        })?;
        (self.events)(Event::ClashesChanged { page: id });
        Ok(undo)
    }

    pub(crate) fn unsettle_clash(&mut self, id: PageId, undo: &str) -> Result<(), ApiError> {
        let (before, after) = crate::history::decode_id(undo)?;
        self.workspace.title(id)?;
        self.change_page(id, |page| {
            page.unsettle(&before, &after)?;
            Ok(())
        })?;
        (self.events)(Event::ClashesChanged { page: id });
        Ok(())
    }

    /// See [`crate::api::Command::CompareEntries`].
    pub(crate) fn compare_entries(
        &mut self,
        left: PageId,
        right: PageId,
    ) -> Result<Vec<ComparedLine>, ApiError> {
        for id in [left, right] {
            self.workspace.title(id)?;
        }
        let (a, b) = (self.page_blocks(left)?, self.page_blocks(right)?);
        let line = |block: &Block, other: Option<&Block>, same: bool| {
            let text = shown(block);
            let (status, spans) = match other {
                _ if same => (BlockStatus::Same, None),
                None => (BlockStatus::Added, None),
                Some(o) => (BlockStatus::Changed, Some(highlight(&text, &shown(o)))),
            };
            VersionBlock {
                id: block.id,
                kind: block.kind.clone(),
                indent: block.indent,
                status,
                was_kind: None,
                spans: spans.unwrap_or_else(|| {
                    vec![DiffSpan {
                        text,
                        op: if same { "same" } else { "ins" }.to_owned(),
                    }]
                }),
            }
        };
        Ok(drusite_crdt::rows(&a, &b)
            .into_iter()
            .map(|r| {
                let (x, y) = (r.a.map(|i| &a[i]), r.b.map(|j| &b[j]));
                // A tick that's only on one side is a difference to look at.
                let same = r.same && x.map(|b| &b.kind) == y.map(|b| &b.kind);
                ComparedLine {
                    left: x.map(|b| line(b, y, same)),
                    right: y.map(|b| line(b, x, same)),
                }
            })
            .collect())
    }

    /// Makes one of a day's two entries: `from`'s blocks go into `into`, line by line
    /// (`drusite_crdt`'s `page/join`), with its subpages and the values `into` doesn't have, and
    /// `from` goes to the trash.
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
        let wrote: HashMap<_, _> = self.with_page(from, |_, page| {
            Ok(blocks
                .iter()
                .filter_map(|b| Some((b.id, page.last_writer(b.id)?)))
                .collect())
        })?;
        self.change_page(into, |page| {
            page.join_in(&blocks, |b| wrote.get(&b).copied())?;
            Ok(())
        })?;
        (self.events)(Event::ClashesChanged { page: into });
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
