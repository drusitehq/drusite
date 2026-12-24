// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tags on pages.
//!
//! A page's tags are keys of its entry in the document that lists it, one for each:
//! `tag:<key>`, whose value is the name as it was written (`drusite_model::tag` says what makes
//! two names one tag). So two devices tagging a page at once each keep theirs, the same tag put
//! on twice is there once, and an app from before tags ignores them. They're part of the page's
//! version history, as its properties are.
//!
//! There is no list of tags: a tag is there while a page has it. A list everyone in the
//! workspace has would give away the names used on private pages, and wouldn't reach a guest,
//! who has only the pages shared with them. What is said of a tag beside that is kept in the
//! root map `tags` of each document with a page that has it, as flat facts:
//!
//! - `color:<key>`: the colour someone chose. Without one its name gives it one.
//! - `to:<key>`: the tag was renamed (or merged) to this name. The rename rewrites the pages
//!   there are; this is for those that turn up under the old name later, from a device that was
//!   away. Tagging a page with the old name again takes it back.

use std::collections::{BTreeMap, HashMap, HashSet};

use drusite_model::database::Color;
use drusite_model::tag::{TAGS_PROPERTY, Tag, auto_color, clean_tag, split_tags, tag_key};
use drusite_model::{PageId, PropertyValue, WorkspaceId};
use loro::{LoroMap, LoroValue, ValueOrContainer};

use super::{PageNode, Workspace, decode_value, prop_key};
use crate::{Error, Result};

/// The prefix of a page's tags in its entry.
const TAG: &str = "tag:";
/// The root map of what's said of tags, and its keys' prefixes.
const TAGS: &str = "tags";
const COLOR: &str = "color:";
const TO: &str = "to:";

/// What one document says of tags.
#[derive(Default)]
pub(super) struct Rules {
    colors: HashMap<String, Color>,
    to: HashMap<String, String>,
}

impl Rules {
    /// The name `name` goes by now.
    fn now(&self, name: &str) -> String {
        let mut name = name.to_owned();
        let mut seen: Vec<(String, String)> = Vec::new();
        loop {
            let key = tag_key(&name);
            let Some(to) = self.to.get(&key) else {
                return name;
            };
            // Renamed in a circle (two devices, apart): the same one of them everywhere.
            if let Some(at) = seen.iter().position(|(k, _)| *k == key) {
                return seen
                    .split_off(at)
                    .into_iter()
                    .min()
                    .map_or(name, |(_, n)| n);
            }
            seen.push((key, name));
            name = to.clone();
        }
    }
}

fn text(value: &ValueOrContainer) -> Option<String> {
    match value {
        ValueOrContainer::Value(LoroValue::String(s)) => Some(s.to_string()),
        _ => None,
    }
}

/// The tags an entry holds, as stored: their keys and names.
fn stored(meta: &LoroMap) -> Vec<(String, String)> {
    let mut out = Vec::new();
    meta.for_each(|key, value| {
        if let Some(tag) = key.strip_prefix(TAG)
            && let Some(name) = text(&value)
        {
            out.push((tag.to_owned(), name));
        }
    });
    out
}

/// The tags an entry holds, by key, each under the name it goes by now.
pub(super) fn read(meta: &LoroMap, rules: &Rules) -> BTreeMap<String, String> {
    let mut held = stored(meta);
    held.sort();
    let mut out = BTreeMap::new();
    for (_, name) in held {
        let name = rules.now(&name);
        let key = tag_key(&name);
        if !key.is_empty() {
            out.entry(key).or_insert(name);
        }
    }
    out
}

fn unknown(name: &str) -> Error {
    Error::Invalid(format!("no page has the tag {name:?}"))
}

fn cleaned(name: &str) -> Result<String> {
    clean_tag(name).ok_or_else(|| Error::Invalid("a tag needs a name".to_owned()))
}

impl Workspace {
    /// What the document at `slot` says of tags.
    pub(super) fn tag_rules(&self, slot: usize) -> Rules {
        let mut rules = Rules::default();
        self.doc_at(slot).get_map(TAGS).for_each(|key, value| {
            let Some(value) = text(&value) else { return };
            if let Some(tag) = key.strip_prefix(COLOR) {
                rules
                    .colors
                    .insert(tag.to_owned(), Color::from_name(&value));
            } else if let Some(tag) = key.strip_prefix(TO) {
                rules.to.insert(tag.to_owned(), value);
            }
        });
        rules
    }

    /// [`Self::tag_rules`] of every document, by slot.
    pub(super) fn all_tag_rules(&self) -> Vec<Rules> {
        (0..=self.trees.len()).map(|s| self.tag_rules(s)).collect()
    }

    /// The colour of the tag `key`: the workspace's, else a restricted tree's, else its name's.
    fn color_in(&self, rules: &[Rules], key: &str) -> Color {
        if let Some(c) = rules.first().and_then(|r| r.colors.get(key)) {
            return *c;
        }
        // The trees come in no set order: the same one of them each time.
        let mut trees: Vec<(WorkspaceId, &Rules)> = self
            .trees
            .iter()
            .map(|t| t.id)
            .zip(rules.iter().skip(1))
            .collect();
        trees.sort_by_key(|(id, _)| *id.as_uuid());
        trees
            .into_iter()
            .find_map(|(_, r)| r.colors.get(key).copied())
            .unwrap_or_else(|| auto_color(key))
    }

    /// Gives the pages listed their tags' colours, and one name to a tag that pages have in
    /// different case (made on two devices at once): the one most of them have.
    pub(super) fn dress_tags(&self, nodes: &mut [PageNode], rules: &[Rules]) {
        let mut names: HashMap<String, BTreeMap<String, usize>> = HashMap::new();
        for tag in nodes.iter().flat_map(|n| &n.tags) {
            *names
                .entry(tag_key(&tag.name))
                .or_default()
                .entry(tag.name.clone())
                .or_default() += 1;
        }
        let shown: HashMap<String, Tag> = names
            .into_iter()
            .map(|(key, names)| {
                let most = names.values().copied().max().unwrap_or_default();
                let name = names
                    .into_iter()
                    .find(|(_, n)| *n == most)
                    .map(|(name, _)| name)
                    .unwrap_or_default();
                let color = self.color_in(rules, &key);
                (key, Tag { name, color })
            })
            .collect();
        for tag in nodes.iter_mut().flat_map(|n| &mut n.tags) {
            if let Some(t) = shown.get(&tag_key(&tag.name)) {
                tag.clone_from(t);
            }
        }
    }

    /// Every entry of the document at `slot` that's a page's own, the trash's included.
    fn entries_of(&self, slot: usize) -> Vec<PageId> {
        let mut out: Vec<PageId> = self
            .slots
            .iter()
            .filter(|(_, s)| **s == slot)
            .map(|(id, _)| *id)
            .collect();
        out.sort();
        out
    }

    fn entry_map(&self, id: PageId) -> Result<LoroMap> {
        Ok(self.tree_for(id)?.get_meta(self.node(id)?)?)
    }

    /// The names of a page's tags, in alphabetical order.
    pub fn tags(&self, id: PageId) -> Result<Vec<String>> {
        self.guard.run(|| {
            let rules = self.tag_rules(self.slot(id)?);
            Ok(read(&self.entry_map(id)?, &rules).into_values().collect())
        })
    }

    /// Whether something else on a page is called `tags`: a property of its own, or a column of
    /// the database it's in. Its file then has its tags under another name.
    pub fn tags_name_taken(&self, id: PageId) -> bool {
        let own = self
            .properties(id)
            .is_ok_and(|props| props.iter().any(|p| p.name == TAGS_PROPERTY));
        own || self
            .database_of(id)
            .is_some_and(|db| self.has_tags_column(db))
    }

    /// Whether database `db` has a column called `tags`, in any case.
    pub fn has_tags_column(&self, db: PageId) -> bool {
        self.schema(db)
            .is_ok_and(|s| s.property_named(TAGS_PROPERTY).is_some())
    }

    /// Puts tag `name` on a page, or takes it off; nothing changes when it's so already. A tag
    /// some page has keeps the name it has there, whatever case this one is in.
    pub fn set_tag(&mut self, id: PageId, name: &str, on: bool) -> Result<()> {
        let name = cleaned(name)?;
        let key = tag_key(&name);
        self.guard.run(|| {
            let slot = self.slot(id)?;
            let rules = self.all_tag_rules();
            let meta = self.entry_map(id)?;
            let here = &rules[slot];
            if !on {
                for (raw, name) in stored(&meta) {
                    if tag_key(&here.now(&name)) == key {
                        meta.delete(&format!("{TAG}{raw}"))?;
                    }
                }
                self.commit_all();
                return Ok(());
            }
            if read(&meta, here).contains_key(&key) {
                return Ok(());
            }
            let said = self.doc_at(slot).get_map(TAGS);
            if here.to.contains_key(&key) {
                said.delete(&format!("{TO}{key}"))?;
            }
            // A colour chosen where the page isn't listed goes with the tag to those who see
            // only this page.
            if !here.colors.contains_key(&key) {
                let color = self.color_in(&rules, &key);
                if color != auto_color(&key) {
                    said.insert(&format!("{COLOR}{key}"), color.name())?;
                }
            }
            let name = self.name_in_use(&rules, &key)?.unwrap_or(name);
            meta.insert(&format!("{TAG}{key}"), name)?;
            self.commit_all();
            Ok(())
        })
    }

    /// The name some page has the tag `key` under, if one has it.
    fn name_in_use(&self, rules: &[Rules], key: &str) -> Result<Option<String>> {
        let mut found: Option<(PageId, String)> = None;
        for (&id, &slot) in &self.slots {
            if found.as_ref().is_some_and(|(first, _)| *first < id) {
                continue;
            }
            if let Some(name) = read(&self.entry_map(id)?, &rules[slot]).remove(key) {
                found = Some((id, name));
            }
        }
        Ok(found.map(|(_, name)| name))
    }

    /// Makes a page's tags exactly `names`.
    pub fn set_tags(&mut self, id: PageId, names: &[String]) -> Result<()> {
        let keep: HashSet<String> = names.iter().map(|n| tag_key(n)).collect();
        for have in self.tags(id)? {
            if !keep.contains(&tag_key(&have)) {
                self.set_tag(id, &have, false)?;
            }
        }
        for name in names.iter().filter(|n| !tag_key(n).is_empty()) {
            self.set_tag(id, name, true)?;
        }
        Ok(())
    }

    /// The pages of each document `may` allows that have the tag `key`, the trash's included.
    fn tagged(
        &self,
        rules: &[Rules],
        key: &str,
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<Vec<(usize, Vec<PageId>)>> {
        let mut out = Vec::new();
        for (slot, rules) in rules.iter().enumerate() {
            let tree = slot.checked_sub(1).map(|i| self.trees[i].id);
            if !may(tree) {
                continue;
            }
            let mut pages = Vec::new();
            for id in self.entries_of(slot) {
                if read(&self.entry_map(id)?, rules).contains_key(key) {
                    pages.push(id);
                }
            }
            if !pages.is_empty() {
                out.push((slot, pages));
            }
        }
        Ok(out)
    }

    /// Renames tag `from` on every page that has it, in the documents `may` allows (`None` is
    /// the workspace's own). To a name another tag has, the two become that one. A renamed tag
    /// keeps its colour; a merged one takes the other's.
    pub fn rename_tag(
        &mut self,
        from: &str,
        to: &str,
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<()> {
        let to = cleaned(to)?;
        let (old, new) = (tag_key(from), tag_key(&to));
        self.guard.run(|| {
            let rules = self.all_tag_rules();
            let tagged = self.tagged(&rules, &old, may)?;
            if tagged.is_empty() {
                return Err(unknown(from));
            }
            let other = (old != new)
                .then(|| self.name_in_use(&rules, &new))
                .transpose()?
                .flatten();
            let color = self.color_in(&rules, if other.is_some() { &new } else { &old });
            let name = other.unwrap_or(to);
            for (slot, pages) in tagged {
                for id in pages {
                    let meta = self.entry_map(id)?;
                    for (raw, was) in stored(&meta) {
                        if tag_key(&rules[slot].now(&was)) == old {
                            meta.delete(&format!("{TAG}{raw}"))?;
                        }
                    }
                    meta.insert(&format!("{TAG}{new}"), name.as_str())?;
                }
                let said = self.doc_at(slot).get_map(TAGS);
                if old != new {
                    if rules[slot].to.contains_key(&new) {
                        said.delete(&format!("{TO}{new}"))?;
                    }
                    said.insert(&format!("{TO}{old}"), name.as_str())?;
                    if rules[slot].colors.contains_key(&old) {
                        said.delete(&format!("{COLOR}{old}"))?;
                    }
                }
                if color != auto_color(&new) && rules[slot].colors.get(&new) != Some(&color) {
                    said.insert(&format!("{COLOR}{new}"), color.name())?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Gives a tag a colour, in the documents `may` allows. Last writer wins.
    pub fn set_tag_color(
        &mut self,
        name: &str,
        color: Color,
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<()> {
        let key = tag_key(name);
        self.guard.run(|| {
            let rules = self.all_tag_rules();
            let tagged = self.tagged(&rules, &key, may)?;
            if tagged.is_empty() {
                return Err(unknown(name));
            }
            for (slot, _) in tagged {
                if rules[slot].colors.get(&key) != Some(&color) {
                    self.doc_at(slot)
                        .get_map(TAGS)
                        .insert(&format!("{COLOR}{key}"), color.name())?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Takes a tag off every page that has it, in the documents `may` allows. The pages stay.
    pub fn remove_tag(
        &mut self,
        name: &str,
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<()> {
        let key = tag_key(name);
        self.guard.run(|| {
            let rules = self.all_tag_rules();
            let tagged = self.tagged(&rules, &key, may)?;
            if tagged.is_empty() {
                return Err(unknown(name));
            }
            for (slot, pages) in tagged {
                for id in pages {
                    let meta = self.entry_map(id)?;
                    for (raw, was) in stored(&meta) {
                        if tag_key(&rules[slot].now(&was)) == key {
                            meta.delete(&format!("{TAG}{raw}"))?;
                        }
                    }
                }
                if rules[slot].colors.contains_key(&key) {
                    self.doc_at(slot)
                        .get_map(TAGS)
                        .delete(&format!("{COLOR}{key}"))?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// After pages moved from the document at `from` to the one at `to`: what `from` said of
    /// their tags goes with them.
    pub(super) fn carry_tags(&self, from: usize, to: usize, pages: &[PageId]) -> Result<()> {
        let (was, there) = (self.tag_rules(from), self.tag_rules(to));
        let said = self.doc_at(to).get_map(TAGS);
        for &id in pages {
            let meta = self.entry_map(id)?;
            for (raw, old) in stored(&meta) {
                let name = was.now(&old);
                let key = tag_key(&name);
                if key != raw {
                    meta.delete(&format!("{TAG}{raw}"))?;
                    meta.insert(&format!("{TAG}{key}"), name)?;
                }
                if let Some(c) = was.colors.get(&key)
                    && !there.colors.contains_key(&key)
                {
                    said.insert(&format!("{COLOR}{key}"), c.name())?;
                }
            }
        }
        Ok(())
    }

    /// Makes tags of the text property an Obsidian vault's `tags` were read into before pages
    /// had tags, in the documents `may` allows. Whether it changed anything.
    pub fn tags_from_properties(
        &mut self,
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<bool> {
        let at = prop_key(TAGS_PROPERTY);
        let mut found: Vec<(PageId, Vec<String>)> = self.guard.run(|| {
            let mut found = Vec::new();
            for (&id, &slot) in &self.slots {
                let tree = slot.checked_sub(1).map(|i| self.trees[i].id);
                if may(tree)
                    && let Some(ValueOrContainer::Value(v)) = self.entry_map(id)?.get(&at)
                    && let Some(PropertyValue::Text(list)) = decode_value(&v)
                {
                    found.push((id, split_tags(&list)));
                }
            }
            Ok(found)
        })?;
        found.sort_by_key(|(id, _)| *id);
        for (id, tags) in &found {
            for tag in tags {
                self.set_tag(*id, tag, true)?;
            }
            self.set_property(*id, TAGS_PROPERTY, None)?;
        }
        Ok(!found.is_empty())
    }
}
