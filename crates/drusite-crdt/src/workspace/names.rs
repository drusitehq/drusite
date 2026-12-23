// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's name when two devices rename it at once.
//!
//! A title is a text, so two edits of different parts of it merge: "Weekly meeting notes" and
//! "Meeting notes, Tuesday" become "Weekly meeting notes, Tuesday". But two new names for "Notes"
//! would become "GardenKitchen", every letter of both. So a rename also writes, under one key, the
//! whole name and what it was before. The later of the two stays there, and where the text isn't
//! that name with changes elsewhere in it, that is the page's name. The other one is in the page's
//! history.
//!
//! Apps from before this read and write only the text. When one renames a page, its text changes
//! after the last rename, and the key doesn't: [`Workspace::take_old_renames`] then makes the text
//! the name. (A rename that lost to another also changes the text and not the key, but it was made
//! without knowing the one that stayed. So a rename says which change it is.)

use std::collections::HashMap;

use drusite_model::PageId;
use loro::{ContainerID, ContainerTrait, ContainerType, ID, IdSpan, VersionVector};

use super::Workspace;
use crate::{Result, attrs};

/// The tree entry key that holds a page's last rename.
pub(super) const NAME: &str = "name";

/// A rename, as it's stored.
#[derive(serde::Serialize, serde::Deserialize)]
struct Rename {
    /// What the page was called.
    was: String,
    /// What it's called now.
    name: String,
    /// The writer (Loro peer) of the rename, and how many operations it had written before it.
    by: (u64, i32),
}

impl Rename {
    /// The page's name, where its text is `text` now.
    fn name_in(self, text: String) -> String {
        if text == self.name || self.kept_in(&text) {
            text
        } else {
            self.name
        }
    }

    /// Whether `text` is this rename with changes in other parts of the name. What it put in is
    /// there, and beside it, on either side, is what was beside it.
    fn kept_in(&self, text: &str) -> bool {
        let (was, name, text): (Vec<char>, Vec<char>, Vec<char>) = (
            self.was.chars().collect(),
            self.name.chars().collect(),
            text.chars().collect(),
        );
        let (before, after) = super::around(&was, &name);
        let put = &name[before..name.len() - after];
        let (left, right) = (&name[..before], &name[name.len() - after..]);
        (0..=text.len().saturating_sub(put.len())).any(|at| {
            let (l, r) = (&text[..at], &text[(at + put.len()).min(text.len())..]);
            text[at..].starts_with(put)
                && (l == left || (!left.is_empty() && l.last() == left.last()))
                && (r == right || (!right.is_empty() && r.first() == right.first()))
        })
    }
}

/// Changes longer than this are a first copy, or a long time away: not looked through.
const LOOKED_THROUGH: i64 = 100_000;

fn rename(meta: &loro::LoroMap) -> Option<Rename> {
    serde_json::from_str(&attrs::get_str(meta, NAME)?).ok()
}

impl Workspace {
    pub(super) fn title_in(&self, id: PageId) -> Result<String> {
        let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
        let text = self.title_text(id)?.to_string();
        Ok(match rename(&meta) {
            Some(r) => r.name_in(text),
            None => text,
        })
    }

    pub(super) fn write_name(&self, id: PageId, was: String, name: &str) -> Result<()> {
        let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
        if was != name {
            let name = name.to_owned();
            let doc = self.doc_at(self.slot(id)?);
            let peer = doc.peer_id();
            let by = (peer, doc.oplog_vv().get(&peer).copied().unwrap_or(0));
            let stored = serde_json::to_string(&Rename { was, name, by })
                .map_err(|e| crate::Error::Invalid(e.to_string()))?;
            meta.insert(NAME, stored)?;
        }
        Ok(())
    }

    /// Notes the pages whose title an older app changed, in what the tree at `slot` got since
    /// `before`.
    pub(super) fn note_renames(&mut self, slot: usize, before: &VersionVector) -> Result<()> {
        let found = self.guard.run(|| {
            let doc = self.doc_at(slot);
            let spans: Vec<IdSpan> = doc.oplog_vv().sub_iter(before).collect();
            let new: i64 = spans
                .iter()
                .map(|s| i64::from(s.counter.end - s.counter.start))
                .sum();
            if new > LOOKED_THROUGH || before.is_empty() {
                return Ok(Vec::new());
            }
            // What each change wrote to, and what its writer knew.
            let mut wrote: HashMap<ContainerID, Vec<VersionVector>> = HashMap::new();
            for span in spans {
                let mut at = span.counter.start;
                while at < span.counter.end {
                    let id = ID::new(span.peer, at);
                    let Some(change) = doc.get_change(id) else {
                        break;
                    };
                    let end = change.id.counter + i32::try_from(change.len).unwrap_or(i32::MAX);
                    let len = usize::try_from(end - at).unwrap_or(0);
                    let knew = doc.frontiers_to_vv(&change.deps).unwrap_or_default();
                    for c in doc.get_changed_containers_in(id, len) {
                        if c.container_type() == ContainerType::Text {
                            wrote.entry(c).or_default().push(knew.clone());
                        }
                    }
                    at = end;
                }
            }
            if wrote.is_empty() {
                return Ok(Vec::new());
            }
            let tree = self.tree_at(slot);
            let mut found = Vec::new();
            for (&id, &node) in &self.nodes {
                if self.slots.get(&id) == Some(&slot)
                    && let Some(rename) = rename(&tree.get_meta(node)?)
                    && let Some(knew) = wrote.get(&self.title_text(id)?.id())
                    && knew
                        .iter()
                        .any(|v| v.includes_id(ID::new(rename.by.0, rename.by.1)))
                {
                    found.push(id);
                }
            }
            Ok(found)
        })?;
        self.renamed.extend(found);
        Ok(())
    }

    /// Gives pages renamed by an older app the name it wrote. Whether it changed anything.
    pub fn take_old_renames(&mut self) -> Result<bool> {
        let mut changed = false;
        for id in std::mem::take(&mut self.renamed) {
            if !self.nodes.contains_key(&id) {
                continue;
            }
            let text = self.guard.run(|| Ok(self.title_text(id)?.to_string()))?;
            let was = self.title(id)?;
            if was != text {
                self.guard.run(|| {
                    self.write_name(id, was, &text)?;
                    self.commit_all();
                    Ok(())
                })?;
                changed = true;
            }
        }
        Ok(changed)
    }
}
