// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's own properties, in the document that lists it.
//!
//! Text, a number, a checkbox and a day are one key of the page's entry each, `prop:<name>`, as
//! they were before there were other types. A property of another type (`drusite_model::own`) is
//! `own:<name>`, its kind as JSON, with its value where a database's row keeps one
//! (`v:<id>`, and `v:<id>#<item>` for each item of several; see `database`): so two devices that
//! each add a person while apart both keep theirs. Its ID comes from its name. An app from before
//! these ignores them, and they're there when it's updated.
//!
//! The options of a select belong to its name: every page with a "Status" picks from the same
//! ones. As with tags (see `tags`), there is no list everyone has, which would give away the ones
//! used on private pages: each document keeps, in its root map `props`, those its own pages use
//! or were given, `o:<name's key>#<option>`. A person choosing is offered what every document
//! they have says; what they choose goes to the page's own.

use std::collections::{BTreeMap, HashMap, HashSet};

use drusite_model::database::{Person, PropertyKind, SelectOption, Value};
use drusite_model::own::{Typed, option_id, property_key};
use drusite_model::{PageId, Property, PropertyValue, WorkspaceId};
use loro::{LoroMap, LoroValue, ValueOrContainer};

use super::database::{RowData, blake3_short, from_json, read_row, to_json, write_value};
use super::{PROP_PREFIX, Workspace, attrs, decode_value, encode_value, prop_key};
use crate::{Error, Result};

/// The prefix of a typed property in a page's entry.
const OWN: &str = "own:";
/// The root map of the options, and its keys' prefix.
const PROPS: &str = "props";
const OPTION: &str = "o:";

/// The options one document has, by their property's key, in order.
pub(super) type Options = HashMap<String, Vec<SelectOption>>;

/// A property pages have of their own, by name.
#[derive(Debug, Clone, PartialEq)]
pub struct OwnProperty {
    /// As most of the pages that have it write it.
    pub name: String,
    /// What most of them hold in it.
    pub kind: PropertyKind,
    /// Every option there is to choose from.
    pub options: Vec<SelectOption>,
    /// How many pages have it.
    pub pages: usize,
}

/// Where a typed property's value is kept.
fn value_id(name: &str) -> String {
    format!("own-{}", blake3_short(name))
}

fn in_order(options: &mut [SelectOption]) {
    options.sort_by(|a, b| {
        a.position
            .partial_cmp(&b.position)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The typed properties an entry holds: names and kinds, in name order.
fn kinds(meta: &LoroMap) -> Vec<(String, PropertyKind)> {
    let mut out: Vec<(String, PropertyKind)> = Vec::new();
    meta.for_each(|key, value| {
        if let Some(name) = key.strip_prefix(OWN)
            && let Some(kind) = from_json::<PropertyKind>(&value)
            && drusite_model::own::fits_page(&kind)
        {
            out.push((name.to_owned(), kind));
        }
    });
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The value of a property as its options now are: one that was removed isn't chosen any more.
fn known_only(value: Option<Value>, options: &[SelectOption]) -> Option<Value> {
    let known = |id: &String| options.iter().any(|o| o.id == *id);
    match value {
        Some(Value::Select(id) | Value::Status(id)) if !known(&id) => None,
        Some(Value::MultiSelect(ids)) => {
            let ids: Vec<String> = ids.into_iter().filter(known).collect();
            (!ids.is_empty()).then_some(Value::MultiSelect(ids))
        }
        v => v,
    }
}

/// What an entry's `row` says for a kind Drusite fills in.
#[allow(clippy::cast_precision_loss)]
fn filled_in(kind: &PropertyKind, id: PageId, row: &RowData) -> Option<Value> {
    let made = || {
        row.created.or_else(|| {
            let (secs, nanos) = id.as_uuid().get_timestamp()?.to_unix();
            Some(i64::try_from(secs).ok()? * 1000 + i64::from(nanos / 1_000_000))
        })
    };
    let person = |p: &Option<Person>| p.clone().map(|p| Value::People(vec![p]));
    match kind {
        PropertyKind::CreatedTime => made().map(|t| Value::Number(t as f64)),
        PropertyKind::EditedTime => row.edited.or_else(made).map(|t| Value::Number(t as f64)),
        PropertyKind::CreatedBy => person(&row.created_by),
        PropertyKind::EditedBy => person(&row.edited_by),
        _ => None,
    }
}

/// An entry's properties, in name order. Values this build can't read are left out.
pub(super) fn read_props(id: PageId, meta: &LoroMap, options: &Options) -> Vec<Property> {
    let mut out: BTreeMap<String, PropertyValue> = BTreeMap::new();
    meta.for_each(|key, value| {
        if let Some(name) = key.strip_prefix(PROP_PREFIX)
            && let ValueOrContainer::Value(v) = value
            && let Some(value) = decode_value(&v)
        {
            out.insert(name.to_owned(), value);
        }
    });
    let typed = kinds(meta);
    if !typed.is_empty() {
        let ids: Vec<String> = typed.iter().map(|(n, _)| value_id(n)).collect();
        let mut row = read_row(
            meta,
            ids.iter()
                .map(String::as_str)
                .zip(typed.iter().map(|t| &t.1)),
        );
        for ((name, kind), vid) in typed.into_iter().zip(ids) {
            let value = if kind.is_stored() {
                row.values.remove(&vid)
            } else {
                filled_in(&kind, id, &row)
            };
            let mut chosen = Vec::new();
            let value = if kind.has_options() {
                let all = options
                    .get(&property_key(&name))
                    .map_or(&[][..], |o| &o[..]);
                let value = known_only(value, all);
                let t = Typed {
                    kind: kind.clone(),
                    value,
                    options: Vec::new(),
                };
                let ids = t.chosen();
                chosen = all
                    .iter()
                    .filter(|o| ids.contains(&o.id.as_str()))
                    .cloned()
                    .collect();
                t.value
            } else {
                value
            };
            if let Some(v) = PropertyValue::of(kind, value, chosen) {
                out.insert(name, v);
            }
        }
    }
    out.into_iter()
        .map(|(name, value)| Property { name, value })
        .collect()
}

/// Takes a property off an entry, whichever way it's kept.
fn clear(meta: &LoroMap, name: &str) -> Result<()> {
    if meta.get(&prop_key(name)).is_some() {
        meta.delete(&prop_key(name))?;
    }
    if meta.get(&format!("{OWN}{name}")).is_some() {
        meta.delete(&format!("{OWN}{name}"))?;
        write_value(meta, &value_id(name), None)?;
    }
    Ok(())
}

fn checked(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(Error::Invalid(format!("not a property name: {name:?}")));
    }
    Ok(name)
}

impl Workspace {
    /// The options the document at `slot` has.
    pub(super) fn options_of(&self, slot: usize) -> Options {
        let mut out = Options::new();
        self.doc_at(slot).get_map(PROPS).for_each(|key, value| {
            if let Some((prop, _)) = key.strip_prefix(OPTION).and_then(|k| k.rsplit_once('#'))
                && let Some(o) = from_json::<SelectOption>(&value)
            {
                out.entry(prop.to_owned()).or_default().push(o);
            }
        });
        for options in out.values_mut() {
            in_order(options);
        }
        out
    }

    /// The documents, the page's own first, then the workspace's, then the restricted trees in
    /// an order that's the same each time.
    fn slots_from(&self, first: usize) -> Vec<usize> {
        let mut trees: Vec<usize> = (1..=self.trees.len()).collect();
        trees.sort_by_key(|s| *self.trees[s - 1].id.as_uuid());
        let mut out = vec![first, 0];
        out.extend(trees);
        let mut seen = HashSet::new();
        out.retain(|s| seen.insert(*s));
        out
    }

    /// Every option of the property called `name` there is to choose from on page `id`, in
    /// order. Where two documents each have a "Done", it's the page's own.
    pub fn own_options(&self, id: PageId, name: &str) -> Result<Vec<SelectOption>> {
        self.guard.run(|| {
            let all: Vec<Options> = self
                .slots_from(self.slot(id)?)
                .into_iter()
                .map(|s| self.options_of(s))
                .collect();
            Ok(merged(&all, &property_key(name)))
        })
    }

    /// The properties pages have of their own (none in the trash), in name order, with the
    /// options there are to choose from on `page`.
    pub fn own_properties(&self, page: Option<PageId>) -> Result<Vec<OwnProperty>> {
        self.guard.run(|| {
            type Seen = (BTreeMap<String, usize>, Vec<(PropertyKind, usize)>, usize);
            let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
            for &id in self.nodes.keys() {
                // A row's own properties don't show: its columns do.
                if self.is_trashed(id)? || self.database_of(id).is_some() {
                    continue;
                }
                let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
                let mut held = kinds(&meta);
                meta.for_each(|key, value| {
                    if let Some(name) = key.strip_prefix(PROP_PREFIX)
                        && let ValueOrContainer::Value(v) = value
                        && let Some(value) = decode_value(&v)
                        && !held.iter().any(|(n, _)| n == name)
                    {
                        held.push((name.to_owned(), value.kind()));
                    }
                });
                for (name, kind) in held {
                    let (names, kinds, pages) = seen.entry(property_key(&name)).or_default();
                    *names.entry(name).or_default() += 1;
                    match kinds.iter_mut().find(|(k, _)| *k == kind) {
                        Some((_, n)) => *n += 1,
                        None => kinds.push((kind, 1)),
                    }
                    *pages += 1;
                }
            }
            let first = page.map_or(Ok(0), |p| self.slot(p))?;
            let all: Vec<Options> = self
                .slots_from(first)
                .into_iter()
                .map(|s| self.options_of(s))
                .collect();
            Ok(seen
                .into_iter()
                .filter_map(|(key, (names, kinds, pages))| {
                    // The most used; of two alike, always the same one.
                    let most = names.values().copied().max()?;
                    let name = names.into_iter().find(|(_, n)| *n == most)?.0;
                    let kind = kinds
                        .into_iter()
                        .min_by_key(|(k, n)| (std::cmp::Reverse(*n), k.name()))?
                        .0;
                    let options = merged(&all, &key);
                    Some(OwnProperty {
                        name,
                        kind,
                        options,
                        pages,
                    })
                })
                .collect())
        })
    }

    /// A page's properties, in name order. Values this build can't read are left out.
    pub fn properties(&self, id: PageId) -> Result<Vec<Property>> {
        self.guard.run(|| {
            let slot = self.slot(id)?;
            let meta = self.tree_at(slot).get_meta(self.node(id)?)?;
            Ok(read_props(id, &meta, &self.options_of(slot)))
        })
    }

    /// Sets property `name` on a page, or removes it (`None`). Each property is its own key in
    /// the page's tree entry (never a map of their own, which two devices could each create and
    /// one lose), so concurrent changes to different properties both stay; to the same one, the
    /// last writer wins, or both, for items of several (people, files, a multi-select's options).
    pub fn set_property(
        &mut self,
        id: PageId,
        name: &str,
        value: Option<&PropertyValue>,
    ) -> Result<()> {
        let name = checked(name)?;
        self.guard.run(|| {
            let slot = self.slot(id)?;
            let meta = self.tree_at(slot).get_meta(self.node(id)?)?;
            match value {
                Some(v) => self.write_prop(slot, &meta, name, v)?,
                None => clear(&meta, name)?,
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Writes one property into an entry of the document at `slot`, only what differs.
    pub(super) fn write_prop(
        &self,
        slot: usize,
        meta: &LoroMap,
        name: &str,
        value: &PropertyValue,
    ) -> Result<()> {
        let own = format!("{OWN}{name}");
        let PropertyValue::Typed(typed) = value else {
            let now = encode_value(value);
            let same =
                matches!(meta.get(&prop_key(name)), Some(ValueOrContainer::Value(v)) if v == now);
            if meta.get(&own).is_some() || !same {
                clear(meta, name)?;
                meta.insert(&prop_key(name), now)?;
            }
            return Ok(());
        };
        if !drusite_model::own::fits_page(&typed.kind)
            || typed.kind.is_stored() && typed.value.as_ref().is_some_and(|v| !v.fits(&typed.kind))
        {
            return Err(Error::Invalid(format!(
                "a page's {name:?} can't be that {}",
                typed.kind.name()
            )));
        }
        let vid = value_id(name);
        let kind = to_json(&typed.kind)?;
        let was = match meta.get(&own) {
            Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
            _ => None,
        };
        if was.as_deref() != Some(kind.as_str()) {
            clear(meta, name)?;
            meta.insert(&own, kind.as_str())?;
        }
        if !typed.kind.is_stored() {
            return Ok(());
        }
        self.learn_options(slot, name, typed)?;
        let have = read_row(meta, std::iter::once((vid.as_str(), &typed.kind)))
            .values
            .remove(&vid);
        let wanted = typed.value.as_ref().filter(|v| !v.is_empty());
        if have.as_ref() != wanted {
            write_value(meta, &vid, wanted)?;
        }
        Ok(())
    }

    /// Makes sure the document at `slot` has the options `typed` chooses: as another document
    /// has them, or as they came with the value.
    fn learn_options(&self, slot: usize, name: &str, typed: &Typed) -> Result<()> {
        let key = property_key(name);
        let here = self.options_of(slot);
        let missing: Vec<&str> = typed
            .chosen()
            .into_iter()
            .filter(|id| {
                !here
                    .get(&key)
                    .is_some_and(|o| o.iter().any(|o| o.id == *id))
            })
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let there: Vec<Options> = self
            .slots_from(slot)
            .into_iter()
            .map(|s| self.options_of(s))
            .collect();
        for id in missing {
            let option = there
                .iter()
                .filter_map(|o| o.get(&key))
                .flatten()
                .chain(&typed.options)
                .find(|o| o.id == id)
                .ok_or_else(|| Error::Invalid(format!("{name:?} has no option {id:?}")))?;
            self.put_own_option(slot, &key, option)?;
        }
        Ok(())
    }

    fn put_own_option(&self, slot: usize, key: &str, option: &SelectOption) -> Result<()> {
        if option.id.is_empty()
            || option.id.contains('#')
            || option.id.chars().any(char::is_control)
            || option.name.trim().is_empty()
        {
            return Err(Error::Invalid(format!("not an option: {:?}", option.name)));
        }
        self.doc_at(slot)
            .get_map(PROPS)
            .insert(&format!("{OPTION}{key}#{}", option.id), to_json(option)?)?;
        Ok(())
    }

    /// Makes the options of the property called `name` exactly `options`, for every page that
    /// has it in the documents `may` allows (`None` is the workspace's own). New ones go to
    /// page `id`'s document, with an ID from their name when they come without one. One known
    /// only from another document is changed there, and isn't given away to this one.
    pub fn set_own_options(
        &mut self,
        id: PageId,
        name: &str,
        options: &[SelectOption],
        may: &dyn Fn(Option<WorkspaceId>) -> bool,
    ) -> Result<()> {
        let key = property_key(checked(name)?);
        let offered = self.own_options(id, name)?;
        self.guard.run(|| {
            let home = self.slot(id)?;
            let mut known: HashSet<&str> = HashSet::new();
            let stored: Vec<(usize, Vec<SelectOption>)> = self
                .slots_from(home)
                .into_iter()
                .map(|s| (s, self.options_of(s).remove(&key).unwrap_or_default()))
                .collect();
            for (slot, have) in &stored {
                known.extend(have.iter().map(|o| o.id.as_str()));
                if !may(slot.checked_sub(1).map(|i| self.trees[i].id)) {
                    continue;
                }
                for was in have {
                    // Offered under the page's own ID when another document's has its name.
                    let shown = offered.iter().find(|o| o.id == was.id).or_else(|| {
                        offered
                            .iter()
                            .find(|o| property_key(&o.name) == property_key(&was.name))
                    });
                    let Some(shown) = shown else { continue };
                    match options.iter().find(|o| o.id == shown.id) {
                        Some(now) => {
                            let now = SelectOption {
                                id: was.id.clone(),
                                ..now.clone()
                            };
                            if now != *was {
                                self.put_own_option(*slot, &key, &now)?;
                            }
                        }
                        None => self
                            .doc_at(*slot)
                            .get_map(PROPS)
                            .delete(&format!("{OPTION}{key}#{}", was.id))?,
                    }
                }
            }
            let mut taken: HashSet<String> = known.iter().map(|id| (*id).to_owned()).collect();
            for o in options.iter().filter(|o| !known.contains(o.id.as_str())) {
                let mut o = o.clone();
                if o.id.is_empty() {
                    o.id = option_id(&key, &o.name);
                    // An option that had this name was given another: this is a new one.
                    while taken.contains(&o.id) {
                        o.id = option_id(&o.id, &o.name);
                    }
                }
                taken.insert(o.id.clone());
                self.put_own_option(home, &key, &o)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Gives a page's property another name, with its value. The options it can choose from go
    /// along, unless the new name has its own.
    pub fn rename_property(&mut self, id: PageId, from: &str, to: &str) -> Result<()> {
        let (from, to) = (checked(from)?, checked(to)?);
        if from == to {
            return Ok(());
        }
        let props = self.properties(id)?;
        let Some(p) = props.iter().find(|p| p.name == from) else {
            return Err(Error::Invalid(format!("the page has no property {from:?}")));
        };
        if props.iter().any(|p| p.name == to) {
            return Err(Error::Invalid(format!(
                "the page has a property {to:?} already"
            )));
        }
        self.guard.run(|| {
            let slot = self.slot(id)?;
            let (old, new) = (property_key(from), property_key(to));
            let options = self.options_of(slot);
            if old != new && !options.contains_key(&new) {
                for o in options.get(&old).into_iter().flatten() {
                    self.put_own_option(slot, &new, o)?;
                }
            }
            let meta = self.tree_at(slot).get_meta(self.node(id)?)?;
            self.write_prop(slot, &meta, to, &p.value)?;
            clear(&meta, from)?;
            self.commit_all();
            Ok(())
        })
    }

    /// After pages moved from the document at `from` to the one at `to`: the options they chose
    /// go with them. The others stay: they may be from pages that aren't shared.
    pub(super) fn carry_options(&self, from: usize, to: usize, pages: &[PageId]) -> Result<()> {
        let was = self.options_of(from);
        for &id in pages {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            for p in read_props(id, &meta, &was) {
                if let PropertyValue::Typed(t) = &p.value {
                    let here = self.options_of(to);
                    let key = property_key(&p.name);
                    for o in &t.options {
                        if !here
                            .get(&key)
                            .is_some_and(|h| h.iter().any(|h| h.id == o.id))
                        {
                            self.put_own_option(to, &key, o)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Records that a page was edited at `now` (Unix milliseconds) by `by`, where that shows: on
    /// a database's row, and on a page with a "Last edited" property of its own. Not on others,
    /// whose entry would then change with every edit for nobody.
    pub fn note_edit(&mut self, id: PageId, now: i64, by: Option<&Person>) -> Result<()> {
        if self.database_of(id).is_some() {
            return self.touch_row(id, now, by);
        }
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            let shows = kinds(&meta)
                .iter()
                .any(|(_, k)| matches!(k, PropertyKind::EditedTime | PropertyKind::EditedBy));
            if !shows {
                return Ok(());
            }
            let by = by.map(to_json).transpose()?;
            let last = match meta.get("editedBy") {
                Some(ValueOrContainer::Value(LoroValue::String(s))) => Some(s.to_string()),
                _ => None,
            };
            if now - attrs::get_int(&meta, "edited") < 60_000 && last == by {
                return Ok(());
            }
            meta.insert("edited", now)?;
            match by {
                Some(by) => meta.insert("editedBy", by)?,
                // Someone else's name would be wrong for this edit.
                None if last.is_some() => meta.delete("editedBy")?,
                None => {}
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Records who made a page, as it's made. Pages from before this was kept have nobody.
    pub fn note_author(&mut self, id: PageId, by: Option<&Person>) -> Result<()> {
        let Some(by) = by.map(to_json).transpose()? else {
            return Ok(());
        };
        self.guard.run(|| {
            let meta = self.tree_for(id)?.get_meta(self.node(id)?)?;
            if meta.get("createdBy").is_none() {
                meta.insert("createdBy", by)?;
                self.commit_all();
            }
            Ok(())
        })
    }
}

/// The options of `key` in documents listed in order: each ID and each name once, the first's.
fn merged(all: &[Options], key: &str) -> Vec<SelectOption> {
    let mut out: Vec<SelectOption> = Vec::new();
    for o in all.iter().filter_map(|o| o.get(key)).flatten() {
        let name = property_key(&o.name);
        if !out
            .iter()
            .any(|x| x.id == o.id || property_key(&x.name) == name)
        {
            out.push(o.clone());
        }
    }
    in_order(&mut out);
    out
}

/// Whether an entry's key is a property of the page's own, and which: for its history.
pub fn own_key(key: &str) -> Option<&str> {
    key.strip_prefix(OWN)
}

/// The entry key prefix of a typed property's value.
pub fn own_value_key(name: &str) -> String {
    format!("v:{}", value_id(name))
}
