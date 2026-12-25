// SPDX-License-Identifier: AGPL-3.0-or-later

//! A database's shape, as a person changes it in the app: its properties (adding, renaming,
//! retyping, their options, taking them out) and its views (layout, filter, sorts, groups, which
//! properties show); and rows one at a time (one value, or the row to the trash).

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};

use drusite_crdt::Workspace;
use drusite_db::compute::{Db, Types, utc_now};
use drusite_formula::{Expr, Type, TypeEnv};
use drusite_model::database::{
    Color, DateTime, DateUnit, DateValue, Filter, FilterCondition, FilterOp, FilterValue, Grouping,
    Layout, NumberFormat, Person, PropertyDef, PropertyKind, RelativeDay, RollupFunction, Schema,
    SelectOption, StatusGroup, TITLE, Value, View, ViewProperty, ViewSort, short_id,
};
use drusite_model::{Day, PageId};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Tools, page_id, quote};
use crate::{Notes, ToolError, ToolResult};

/// A select, multi-select or status option: its name, or its name with a colour (and a status
/// option's group).
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum OptionSpec {
    Name(String),
    Full {
        name: String,
        /// default, gray, brown, orange, yellow, green, blue, purple, pink or red.
        color: Option<String>,
        /// For a status option: to_do, in_progress or complete.
        group: Option<String>,
    },
}

impl OptionSpec {
    fn name(&self) -> &str {
        match self {
            Self::Name(n) | Self::Full { name: n, .. } => n.trim(),
        }
    }
}

/// A property, as add_property, update_property and create_database take one.
#[derive(Debug, Clone, Default, Deserialize, JsonSchema)]
pub(crate) struct PropertySpec {
    /// Its name.
    pub(crate) name: Option<String>,
    /// Its type: text, number, select, multi_select, status, date, checkbox, url, email,
    /// phone_number, files, people, relation, rollup, formula, unique_id, created_time,
    /// created_by, last_edited_time or last_edited_by.
    #[serde(rename = "type")]
    pub(crate) kind: Option<String>,
    /// For select, multi_select and status: the options, in order.
    pub(crate) options: Option<Vec<OptionSpec>>,
    /// For number: number, number_with_commas, percent, dollar, euro, pound, yen, rupee…
    pub(crate) number_format: Option<String>,
    /// For formula: the expression, in Notion's formula language (`prop("Due") < now()`).
    pub(crate) expression: Option<String>,
    /// For relation: the database it links to, by page ID.
    pub(crate) database: Option<String>,
    /// For relation: also show the links on the other database, under this name.
    pub(crate) related_name: Option<String>,
    /// For relation: at most one row.
    pub(crate) single: Option<bool>,
    /// For rollup: the relation property it follows, by name.
    pub(crate) relation: Option<String>,
    /// For rollup: the property it sums up on the related rows, by name.
    pub(crate) target: Option<String>,
    /// For rollup: show_original, count_all, count_values, sum, average, median, min, max,
    /// range, earliest_date, latest_date, checked, percent_checked…
    pub(crate) function: Option<String>,
    /// For unique_id: the text before the number (`TASK` makes TASK-12).
    pub(crate) prefix: Option<String>,
    /// What it's for, shown as its tooltip.
    pub(crate) description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AddProperty {
    /// The database's page ID.
    pub(crate) database: String,
    #[serde(flatten)]
    pub(crate) property: PropertySpec,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct UpdateProperty {
    /// The database's page ID.
    pub(crate) database: String,
    /// The property to change, by its name.
    pub(crate) property: String,
    /// A new name.
    pub(crate) name: Option<String>,
    /// A new type (values that fit it stay, as in the app), with what that type needs (options,
    /// expression, database…).
    #[serde(rename = "type")]
    pub(crate) kind: Option<String>,
    /// The options, all of them, in order: one named as an existing option keeps its ID, so rows
    /// keep it; one left out is removed.
    pub(crate) options: Option<Vec<OptionSpec>>,
    /// Options to add after the others.
    pub(crate) add_options: Option<Vec<OptionSpec>>,
    /// Options to take out, by name.
    pub(crate) remove_options: Option<Vec<String>>,
    /// Options to rename: old name → new name.
    pub(crate) rename_options: Option<BTreeMap<String, String>>,
    pub(crate) number_format: Option<String>,
    pub(crate) expression: Option<String>,
    pub(crate) database_to_link: Option<String>,
    pub(crate) single: Option<bool>,
    pub(crate) relation: Option<String>,
    pub(crate) target: Option<String>,
    pub(crate) function: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeleteProperty {
    /// The database's page ID.
    pub(crate) database: String,
    /// The property, by name.
    pub(crate) property: String,
}

/// What a condition compares with, as an agent may send it: text, or a bare number or true or
/// false. All three read alike, so `300` is the number `"300"` is.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum ValueSpec {
    Text(String),
    Number(f64),
    Bool(bool),
}

impl ValueSpec {
    fn text(&self) -> String {
        match self {
            Self::Text(t) => t.clone(),
            Self::Number(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
        }
    }
}

/// One condition of a view's filter.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(crate) struct ConditionSpec {
    /// The property, by name.
    pub(crate) property: String,
    /// What it tests, by the property's type (another type's operator is refused). Text, url,
    /// email, phone: contains, not_contains, equals, not_equals, starts_with, ends_with.
    /// Number, unique_id: equals, not_equals, greater, less, greater_or_equal, less_or_equal.
    /// Checkbox: equals, not_equals. Select, status, created_by, last_edited_by: equals,
    /// not_equals. Multi_select, people, relation: contains, not_contains. Date, created_time,
    /// last_edited_time: equals, before, after, on_or_before, on_or_after, between, and with no
    /// value past_week, past_month, past_year, this_week, this_month, this_year, next_week,
    /// next_month, next_year. A formula or rollup takes the operators of what it works out (a
    /// number, a date, a checkbox, else text). Every type but checkbox: is_empty, is_not_empty
    /// (the only two for files).
    pub(crate) op: String,
    /// What it compares with: an option's name (or, for a status, to_do, in_progress or
    /// complete for all of that group's), a number, true/false, a date (YYYY-MM-DD, or today,
    /// tomorrow, yesterday, one_week_ago, one_week_from_now, one_month_ago,
    /// one_month_from_now), a person's name or email, a row's title or page ID. A number or
    /// true/false may be sent bare or as text; a number takes a point for its decimal, commas
    /// only between thousands, and a unique_id's also its prefix (TASK-12). Needed, except for is_empty, is_not_empty and
    /// past_week … next_year, which take none.
    pub(crate) value: Option<ValueSpec>,
    /// For between: the last day, as value gives the first (both are counted in, and the
    /// first can't be the later one).
    pub(crate) to: Option<ValueSpec>,
}

/// A view's filter: conditions that must all hold, or any one of them. The person sees and
/// edits it in the app as you wrote it.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(crate) struct FilterSpec {
    /// "all" (if left out) or "any".
    #[serde(rename = "match")]
    pub(crate) mode: Option<String>,
    #[serde(deserialize_with = "crate::tools::few::<_, _, 200>")]
    pub(crate) conditions: Vec<ConditionSpec>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(crate) struct SortSpec {
    /// The property, by name.
    pub(crate) property: String,
    /// Largest, latest or Z first.
    #[serde(default)]
    pub(crate) descending: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AddView {
    /// The database's page ID.
    pub(crate) database: String,
    pub(crate) name: String,
    /// table, board, calendar, list or gallery.
    pub(crate) layout: String,
    pub(crate) filter: Option<FilterSpec>,
    /// The first decides, the next breaks ties.
    pub(crate) sorts: Option<Vec<SortSpec>>,
    /// The property to group by (a board's columns; for a board, its status or first select
    /// if left out).
    pub(crate) group_by: Option<String>,
    /// For grouping by a date: day, week, month (if left out) or year.
    pub(crate) date_unit: Option<String>,
    /// Leave out the groups no row is in.
    pub(crate) hide_empty_groups: Option<bool>,
    /// Groups not to show (a board's hidden columns), each by what query_database heads it:
    /// an option's name (or, for a status, to_do, in_progress or complete for all of that
    /// group's), a person's name or email, a row's title, true or false, a month ("January
    /// 2026" or 2026-01), day or year; "No value" for the rows without one. A name no group
    /// has is refused.
    #[serde(default, deserialize_with = "crate::tools::few_if_any::<_, _, 1000>")]
    pub(crate) hidden_groups: Option<Vec<String>>,
    /// For a calendar: the date property it places rows by (its first if left out).
    pub(crate) date_property: Option<String>,
    /// The properties it shows, by name, in order (all if left out).
    pub(crate) properties: Option<Vec<String>>,
    /// For a table: wrap long cells.
    pub(crate) wrap: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct UpdateView {
    /// The database's page ID.
    pub(crate) database: String,
    /// The view, by name or ID.
    pub(crate) view: String,
    pub(crate) name: Option<String>,
    /// table, board, calendar, list or gallery. A board with no grouping groups by the
    /// database's status or first select; a calendar with no date property takes its first.
    pub(crate) layout: Option<String>,
    /// A new filter, in place of the one it has; null takes the filter away.
    #[serde(default, deserialize_with = "present")]
    pub(crate) filter: Option<Option<FilterSpec>>,
    /// New sorts, in place of the ones it has; an empty list takes them away.
    pub(crate) sorts: Option<Vec<SortSpec>>,
    /// A property to group by; null stops grouping (refused on a board, which always groups:
    /// name another property or change the layout). Naming the property it groups by already
    /// keeps its hidden groups.
    #[serde(default, deserialize_with = "present")]
    pub(crate) group_by: Option<Option<String>>,
    /// For grouping by a date: day, week, month or year. Another unit makes other groups, so
    /// the hidden ones show again.
    pub(crate) date_unit: Option<String>,
    /// Leave out the groups no row is in, or (false) show them. For a grouped view, or a
    /// board.
    pub(crate) hide_empty_groups: Option<bool>,
    /// The groups not to show, all of them (an empty list shows every group), each named as
    /// add_view's are.
    #[serde(default, deserialize_with = "crate::tools::few_if_any::<_, _, 1000>")]
    pub(crate) hidden_groups: Option<Vec<String>>,
    /// For a calendar: the date property it places rows by.
    pub(crate) date_property: Option<String>,
    /// The properties it shows, by name, in order; the others are hidden. A column the person
    /// resized keeps its width.
    pub(crate) properties: Option<Vec<String>>,
    /// For a table: wrap long cells.
    pub(crate) wrap: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeleteView {
    /// The database's page ID.
    pub(crate) database: String,
    /// The view, by name or ID.
    pub(crate) view: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeleteRow {
    /// The row's page ID.
    pub(crate) row: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetRowValue {
    /// The row's page ID.
    pub(crate) row: String,
    /// The property, by name (the title column renames the row).
    pub(crate) property: String,
    /// The value as add_row reads values; null clears it.
    pub(crate) value: Option<String>,
}

/// A field there as null reads as `Some(None)`, apart from one left out.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// `a_b`, `aB`, `a-b` and `a b` all read as the same name.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn one_of<T: Copy>(what: &str, s: &str, all: &[(T, &str)]) -> ToolResult<T> {
    let want = norm(s);
    all.iter()
        .find(|(_, n)| norm(n) == want)
        .map(|(t, _)| *t)
        .ok_or_else(|| {
            ToolError::Invalid(format!(
                "no {what} {}: use one of {}",
                quote(s),
                all.iter().map(|(_, n)| *n).collect::<Vec<_>>().join(", ")
            ))
        })
}

fn serde_name<T: serde::Serialize>(t: &T) -> String {
    serde_json::to_value(t)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn number_format(s: &str) -> ToolResult<NumberFormat> {
    serde_json::from_value(serde_json::Value::String(
        s.trim().to_ascii_lowercase().replace([' ', '-'], "_"),
    ))
    .map_err(|_| ToolError::Invalid(format!("no number format {}", quote(s))))
}

fn rollup_function(s: &str) -> ToolResult<RollupFunction> {
    let all: Vec<(RollupFunction, String)> = RollupFunction::ALL
        .iter()
        .map(|f| (*f, serde_name(f)))
        .collect();
    let pairs: Vec<(RollupFunction, &str)> = all.iter().map(|(f, n)| (*f, n.as_str())).collect();
    one_of("rollup function", s, &pairs)
}

fn layout(s: &str) -> ToolResult<Layout> {
    let pairs: Vec<(Layout, &str)> = Layout::ALL.iter().map(|l| (*l, l.name())).collect();
    one_of("layout", s, &pairs)
}

fn color(s: Option<&str>, i: usize) -> Color {
    match s {
        Some(c) => Color::from_name(&c.trim().to_ascii_lowercase()),
        // As the app gives new options: around the palette, skipping the plain one.
        None => Color::ALL[1 + i % (Color::ALL.len() - 1)],
    }
}

fn status_group(s: &str) -> ToolResult<StatusGroup> {
    one_of(
        "status group",
        s,
        &[
            (StatusGroup::ToDo, "to_do"),
            (StatusGroup::InProgress, "in_progress"),
            (StatusGroup::Complete, "complete"),
        ],
    )
}

/// Options from specs, keeping the IDs (and colours, unless given) of the ones `old` has by name.
fn options(
    specs: &[OptionSpec],
    old: &[SelectOption],
    status: bool,
) -> ToolResult<Vec<SelectOption>> {
    let mut out = Vec::new();
    for (i, s) in specs.iter().enumerate() {
        let name = s.name();
        if name.is_empty() {
            return Err(ToolError::Invalid("an option needs a name".to_owned()));
        }
        if out
            .iter()
            .any(|o: &SelectOption| o.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let before = old.iter().find(|o| o.name.eq_ignore_ascii_case(name));
        let (c, g) = match s {
            OptionSpec::Full { color, group, .. } => (color.as_deref(), group.as_deref()),
            OptionSpec::Name(_) => (None, None),
        };
        let group = match (g, before.and_then(|b| b.group)) {
            (Some(g), _) => Some(status_group(g)?),
            (None, Some(b)) => Some(b),
            (None, None) if status => Some(StatusGroup::ToDo),
            _ => None,
        };
        out.push(SelectOption {
            id: before.map_or_else(short_id, |b| b.id.clone()),
            name: name.to_owned(),
            color: match (c, before) {
                (None, Some(b)) => b.color,
                _ => color(c, i),
            },
            group: if status { group } else { None },
            position: i as f64,
        });
    }
    Ok(out)
}

/// The kinds an agent can name, by name.
const KINDS: [&str; 20] = [
    "text",
    "number",
    "select",
    "multi_select",
    "status",
    "date",
    "checkbox",
    "url",
    "email",
    "phone_number",
    "files",
    "people",
    "relation",
    "rollup",
    "formula",
    "unique_id",
    "created_time",
    "created_by",
    "last_edited_time",
    "last_edited_by",
];

/// The parts of a kind that come from elsewhere than its type's name.
struct KindParts<'a> {
    number_format: Option<&'a str>,
    expression: Option<&'a str>,
    database: Option<&'a str>,
    single: Option<bool>,
    relation: Option<&'a str>,
    target: Option<&'a str>,
    function: Option<&'a str>,
    prefix: Option<&'a str>,
}

/// A property kind from its type's name and its parts, for database `db` (whose schema is
/// `schema`).
fn kind(
    ws: &Workspace,
    schema: &Schema,
    name: &str,
    p: &KindParts<'_>,
    old: Option<&PropertyKind>,
) -> ToolResult<PropertyKind> {
    let want = norm(name);
    let Some(k) = KINDS
        .iter()
        .find(|k| norm(k) == want || (want == "phone" && **k == "phone_number"))
    else {
        if want == "title" {
            return Err(ToolError::Invalid(
                "a database has one title property, already".to_owned(),
            ));
        }
        return Err(ToolError::Invalid(format!(
            "no property type {}: use one of {}",
            quote(name),
            KINDS.join(", ")
        )));
    };
    Ok(match *k {
        "text" => PropertyKind::Text,
        "number" => PropertyKind::Number {
            format: match (p.number_format, old) {
                (Some(f), _) => number_format(f)?,
                (None, Some(PropertyKind::Number { format })) => *format,
                _ => NumberFormat::Number,
            },
        },
        "select" => PropertyKind::Select,
        "multi_select" => PropertyKind::MultiSelect,
        "status" => PropertyKind::Status,
        "date" => PropertyKind::Date,
        "checkbox" => PropertyKind::Checkbox,
        "url" => PropertyKind::Url,
        "email" => PropertyKind::Email,
        "phone_number" => PropertyKind::Phone,
        "files" => PropertyKind::Files,
        "people" => PropertyKind::People,
        "created_time" => PropertyKind::CreatedTime,
        "created_by" => PropertyKind::CreatedBy,
        "last_edited_time" => PropertyKind::EditedTime,
        "last_edited_by" => PropertyKind::EditedBy,
        "unique_id" => PropertyKind::UniqueId {
            prefix: p
                .prefix
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        },
        "formula" => {
            let expression = match (p.expression, old) {
                (Some(e), _) => e.to_owned(),
                (None, Some(PropertyKind::Formula { expression })) => expression.clone(),
                _ => {
                    return Err(ToolError::Invalid(
                        "a formula needs its expression".to_owned(),
                    ));
                }
            };
            PropertyKind::Formula { expression }
        }
        "relation" => {
            let (database, single) = match (p.database, old) {
                (Some(d), _) => (page_id(d)?, p.single.unwrap_or(false)),
                (
                    None,
                    Some(PropertyKind::Relation {
                        database, single, ..
                    }),
                ) => (*database, p.single.unwrap_or(*single)),
                _ => {
                    return Err(ToolError::Invalid(
                        "a relation needs the database it links to".to_owned(),
                    ));
                }
            };
            if !ws.is_database(database) {
                return Err(ToolError::Invalid(
                    "a relation must link to a database".to_owned(),
                ));
            }
            let (twin, mirror) = match old {
                Some(PropertyKind::Relation {
                    twin,
                    mirror,
                    database: d,
                    ..
                }) if *d == database => (twin.clone(), *mirror),
                _ => (None, false),
            };
            PropertyKind::Relation {
                database,
                twin,
                mirror,
                single,
            }
        }
        "rollup" => {
            let (old_rel, old_target, old_fn) = match old {
                Some(PropertyKind::Rollup {
                    relation,
                    target,
                    function,
                }) => (
                    Some(relation.clone()),
                    Some(target.clone()),
                    Some(*function),
                ),
                _ => (None, None, None),
            };
            let relation = match p.relation {
                Some(r) => {
                    let def = schema
                        .property_named(r)
                        .ok_or_else(|| ToolError::NotFound(format!("no property {}", quote(r))))?;
                    if !matches!(def.kind, PropertyKind::Relation { .. }) {
                        return Err(ToolError::Invalid(format!("{} isn't a relation", quote(r))));
                    }
                    def.id.clone()
                }
                None => old_rel.ok_or_else(|| {
                    ToolError::Invalid("a rollup needs the relation it follows".to_owned())
                })?,
            };
            let other = match schema.property(&relation).map(|d| &d.kind) {
                Some(PropertyKind::Relation { database, .. }) => ws.schema(*database)?,
                _ => return Err(ToolError::Invalid("a rollup needs a relation".to_owned())),
            };
            let target = match p.target {
                Some(t) => other
                    .property_named(t)
                    .ok_or_else(|| {
                        ToolError::NotFound(format!(
                            "the related database has no property {}",
                            quote(t)
                        ))
                    })?
                    .id
                    .clone(),
                None => old_target.ok_or_else(|| {
                    ToolError::Invalid("a rollup needs the property it sums up".to_owned())
                })?,
            };
            let function = match p.function {
                Some(f) => rollup_function(f)?,
                None => old_fn.unwrap_or_default(),
            };
            PropertyKind::Rollup {
                relation,
                target,
                function,
            }
        }
        _ => PropertyKind::Text,
    })
}

/// Refuses a formula the app would refuse.
fn check_formula(schema: &Schema, def: &PropertyDef) -> ToolResult<()> {
    if let PropertyKind::Formula { expression } = &def.kind {
        let expr = drusite_formula::parse(expression)
            .map_err(|e| ToolError::Invalid(format!("the formula doesn't read: {}", e.message)))?;
        let mut with = schema.clone();
        with.properties.retain(|p| p.id != def.id);
        with.properties.push(def.clone());
        drusite_formula::check(&expr, &Types(&with))
            .map_err(|e| ToolError::Invalid(format!("the formula doesn't work: {}", e.message)))?;
    }
    Ok(())
}

/// What a change to a database touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Touches {
    /// Which columns it has.
    Columns,
    /// What its rows say, too.
    Values,
}

/// Refuses a change to a database the agent may not make ([`Tools::may_change_database`]): asked
/// of every database a change reaches, not only the one it was asked for.
pub(crate) type MayChange<'a> = dyn Fn(&Workspace, PageId, Touches) -> ToolResult<()> + 'a;

/// Writes `def` into `db`'s schema as the app does: a new two-way relation gets its twin on the
/// other database, and a new property shows in every view.
pub(crate) fn put_property(
    ws: &mut Workspace,
    db: PageId,
    mut def: PropertyDef,
    related_name: Option<&str>,
    may: &MayChange<'_>,
) -> ToolResult<()> {
    let schema = ws.schema(db)?;
    let is_new = schema.property(&def.id).is_none();
    check_formula(&schema, &def)?;
    if let PropertyKind::Relation {
        database: other,
        twin: None,
        mirror: false,
        single,
    } = def.kind.clone()
        && let Some(name) = related_name
    {
        // Its other side is a new column there.
        may(ws, other, Touches::Columns)?;
        let twin_id = short_id();
        let position = ws
            .schema(other)?
            .properties
            .iter()
            .map(|p| p.position)
            .fold(0.0, f64::max)
            + 1.0;
        let twin = PropertyDef {
            id: twin_id.clone(),
            name: if name.trim().is_empty() {
                format!("Related to {}", schema.title)
            } else {
                name.trim().to_owned()
            },
            kind: PropertyKind::Relation {
                database: db,
                twin: Some(def.id.clone()),
                mirror: true,
                single: false,
            },
            options: Vec::new(),
            position,
            description: None,
        };
        ws.put_property(other, &twin)?;
        def.kind = PropertyKind::Relation {
            database: other,
            twin: Some(twin_id),
            mirror: false,
            single,
        };
    }
    ws.put_property(db, &def)?;
    if is_new {
        for mut v in ws.schema(db)?.views {
            if !v.properties.is_empty() && !v.properties.iter().any(|p| p.id == def.id) {
                v.properties.push(ViewProperty {
                    id: def.id.clone(),
                    width: None,
                    wrap: None,
                });
                ws.put_view(db, &v)?;
            }
        }
    }
    Ok(())
}

/// A new property from a spec.
pub(crate) fn new_property(
    ws: &mut Workspace,
    db: PageId,
    spec: &PropertySpec,
    may: &MayChange<'_>,
) -> ToolResult<String> {
    let schema = ws.schema(db)?;
    let name = spec.name.as_deref().map(str::trim).unwrap_or_default();
    if name.is_empty() {
        return Err(ToolError::Invalid("a property needs a name".to_owned()));
    }
    if schema
        .property_named(name)
        .is_some_and(|p| p.name.eq_ignore_ascii_case(name))
    {
        return Err(ToolError::Invalid(format!(
            "the database has a property {} already",
            quote(name)
        )));
    }
    let type_name = spec.kind.as_deref().unwrap_or("text");
    let parts = KindParts {
        number_format: spec.number_format.as_deref(),
        expression: spec.expression.as_deref(),
        database: spec.database.as_deref(),
        single: spec.single,
        relation: spec.relation.as_deref(),
        target: spec.target.as_deref(),
        function: spec.function.as_deref(),
        prefix: spec.prefix.as_deref(),
    };
    let k = kind(ws, &schema, type_name, &parts, None)?;
    if matches!(k, PropertyKind::UniqueId { .. }) {
        // It numbers the rows there are.
        may(ws, db, Touches::Values)?;
    }
    let status = matches!(k, PropertyKind::Status);
    let opts = match (&spec.options, status) {
        (Some(o), _) if k.has_options() => options(o, &[], status)?,
        (None, true) => default_status(),
        _ => Vec::new(),
    };
    let position = schema
        .properties
        .iter()
        .map(|p| p.position)
        .fold(0.0, f64::max)
        + 1.0;
    let def = PropertyDef {
        id: short_id(),
        name: name.to_owned(),
        kind: k,
        options: opts,
        position,
        description: spec.description.clone().filter(|d| !d.trim().is_empty()),
    };
    let related = match (&def.kind, spec.related_name.as_deref()) {
        (PropertyKind::Relation { .. }, Some(n)) => Some(n),
        _ => None,
    };
    put_property(ws, db, def, related, may)?;
    Ok(name.to_owned())
}

fn default_status() -> Vec<SelectOption> {
    let o = |name: &str, color, group, position| SelectOption {
        id: short_id(),
        name: name.to_owned(),
        color,
        group: Some(group),
        position,
    };
    vec![
        o("Not started", Color::Default, StatusGroup::ToDo, 0.0),
        o("In progress", Color::Blue, StatusGroup::InProgress, 1.0),
        o("Done", Color::Green, StatusGroup::Complete, 2.0),
    ]
}

/// The journal's database keeps its Date and Mood.
fn journal_column(ws: &Workspace, db: PageId, prop: &str) -> bool {
    crate::databases::journal_database(ws, db)
        && (prop == drusite_model::journal::DATE_COLUMN
            || prop == drusite_model::journal::MOOD_COLUMN)
}

/// The other side of a two-way relation: its database, and which column of it.
fn twin_of(ws: &Workspace, def: &PropertyDef) -> Option<(PageId, String)> {
    match &def.kind {
        PropertyKind::Relation {
            database,
            twin: Some(twin),
            ..
        } if ws.is_database(*database) => Some((*database, twin.clone())),
        _ => None,
    }
}

fn property_def<'a>(schema: &'a Schema, name: &str) -> ToolResult<&'a PropertyDef> {
    schema
        .property_named(name.trim())
        .or_else(|| schema.property(name.trim()))
        .ok_or_else(|| {
            ToolError::NotFound(format!(
                "the database has no property {}",
                quote(name.trim())
            ))
        })
}

fn find_view(schema: &Schema, view: &str) -> ToolResult<View> {
    let v = view.trim();
    schema
        .views
        .iter()
        .find(|x| x.id == v || x.name.eq_ignore_ascii_case(v))
        .cloned()
        .ok_or_else(|| ToolError::NotFound(format!("no view {}", quote(v))))
}

/// The filter operators, as the tools spell them.
const OPS: [(FilterOp, &str); 25] = [
    (FilterOp::Equals, "equals"),
    (FilterOp::NotEquals, "not_equals"),
    (FilterOp::Contains, "contains"),
    (FilterOp::NotContains, "not_contains"),
    (FilterOp::StartsWith, "starts_with"),
    (FilterOp::EndsWith, "ends_with"),
    (FilterOp::IsEmpty, "is_empty"),
    (FilterOp::IsNotEmpty, "is_not_empty"),
    (FilterOp::Greater, "greater"),
    (FilterOp::Less, "less"),
    (FilterOp::GreaterOrEqual, "greater_or_equal"),
    (FilterOp::LessOrEqual, "less_or_equal"),
    (FilterOp::Before, "before"),
    (FilterOp::After, "after"),
    (FilterOp::OnOrBefore, "on_or_before"),
    (FilterOp::OnOrAfter, "on_or_after"),
    (FilterOp::PastWeek, "past_week"),
    (FilterOp::PastMonth, "past_month"),
    (FilterOp::PastYear, "past_year"),
    (FilterOp::NextWeek, "next_week"),
    (FilterOp::NextMonth, "next_month"),
    (FilterOp::NextYear, "next_year"),
    (FilterOp::ThisWeek, "this_week"),
    (FilterOp::ThisMonth, "this_month"),
    (FilterOp::ThisYear, "this_year"),
];

/// The days counted from today, as the tools spell them.
const DAYS: [(RelativeDay, &str); 7] = [
    (RelativeDay::Today, "today"),
    (RelativeDay::Tomorrow, "tomorrow"),
    (RelativeDay::Yesterday, "yesterday"),
    (RelativeDay::OneWeekAgo, "one_week_ago"),
    (RelativeDay::OneWeekFromNow, "one_week_from_now"),
    (RelativeDay::OneMonthAgo, "one_month_ago"),
    (RelativeDay::OneMonthFromNow, "one_month_from_now"),
];

fn op_name(op: FilterOp) -> &'static str {
    OPS.iter().find(|(o, _)| *o == op).map_or("", |(_, n)| n)
}

fn day_name(day: RelativeDay) -> &'static str {
    DAYS.iter().find(|(d, _)| *d == day).map_or("", |(_, n)| n)
}

/// The operators that say it all themselves, and compare with nothing.
const fn takes_no_value(op: FilterOp) -> bool {
    use FilterOp as F;
    matches!(
        op,
        F::IsEmpty
            | F::IsNotEmpty
            | F::PastWeek
            | F::PastMonth
            | F::PastYear
            | F::NextWeek
            | F::NextMonth
            | F::NextYear
            | F::ThisWeek
            | F::ThisMonth
            | F::ThisYear
    )
}

fn filter_op(s: &str) -> ToolResult<FilterOp> {
    let want = norm(s);
    OPS.iter()
        .find(|(_, n)| norm(n) == want)
        .map(|(o, _)| *o)
        .ok_or_else(|| {
            ToolError::Invalid(format!(
                "no filter operator {}: use one of {}, between",
                quote(s),
                OPS.map(|(_, n)| n).join(", ")
            ))
        })
}

fn relative_day(s: &str) -> Option<RelativeDay> {
    let want = norm(s);
    DAYS.iter().find(|(_, n)| norm(n) == want).map(|(d, _)| *d)
}

/// How a property is filtered: by what its values are, whatever its type is called. The kinds
/// and the operators each takes are the app's own (ui/src/lib/database/filters.ts), so a filter
/// an agent writes is one the person can read and change in the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterKind {
    Text,
    Number,
    Checkbox,
    /// A select or a status: one option.
    Option,
    /// A multi-select: several.
    Options,
    /// Who made or last changed the row: one person.
    Person,
    People,
    Relation,
    Date,
    Files,
}

/// How the properties of a database are filtered, each worked out once for a call.
struct Kinds<'a> {
    ws: &'a Workspace,
    schema: &'a Schema,
    /// The formulas typed so far, by property.
    types: RefCell<HashMap<String, Type>>,
    known: RefCell<HashMap<String, FilterKind>>,
}

/// The types of a database's properties once every formula one reads has been typed. [`Types`]
/// doesn't look into a formula's formulas, so that ones naming each other can't loop.
struct Typed<'a> {
    schema: &'a Schema,
    types: &'a HashMap<String, Type>,
}

impl TypeEnv for Typed<'_> {
    fn prop(&self, name: &str) -> Option<Type> {
        let def = self.schema.property_named(name)?;
        match def.kind {
            // One not typed yet leads back to the one that asks: the unknown it is.
            PropertyKind::Formula { .. } => {
                Some(self.types.get(&def.id).cloned().unwrap_or(Type::Any))
            }
            _ => Types(self.schema).prop(name),
        }
    }
}

impl<'a> Kinds<'a> {
    fn new(ws: &'a Workspace, schema: &'a Schema) -> Self {
        Self {
            ws,
            schema,
            types: RefCell::default(),
            known: RefCell::default(),
        }
    }

    /// The type of `def`, a formula, by those of the formulas it reads. Those come first, each
    /// once, and wait in a list rather than on the stack: a formula can lead to any number.
    fn formula(&self, def: &PropertyDef) -> Type {
        struct Open {
            id: String,
            expr: Option<Expr>,
            reads: Vec<String>,
        }
        let read = |id: &str, expression: &str| {
            let expr = drusite_formula::parse(expression).ok();
            let reads = expr.iter().flat_map(Expr::own_props).map(str::to_owned);
            Open {
                id: id.to_owned(),
                reads: reads.collect(),
                expr,
            }
        };
        let mut types = self.types.borrow_mut();
        let mut met: HashSet<String> = HashSet::from([def.id.clone()]);
        let mut open = Vec::new();
        if let PropertyKind::Formula { expression } = &def.kind
            && !types.contains_key(&def.id)
        {
            open.push(read(&def.id, expression));
        }
        while let Some(top) = open.last_mut() {
            if let Some(name) = top.reads.pop() {
                if let Some(next) = self.schema.property_named(&name)
                    && let PropertyKind::Formula { expression } = &next.kind
                    && !types.contains_key(&next.id)
                    && met.insert(next.id.clone())
                {
                    open.push(read(&next.id, expression));
                }
                continue;
            }
            let env = Typed {
                schema: self.schema,
                types: &types,
            };
            let ty = top
                .expr
                .as_ref()
                .and_then(|e| drusite_formula::check(e, &env).ok())
                .unwrap_or(Type::Any);
            types.insert(top.id.clone(), ty);
            open.pop();
        }
        types.get(&def.id).cloned().unwrap_or(Type::Any)
    }

    fn of(&self, def: &PropertyDef) -> FilterKind {
        if let Some(kind) = self.known.borrow().get(&def.id) {
            return *kind;
        }
        let kind = self.work_out(def);
        self.known.borrow_mut().insert(def.id.clone(), kind);
        kind
    }

    fn work_out(&self, def: &PropertyDef) -> FilterKind {
        use FilterKind as K;
        use PropertyKind as P;
        // A formula or a rollup is filtered as what it works out: compared as text, a number or
        // a date would match nothing.
        let ty = match &def.kind {
            P::Number { .. } | P::UniqueId { .. } => return K::Number,
            P::Checkbox => return K::Checkbox,
            P::Select | P::Status => return K::Option,
            P::MultiSelect => return K::Options,
            P::People => return K::People,
            P::CreatedBy | P::EditedBy => return K::Person,
            P::Relation { .. } => return K::Relation,
            P::Date | P::CreatedTime | P::EditedTime => return K::Date,
            P::Files => return K::Files,
            P::Formula { .. } => Some(self.formula(def)),
            P::Rollup { .. } => Types(self.schema).prop(&def.name),
            _ => return K::Text,
        };
        match ty {
            Some(Type::Number) => K::Number,
            Some(Type::Date) => K::Date,
            Some(Type::Bool) => K::Checkbox,
            // What the formula doesn't say, its rows do.
            Some(Type::Any) | None => K::worked_out(self.ws, self.schema, def),
            _ => K::Text,
        }
    }
}

impl FilterKind {
    /// What a formula or rollup gives, from the first row that has a value: how the app types
    /// one (`computedKind` in ui/src/lib/database/Database.svelte), so the two agree on a
    /// formula whose type can't be told from how it's written.
    fn worked_out(ws: &Workspace, schema: &Schema, def: &PropertyDef) -> Self {
        use drusite_formula::Value as F;
        let db = Db::new(ws, utc_now(), 0).on_server();
        db.all_rows(schema.database)
            .filter_map(|r| r.cells.into_iter().find(|c| c.property == def.id))
            .filter_map(|c| c.computed)
            .find(|v| !matches!(v, F::Empty))
            .map_or(Self::Text, |v| match v {
                F::Number(_) => Self::Number,
                F::Date(_) => Self::Date,
                F::Bool(_) => Self::Checkbox,
                _ => Self::Text,
            })
    }

    /// The operators it takes, in the app's order.
    const fn ops(self) -> &'static [FilterOp] {
        use FilterOp as F;
        match self {
            Self::Text => &[
                F::Contains,
                F::NotContains,
                F::Equals,
                F::NotEquals,
                F::StartsWith,
                F::EndsWith,
                F::IsEmpty,
                F::IsNotEmpty,
            ],
            Self::Number => &[
                F::Equals,
                F::NotEquals,
                F::Greater,
                F::Less,
                F::GreaterOrEqual,
                F::LessOrEqual,
                F::IsEmpty,
                F::IsNotEmpty,
            ],
            Self::Checkbox => &[F::Equals, F::NotEquals],
            Self::Option | Self::Person => &[F::Equals, F::NotEquals, F::IsEmpty, F::IsNotEmpty],
            Self::Options | Self::People | Self::Relation => {
                &[F::Contains, F::NotContains, F::IsEmpty, F::IsNotEmpty]
            }
            Self::Date => &[
                F::Equals,
                F::Before,
                F::After,
                F::OnOrBefore,
                F::OnOrAfter,
                F::PastWeek,
                F::PastMonth,
                F::PastYear,
                F::ThisWeek,
                F::ThisMonth,
                F::ThisYear,
                F::NextWeek,
                F::NextMonth,
                F::NextYear,
                F::IsEmpty,
                F::IsNotEmpty,
            ],
            Self::Files => &[F::IsEmpty, F::IsNotEmpty],
        }
    }

    /// `op` as this kind spells it. One option "contains" what it "equals", and a list
    /// "equals" what it "contains": the two mean the same there, and the app shows only one.
    fn spelled(self, op: FilterOp) -> FilterOp {
        use FilterOp as F;
        match (self, op) {
            (Self::Option | Self::Person, F::Contains) => F::Equals,
            (Self::Option | Self::Person, F::NotContains) => F::NotEquals,
            (Self::Options | Self::People | Self::Relation, F::Equals) => F::Contains,
            (Self::Options | Self::People | Self::Relation, F::NotEquals) => F::NotContains,
            _ => op,
        }
    }

    /// Its operators as the tools spell them, for an error.
    fn op_names(self) -> String {
        let mut names: Vec<&str> = self.ops().iter().map(|o| op_name(*o)).collect();
        if self == Self::Date {
            names.push("between");
        }
        names.join(", ")
    }

    /// What its values are, for an error.
    const fn holds(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Number => "a number",
            Self::Checkbox => "a checkbox",
            Self::Option => "one option",
            Self::Options => "options",
            Self::Person => "a person",
            Self::People => "people",
            Self::Relation => "rows",
            Self::Date => "a date",
            Self::Files => "files",
        }
    }

    /// What a condition on it compares with, for an error.
    const fn takes(self) -> &'static str {
        match self {
            Self::Text | Self::Files => "some text",
            Self::Number => "a number",
            Self::Checkbox => "true or false",
            Self::Option | Self::Options => "an option's name",
            Self::Person | Self::People => "a person's name or email",
            Self::Relation => "a row's title or page ID",
            Self::Date => "a date (YYYY-MM-DD, today, tomorrow…)",
        }
    }
}

/// A checkbox's value as an agent may spell it. Anything else is refused: read as unchecked,
/// it would show the very rows the agent meant to leave out.
fn checkbox(s: &str) -> ToolResult<bool> {
    match s.trim().to_lowercase().as_str() {
        "true" | "yes" | "checked" | "x" | "1" | "on" => Ok(true),
        "false" | "no" | "unchecked" | "0" | "off" => Ok(false),
        _ => Err(ToolError::Invalid(format!(
            "{} isn't a checkbox's value: use true or false",
            quote(s.trim())
        ))),
    }
}

/// A day a date condition compares with: a fixed one, or one counted from today.
fn day_value(t: &str) -> ToolResult<FilterValue> {
    match relative_day(t) {
        Some(r) => Ok(FilterValue::Relative(r)),
        None => t.parse().map(FilterValue::Date).map_err(|_| {
            ToolError::Invalid(format!(
                "{} isn't a date: use YYYY-MM-DD, or one of {}",
                quote(t),
                DAYS.map(|(_, n)| n).join(", ")
            ))
        }),
    }
}

/// The people a database's rows name: in its people properties, and who made and last changed
/// each row. Each once, by ID.
fn people(ws: &Workspace, schema: &Schema) -> Vec<Person> {
    let mut out: Vec<Person> = Vec::new();
    let mut add = |p: Person| {
        if !out.iter().any(|o| o.id.eq_ignore_ascii_case(&p.id)) {
            out.push(p);
        }
    };
    for row in ws.rows(schema.database).unwrap_or_default() {
        let Ok(data) = ws.row(row, schema) else {
            continue;
        };
        for v in data.values.into_values() {
            if let Value::People(list) = v {
                list.into_iter().for_each(&mut add);
            }
        }
        data.created_by.into_iter().for_each(&mut add);
        data.edited_by.into_iter().for_each(&mut add);
    }
    out
}

fn is_person(p: &Person, id: &str) -> bool {
    p.id.eq_ignore_ascii_case(id)
        || p.email
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(id))
}

/// The ID a person filter keeps for the person `t` names, by email, ID or name. A filter on a
/// person's name as text would miss: the name a row keeps isn't always the one the app shows.
fn person_id(ws: &Workspace, schema: &Schema, t: &str) -> ToolResult<String> {
    let known = people(ws, schema);
    if let Some(p) = known.iter().find(|p| is_person(p, t)) {
        return Ok(p.id.clone());
    }
    let named: Vec<&Person> = known
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(t))
        .collect();
    let said = |list: &[&Person]| {
        list.iter()
            .map(|p| match &p.email {
                Some(e) if !e.eq_ignore_ascii_case(&p.name) => format!("{} ({e})", p.name),
                _ if p.id.eq_ignore_ascii_case(&p.name) => p.name.clone(),
                _ => format!("{} ({})", p.name, p.id),
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    match named.as_slice() {
        [p] => Ok(p.id.clone()),
        // Someone the rows don't name yet, by email or by an agent's ID.
        [] if t.contains('@') || t.starts_with("agent:") => Ok(t.to_owned()),
        [] if known.is_empty() => Err(ToolError::Invalid(format!(
            "the rows of {} name no one yet: say who by email",
            quote(&schema.title)
        ))),
        [] => Err(ToolError::Invalid(format!(
            "the rows of {} name no one called {}: they name {}; or say who by email",
            quote(&schema.title),
            quote(t),
            said(&known.iter().collect::<Vec<_>>())
        ))),
        several => Err(ToolError::Invalid(format!(
            "more than one person is called {}: say which by email or ID ({})",
            quote(t),
            said(several)
        ))),
    }
}

/// The row of `database` that `t` names, by page ID or by title.
fn row_id(ws: &Workspace, database: PageId, t: &str) -> ToolResult<String> {
    if let Ok(id) = page_id(t) {
        return Ok(id.to_string());
    }
    let titled: Vec<PageId> = ws
        .rows(database)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            ws.title(*r)
                .is_ok_and(|title| title.eq_ignore_ascii_case(t))
        })
        .collect();
    match titled.as_slice() {
        [row] => Ok(row.to_string()),
        [] => Err(ToolError::NotFound(format!(
            "the related database has no row titled {}: give its title or its page ID",
            quote(t)
        ))),
        _ => Err(ToolError::Invalid(format!(
            "more than one row is titled {}: say which by page ID",
            quote(t)
        ))),
    }
}

/// The group of a status's options that `t` names: to_do, in_progress or complete.
fn status_group_named(def: &PropertyDef, t: &str) -> Option<StatusGroup> {
    matches!(def.kind, PropertyKind::Status)
        .then(|| {
            StatusGroup::ALL
                .into_iter()
                .find(|g| norm(g.key()) == norm(t) || norm(g.name()) == norm(t))
        })
        .flatten()
}

/// The option of `def` that `t` names; for a status, also one of its three groups.
fn option_id(def: &PropertyDef, t: &str) -> ToolResult<String> {
    if let Some(o) = def.options.iter().find(|o| o.name.eq_ignore_ascii_case(t)) {
        return Ok(o.id.clone());
    }
    let status = matches!(def.kind, PropertyKind::Status);
    if let Some(g) = status_group_named(def, t) {
        return Ok(g.key().to_owned());
    }
    Err(ToolError::Invalid(format!(
        "{} has no option {}: its options are {}{}",
        quote(&def.name),
        quote(t),
        def.options
            .iter()
            .map(|o| o.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        if status {
            " (or a group of them: to_do, in_progress, complete)"
        } else {
            ""
        }
    )))
}

/// A number a condition compares with. Commas are taken out only where they part thousands
/// (`1,000`): `1,5` read as fifteen would filter by a number nobody wrote. An ID's number may
/// come with its prefix, as its cell shows it (`TASK-12`).
fn number(def: &PropertyDef, t: &str) -> ToolResult<f64> {
    let bare = match &def.kind {
        PropertyKind::UniqueId { prefix: Some(p) } if !p.is_empty() => t
            .get(..p.len())
            .filter(|head| head.eq_ignore_ascii_case(p))
            .and_then(|_| t[p.len()..].strip_prefix('-'))
            .unwrap_or(t),
        _ => t,
    };
    let whole = bare.split('.').next().unwrap_or_default();
    let mut parts = whole.trim_start_matches(['-', '+']).split(',');
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    let first = parts.next().unwrap_or_default();
    let grouped =
        (1..=3).contains(&first.len()) && digits(first) && parts.all(|p| p.len() == 3 && digits(p));
    if bare.contains(',') && !(grouped && !bare[whole.len()..].contains(',')) {
        return Err(ToolError::Invalid(format!(
            "{} isn't a number: write a decimal with a point (1.5), and commas only between \
             thousands (1,000)",
            quote(t)
        )));
    }
    bare.replace(',', "")
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite())
        .ok_or_else(|| ToolError::Invalid(format!("{} isn't a number", quote(t))))
}

/// Where a day counted from today falls among the others, earliest first.
const fn day_order(day: RelativeDay) -> u8 {
    match day {
        RelativeDay::OneMonthAgo => 0,
        RelativeDay::OneWeekAgo => 1,
        RelativeDay::Yesterday => 2,
        RelativeDay::Today => 3,
        RelativeDay::Tomorrow => 4,
        RelativeDay::OneWeekFromNow => 5,
        RelativeDay::OneMonthFromNow => 6,
    }
}

fn filter_value(
    ws: &Workspace,
    schema: &Schema,
    def: &PropertyDef,
    kind: FilterKind,
    t: &str,
) -> ToolResult<FilterValue> {
    Ok(match kind {
        FilterKind::Option | FilterKind::Options => FilterValue::Id(option_id(def, t)?),
        FilterKind::Checkbox => FilterValue::Checkbox(checkbox(t)?),
        FilterKind::Number => FilterValue::Number(number(def, t)?),
        FilterKind::Date => day_value(t)?,
        FilterKind::Person | FilterKind::People => FilterValue::Id(person_id(ws, schema, t)?),
        FilterKind::Relation => match &def.kind {
            PropertyKind::Relation { database, .. } => FilterValue::Id(row_id(ws, *database, t)?),
            _ => FilterValue::Id(page_id(t)?.to_string()),
        },
        FilterKind::Text | FilterKind::Files => FilterValue::Text(t.to_owned()),
    })
}

/// What an agent said for a value, if anything.
fn said(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|v| !v.is_empty())
}

/// One condition as the view keeps it; `between` as the pair of conditions the app keeps for a
/// date range, which every version of the app already understands.
fn condition(kinds: &Kinds<'_>, c: &ConditionSpec) -> ToolResult<Filter> {
    let (ws, schema) = (kinds.ws, kinds.schema);
    let def = property_def(schema, &c.property)?;
    let kind = kinds.of(def);
    let (value, to) = (
        c.value.as_ref().map(ValueSpec::text),
        c.to.as_ref().map(ValueSpec::text),
    );
    let (value, to) = (said(value.as_deref()), said(to.as_deref()));
    let refused = |op: &str| {
        ToolError::Invalid(format!(
            "{op} doesn't apply to {}, which holds {}: use one of {}",
            quote(&def.name),
            kind.holds(),
            kind.op_names()
        ))
    };
    let one = |op: FilterOp, value: Option<FilterValue>| {
        Filter::Condition(FilterCondition {
            property: def.id.clone(),
            op,
            value,
        })
    };
    if norm(&c.op) == "between" {
        if kind != FilterKind::Date {
            return Err(refused("between"));
        }
        let (Some(from), Some(to)) = (value, to) else {
            return Err(ToolError::Invalid(format!(
                "between needs both days of {}: the first as value, the last as to",
                quote(&def.name)
            )));
        };
        let (from, to) = (day_value(from)?, day_value(to)?);
        // A range that ends before it starts matches no row, whatever the day. (A fixed day
        // against a counted one can't be told here: it depends on the day it's read.)
        let backwards = match (&from, &to) {
            (FilterValue::Date(a), FilterValue::Date(b)) if a > b => {
                Some((a.to_string(), b.to_string()))
            }
            (FilterValue::Relative(a), FilterValue::Relative(b))
                if day_order(*a) > day_order(*b) =>
            {
                Some((day_name(*a).to_owned(), day_name(*b).to_owned()))
            }
            _ => None,
        };
        if let Some((a, b)) = backwards {
            return Err(ToolError::Invalid(format!(
                "between runs from the earlier day to the later: {a} is after {b}"
            )));
        }
        return Ok(Filter::And {
            filters: vec![
                one(FilterOp::OnOrAfter, Some(from)),
                one(FilterOp::OnOrBefore, Some(to)),
            ],
        });
    }
    if to.is_some() {
        return Err(ToolError::Invalid(
            "to is the last day of a between; other operators take value alone".to_owned(),
        ));
    }
    let asked = filter_op(&c.op)?;
    let op = kind.spelled(asked);
    if !kind.ops().contains(&op) {
        return Err(refused(op_name(asked)));
    }
    if takes_no_value(op) {
        return Ok(one(op, None));
    }
    // A condition with nothing to compare with would let every row through while the view
    // says it's filtered.
    let Some(value) = value else {
        return Err(ToolError::Invalid(format!(
            "{} on {} needs a value: {}",
            op_name(asked),
            quote(&def.name),
            kind.takes()
        )));
    };
    Ok(one(op, Some(filter_value(ws, schema, def, kind, value)?)))
}

fn filter(ws: &Workspace, schema: &Schema, spec: &FilterSpec) -> ToolResult<Option<Filter>> {
    let any = match spec.mode.as_deref().map(norm).as_deref() {
        None | Some("all" | "and") => false,
        Some("any" | "or") => true,
        Some(_) => {
            return Err(ToolError::Invalid(format!(
                "match is \"all\" or \"any\", not {}",
                quote(spec.mode.as_deref().unwrap_or_default())
            )));
        }
    };
    let kinds = Kinds::new(ws, schema);
    let conditions = spec
        .conditions
        .iter()
        .map(|c| condition(&kinds, c))
        .collect::<ToolResult<Vec<_>>>()?;
    if conditions.is_empty() {
        return Ok(None);
    }
    Ok(Some(if any {
        Filter::Or {
            filters: conditions,
        }
    } else {
        Filter::And {
            filters: conditions,
        }
    }))
}

fn sorts(schema: &Schema, specs: &[SortSpec]) -> ToolResult<Vec<ViewSort>> {
    let mut out: Vec<ViewSort> = Vec::new();
    for s in specs {
        let def = property_def(schema, &s.property)?;
        // A second sort by the same property could never break a tie.
        if out.iter().any(|o| o.property == def.id) {
            return Err(ToolError::Invalid(format!(
                "{} is sorted by twice: name each property once",
                quote(&def.name)
            )));
        }
        out.push(ViewSort {
            property: def.id.clone(),
            descending: s.descending,
        });
    }
    Ok(out)
}

fn date_unit(s: &str) -> ToolResult<DateUnit> {
    one_of("date unit", s, &UNITS)
}

const UNITS: [(DateUnit, &str); 4] = [
    (DateUnit::Day, "day"),
    (DateUnit::Week, "week"),
    (DateUnit::Month, "month"),
    (DateUnit::Year, "year"),
];

/// Whether a property holds a date a view can group by its day, week, month or year, and a
/// calendar can place rows by.
const fn is_date(kind: &PropertyKind) -> bool {
    matches!(
        kind,
        PropertyKind::Date | PropertyKind::CreatedTime | PropertyKind::EditedTime
    )
}

/// `g` grouping by days, weeks, months or years, which only a date can be grouped by.
fn set_date_unit(schema: &Schema, g: &mut Grouping, unit: &str) -> ToolResult<()> {
    let unit = date_unit(unit)?;
    match schema.property(&g.property) {
        Some(def) if !is_date(&def.kind) => Err(ToolError::Invalid(format!(
            "date_unit is for grouping by a date, and {} is {}",
            quote(&def.name),
            def.kind.name()
        ))),
        _ => {
            // The hidden groups are kept by their keys, and another unit's groups have other
            // keys: a hidden month names no week.
            if g.date_unit.is_some_and(|old| old != unit) {
                g.hidden.clear();
            }
            g.date_unit = Some(unit);
            Ok(())
        }
    }
}

/// The view grouped by `by`. What the person set on a grouping by the same property (the
/// groups they hid, leaving empty ones out, the date unit) stays.
fn grouping(
    schema: &Schema,
    by: &str,
    unit: Option<&str>,
    old: Option<&Grouping>,
) -> ToolResult<Grouping> {
    let def = property_def(schema, by)?;
    let mut g = match old {
        Some(old) if old.property == def.id => old.clone(),
        _ => Grouping {
            property: def.id.clone(),
            hidden: Vec::new(),
            hide_empty: false,
            date_unit: is_date(&def.kind).then_some(DateUnit::Month),
            collapsed: Vec::new(),
        },
    };
    if let Some(u) = unit {
        set_date_unit(schema, &mut g, u)?;
    }
    Ok(g)
}

/// The groups a view grouped as `g` has now, as the engine makes them: each one's key and what
/// it's headed, but for the group of the rows without a value.
fn groups_now(ws: &Workspace, schema: &Schema, g: &Grouping) -> Vec<(String, String)> {
    let mut all = View::new(short_id(), "", Layout::Table);
    all.group = Some(Grouping {
        property: g.property.clone(),
        hidden: Vec::new(),
        hide_empty: false,
        date_unit: g.date_unit,
        collapsed: Vec::new(),
    });
    let now = utc_now();
    Db::new(ws, now, 0)
        .query(schema.database, &all, now.day)
        .map(|r| {
            r.groups
                .into_iter()
                .filter(|g| !g.key.is_empty())
                .map(|g| (g.key, g.label))
                .collect()
        })
        .unwrap_or_default()
}

/// What the group of days keyed `key` is headed, as the engine heads it (`date_group` in
/// drusite-db's compute.rs).
fn date_group_label(key: &str, unit: DateUnit) -> Option<String> {
    let show = |d: Day| {
        drusite_formula::show_date(&DateValue {
            start: DateTime::day(d),
            end: None,
        })
    };
    match unit {
        DateUnit::Day => key.parse().ok().map(show),
        DateUnit::Week => key.parse().ok().map(|d| format!("Week of {}", show(d))),
        DateUnit::Month => {
            let (year, month) = key.split_once('-')?;
            let first = Day::new(year.parse().ok()?, month.parse().ok()?, 1)?;
            Some(format!("{} {}", first.month_name(), first.year()))
        }
        DateUnit::Year => key.parse::<i32>().ok().map(|y| y.to_string()),
    }
}

/// The key of a group of days no row is in yet, from how an agent names it: a month as
/// `2026-01` or `January 2026`, a year, a day; or any day in the month or the year. A week is
/// keyed by its first day, which depends on the day the person's weeks start on, so a week is
/// named only by what an existing group is headed.
fn date_group_key(t: &str, unit: DateUnit) -> Option<String> {
    let month_key = |d: Day| format!("{:04}-{:02}", d.year(), d.month());
    let day: Option<Day> = t.parse().ok();
    match unit {
        DateUnit::Day => day.map(|d| d.to_string()),
        DateUnit::Week => None,
        DateUnit::Month => day.map(month_key).or_else(|| {
            let (a, b) = t.split_once(['-', ' '])?;
            // `2026-01`, or the month by name before its year.
            let numbered = || Day::new(a.parse().ok()?, b.trim().parse().ok()?, 1);
            let named = || {
                let year = b.trim().parse().ok()?;
                (1..=12)
                    .filter_map(|m| Day::new(year, m, 1))
                    .find(|d| d.month_name().eq_ignore_ascii_case(a))
            };
            numbered().or_else(named).map(month_key)
        }),
        DateUnit::Year => day
            .map(|d| d.year())
            .or_else(|| t.parse().ok().filter(|y| (1..=9999).contains(y)))
            .map(|y| y.to_string()),
    }
}

/// The key of the group `t` names on a property whose groups are whatever its rows hold: a
/// person, a day, a number, some text. A group is kept by its key (a person's ID, `2026-01`),
/// not by what it's headed, and a name stored as typed would hide nothing while the view said it
/// did.
fn free_group_key(
    kinds: &Kinds<'_>,
    groups: &OnceCell<Vec<(String, String)>>,
    def: &PropertyDef,
    g: &Grouping,
    t: &str,
) -> ToolResult<String> {
    let (ws, schema) = (kinds.ws, kinds.schema);
    let groups = groups.get_or_init(|| groups_now(ws, schema, g));
    let keyed = |want: &str| {
        groups
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(want))
            .map(|(k, _)| k.clone())
    };
    let headed = || {
        groups
            .iter()
            .find(|(_, label)| label.eq_ignore_ascii_case(t))
            .map(|(k, _)| k.clone())
    };
    let person = matches!(
        def.kind,
        PropertyKind::People | PropertyKind::CreatedBy | PropertyKind::EditedBy
    );
    if person {
        // By email, ID or name, as a filter names one; two people of one name are told apart
        // there. Someone no row has yet can still be hidden ahead.
        let id = person_id(ws, schema, t)?;
        return Ok(keyed(&id).unwrap_or(id));
    }
    if let Some(key) = keyed(t).or_else(headed) {
        return Ok(key);
    }
    let unit = g.date_unit.unwrap_or(DateUnit::Month);
    let date = kinds.of(def) == FilterKind::Date;
    if date && let Some(key) = date_group_key(t, unit) {
        return Ok(key);
    }
    // A formula that gives a person, named by email.
    if let Some(key) = people(ws, schema)
        .iter()
        .find(|p| is_person(p, t))
        .and_then(|p| keyed(&p.id))
    {
        return Ok(key);
    }
    let how = match (date, unit) {
        (false, _) => "",
        (true, DateUnit::Day) => "; or name a day as YYYY-MM-DD",
        (true, DateUnit::Week) => "",
        (true, DateUnit::Month) => "; or name a month as YYYY-MM",
        (true, DateUnit::Year) => "; or name a year as YYYY",
    };
    // Enough to pick from, without a line per row of a long database.
    const LISTED: usize = 30;
    let mut names: Vec<&str> = groups
        .iter()
        .take(LISTED)
        .map(|(_, label)| label.as_str())
        .collect();
    if groups.len() > LISTED {
        names.push("…");
    }
    Err(ToolError::Invalid(if groups.is_empty() {
        format!(
            "{} has no group {}: no row has a value for it yet{how}",
            quote(&def.name),
            quote(t)
        )
    } else {
        format!(
            "{} has no group {}: its groups are {}{how}",
            quote(&def.name),
            quote(t),
            names.join(", ")
        )
    }))
}

/// The keys of the groups `s` names, as the view keeps its hidden groups: an option's ID (each
/// option's, for a status's group), a person's, a row's, `true` or `false`, a month as
/// `2026-01`; nothing for the rows without a value.
fn group_keys(
    kinds: &Kinds<'_>,
    groups: &OnceCell<Vec<(String, String)>>,
    g: &Grouping,
    s: &str,
) -> ToolResult<Vec<String>> {
    let (ws, schema) = (kinds.ws, kinds.schema);
    let t = s.trim();
    let Some(def) = schema.property(&g.property) else {
        return Err(ToolError::Invalid(
            "the view groups by a property since removed: say group_by".to_owned(),
        ));
    };
    if def.kind.has_options()
        && let Some(o) = def.options.iter().find(|o| o.name.eq_ignore_ascii_case(t))
    {
        return Ok(vec![o.id.clone()]);
    }
    if t.is_empty() || norm(t) == "novalue" {
        return Ok(vec![String::new()]);
    }
    match &def.kind {
        k if k.has_options() => {
            // A filter keeps a status's group by the group's own key, but a view has a group
            // for each option and none for the three: hiding one is hiding its options.
            let Some(group) = status_group_named(def, t) else {
                return option_id(def, t).map(|id| vec![id]);
            };
            let ids: Vec<String> = def
                .options
                .iter()
                .filter(|o| o.group == Some(group))
                .map(|o| o.id.clone())
                .collect();
            if ids.is_empty() {
                return Err(ToolError::Invalid(format!(
                    "{} has no {} option to hide",
                    quote(&def.name),
                    group.name()
                )));
            }
            Ok(ids)
        }
        PropertyKind::Checkbox => Ok(vec![checkbox(t)?.to_string()]),
        PropertyKind::Relation { database, .. } => row_id(ws, *database, t).map(|id| vec![id]),
        _ => free_group_key(kinds, groups, def, g, t).map(|key| vec![key]),
    }
}

/// Sets what `hide_empty_groups` and `hidden_groups` say on the view's grouping.
fn group_options(
    ws: &Workspace,
    schema: &Schema,
    v: &mut View,
    hide_empty: Option<bool>,
    hidden: Option<&[String]>,
) -> ToolResult<()> {
    if hide_empty.is_none() && hidden.is_none() {
        return Ok(());
    }
    // A board that keeps no grouping is grouped all the same: what's said of its groups is
    // said of those, and the grouping is kept from here on to hold it.
    board_grouping(schema, v)?;
    let Some(g) = v.group.as_mut() else {
        return Err(ToolError::Invalid(
            "hidden_groups and hide_empty_groups are for a grouped view: say group_by".to_owned(),
        ));
    };
    if let Some(h) = hide_empty {
        g.hide_empty = h;
    }
    if let Some(names) = hidden {
        let mut keys: Vec<String> = Vec::new();
        // What the rows' groups are is worked out once for all the names.
        let (kinds, groups) = (Kinds::new(ws, schema), OnceCell::new());
        for n in names {
            for key in group_keys(&kinds, &groups, g, n)? {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        g.hidden = keys;
    }
    Ok(())
}

/// The properties a view shows. One it showed already stays as the person left it: its width
/// if they resized it, and whether it wraps.
fn shown(schema: &Schema, names: &[String], old: &[ViewProperty]) -> ToolResult<Vec<ViewProperty>> {
    let kept = |id: &str| {
        old.iter()
            .find(|p| p.id == id)
            .cloned()
            .unwrap_or_else(|| ViewProperty {
                id: id.to_owned(),
                width: None,
                wrap: None,
            })
    };
    // The title always shows first, as in the app.
    let mut out = vec![kept(TITLE)];
    for n in names {
        let id = &property_def(schema, n)?.id;
        if !out.iter().any(|p| p.id == *id) {
            out.push(kept(id));
        }
    }
    Ok(out)
}

/// The date property a calendar places rows by, by name.
fn date_property(schema: &Schema, name: &str) -> ToolResult<String> {
    let def = property_def(schema, name)?;
    if !is_date(&def.kind) {
        return Err(ToolError::Invalid(format!(
            "a calendar places rows by a date, and {} is {}",
            quote(&def.name),
            def.kind.name()
        )));
    }
    Ok(def.id.clone())
}

/// The first property of a kind, in the database's order.
fn first_of(schema: &Schema, is: fn(&PropertyKind) -> bool) -> Option<&PropertyDef> {
    schema.properties.iter().find(|p| is(&p.kind))
}

/// A board's grouping, picked as the app and the engine pick it where the view keeps none: the
/// status, else the first select. Refused only where the database has neither. add_view and
/// update_view both come here, so a view is the same whichever made it a board.
fn board_grouping(schema: &Schema, v: &mut View) -> ToolResult<()> {
    if v.layout == Layout::Board && v.group.is_none() {
        let first = |is| first_of(schema, is);
        let by = first(|k| matches!(k, PropertyKind::Status))
            .or_else(|| first(|k| matches!(k, PropertyKind::Select)))
            .ok_or_else(|| {
                ToolError::Invalid(
                    "a board groups its rows, and this database has no status or select: say \
                     which property (group_by), or add one first (add_property)"
                        .to_owned(),
                )
            })?;
        v.group = Some(Grouping {
            property: by.id.clone(),
            hidden: Vec::new(),
            hide_empty: false,
            date_unit: None,
            collapsed: Vec::new(),
        });
    }
    Ok(())
}

/// A calendar's date property, picked as the app picks it where the view keeps none: the first
/// date. Refused only where the database has none.
fn calendar_date(schema: &Schema, v: &mut View) -> ToolResult<()> {
    let first = |is| first_of(schema, is);
    let placed = v
        .date_property
        .as_deref()
        .and_then(|d| schema.property(d))
        .is_some_and(|d| is_date(&d.kind));
    if v.layout == Layout::Calendar && !placed {
        let by = first(|k| matches!(k, PropertyKind::Date))
            .or_else(|| first(is_date))
            .ok_or_else(|| {
                ToolError::Invalid(
                    "a calendar needs a date property; add one first (add_property)".to_owned(),
                )
            })?;
        v.date_property = Some(by.id.clone());
    }
    Ok(())
}

/// A view in words: what its IDs name, in the tools' own spelling.
struct Words<'a> {
    ws: &'a Workspace,
    schema: &'a Schema,
    /// The people the rows name, read only if a condition or a group is a person.
    people: OnceCell<Vec<Person>>,
}

impl Words<'_> {
    fn property(&self, id: &str) -> String {
        self.schema.property(id).map_or_else(
            // The engine lets every row through such a condition.
            || "(a property since removed)".to_owned(),
            |p| p.name.clone(),
        )
    }

    /// What an ID names on a property: an option (or a status's group), a person, a row.
    fn named(&self, property: &str, id: &str) -> String {
        let Some(def) = self.schema.property(property) else {
            return id.to_owned();
        };
        match &def.kind {
            PropertyKind::Relation { .. } => id
                .parse::<PageId>()
                .ok()
                .and_then(|p| self.ws.title(p).ok())
                .filter(|t| !t.is_empty())
                .map_or_else(|| id.to_owned(), |t| quote(&t)),
            PropertyKind::People | PropertyKind::CreatedBy | PropertyKind::EditedBy => self
                .people
                .get_or_init(|| people(self.ws, self.schema))
                .iter()
                .find(|p| is_person(p, id))
                .map_or_else(|| id.to_owned(), |p| p.name.clone()),
            // A formula's or a rollup's group can be a person's too.
            PropertyKind::Formula { .. } | PropertyKind::Rollup { .. } => self
                .people
                .get_or_init(|| people(self.ws, self.schema))
                .iter()
                .find(|p| p.id == id)
                .map_or_else(|| id.to_owned(), |p| p.name.clone()),
            _ => def
                .options
                .iter()
                .find(|o| o.id == id)
                .map(|o| o.name.clone())
                .or_else(|| StatusGroup::from_key(id).map(|g| format!("any {} option", g.name())))
                .unwrap_or_else(|| id.to_owned()),
        }
    }

    fn value(&self, c: &FilterCondition) -> String {
        match &c.value {
            Some(FilterValue::Id(id)) => self.named(&c.property, id),
            Some(FilterValue::Text(t)) => quote(t),
            Some(FilterValue::Number(n)) => n.to_string(),
            Some(FilterValue::Checkbox(b)) => b.to_string(),
            Some(FilterValue::Date(d)) => d.to_string(),
            Some(FilterValue::Relative(r)) => day_name(*r).to_owned(),
            None => String::new(),
        }
    }

    /// A filter in words; a group inside another goes in brackets.
    fn filter(&self, f: &Filter, inside: bool) -> String {
        let (filters, join) = match f {
            Filter::Condition(c) => {
                return format!(
                    "{} {} {}",
                    self.property(&c.property),
                    op_name(c.op),
                    self.value(c)
                )
                .trim()
                .to_owned();
            }
            Filter::And { filters } => (filters, " and "),
            Filter::Or { filters } => (filters, " or "),
        };
        // A date range, as the app and `between` keep one.
        if let (Filter::And { .. }, [Filter::Condition(a), Filter::Condition(b)]) =
            (f, filters.as_slice())
            && a.property == b.property
            && a.op == FilterOp::OnOrAfter
            && b.op == FilterOp::OnOrBefore
            && a.value.is_some()
            && b.value.is_some()
        {
            return format!(
                "{} between {} and {}",
                self.property(&a.property),
                self.value(a),
                self.value(b)
            );
        }
        let words = filters
            .iter()
            .map(|f| self.filter(f, true))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>();
        if inside && words.len() > 1 {
            format!("({})", words.join(join))
        } else {
            words.join(join)
        }
    }

    fn group(&self, g: &Grouping) -> String {
        let mut out = format!("grouped by {}", self.property(&g.property));
        let date = self
            .schema
            .property(&g.property)
            .is_some_and(|d| is_date(&d.kind));
        if let (true, Some(unit)) = (date, g.date_unit) {
            let unit = UNITS
                .iter()
                .find(|(u, _)| *u == unit)
                .map_or("", |(_, n)| n);
            out.push_str(&format!(" by {unit}"));
        }
        // A group of days by what it's headed, a formula's as much as a date's.
        let days = !g.hidden.is_empty()
            && self
                .schema
                .property(&g.property)
                .is_some_and(|d| Kinds::new(self.ws, self.schema).of(d) == FilterKind::Date);
        let unit = g.date_unit.unwrap_or(DateUnit::Month);
        if !g.hidden.is_empty() {
            let hidden: Vec<String> = g
                .hidden
                .iter()
                .map(|k| {
                    if k.is_empty() {
                        "No value".to_owned()
                    } else if days {
                        date_group_label(k, unit).unwrap_or_else(|| k.clone())
                    } else {
                        self.named(&g.property, k)
                    }
                })
                .collect();
            out.push_str(&format!(", hiding {}", hidden.join(", ")));
        }
        if g.hide_empty {
            out.push_str(", leaving out empty groups");
        }
        out
    }
}

/// A view's filter, sorts, groups and calendar date in words, for query_database.
pub(crate) fn describe_view(ws: &Workspace, schema: &Schema, v: &View) -> String {
    let words = Words {
        ws,
        schema,
        people: OnceCell::new(),
    };
    let mut parts = Vec::new();
    if let Some(f) = &v.filter {
        let said = words.filter(f, false);
        if !said.is_empty() {
            parts.push(format!("filter: {said}"));
        }
    }
    if !v.sorts.is_empty() {
        let s: Vec<String> = v
            .sorts
            .iter()
            .map(|s| {
                format!(
                    "{}{}",
                    words.property(&s.property),
                    if s.descending { " descending" } else { "" }
                )
            })
            .collect();
        parts.push(format!("sorted by {}", s.join(", then ")));
    }
    if let Some(g) = &v.group {
        parts.push(words.group(g));
    }
    if let (Layout::Calendar, Some(d)) = (v.layout, &v.date_property) {
        parts.push(format!("placed by {}", words.property(d)));
    }
    parts.join("; ")
}

impl<N: Notes> Tools<'_, N> {
    /// The database `database` names, ready to change.
    async fn database(&self, database: &str) -> ToolResult<crate::tools::Located> {
        let at = self.locate(database).await?;
        self.may_write(&at.info, Some(&at.node))?;
        if !at.ws.is_database(at.node.id) {
            return Err(ToolError::Invalid("that page isn't a database".to_owned()));
        }
        Ok(at)
    }

    pub(crate) async fn add_property(&self, a: AddProperty) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let before = at.ws.version();
        let name = new_property(&mut at.ws, at.node.id, &a.property, &|ws, db, touches| {
            self.may_change_database(ws, db, touches)
        })?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "add_property",
            format!(
                "Added the property {} to {}",
                quote(&name),
                quote(&at.node.title)
            ),
        )
        .await
    }

    pub(crate) async fn update_property(&self, a: UpdateProperty) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let db = at.node.id;
        let schema = at.ws.schema(db)?;
        let old = property_def(&schema, &a.property)?.clone();
        let mut def = old.clone();
        if let Some(n) = a.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            if n != old.name
                && schema
                    .property_named(n)
                    .is_some_and(|p| p.id != old.id && p.name.eq_ignore_ascii_case(n))
            {
                return Err(ToolError::Invalid(format!(
                    "the database has a property {} already",
                    quote(n)
                )));
            }
            def.name = n.to_owned();
        }
        let retyping = a.kind.is_some()
            || a.number_format.is_some()
            || a.expression.is_some()
            || a.database_to_link.is_some()
            || a.single.is_some()
            || a.relation.is_some()
            || a.target.is_some()
            || a.function.is_some()
            || a.prefix.is_some();
        if retyping {
            if old.id == TITLE {
                return Err(ToolError::Invalid(
                    "the title property can only be renamed".to_owned(),
                ));
            }
            let type_name = a.kind.clone().unwrap_or_else(|| old.kind.name().to_owned());
            let parts = KindParts {
                number_format: a.number_format.as_deref(),
                expression: a.expression.as_deref(),
                database: a.database_to_link.as_deref(),
                single: a.single,
                relation: a.relation.as_deref(),
                target: a.target.as_deref(),
                function: a.function.as_deref(),
                prefix: a.prefix.as_deref(),
            };
            def.kind = kind(&at.ws, &schema, &type_name, &parts, Some(&old.kind))?;
            if matches!(def.kind, PropertyKind::Status) && def.options.is_empty() {
                def.options = default_status();
            }
            if matches!(old.kind, PropertyKind::Relation { mirror: true, .. })
                && def.kind != old.kind
            {
                return Err(ToolError::Invalid(
                    "this relation shows the other database's links; change it there".to_owned(),
                ));
            }
        }
        if def.kind != old.kind {
            if journal_column(&at.ws, db, &old.id) {
                return Err(ToolError::Invalid(
                    "the journal keeps its Date and Mood as they are".to_owned(),
                ));
            }
            self.may_change_database(&at.ws, db, Touches::Values)?;
            // Its other side goes with it.
            if let Some((other, twin)) = twin_of(&at.ws, &old)
                && twin_of(&at.ws, &def) != Some((other, twin))
            {
                self.may_change_database(&at.ws, other, Touches::Values)?;
            }
        }
        let status = matches!(def.kind, PropertyKind::Status);
        let editing_options = a.options.is_some()
            || a.add_options.is_some()
            || a.remove_options.is_some()
            || a.rename_options.is_some();
        if editing_options && !def.kind.has_options() {
            return Err(ToolError::Invalid(format!(
                "{} has no options (it's {})",
                quote(&def.name),
                def.kind.name()
            )));
        }
        if editing_options {
            self.may_change_database(&at.ws, db, Touches::Values)?;
        }
        if let Some(o) = &a.options {
            def.options = options(o, &def.options, status)?;
        }
        if let Some(renames) = &a.rename_options {
            for (from, to) in renames {
                let to = to.trim();
                let o = def
                    .options
                    .iter_mut()
                    .find(|o| o.name.eq_ignore_ascii_case(from.trim()))
                    .ok_or_else(|| {
                        ToolError::NotFound(format!(
                            "{} has no option {}",
                            quote(&def.name),
                            quote(from)
                        ))
                    })?;
                if to.is_empty() {
                    return Err(ToolError::Invalid("an option needs a name".to_owned()));
                }
                o.name = to.to_owned();
            }
        }
        if let Some(remove) = &a.remove_options {
            for r in remove {
                let n = def.options.len();
                def.options
                    .retain(|o| !o.name.eq_ignore_ascii_case(r.trim()));
                if def.options.len() == n {
                    return Err(ToolError::NotFound(format!(
                        "{} has no option {}",
                        quote(&def.name),
                        quote(r)
                    )));
                }
            }
        }
        if let Some(add) = &a.add_options {
            let start = def.options.len();
            let mut all: Vec<OptionSpec> = def
                .options
                .iter()
                .map(|o| OptionSpec::Full {
                    name: o.name.clone(),
                    color: Some(o.color.name().to_owned()),
                    group: o.group.map(|g| match g {
                        StatusGroup::ToDo => "to_do".to_owned(),
                        StatusGroup::InProgress => "in_progress".to_owned(),
                        StatusGroup::Complete => "complete".to_owned(),
                    }),
                })
                .collect();
            for (i, s) in add.iter().enumerate() {
                match s {
                    OptionSpec::Name(n) => all.push(OptionSpec::Full {
                        name: n.clone(),
                        color: Some(color(None, start + i).name().to_owned()),
                        group: None,
                    }),
                    full => all.push(full.clone()),
                }
            }
            def.options = options(&all, &def.options, status)?;
        }
        if let Some(d) = &a.description {
            def.description = Some(d.trim().to_owned()).filter(|d| !d.is_empty());
        }
        let before = at.ws.version();
        put_property(&mut at.ws, db, def.clone(), None, &|ws, db, touches| {
            self.may_change_database(ws, db, touches)
        })?;
        let what = if def.name != old.name {
            format!("{} (now {})", quote(&old.name), quote(&def.name))
        } else {
            quote(&old.name)
        };
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "update_property",
            format!("Changed the property {what} of {}", quote(&at.node.title)),
        )
        .await
    }

    pub(crate) async fn delete_property(&self, a: DeleteProperty) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let db = at.node.id;
        let schema = at.ws.schema(db)?;
        let def = property_def(&schema, &a.property)?.clone();
        if def.id == TITLE {
            return Err(ToolError::Invalid(
                "the title property can't be removed".to_owned(),
            ));
        }
        if journal_column(&at.ws, db, &def.id) {
            return Err(ToolError::Invalid(
                "the journal keeps its Date and Mood".to_owned(),
            ));
        }
        self.may_change_database(&at.ws, db, Touches::Values)?;
        let other = twin_of(&at.ws, &def);
        if let Some((database, _)) = &other {
            self.may_change_database(&at.ws, *database, Touches::Values)?;
        }
        let before = at.ws.version();
        if let Some((database, twin)) = other {
            at.ws.delete_property(database, &twin)?;
        }
        at.ws.delete_property(db, &def.id)?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "delete_property",
            format!(
                "Took the property {} out of {} (its values come back if this is undone)",
                quote(&def.name),
                quote(&at.node.title)
            ),
        )
        .await
    }

    pub(crate) async fn add_view(&self, a: AddView) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let db = at.node.id;
        let schema = at.ws.schema(db)?;
        let name = a.name.trim();
        if name.is_empty() {
            return Err(ToolError::Invalid("a view needs a name".to_owned()));
        }
        let mut v = View::new(short_id(), name, layout(&a.layout)?);
        v.position = schema.views.iter().map(|v| v.position).fold(0.0, f64::max) + 1.0;
        v.filter = match &a.filter {
            Some(f) => filter(&at.ws, &schema, f)?,
            None => None,
        };
        v.sorts = sorts(&schema, a.sorts.as_deref().unwrap_or_default())?;
        if let Some(d) = &a.date_property {
            v.date_property = Some(date_property(&schema, d)?);
        }
        match &a.group_by {
            Some(g) => v.group = Some(grouping(&schema, g, a.date_unit.as_deref(), None)?),
            None if a.date_unit.is_some() => {
                return Err(ToolError::Invalid(
                    "date_unit is for a view grouped by a date: say group_by".to_owned(),
                ));
            }
            None => {}
        }
        board_grouping(&schema, &mut v)?;
        calendar_date(&schema, &mut v)?;
        group_options(
            &at.ws,
            &schema,
            &mut v,
            a.hide_empty_groups,
            a.hidden_groups.as_deref(),
        )?;
        v.properties = match &a.properties {
            Some(names) => shown(&schema, names, &[])?,
            None => schema
                .properties
                .iter()
                .map(|p| ViewProperty {
                    id: p.id.clone(),
                    width: None,
                    wrap: None,
                })
                .collect(),
        };
        v.wrap = a.wrap.unwrap_or(false);
        let before = at.ws.version();
        at.ws.put_view(db, &v)?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "add_view",
            format!(
                "Added the view {} to {}",
                quote(name),
                quote(&at.node.title)
            ),
        )
        .await
    }

    pub(crate) async fn update_view(&self, a: UpdateView) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let db = at.node.id;
        let schema = at.ws.schema(db)?;
        let mut v = find_view(&schema, &a.view)?;
        let old_name = v.name.clone();
        if let Some(n) = a.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            v.name = n.to_owned();
        }
        if let Some(l) = &a.layout {
            v.layout = layout(l)?;
        }
        match &a.filter {
            Some(Some(f)) => v.filter = filter(&at.ws, &schema, f)?,
            Some(None) => v.filter = None,
            None => {}
        }
        if let Some(s) = &a.sorts {
            v.sorts = sorts(&schema, s)?;
        }
        match &a.group_by {
            Some(Some(g)) => {
                v.group = Some(grouping(
                    &schema,
                    g,
                    a.date_unit.as_deref(),
                    v.group.as_ref(),
                )?);
            }
            // The engine groups a board that keeps no grouping by its status anyway: taken as
            // asked, the board would stay grouped and the agent be told it wasn't.
            Some(None) if v.layout == Layout::Board => {
                return Err(ToolError::Invalid(
                    "a board always groups its rows: name the property to group by, or change \
                     the layout"
                        .to_owned(),
                ));
            }
            Some(None) => v.group = None,
            None => {}
        }
        if let Some(d) = &a.date_property {
            v.date_property = Some(date_property(&schema, d)?);
        }
        // Each only where this call touches what it checks: a board the person left without
        // groups can still be renamed or filtered, and a calendar they left without a date can
        // still be grouped.
        if a.layout.is_some() || a.group_by.is_some() {
            board_grouping(&schema, &mut v)?;
        }
        if a.layout.is_some() || a.date_property.is_some() {
            calendar_date(&schema, &mut v)?;
        }
        // A new grouping took the unit as it was made. Otherwise it goes on the grouping the
        // view has after this call, so one that `group_by: null` just took away refuses it.
        if let (Some(u), false) = (&a.date_unit, matches!(a.group_by, Some(Some(_)))) {
            let Some(g) = v.group.as_mut() else {
                return Err(ToolError::Invalid(
                    "date_unit is for a view grouped by a date: say group_by".to_owned(),
                ));
            };
            set_date_unit(&schema, g, u)?;
        }
        group_options(
            &at.ws,
            &schema,
            &mut v,
            a.hide_empty_groups,
            a.hidden_groups.as_deref(),
        )?;
        if let Some(p) = &a.properties {
            v.properties = shown(&schema, p, &v.properties)?;
        }
        if let Some(w) = a.wrap {
            v.wrap = w;
        }
        let before = at.ws.version();
        at.ws.put_view(db, &v)?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "update_view",
            format!(
                "Changed the view {} of {}",
                quote(&old_name),
                quote(&at.node.title)
            ),
        )
        .await
    }

    pub(crate) async fn delete_view(&self, a: DeleteView) -> ToolResult<String> {
        let mut at = self.database(&a.database).await?;
        let db = at.node.id;
        let schema = at.ws.schema(db)?;
        let v = find_view(&schema, &a.view)?;
        if schema.views.len() <= 1 {
            return Err(ToolError::Invalid(
                "a database keeps at least one view".to_owned(),
            ));
        }
        let before = at.ws.version();
        at.ws.delete_view(db, &v.id)?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "delete_view",
            format!(
                "Took the view {} out of {}",
                quote(&v.name),
                quote(&at.node.title)
            ),
        )
        .await
    }

    pub(crate) async fn delete_row(&self, a: DeleteRow) -> ToolResult<String> {
        self.may_trash()?;
        let mut at = self.locate(&a.row).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let Some(db) = at.ws.database_of(at.node.id) else {
            return Err(ToolError::Invalid(
                "that page isn't a row of a database (delete_page moves a page to the trash)"
                    .to_owned(),
            ));
        };
        let (before, shown) = (at.ws.version(), at.ws.pages()?);
        at.ws.trash_page(at.node.id, crate::tools::now_ms())?;
        self.may_change_shown(&shown, &at.ws)?;
        let db_title = at.ws.title(db)?;
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "delete_row",
            format!(
                "Moved the row {} of {} to the trash",
                quote(&at.node.title),
                quote(&db_title)
            ),
        )
        .await
    }

    pub(crate) async fn set_row_value(&self, a: SetRowValue) -> ToolResult<String> {
        let mut values = BTreeMap::new();
        values.insert(a.property.clone(), a.value.clone());
        self.update_row(crate::databases::UpdateRow { row: a.row, values })
            .await
    }
}

/// Adds `specs` to a new database, as create_database takes them.
pub(crate) fn add_properties(
    ws: &mut Workspace,
    db: PageId,
    specs: &[PropertySpec],
    may: &MayChange<'_>,
) -> ToolResult<()> {
    for s in specs {
        new_property(ws, db, s, may)?;
    }
    Ok(())
}
