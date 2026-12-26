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

use std::collections::{BTreeSet, HashMap};

use drusite_crdt::Question;
use drusite_model::{Block, BlockKind, PageId, PageKind, PropertyValue, journal};

use crate::api::{
    ApiError, Clash, ClashAnswer, ComparedLine, ErrorCode, Event, KeptPage, SettledClash,
};
use crate::engine::Core;
use crate::history::{Author, BlockStatus, DiffSpan, VersionBlock, highlight, shown};

/// The most other entries of a day read for who wrote what was brought in from them.
const MOST_ENTRIES: usize = 4;
/// The most of those looked at, and the most writers looked for in each.
const MOST_LOOKED_AT: usize = 100;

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
        let mut wrote = self.answered_by(id, &questions)?;
        Ok(questions
            .into_iter()
            .enumerate()
            .map(|(n, q)| {
                let texts: Vec<String> = q.answers.iter().map(|a| a.text.clone()).collect();
                Clash {
                    under: headings.get(&q.block).cloned().flatten(),
                    id: q.id,
                    block: q.block,
                    answers: q
                        .answers
                        .into_iter()
                        .enumerate()
                        .map(|(i, a)| {
                            let (author, at) = wrote.remove(&(n, i)).unwrap_or_default();
                            ClashAnswer {
                                spans: highlight(&a.text, &texts[usize::from(i == 0)]),
                                id: a.id,
                                kind: a.kind,
                                author,
                                at: at as f64,
                            }
                        })
                        .collect(),
                }
            })
            .collect())
    }

    /// Who wrote each answer, and when, by its question and place in it: those that a page's own
    /// changes show, and those brought in from another entry of the day, which that one's show. A
    /// writer's number is theirs in the document it was found in, and says nothing in another.
    #[allow(clippy::type_complexity)]
    fn answered_by(
        &self,
        id: PageId,
        questions: &[Question],
    ) -> Result<HashMap<(usize, usize), (Option<Author>, i64)>, ApiError> {
        let mut found = HashMap::new();
        let mut open = Vec::new();
        for (n, q) in questions.iter().enumerate() {
            for (i, a) in q.answers.iter().enumerate() {
                match a.by {
                    Some(w) => {
                        let author = self.author(&id.to_string(), w.peer);
                        found.insert((n, i), (author, w.at));
                    }
                    None => open.push(((n, i), &a.said)),
                }
            }
        }
        open.retain(|(_, said)| said.peers().next().is_some());
        if open.is_empty() {
            return Ok(found);
        }
        let named: BTreeSet<u64> = open.iter().flat_map(|(_, said)| said.peers()).collect();
        let mut read = 0;
        for doc in self.other_entries(id)?.into_iter().take(MOST_LOOKED_AT) {
            if open.is_empty() || read == MOST_ENTRIES {
                break;
            }
            let mut named = named.iter().take(MOST_LOOKED_AT);
            if !named.any(|&p| self.author(&doc, p).is_some()) {
                continue;
            }
            read += 1;
            let Some(page) = doc.parse().ok().and_then(|d| self.store.load_page(d).ok()) else {
                continue;
            };
            let mut writers = page.0.writers();
            open.retain(|(key, said)| {
                let Some(w) = writers.who(said) else {
                    return true;
                };
                found.insert(*key, (self.author(&doc, w.peer), w.at));
                false
            });
        }
        Ok(found)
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use drusite_model::Day;

    use super::*;
    use crate::api::{Command, Response};

    struct Entries {
        core: Core,
        _dir: tempfile::TempDir,
    }

    impl Entries {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let key = crate::StoreKey::generate().unwrap();
            let core = Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
            Self { core, _dir: dir }
        }

        /// An entry for 20 December, made on `made` and moved there, that reads `text`, written by
        /// `name`. Gives its page and whom it's by.
        fn entry(&mut self, made: &str, text: &str, name: &str) -> (PageId, u64) {
            let date: Day = made.parse().unwrap();
            let Response::JournalDay { page, .. } =
                self.core.handle(Command::OpenJournalDay { date }).unwrap()
            else {
                panic!()
            };
            // Written by someone else, as this device's own writing is always its own.
            let (mut theirs, _) = self.core.store.load_page(page.id).unwrap();
            let (peer, before) = (theirs.peer(), theirs.version());
            let block = *theirs.order().last().unwrap();
            theirs.insert_text(block, 0, text).unwrap();
            // It comes here as any change of someone else's does.
            let (mut here, mut at) = self.core.store.load_page(page.id).unwrap();
            here.import(&theirs.export_updates(&before).unwrap())
                .unwrap();
            self.core.store.save_page(&here, &mut at).unwrap();
            self.wrote(page.id, peer, name);
            let day = PropertyValue::Date("2026-12-20".parse().unwrap());
            let set = Command::SetProperty {
                page: page.id,
                name: journal::DATE.into(),
                value: Some(day),
            };
            self.core.handle(set).unwrap();
            (page.id, peer)
        }

        /// Says who `peer` is in a page, as the server does.
        fn wrote(&mut self, page: PageId, peer: u64, name: &str) {
            let author = format!(
                r#"{{"name":"{name}","email":null,"device":null,"you":false,"agent":null}}"#
            );
            self.core
                .store
                .set_peers(&page.to_string(), &[(peer, author)])
                .unwrap();
        }

        /// Who the answers to the page's one question are by.
        fn names(&mut self, page: PageId) -> Vec<(String, Option<String>)> {
            let mut clashes = self.core.page_clashes(page).unwrap();
            assert_eq!(clashes.len(), 1, "{clashes:?}");
            let mut names: Vec<_> = clashes
                .remove(0)
                .answers
                .into_iter()
                .map(|a| {
                    let text = a.spans.into_iter().map(|s| s.text).collect();
                    (text, a.author.map(|a| a.name))
                })
                .collect();
            names.sort();
            names
        }
    }

    fn named(all: [(&str, Option<&str>); 2]) -> Vec<(String, Option<String>)> {
        all.map(|(text, name)| (text.to_owned(), name.map(str::to_owned)))
            .into()
    }

    #[test]
    fn answers_of_two_joined_entries_are_by_who_wrote_each() {
        let mut e = Entries::new();
        let (into, _) = e.entry("2026-12-20", "Energy: 4", "Ada");
        let (from, _) = e.entry("2026-12-21", "Energy: 3", "Vic");
        e.core.join_entries(into, from).unwrap();
        let both = named([("Energy: 3", Some("Vic")), ("Energy: 4", Some("Ada"))]);
        assert_eq!(e.names(into), both);
        // Chosen and taken back, too.
        let clash = e.core.page_clashes(into).unwrap().remove(0);
        for a in &clash.answers {
            let undo = e.core.settle_clash(into, &clash.id, Some(&a.id)).unwrap();
            assert!(e.core.page_clashes(into).unwrap().is_empty());
            e.core.unsettle_clash(into, &undo).unwrap();
            assert_eq!(e.names(into), both);
        }
        // Without the entry it came from, nothing shows whose it was.
        e.core
            .handle(Command::DeleteForever { page: from })
            .unwrap();
        assert_eq!(
            e.names(into),
            named([("Energy: 3", None), ("Energy: 4", Some("Ada"))])
        );
    }

    /// A writer's number names someone in the document its line was found in, and in no other.
    #[test]
    fn another_entry_shows_only_who_wrote_the_line_there() {
        for (text, name) in [("Energy: 9", None), ("Energy: 3", Some("Mallory"))] {
            let mut e = Entries::new();
            let (into, _) = e.entry("2026-12-20", "Energy: 4", "Vic");
            let (from, _) = e.entry("2026-12-21", text, "Mallory");
            // Joined with words that aren't there, or are, said to be by the other entry's writer.
            let (page, _) = e.core.store.load_page(from).unwrap();
            let changes = page.changes().unwrap();
            let last = changes.last().unwrap();
            let said = Some(drusite_crdt::Written {
                peer: last.peer,
                at: last.time,
            });
            // The same number in the entry that's kept is someone else.
            e.wrote(into, last.peer, "Zoe");
            let mut blocks = page.blocks().unwrap();
            for b in &mut blocks {
                if b.text() == text {
                    b.spans[0].text = "Energy: 3".into();
                }
            }
            e.core
                .change_page(into, |page| {
                    page.join_in(&blocks, |_| said)?;
                    Ok(())
                })
                .unwrap();
            e.core.workspace.trash_page(from, 1).unwrap();
            assert_eq!(
                e.names(into),
                named([("Energy: 3", name), ("Energy: 4", Some("Vic"))])
            );
        }
    }
}
