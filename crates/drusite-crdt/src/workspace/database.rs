// SPDX-License-Identifier: AGPL-3.0-or-later

//! Databases in the workspace document.
//!
//! A database is a page of kind `database`; its rows are its subpages. Everything is stored as
//! flat keys in tree entries, never in containers of their own (two devices could each make the
//! same container, and one would be lost), so each fact merges on its own:
//!
//! - in the **database's** entry: `db:p:<prop>:name`, `:kind`, `:pos`, `:desc` for each
//!   property; `db:o:<prop>:<option>` for each select option; `db:v:<view>:<field>` for each
//!   field of each view (its name, layout, filter, sorts, grouping…), each as JSON;
//! - in each **row's** entry: `v:<prop>` for a single value, as JSON, and `v:<prop>#<item>` for
//!   each item of a multi-select, relation, people or files value, so two devices adding a tag
//!   each keep theirs; plus `created`, `createdBy`, `edited` and `editedBy`.
//!
//! So a rename on one device and a new value on another both stay; two devices changing the
//! same field of the same thing keep the last writer's.
//!
//! A unique-ID property numbers rows 1, 2, 3…, as Notion's does. There's no counter to merge:
//! the next number is one past the highest any row holds, the trash's rows included, so a
//! restored row never shares its number with one made while it was away. Rows that have no
//! number (made before the property was, or on a device that hadn't seen it yet) get one in the
//! order they were made, oldest first, ties by row ID: the same numbers on every device that
//! sees the same rows, so two devices filling them in at once write the same values. A row that
//! has a number keeps it; nothing renumbers. A template is a row like any other here, as it is
//! in its database's views.

use std::collections::{BTreeMap, HashMap};

use drusite_model::database::{
    FileRef, FilterOp, Layout, OptionId, Person, PropId, PropertyDef, PropertyKind, Schema,
    SelectOption, TITLE, Value, View, ViewId,
};
use drusite_model::{PageId, PageKind};
use loro::{LoroMap, LoroValue, ValueOrContainer};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::Workspace;
use crate::page::Page;
use crate::{Error, Result, attrs};

const INLINE: &str = "db:inline";

/// What a row holds besides its title and content.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RowData {
    pub values: HashMap<PropId, Value>,
    /// Unix milliseconds; from the page's ID unless an import set it.
    pub created: Option<i64>,
    pub created_by: Option<Person>,
    pub edited: Option<i64>,
    pub edited_by: Option<Person>,
}

fn to_json<T: Serialize>(v: &T) -> Result<String> {
    serde_json::to_string(v).map_err(|e| Error::Invalid(e.to_string()))
}

fn from_json<T: DeserializeOwned>(v: &ValueOrContainer) -> Option<T> {
    match v {
        ValueOrContainer::Value(LoroValue::String(s)) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || id.contains(':') || id.contains('#') || id.chars().any(char::is_control) {
        return Err(Error::Invalid(format!("not an ID: {id:?}")));
    }
    Ok(())
}

/// The key a multi-valued item is stored under, and the item's own key.
fn item_key(prop: &str, item: &str) -> String {
    format!("v:{prop}#{item}")
}

/// A stored item: its place among the others, and what it is.
#[derive(serde::Serialize, serde::Deserialize)]
struct Item<T> {
    o: f64,
    v: T,
}

fn file_key(f: &FileRef) -> String {
    let id = f.blob.clone().or_else(|| f.url.clone()).unwrap_or_default();
    blake3_short(&format!("{}\u{0}{id}", f.name))
}

/// A short, stable key for an item that has no ID of its own.
fn blake3_short(s: &str) -> String {
    // FNV-1a: stable, tiny and good enough for keys within one row.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The JSON key beside a stored condition's `op` holding its exact operator, when that is one
/// apps from before it can't read ([`FilterOp::older_reading`]).
const EXACT_OP: &str = "exactOp";

/// Writes a view's filter as the workspace stores it: a condition whose operator older apps
/// don't know keeps it under [`EXACT_OP`] and has, as its `op`, the one they read it as, so they
/// still show the view (the whole view fails to read where one condition does).
fn stored_filter(fields: &mut serde_json::Map<String, serde_json::Value>) {
    fn walk(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Array(items) => items.iter_mut().for_each(walk),
            serde_json::Value::Object(m) => {
                if let Some(op) = m
                    .get("op")
                    .and_then(|op| serde_json::from_value::<FilterOp>(op.clone()).ok())
                    && let Some(older) = op.older_reading()
                    && let (Ok(exact), Ok(older)) =
                        (serde_json::to_value(op), serde_json::to_value(older))
                {
                    m.insert(EXACT_OP.into(), exact);
                    m.insert("op".into(), older);
                }
                m.values_mut().for_each(walk);
            }
            _ => {}
        }
    }
    if let Some(filter) = fields.get_mut("filter") {
        walk(filter);
    }
}

/// Reads a view's filter as [`stored_filter`] wrote it: a condition's exact operator, where
/// this app knows it, replaces the one older apps read.
fn read_filter(fields: &mut serde_json::Map<String, serde_json::Value>) {
    fn walk(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Array(items) => items.iter_mut().for_each(walk),
            serde_json::Value::Object(m) => {
                if let Some(exact) = m.remove(EXACT_OP)
                    && serde_json::from_value::<FilterOp>(exact.clone()).is_ok()
                {
                    m.insert("op".into(), exact);
                }
                m.values_mut().for_each(walk);
            }
            _ => {}
        }
    }
    if let Some(filter) = fields.get_mut("filter") {
        walk(filter);
    }
}

/// A view from its stored fields. A field this app can't read (a newer app's, such as a filter
/// with an operator it doesn't know) is left at its default rather than losing the whole view;
/// a view with no name is one deleted on another device while this one changed a field, and is
/// gone.
fn read_view(id: String, mut fields: serde_json::Map<String, serde_json::Value>) -> Option<View> {
    read_filter(&mut fields);
    fields.insert("id".into(), serde_json::Value::String(id.clone()));
    if let Ok(view) = serde_json::from_value(serde_json::Value::Object(fields.clone())) {
        return Some(view);
    }
    if !fields.contains_key("name") {
        return None;
    }
    let serde_json::Value::Object(mut read) =
        serde_json::to_value(View::new(id, "", Layout::Table)).ok()?
    else {
        return None;
    };
    for (field, value) in fields {
        let mut with = read.clone();
        with.insert(field.clone(), value.clone());
        if serde_json::from_value::<View>(serde_json::Value::Object(with)).is_ok() {
            read.insert(field, value);
        }
    }
    serde_json::from_value(serde_json::Value::Object(read)).ok()
}

impl Workspace {
    /// Whether a database is shown inside its parent page (an inline database) rather than
    /// being a page of its own. `false` for a page that isn't a database.
    pub fn is_inline(&self, db: PageId) -> Result<bool> {
        self.guard.run(|| {
            let meta = self.tree_for(db)?.get_meta(self.node(db)?)?;
            Ok(matches!(
                meta.get(INLINE),
                Some(ValueOrContainer::Value(LoroValue::Bool(true)))
            ))
        })
    }

    /// Makes a database: a page of kind database with just a title property and one table view.
    /// `inline` marks one shown inside its parent page rather than as a page of its own.
    pub fn create_database(
        &mut self,
        parent: Option<PageId>,
        title: &str,
        inline: bool,
    ) -> Result<(Page, Schema)> {
        self.make_database(
            Page::create()?,
            parent,
            title,
            inline,
            drusite_model::database::short_id(),
        )
    }

    /// [`Self::create_database`], from a page made the same on every device
    /// ([`Page::create_same`]): its first view is the same one too.
    pub fn create_database_of(
        &mut self,
        page: Page,
        parent: Option<PageId>,
        title: &str,
        inline: bool,
    ) -> Result<(Page, Schema)> {
        self.make_database(page, parent, title, inline, "table".into())
    }

    fn make_database(
        &mut self,
        page: Page,
        parent: Option<PageId>,
        title: &str,
        inline: bool,
        first_view: ViewId,
    ) -> Result<(Page, Schema)> {
        self.place_page(&page, parent, title, PageKind::Database, &[])?;
        let db = page.id();
        self.put_property(
            db,
            &PropertyDef {
                id: TITLE.into(),
                name: "Name".into(),
                kind: PropertyKind::Title,
                options: Vec::new(),
                position: 0.0,
                description: None,
            },
        )?;
        if inline {
            self.with_meta(db, |m| Ok(m.insert(INLINE, true)?))?;
        }
        let mut view = View::new(first_view, "Table", drusite_model::database::Layout::Table);
        view.properties = vec![drusite_model::database::ViewProperty {
            id: TITLE.into(),
            width: None,
            wrap: None,
        }];
        self.put_view(db, &view)?;
        let schema = self.schema(db)?;
        Ok((page, schema))
    }

    fn with_meta<T>(&mut self, page: PageId, f: impl FnOnce(&LoroMap) -> Result<T>) -> Result<T> {
        let out = self.guard.run(|| {
            let meta = self.tree_for(page)?.get_meta(self.node(page)?)?;
            let out = f(&meta)?;
            self.commit_all();
            Ok(out)
        })?;
        Ok(out)
    }

    fn database_meta(&self, db: PageId) -> Result<LoroMap> {
        let meta = self.tree_for(db)?.get_meta(self.node(db)?)?;
        if attrs::get_str(&meta, "kind").as_deref() != Some(PageKind::Database.name()) {
            return Err(Error::Invalid("that page isn't a database".into()));
        }
        Ok(meta)
    }

    /// Whether `page` is a database.
    pub fn is_database(&self, page: PageId) -> bool {
        self.kind(page).is_ok_and(|k| k == PageKind::Database)
    }

    /// The database a row belongs to: its parent, when that is a database.
    pub fn database_of(&self, row: PageId) -> Option<PageId> {
        let slot = self.slot(row).ok()?;
        let tree = self.tree_at(slot);
        let parent = match tree.parent(self.node(row).ok()?)? {
            loro::TreeParentId::Node(p) => self.page_of(slot, p)?,
            _ => return None,
        };
        self.is_database(parent).then_some(parent)
    }

    /// The day a journal entry is for: its `Date` property, or, for a row of a database (the
    /// journal's), its Date column. `None` for a page that isn't an entry: a template in the
    /// journal's database isn't one (see `templates`).
    pub fn entry_day(&self, node: &super::PageNode) -> Option<drusite_model::Day> {
        if node.kind != PageKind::Journal || self.node_is_template(node) {
            return None;
        }
        if let Some(day) = node
            .properties
            .iter()
            .find(|p| p.name == drusite_model::journal::DATE)
            .and_then(|p| p.value.as_day())
        {
            return Some(day);
        }
        let db = self.database_of(node.id)?;
        let schema = self.schema(db).ok()?;
        match self
            .row(node.id, &schema)
            .ok()?
            .values
            .remove(drusite_model::journal::DATE_COLUMN)
        {
            Some(Value::Date(d)) => Some(d.start.day),
            _ => None,
        }
    }

    /// A database's schema and views.
    pub fn schema(&self, db: PageId) -> Result<Schema> {
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            let mut props: BTreeMap<String, PropertyDef> = BTreeMap::new();
            let mut options: HashMap<String, Vec<SelectOption>> = HashMap::new();
            let mut views: BTreeMap<String, serde_json::Map<String, serde_json::Value>> =
                BTreeMap::new();
            let mut inline = false;
            meta.for_each(|key, value| {
                if key == INLINE {
                    inline = matches!(value, ValueOrContainer::Value(LoroValue::Bool(true)));
                } else if let Some(rest) = key.strip_prefix("db:p:") {
                    let Some((id, field)) = rest.rsplit_once(':') else {
                        return;
                    };
                    let p = props.entry(id.to_owned()).or_insert_with(|| PropertyDef {
                        id: id.to_owned(),
                        name: String::new(),
                        kind: PropertyKind::Text,
                        options: Vec::new(),
                        position: f64::MAX,
                        description: None,
                    });
                    match field {
                        "name" => p.name = from_json(&value).unwrap_or_default(),
                        "kind" => {
                            if let Some(k) = from_json(&value) {
                                p.kind = k;
                            }
                        }
                        "pos" => p.position = from_json(&value).unwrap_or(f64::MAX),
                        "desc" => p.description = from_json(&value),
                        _ => {}
                    }
                } else if let Some(rest) = key.strip_prefix("db:o:") {
                    let Some((prop, _)) = rest.split_once(':') else {
                        return;
                    };
                    if let Some(o) = from_json::<SelectOption>(&value) {
                        options.entry(prop.to_owned()).or_default().push(o);
                    }
                } else if let Some(rest) = key.strip_prefix("db:v:") {
                    let Some((id, field)) = rest.split_once(':') else {
                        return;
                    };
                    if let ValueOrContainer::Value(LoroValue::String(s)) = &value
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(s)
                    {
                        views
                            .entry(id.to_owned())
                            .or_default()
                            .insert(field.to_owned(), v);
                    }
                }
            });
            // A property needs a name and a kind; one half-deleted on another device is gone.
            let mut properties: Vec<PropertyDef> = props
                .into_values()
                .filter(|p| !p.name.is_empty())
                .map(|mut p| {
                    let mut opts = options.remove(&p.id).unwrap_or_default();
                    opts.sort_by(|a, b| {
                        a.position
                            .partial_cmp(&b.position)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| a.id.cmp(&b.id))
                    });
                    p.options = opts;
                    p
                })
                .collect();
            properties.sort_by(|a, b| {
                (a.id != TITLE)
                    .cmp(&(b.id != TITLE))
                    .then(
                        a.position
                            .partial_cmp(&b.position)
                            .unwrap_or(std::cmp::Ordering::Equal),
                    )
                    .then_with(|| a.id.cmp(&b.id))
            });
            let mut views: Vec<View> = views
                .into_iter()
                .filter_map(|(id, fields)| read_view(id, fields))
                .collect();
            views.sort_by(|a, b| {
                a.position
                    .partial_cmp(&b.position)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(Schema {
                database: db,
                title: self.title_in(db)?,
                properties,
                views,
                inline,
            })
        })
    }

    /// Adds a property, or changes one: only the fields that differ are written. Its options
    /// are written one by one too; options it no longer lists are removed.
    pub fn put_property(&mut self, db: PageId, def: &PropertyDef) -> Result<()> {
        check_id(&def.id)?;
        let name = def.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(Error::Invalid(format!("not a property name: {name:?}")));
        }
        if (def.id == TITLE) != matches!(def.kind, PropertyKind::Title) {
            return Err(Error::Invalid(
                "only the title property is a title".to_owned(),
            ));
        }
        let old = self
            .schema(db)
            .ok()
            .and_then(|s| s.property(&def.id).cloned());
        let fields = [
            ("name", to_json(&name)?),
            ("kind", to_json(&def.kind)?),
            ("pos", to_json(&def.position)?),
            ("desc", to_json(&def.description)?),
        ];
        let before = old.as_ref().map(|o| {
            [
                to_json(&o.name.as_str()).unwrap_or_default(),
                to_json(&o.kind).unwrap_or_default(),
                to_json(&o.position).unwrap_or_default(),
                to_json(&o.description).unwrap_or_default(),
            ]
        });
        let id = def.id.clone();
        let options = def.options.clone();
        let has_options = def.kind.has_options();
        let old_options = old.map(|o| o.options).unwrap_or_default();
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            for (i, (field, value)) in fields.iter().enumerate() {
                if before.as_ref().is_none_or(|b| b[i] != *value) {
                    meta.insert(&format!("db:p:{id}:{field}"), value.as_str())?;
                }
            }
            if has_options {
                for o in &options {
                    check_id(&o.id)?;
                    let same = old_options.iter().any(|x| x == o);
                    if !same {
                        meta.insert(&format!("db:o:{id}:{}", o.id), to_json(o)?.as_str())?;
                    }
                }
                for o in &old_options {
                    if !options.iter().any(|x| x.id == o.id) {
                        meta.delete(&format!("db:o:{id}:{}", o.id))?;
                    }
                }
            }
            self.commit_all();
            Ok(())
        })?;
        // Rows already there get their numbers, as in Notion.
        if matches!(def.kind, PropertyKind::UniqueId { .. }) {
            self.number_rows(db, &def.id)?;
        }
        Ok(())
    }

    /// Adds or changes one option of a property, leaving the others alone.
    pub fn put_option(&mut self, db: PageId, prop: &str, option: &SelectOption) -> Result<()> {
        check_id(prop)?;
        check_id(&option.id)?;
        let json = to_json(option)?;
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            meta.insert(&format!("db:o:{prop}:{}", option.id), json.as_str())?;
            self.commit_all();
            Ok(())
        })
    }

    pub fn delete_option(&mut self, db: PageId, prop: &str, option: &OptionId) -> Result<()> {
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            meta.delete(&format!("db:o:{prop}:{option}"))?;
            self.commit_all();
            Ok(())
        })
    }

    /// Removes a property from the schema. Rows keep their values under its ID, unseen, so
    /// taking the removal back (undo) brings them back.
    pub fn delete_property(&mut self, db: PageId, prop: &str) -> Result<()> {
        if prop == TITLE {
            return Err(Error::Invalid("the title property can't be removed".into()));
        }
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            let mut gone = Vec::new();
            meta.for_each(|key, _| {
                if key.starts_with(&format!("db:p:{prop}:"))
                    || key.starts_with(&format!("db:o:{prop}:"))
                {
                    gone.push(key.to_owned());
                }
            });
            for k in gone {
                meta.delete(&k)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Adds a view, or changes one: only the fields that differ are written, so two devices
    /// changing one view's filter and its sort both keep theirs.
    pub fn put_view(&mut self, db: PageId, view: &View) -> Result<()> {
        check_id(&view.id)?;
        let serde_json::Value::Object(mut fields) =
            serde_json::to_value(view).map_err(|e| Error::Invalid(e.to_string()))?
        else {
            return Err(Error::Invalid("a view must be an object".into()));
        };
        fields.remove("id");
        stored_filter(&mut fields);
        let old: Option<serde_json::Map<String, serde_json::Value>> = self
            .schema(db)
            .ok()
            .and_then(|s| s.views.into_iter().find(|v| v.id == view.id))
            .and_then(|v| match serde_json::to_value(v) {
                Ok(serde_json::Value::Object(mut m)) => {
                    m.remove("id");
                    stored_filter(&mut m);
                    Some(m)
                }
                _ => None,
            });
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            for (field, value) in &fields {
                if old.as_ref().and_then(|o| o.get(field)) != Some(value) {
                    meta.insert(&format!("db:v:{}:{field}", view.id), value.to_string())?;
                }
            }
            // A field left out when it has no value (a gallery's card size, say) was cleared:
            // its key goes, or the view would keep the value it had. Only fields this app
            // reads are compared, so one a newer app wrote stays.
            for field in old.iter().flat_map(|o| o.keys()) {
                if !fields.contains_key(field) {
                    meta.delete(&format!("db:v:{}:{field}", view.id))?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    pub fn delete_view(&mut self, db: PageId, view: &ViewId) -> Result<()> {
        self.guard.run(|| {
            let meta = self.database_meta(db)?;
            let prefix = format!("db:v:{view}:");
            let mut gone = Vec::new();
            meta.for_each(|key, _| {
                if key.starts_with(&prefix) {
                    gone.push(key.to_owned());
                }
            });
            for k in gone {
                meta.delete(&k)?;
            }
            self.commit_all();
            Ok(())
        })
    }

    /// A database's rows, in their own order, leaving out those in the trash.
    pub fn rows(&self, db: PageId) -> Result<Vec<PageId>> {
        Ok(self.children_of(self.slot(db)?, loro::TreeParentId::Node(self.node(db)?)))
    }

    /// A database's rows, those in the trash too, in their own order.
    fn all_rows(&self, db: PageId) -> Result<Vec<PageId>> {
        self.guard.run(|| {
            let slot = self.slot(db)?;
            let tree = self.tree_at(slot);
            Ok(tree
                .children(loro::TreeParentId::Node(self.node(db)?))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|n| self.page_of(slot, n))
                .collect())
        })
    }

    /// The number `row` holds for unique-ID property `prop`, if it holds one.
    fn unique_id_of(&self, row: PageId, prop: &str) -> Option<u32> {
        let meta = self
            .tree_for(row)
            .ok()?
            .get_meta(self.node(row).ok()?)
            .ok()?;
        match from_json(&meta.get(&format!("v:{prop}"))?)? {
            Value::UniqueId(n) => Some(n),
            _ => None,
        }
    }

    /// When `row` was made, in Unix milliseconds: as an import set it, or from its ID.
    fn made_at(&self, row: PageId) -> i64 {
        let set = self
            .tree_for(row)
            .ok()
            .zip(self.node(row).ok())
            .and_then(|(tree, node)| tree.get_meta(node).ok())
            .map_or(0, |meta| attrs::get_int(&meta, "created"));
        if set != 0 {
            return set;
        }
        row.as_uuid().get_timestamp().map_or(0, |t| {
            let (s, n) = t.to_unix();
            i64::try_from(s).unwrap_or(0) * 1000 + i64::from(n / 1_000_000)
        })
    }

    /// The number a new row of `db` gets for unique-ID property `prop`: one past the highest any
    /// row holds, the trash's included, so no number is given twice.
    pub fn next_unique_id(&self, db: PageId, prop: &str) -> Result<u32> {
        let rows = self.all_rows(db)?;
        self.guard.run(|| {
            Ok(rows
                .iter()
                .filter_map(|r| self.unique_id_of(*r, prop))
                .max()
                .unwrap_or(0)
                .saturating_add(1))
        })
    }

    /// Gives every row of `db` that has no number for unique-ID property `prop` one, oldest
    /// first, after the highest already given; rows with a number keep it. The trash's rows
    /// are numbered too, so restoring one keeps its place in the count. Answers how many rows
    /// it numbered.
    pub fn number_rows(&mut self, db: PageId, prop: &str) -> Result<usize> {
        check_id(prop)?;
        let rows = self.all_rows(db)?;
        let mut next = 0;
        let mut missing = Vec::new();
        self.guard.run(|| {
            for r in rows {
                match self.unique_id_of(r, prop) {
                    Some(n) => next = next.max(n),
                    None => missing.push((self.made_at(r), r)),
                }
            }
            Ok(())
        })?;
        if missing.is_empty() {
            return Ok(0);
        }
        missing.sort();
        let key = format!("v:{prop}");
        self.guard.run(|| {
            for (_, row) in &missing {
                next = next.saturating_add(1);
                let meta = self.tree_for(*row)?.get_meta(self.node(*row)?)?;
                meta.insert(&key, to_json(&Value::UniqueId(next))?.as_str())?;
            }
            self.commit_all();
            Ok(())
        })?;
        Ok(missing.len())
    }

    /// Numbers the rows of `db` that have no number for any of its unique-ID properties (see
    /// [`Self::number_rows`]). Answers how many numbers it gave.
    pub fn number_all_rows(&mut self, db: PageId) -> Result<usize> {
        let mut given = 0;
        for p in self.schema(db)?.properties {
            if matches!(p.kind, PropertyKind::UniqueId { .. }) {
                given += self.number_rows(db, &p.id)?;
            }
        }
        Ok(given)
    }

    /// A row's values, read against its database's `schema` (values whose kind no longer
    /// matches its property are left out).
    pub fn row(&self, row: PageId, schema: &Schema) -> Result<RowData> {
        self.guard.run(|| {
            let meta = self.tree_for(row)?.get_meta(self.node(row)?)?;
            let mut singles: HashMap<String, Value> = HashMap::new();
            let mut items: HashMap<String, Vec<(f64, String, serde_json::Value)>> = HashMap::new();
            let mut out = RowData::default();
            meta.for_each(|key, value| {
                if let Some(rest) = key.strip_prefix("v:") {
                    if let Some((prop, item)) = rest.split_once('#') {
                        if let Some(it) = from_json::<Item<serde_json::Value>>(&value) {
                            items.entry(prop.to_owned()).or_default().push((
                                it.o,
                                item.to_owned(),
                                it.v,
                            ));
                        }
                    } else if let Some(v) = from_json::<Value>(&value) {
                        singles.insert(rest.to_owned(), v);
                    }
                    return;
                }
                match key {
                    "created" => {
                        if let ValueOrContainer::Value(LoroValue::I64(t)) = value {
                            out.created = Some(t);
                        }
                    }
                    "edited" => {
                        if let ValueOrContainer::Value(LoroValue::I64(t)) = value {
                            out.edited = Some(t);
                        }
                    }
                    "createdBy" => out.created_by = from_json(&value),
                    "editedBy" => out.edited_by = from_json(&value),
                    _ => {}
                }
            });
            for p in &schema.properties {
                let value = match &p.kind {
                    PropertyKind::MultiSelect => Some(Value::MultiSelect(
                        ordered(items.remove(&p.id))
                            .into_iter()
                            .map(|(k, _)| k)
                            .collect(),
                    )),
                    PropertyKind::Relation { mirror: false, .. } => Some(Value::Relation(
                        ordered(items.remove(&p.id))
                            .into_iter()
                            .filter_map(|(k, _)| k.parse().ok())
                            .collect(),
                    )),
                    PropertyKind::People => Some(Value::People(
                        ordered(items.remove(&p.id))
                            .into_iter()
                            .filter_map(|(_, v)| serde_json::from_value(v).ok())
                            .collect(),
                    )),
                    PropertyKind::Files => Some(Value::Files(
                        ordered(items.remove(&p.id))
                            .into_iter()
                            .filter_map(|(_, v)| serde_json::from_value(v).ok())
                            .collect(),
                    )),
                    kind if kind.is_stored() => singles.remove(&p.id).filter(|v| v.fits(kind)),
                    _ => None,
                };
                if let Some(v) = value
                    && !v.is_empty()
                {
                    out.values.insert(p.id.clone(), v);
                }
            }
            Ok(out)
        })
    }

    /// Sets a row's value for `prop`, or clears it (`None`). A multi-valued one is written item
    /// by item: what was added is added and what was removed is removed, so another device's
    /// concurrent changes to other items stay.
    pub fn set_value(&mut self, row: PageId, prop: &str, value: Option<&Value>) -> Result<()> {
        check_id(prop)?;
        if prop == TITLE {
            return Err(Error::Invalid("the title is the page's title".into()));
        }
        let wanted: Option<Vec<(String, serde_json::Value)>> = match value {
            Some(Value::MultiSelect(ids)) => Some(
                ids.iter()
                    .map(|i| (i.clone(), serde_json::Value::Bool(true)))
                    .collect(),
            ),
            Some(Value::Relation(pages)) => Some(
                pages
                    .iter()
                    .map(|p| (p.to_string(), serde_json::Value::Bool(true)))
                    .collect(),
            ),
            Some(Value::People(people)) => Some(
                people
                    .iter()
                    .map(|p| {
                        (
                            blake3_short(&p.id),
                            serde_json::to_value(p).unwrap_or_default(),
                        )
                    })
                    .collect(),
            ),
            Some(Value::Files(files)) => Some(
                files
                    .iter()
                    .map(|f| (file_key(f), serde_json::to_value(f).unwrap_or_default()))
                    .collect(),
            ),
            _ => None,
        };
        let single = match value {
            Some(v) if wanted.is_none() => Some(to_json(v)?),
            _ => None,
        };
        self.guard.run(|| {
            let meta = self.tree_for(row)?.get_meta(self.node(row)?)?;
            let prefix = format!("v:{prop}#");
            let mut have: HashMap<String, f64> = HashMap::new();
            meta.for_each(|key, value| {
                if let Some(item) = key.strip_prefix(&prefix)
                    && let Some(it) = from_json::<Item<serde_json::Value>>(&value)
                {
                    have.insert(item.to_owned(), it.o);
                }
            });
            match &wanted {
                Some(items) => {
                    meta.delete(&format!("v:{prop}"))?;
                    let keep: std::collections::HashSet<&str> =
                        items.iter().map(|(k, _)| k.as_str()).collect();
                    for k in have.keys() {
                        if !keep.contains(k.as_str()) {
                            meta.delete(&item_key(prop, k))?;
                        }
                    }
                    let mut last = have.values().copied().fold(0.0, f64::max);
                    for (k, v) in items {
                        if !have.contains_key(k) {
                            last += 1.0;
                            let it = Item { o: last, v };
                            meta.insert(&item_key(prop, k), to_json(&it)?.as_str())?;
                        }
                    }
                }
                None => {
                    for k in have.keys() {
                        meta.delete(&item_key(prop, k))?;
                    }
                    match &single {
                        Some(json) => meta.insert(&format!("v:{prop}"), json.as_str())?,
                        None => meta.delete(&format!("v:{prop}"))?,
                    }
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Records that `row` was edited at `now` (Unix milliseconds) by `by`; also sets who made it
    /// when that isn't known yet. Edits within the same minute aren't recorded again, as Notion
    /// shows edited times to the minute.
    pub fn touch_row(&mut self, row: PageId, now: i64, by: Option<&Person>) -> Result<()> {
        let by_json = by.map(to_json).transpose()?;
        self.guard.run(|| {
            let meta = self.tree_for(row)?.get_meta(self.node(row)?)?;
            let last = attrs::get_int(&meta, "edited");
            let same_by = match (&by_json, meta.get("editedBy")) {
                (Some(j), Some(ValueOrContainer::Value(LoroValue::String(s)))) => **s == *j,
                (None, None) => true,
                _ => false,
            };
            if now - last < 60_000 && same_by {
                return Ok(());
            }
            meta.insert("edited", now)?;
            if let Some(j) = &by_json {
                meta.insert("editedBy", j.as_str())?;
                if meta.get("createdBy").is_none() {
                    meta.insert("createdBy", j.as_str())?;
                }
            }
            self.commit_all();
            Ok(())
        })
    }

    /// Sets a row's created and edited facts as an import found them.
    pub fn set_row_history(
        &mut self,
        row: PageId,
        created: Option<i64>,
        created_by: Option<&Person>,
        edited: Option<i64>,
        edited_by: Option<&Person>,
    ) -> Result<()> {
        let cb = created_by.map(to_json).transpose()?;
        let eb = edited_by.map(to_json).transpose()?;
        self.with_meta(row, |meta| {
            if let Some(t) = created {
                meta.insert("created", t)?;
            }
            if let Some(t) = edited {
                meta.insert("edited", t)?;
            }
            if let Some(j) = &cb {
                meta.insert("createdBy", j.as_str())?;
            }
            if let Some(j) = &eb {
                meta.insert("editedBy", j.as_str())?;
            }
            Ok(())
        })
    }
}

/// Items in the order they were added (ties by key, the same on every device).
fn ordered(
    items: Option<Vec<(f64, String, serde_json::Value)>>,
) -> Vec<(String, serde_json::Value)> {
    let mut items = items.unwrap_or_default();
    items.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    items.into_iter().map(|(_, k, v)| (k, v)).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use drusite_model::database::{
        CardSize, Filter, FilterCondition, FilterValue, Grouping, RelativeDay,
    };

    use super::*;

    fn table() -> (Workspace, PageId, View) {
        let mut ws = Workspace::create().unwrap();
        let (db, schema) = ws.create_database(None, "Tasks", false).unwrap();
        (ws, db.id(), schema.views[0].clone())
    }

    fn stored(ws: &Workspace, db: PageId, view: &str, field: &str) -> Option<serde_json::Value> {
        let meta = ws.database_meta(db).unwrap();
        match meta.get(&format!("db:v:{view}:{field}"))? {
            ValueOrContainer::Value(LoroValue::String(s)) => serde_json::from_str(&s).ok(),
            _ => None,
        }
    }

    #[test]
    fn a_view_field_set_and_then_cleared_stays_cleared() {
        let (mut ws, db, mut view) = table();
        view.card_size = Some(CardSize::Large);
        view.hide_cover = Some(true);
        view.group = Some(Grouping {
            property: TITLE.into(),
            hidden: Vec::new(),
            hide_empty: false,
            date_unit: None,
            collapsed: vec!["a".into()],
        });
        ws.put_view(db, &view).unwrap();
        let v = ws.schema(db).unwrap().views[0].clone();
        assert_eq!(v.card_size, Some(CardSize::Large));
        assert_eq!(v.hide_cover, Some(true));

        view.card_size = None;
        view.hide_cover = None;
        view.group.as_mut().unwrap().collapsed.clear();
        ws.put_view(db, &view).unwrap();
        for ws in [
            &ws,
            &Workspace::load(&ws.export_snapshot().unwrap()).unwrap(),
        ] {
            let v = ws.schema(db).unwrap().views[0].clone();
            assert_eq!(v, view);
            assert_eq!(stored(ws, db, &view.id, "cardSize"), None);
            assert_eq!(stored(ws, db, &view.id, "hideCover"), None);
        }
    }

    #[test]
    fn a_field_only_a_newer_app_knows_survives_this_one_changing_the_view() {
        let (mut ws, db, mut view) = table();
        ws.with_meta(db, |m| {
            Ok(m.insert(&format!("db:v:{}:fromTheFuture", view.id), "1")?)
        })
        .unwrap();
        view.name = "Renamed".into();
        ws.put_view(db, &view).unwrap();
        assert_eq!(
            stored(&ws, db, &view.id, "fromTheFuture"),
            Some(serde_json::json!(1))
        );
    }

    /// `FilterOp` as apps up to 0.9.3 have it, before this month and this year.
    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[allow(dead_code)]
    enum OlderOp {
        Equals,
        NotEquals,
        Contains,
        NotContains,
        StartsWith,
        EndsWith,
        IsEmpty,
        IsNotEmpty,
        Greater,
        Less,
        GreaterOrEqual,
        LessOrEqual,
        Before,
        After,
        OnOrBefore,
        OnOrAfter,
        PastWeek,
        PastMonth,
        PastYear,
        NextWeek,
        NextMonth,
        NextYear,
        ThisWeek,
    }

    #[derive(Debug, serde::Deserialize)]
    #[serde(tag = "type", rename_all = "camelCase")]
    #[allow(dead_code)]
    enum OlderFilter {
        And { filters: Vec<OlderFilter> },
        Or { filters: Vec<OlderFilter> },
        Condition { property: String, op: OlderOp },
    }

    fn cond(op: FilterOp, value: Option<FilterValue>) -> Filter {
        Filter::Condition(FilterCondition {
            property: "due".into(),
            op,
            value,
        })
    }

    #[test]
    fn this_month_and_this_year_are_stored_so_older_apps_still_read_the_view() {
        let (mut ws, db, mut view) = table();
        let filter = Filter::And {
            filters: vec![
                cond(FilterOp::ThisMonth, None),
                Filter::Or {
                    filters: vec![
                        cond(FilterOp::ThisYear, None),
                        cond(
                            FilterOp::OnOrAfter,
                            Some(FilterValue::Relative(RelativeDay::Today)),
                        ),
                    ],
                },
            ],
        };
        view.filter = Some(filter.clone());
        ws.put_view(db, &view).unwrap();
        // This app reads it back exactly.
        assert_eq!(ws.schema(db).unwrap().views[0].filter, Some(filter));
        // An older app reads it too, each new span as "is not empty".
        let raw = stored(&ws, db, &view.id, "filter").unwrap();
        let older: OlderFilter = serde_json::from_value(raw.clone())
            .unwrap_or_else(|e| panic!("an older app can't read {raw}: {e}"));
        let OlderFilter::And { filters } = older else {
            panic!("{older:?}")
        };
        assert!(matches!(
            filters[0],
            OlderFilter::Condition {
                op: OlderOp::IsNotEmpty,
                ..
            }
        ));
        // A change elsewhere in the view leaves the filter as it is.
        view.name = "Renamed".into();
        ws.put_view(db, &view).unwrap();
        assert_eq!(stored(&ws, db, &view.id, "filter"), Some(raw));
    }

    #[test]
    fn a_view_with_a_filter_this_app_cannot_read_shows_unfiltered_not_gone() {
        let (mut ws, db, view) = table();
        let filter = serde_json::json!({"type": "condition", "property": "due", "op": "nextDecade", "value": null});
        ws.with_meta(db, |m| {
            Ok(m.insert(&format!("db:v:{}:filter", view.id), filter.to_string())?)
        })
        .unwrap();
        let views = ws.schema(db).unwrap().views;
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, view.name);
        assert_eq!(views[0].filter, None);
        // A newer app's exact operator this one doesn't know falls back to the one beside it.
        let filter = serde_json::json!({"type": "condition", "property": "due", "op": "isNotEmpty", "exactOp": "nextDecade", "value": null});
        ws.with_meta(db, |m| {
            Ok(m.insert(&format!("db:v:{}:filter", view.id), filter.to_string())?)
        })
        .unwrap();
        assert_eq!(
            ws.schema(db).unwrap().views[0].filter,
            Some(cond(FilterOp::IsNotEmpty, None))
        );
    }

    #[test]
    fn a_view_deleted_on_another_device_while_this_one_changed_it_stays_gone() {
        let (mut ws, db, view) = table();
        // Only a field of a view whose other fields are gone.
        ws.with_meta(db, |m| Ok(m.insert("db:v:orphan:wrap", "true")?))
            .unwrap();
        let views = ws.schema(db).unwrap().views;
        assert_eq!(views.iter().map(|v| &v.id).collect::<Vec<_>>(), [&view.id]);
    }
}
