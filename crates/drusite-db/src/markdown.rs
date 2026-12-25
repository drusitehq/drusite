// SPDX-License-Identifier: AGPL-3.0-or-later

//! Databases as Markdown, for the Markdown folder and agents.
//!
//! The form (documented in `docs/markdown-folder.md`):
//!
//! - A database is a page file like any other (`Tasks.md`), with `drusite-kind: database` and a
//!   `drusite-schema` block listing its properties (name, type, options) and views. It's read only
//!   to make the database again from its file, on a device or server that doesn't have it: change
//!   an existing one in the app or through an agent's tools.
//! - Each row is a page file in the database's folder (`Tasks/Water the seedlings.md`). Its
//!   values are frontmatter, by property name, as text a person would type: an option's name,
//!   `a, b` for several, `2026-11-27`, `2026-11-27T14:30`, `2026-12-03 → 2026-12-05`, `true`,
//!   `[[Other row]]` for a relation. Editing one in the file sets it in the app.
//! - Computed values (formulas, rollups, created and edited) are written too, so a search or an
//!   agent can read them, and ignored when read back.

use drusite_crdt::Workspace;
use drusite_model::database::{
    Color, DateTime, DateValue, FileRef, Person, PropertyDef, PropertyKind, Schema, SelectOption,
    StatusGroup, TITLE, Value,
};
use drusite_model::own::{Typed, kind_named, option_id, property_key};
use drusite_model::{PageId, Property, PropertyValue};

use crate::compute::{Cell, RowView};

/// A row's values as frontmatter properties, in schema order (the title is the file's name).
pub fn row_properties(schema: &Schema, row: &RowView) -> Vec<Property> {
    let mut out = Vec::new();
    for def in &schema.properties {
        if def.id == TITLE {
            continue;
        }
        let Some(cell) = row.cells.iter().find(|c| c.property == def.id) else {
            continue;
        };
        if let Some(value) = cell_property(def, cell) {
            out.push(Property {
                name: def.name.clone(),
                value,
            });
        }
    }
    out
}

fn cell_property(def: &PropertyDef, cell: &Cell) -> Option<PropertyValue> {
    if cell.error.is_some() {
        return None;
    }
    let text = |s: String| (!s.is_empty()).then_some(PropertyValue::Text(s));
    match (&cell.value, &cell.computed) {
        (Some(Value::Number(n)), _) => Some(PropertyValue::Number(*n)),
        (Some(Value::Checkbox(b)), _) => Some(PropertyValue::Checkbox(*b)),
        (_, _) if matches!(def.kind, PropertyKind::Checkbox) => {
            Some(PropertyValue::Checkbox(false))
        }
        (Some(Value::Date(d)), _) => Some(date_property(d)),
        (Some(Value::Relation(_)), _) => text(
            cell.pages
                .iter()
                .map(|p| format!("[[{}]]", p.title))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (Some(Value::People(people)), _) => text(
            people
                .iter()
                .map(|p| p.email.clone().unwrap_or_else(|| p.name.clone()))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (Some(Value::Files(files)), _) => text(
            files
                .iter()
                .map(|f| f.url.clone().unwrap_or_else(|| f.name.clone()))
                .collect::<Vec<_>>()
                .join(", "),
        ),
        (Some(_), _) => text(cell.text.clone()),
        (None, Some(drusite_formula::Value::Number(n))) => Some(PropertyValue::Number(*n)),
        (None, Some(drusite_formula::Value::Bool(b))) => Some(PropertyValue::Checkbox(*b)),
        (None, Some(drusite_formula::Value::Date(d))) => Some(date_property(d)),
        (None, Some(_)) => text(cell.text.clone()),
        (None, None) => None,
    }
}

fn date_property(d: &DateValue) -> PropertyValue {
    match (d.start.minutes, d.end) {
        (None, None) => PropertyValue::Date(d.start.day),
        (_, None) => PropertyValue::Text(d.start.to_string()),
        (_, Some(end)) => PropertyValue::Text(format!("{} → {end}", d.start)),
    }
}

/// A property's value read back from a file, for a property that stores one. None when the
/// text can't be read as that kind (an option that doesn't exist, a date that isn't one).
pub fn value_from_property(
    def: &PropertyDef,
    value: &PropertyValue,
    ws: &Workspace,
) -> Option<Option<Value>> {
    let text = value.text().trim().to_owned();
    if text.is_empty() {
        return Some(None);
    }
    let option = |name: &str| {
        def.options
            .iter()
            .find(|o| o.name == name)
            .or_else(|| {
                def.options
                    .iter()
                    .find(|o| o.name.eq_ignore_ascii_case(name))
            })
            .map(|o| o.id.clone())
    };
    let parts = || text.split(", ").map(str::trim).filter(|s| !s.is_empty());
    Some(Some(match &def.kind {
        PropertyKind::Text => Value::Text(text),
        PropertyKind::Url => Value::Url(text),
        PropertyKind::Email => Value::Email(text),
        PropertyKind::Phone => Value::Phone(text),
        PropertyKind::Number { .. } => match value {
            PropertyValue::Number(n) => Value::Number(*n),
            _ => Value::Number(text.replace(',', "").parse().ok()?),
        },
        PropertyKind::Checkbox => Value::Checkbox(matches!(
            text.to_lowercase().as_str(),
            "true" | "yes" | "x" | "1"
        )),
        PropertyKind::Select => Value::Select(option(&text)?),
        PropertyKind::Status => Value::Status(option(&text)?),
        PropertyKind::MultiSelect => {
            Value::MultiSelect(parts().map(option).collect::<Option<Vec<_>>>()?)
        }
        PropertyKind::Date => {
            let (a, b) = match text.split_once('→') {
                Some((a, b)) => (a.trim(), Some(b.trim())),
                None => (text.as_str(), None),
            };
            Value::Date(DateValue {
                start: DateTime::parse(a)?,
                end: match b {
                    Some(b) => Some(DateTime::parse(b)?),
                    None => None,
                },
            })
        }
        PropertyKind::People => Value::People(
            parts()
                .map(|p| Person {
                    id: p.to_owned(),
                    name: p.split('@').next().unwrap_or(p).to_owned(),
                    email: p.contains('@').then(|| p.to_owned()),
                    agent: false,
                })
                .collect(),
        ),
        PropertyKind::Relation { database, .. } => {
            let rows = ws.rows(*database).ok()?;
            let mut ids: Vec<PageId> = Vec::new();
            for p in parts() {
                let title = p.trim_start_matches("[[").trim_end_matches("]]");
                let title = title.split('|').next().unwrap_or(title);
                let id = rows
                    .iter()
                    .find(|r| ws.title(**r).is_ok_and(|t| t == title))?;
                ids.push(*id);
            }
            Value::Relation(ids)
        }
        PropertyKind::Files => Value::Files(
            parts()
                .map(|u| drusite_model::database::FileRef {
                    name: u.rsplit('/').next().unwrap_or(u).to_owned(),
                    blob: None,
                    url: Some(u.to_owned()),
                })
                .collect(),
        ),
        _ => return None,
    }))
}

/// What a file or an agent says of a page's own property, beside its value as read.
#[derive(Debug, Clone, Copy, Default)]
pub struct Said<'a> {
    /// The type it says the property is (`drusite-types`, or an agent's `type`).
    pub kind: Option<&'a str>,
    /// The value's items, when it was written as a list.
    pub items: Option<&'a [String]>,
    /// A property new to the page is of the type other pages have it as, when they do.
    pub as_elsewhere: bool,
}

/// Sets a page's own property from its value as text: as the type said, else the one it has on
/// the page, else a plain one. An option that isn't there yet is made. False when the text can't
/// be read as that type (a date that isn't one): the page then keeps what it had. What Drusite
/// fills in itself (when a page was made) is only put there, never set.
pub fn set_own(
    ws: &mut Workspace,
    page: PageId,
    p: &Property,
    said: Said<'_>,
) -> drusite_crdt::Result<bool> {
    let have = ws
        .properties(page)?
        .into_iter()
        .find(|have| have.name == p.name)
        .map(|have| have.value);
    let kind = said.kind.and_then(kind_named).or_else(|| match &have {
        Some(PropertyValue::Typed(t)) => Some(t.kind.clone()),
        Some(_) => None,
        None if said.as_elsewhere => {
            let key = property_key(&p.name);
            ws.own_properties(Some(page))
                .ok()?
                .into_iter()
                .find(|o| property_key(&o.name) == key)
                .map(|o| o.kind)
        }
        None => None,
    });
    let Some(kind) = kind else {
        ws.set_property(page, &p.name, Some(&p.value))?;
        return Ok(true);
    };
    let elsewhere = said.kind.is_none() && have.is_none();
    let text = p.value.text().trim().to_owned();
    let mut options = Vec::new();
    let value = if !kind.is_stored() || text.is_empty() {
        None
    } else if kind.has_options() {
        let names: Vec<String> = match (&kind, said.items) {
            (PropertyKind::MultiSelect, Some(items)) => items.to_vec(),
            (PropertyKind::MultiSelect, None) => text.split(',').map(str::to_owned).collect(),
            _ => vec![text],
        };
        let mut known = ws.own_options(page, &p.name)?;
        let mut chosen = Vec::new();
        for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
            let at = known
                .iter()
                .position(|o| property_key(&o.name) == property_key(name));
            let at = at.unwrap_or_else(|| {
                known.push(new_option(&p.name, name, &kind, &known));
                known.len() - 1
            });
            let o = known[at].clone();
            if !chosen.contains(&o.id) {
                chosen.push(o.id.clone());
                options.push(o);
            }
        }
        match (&kind, chosen.first().cloned()) {
            (_, None) => None,
            (PropertyKind::Select, Some(id)) => Some(Value::Select(id)),
            (PropertyKind::Status, Some(id)) => Some(Value::Status(id)),
            _ => Some(Value::MultiSelect(chosen)),
        }
    } else {
        let def = PropertyDef {
            id: "own".to_owned(),
            name: p.name.clone(),
            kind: kind.clone(),
            options: Vec::new(),
            position: 0.0,
            description: None,
        };
        match value_from_property(&def, &p.value, ws) {
            Some(value) => value.map(|v| keep_known(v, have.as_ref(), said.items)),
            // Only a guess at its type: it's what was written, then.
            None if elsewhere => {
                ws.set_property(page, &p.name, Some(&p.value))?;
                return Ok(true);
            }
            None => return Ok(false),
        }
    };
    let Some(value) = PropertyValue::of(kind, value, options) else {
        return Ok(false);
    };
    ws.set_property(page, &p.name, Some(&value))?;
    Ok(true)
}

/// An option made for a name in a file: the next colour, after the others.
fn new_option(
    property: &str,
    name: &str,
    kind: &PropertyKind,
    known: &[SelectOption],
) -> SelectOption {
    let mut id = option_id(property, name);
    // An option that had this name was given another: this is a new one.
    while known.iter().any(|o| o.id == id) {
        id = option_id(&id, name);
    }
    SelectOption {
        id,
        name: name.to_owned(),
        color: Color::ALL[(known.len() + 1) % Color::ALL.len()],
        group: matches!(kind, PropertyKind::Status).then_some(StatusGroup::ToDo),
        position: known.iter().map(|o| o.position).fold(-1.0, f64::max) + 1.0,
    }
}

/// People and files the page already has stay as they are (a file that was uploaded, someone's
/// name), found by what they're written as.
fn keep_known(value: Value, have: Option<&PropertyValue>, items: Option<&[String]>) -> Value {
    let had = |one: Value, kind: PropertyKind| {
        Typed {
            kind,
            value: Some(one),
            options: Vec::new(),
        }
        .parts()
        .concat()
    };
    let have = match have {
        Some(PropertyValue::Typed(t)) => t.value.as_ref(),
        _ => None,
    };
    match value {
        Value::People(mut people) => {
            let known: &[Person] = match have {
                Some(Value::People(k)) => k,
                _ => &[],
            };
            for p in &mut people {
                let same = |k: &&Person| {
                    had(Value::People(vec![(*k).clone()]), PropertyKind::People) == p.id
                };
                if let Some(k) = known.iter().find(same) {
                    *p = k.clone();
                }
            }
            Value::People(people)
        }
        Value::Files(mut files) => {
            if let Some(items) = items {
                files = items
                    .iter()
                    .map(|u| FileRef {
                        name: u.rsplit('/').next().unwrap_or(u).to_owned(),
                        blob: None,
                        url: Some(u.clone()),
                    })
                    .collect();
            }
            let known: &[FileRef] = match have {
                Some(Value::Files(k)) => k,
                _ => &[],
            };
            for f in &mut files {
                let same = |k: &&FileRef| Some(k.url.as_ref().unwrap_or(&k.name)) == f.url.as_ref();
                if let Some(k) = known.iter().find(same) {
                    *f = k.clone();
                }
            }
            // A bare name that's no file of the page's leads nowhere.
            files.retain(|f| f.blob.is_some() || f.url.as_ref().is_some_and(|u| u.contains("://")));
            Value::Files(files)
        }
        v => v,
    }
}

/// The `drusite-schema` block a database's file carries (read back by
/// `drusite_markdown::read_schema`).
pub fn schema_yaml(schema: &Schema) -> String {
    let q = |s: &str| {
        let s = s
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t");
        format!("\"{s}\"")
    };
    let named = |id: &str| schema.property(id).map(|p| q(&p.name));
    let mut out = String::from("drusite-schema:\n  properties:\n");
    for p in &schema.properties {
        out.push_str(&format!(
            "    - name: {}\n      type: {}\n      id: {}\n",
            q(&p.name),
            p.kind.name(),
            q(&p.id)
        ));
        match &p.kind {
            PropertyKind::Formula { expression } => {
                out.push_str(&format!("      formula: {}\n", q(expression)));
            }
            PropertyKind::Number { format } => {
                out.push_str(&format!("      format: {}\n", format.api_name()));
            }
            PropertyKind::Relation { database, .. } => {
                out.push_str(&format!("      database: {database}\n"));
            }
            PropertyKind::Rollup {
                relation,
                target,
                function,
            } => {
                let name = |id: &str| {
                    schema
                        .property(id)
                        .map_or_else(|| id.to_owned(), |p| p.name.clone())
                };
                out.push_str(&format!(
                    "      rollup: {{relation: {}, property: {}, function: {}}}\n",
                    q(&name(relation)),
                    q(target),
                    function.api_name()
                ));
            }
            _ => {}
        }
        if !p.options.is_empty() {
            let names: Vec<String> = p.options.iter().map(|o| q(&o.name)).collect();
            out.push_str(&format!("      options: [{}]\n", names.join(", ")));
            if matches!(p.kind, PropertyKind::Status) {
                let groups: Vec<&str> = p
                    .options
                    .iter()
                    .map(|o| o.group.unwrap_or(StatusGroup::ToDo).key())
                    .collect();
                out.push_str(&format!("      groups: [{}]\n", groups.join(", ")));
            }
        }
    }
    out.push_str("  views:\n");
    for v in &schema.views {
        out.push_str(&format!(
            "    - name: {}\n      layout: {}\n",
            q(&v.name),
            v.layout.name()
        ));
        if let Some(group) = v.group.as_ref().and_then(|g| named(&g.property)) {
            out.push_str(&format!("      group: {group}\n"));
        }
        if let Some(date) = v.date_property.as_deref().and_then(named) {
            out.push_str(&format!("      date: {date}\n"));
        }
    }
    out
}
