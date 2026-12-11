// SPDX-License-Identifier: AGPL-3.0-or-later

//! A database's shape, as a person changes it in the app: its properties (adding, renaming,
//! retyping, their options, taking them out) and its views (layout, filter, sorts, groups, which
//! properties show); and rows one at a time (one value, or the row to the trash).

use std::collections::BTreeMap;

use drusite_crdt::Workspace;
use drusite_db::compute::Types;
use drusite_model::PageId;
use drusite_model::database::{
    Color, DateUnit, Filter, FilterCondition, FilterOp, FilterValue, Grouping, Layout,
    NumberFormat, PropertyDef, PropertyKind, RelativeDay, RollupFunction, Schema, SelectOption,
    StatusGroup, TITLE, View, ViewProperty, ViewSort, short_id,
};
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

/// One condition of a view's filter.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(crate) struct ConditionSpec {
    /// The property, by name.
    pub(crate) property: String,
    /// equals, not_equals, contains, not_contains, starts_with, ends_with, is_empty,
    /// is_not_empty, greater, less, greater_or_equal, less_or_equal, before, after,
    /// on_or_before, on_or_after, past_week, past_month, past_year, next_week, next_month,
    /// next_year, this_week.
    pub(crate) op: String,
    /// What it compares with, as text: an option's name, a number, true/false, a date
    /// (YYYY-MM-DD, or today, tomorrow, yesterday, one_week_ago, one_week_from_now…), a row's
    /// page ID. Left out for the operators that take nothing.
    pub(crate) value: Option<String>,
}

/// A view's filter: conditions that must all hold, or any one of them.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub(crate) struct FilterSpec {
    /// "all" (if left out) or "any".
    #[serde(rename = "match")]
    pub(crate) mode: Option<String>,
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
    /// For grouping by a date: day, week, month or year.
    pub(crate) date_unit: Option<String>,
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
    pub(crate) layout: Option<String>,
    /// A new filter; null takes the filter away.
    #[serde(default, deserialize_with = "present")]
    pub(crate) filter: Option<Option<FilterSpec>>,
    /// New sorts; an empty list takes them away.
    pub(crate) sorts: Option<Vec<SortSpec>>,
    /// A property to group by; null stops grouping.
    #[serde(default, deserialize_with = "present")]
    pub(crate) group_by: Option<Option<String>>,
    pub(crate) date_unit: Option<String>,
    pub(crate) date_property: Option<String>,
    pub(crate) properties: Option<Vec<String>>,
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

/// Writes `def` into `db`'s schema as the app does: a new two-way relation gets its twin on the
/// other database, and a new property shows in every view.
pub(crate) fn put_property(
    ws: &mut Workspace,
    db: PageId,
    mut def: PropertyDef,
    related_name: Option<&str>,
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
    put_property(ws, db, def, related)?;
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
    let is_journal = ws.settings().unwrap_or_default().into_iter().any(|(k, v)| {
        k == "journal.parent" && v == drusite_crdt::SettingValue::Text(db.to_string())
    });
    is_journal
        && (prop == drusite_model::journal::DATE_COLUMN
            || prop == drusite_model::journal::MOOD_COLUMN)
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

fn filter_op(s: &str) -> ToolResult<FilterOp> {
    use FilterOp as F;
    one_of(
        "filter operator",
        s,
        &[
            (F::Equals, "equals"),
            (F::NotEquals, "not_equals"),
            (F::Contains, "contains"),
            (F::NotContains, "not_contains"),
            (F::StartsWith, "starts_with"),
            (F::EndsWith, "ends_with"),
            (F::IsEmpty, "is_empty"),
            (F::IsNotEmpty, "is_not_empty"),
            (F::Greater, "greater"),
            (F::Less, "less"),
            (F::GreaterOrEqual, "greater_or_equal"),
            (F::LessOrEqual, "less_or_equal"),
            (F::Before, "before"),
            (F::After, "after"),
            (F::OnOrBefore, "on_or_before"),
            (F::OnOrAfter, "on_or_after"),
            (F::PastWeek, "past_week"),
            (F::PastMonth, "past_month"),
            (F::PastYear, "past_year"),
            (F::NextWeek, "next_week"),
            (F::NextMonth, "next_month"),
            (F::NextYear, "next_year"),
            (F::ThisWeek, "this_week"),
        ],
    )
}

fn relative_day(s: &str) -> Option<RelativeDay> {
    use RelativeDay as R;
    one_of(
        "day",
        s,
        &[
            (R::Today, "today"),
            (R::Tomorrow, "tomorrow"),
            (R::Yesterday, "yesterday"),
            (R::OneWeekAgo, "one_week_ago"),
            (R::OneWeekFromNow, "one_week_from_now"),
            (R::OneMonthAgo, "one_month_ago"),
            (R::OneMonthFromNow, "one_month_from_now"),
        ],
    )
    .ok()
}

fn filter_value(def: &PropertyDef, s: &str) -> ToolResult<FilterValue> {
    let t = s.trim();
    Ok(match &def.kind {
        PropertyKind::Select | PropertyKind::MultiSelect | PropertyKind::Status => {
            let o = def
                .options
                .iter()
                .find(|o| o.name.eq_ignore_ascii_case(t))
                .ok_or_else(|| {
                    ToolError::Invalid(format!(
                        "{} has no option {}: its options are {}",
                        quote(&def.name),
                        quote(t),
                        def.options
                            .iter()
                            .map(|o| o.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
            FilterValue::Id(o.id.clone())
        }
        PropertyKind::Checkbox => FilterValue::Checkbox(matches!(t, "true" | "yes" | "checked")),
        PropertyKind::Number { .. } | PropertyKind::UniqueId { .. } => FilterValue::Number(
            t.parse()
                .map_err(|_| ToolError::Invalid(format!("{} isn't a number", quote(t))))?,
        ),
        PropertyKind::Date | PropertyKind::CreatedTime | PropertyKind::EditedTime => {
            match relative_day(t) {
                Some(r) => FilterValue::Relative(r),
                None => FilterValue::Date(t.parse().map_err(|_| {
                    ToolError::Invalid(format!(
                        "{} isn't a date (YYYY-MM-DD, today, tomorrow…)",
                        quote(t)
                    ))
                })?),
            }
        }
        PropertyKind::Relation { .. } => FilterValue::Id(page_id(t)?.to_string()),
        _ => FilterValue::Text(t.to_owned()),
    })
}

fn filter(schema: &Schema, spec: &FilterSpec) -> ToolResult<Option<Filter>> {
    let mut conditions = Vec::new();
    for c in &spec.conditions {
        let def = property_def(schema, &c.property)?;
        let op = filter_op(&c.op)?;
        let value = match &c.value {
            Some(v) if !v.trim().is_empty() => Some(filter_value(def, v)?),
            _ => None,
        };
        conditions.push(Filter::Condition(FilterCondition {
            property: def.id.clone(),
            op,
            value,
        }));
    }
    if conditions.is_empty() {
        return Ok(None);
    }
    let any = spec
        .mode
        .as_deref()
        .is_some_and(|m| norm(m) == "any" || norm(m) == "or");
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
    specs
        .iter()
        .map(|s| {
            Ok(ViewSort {
                property: property_def(schema, &s.property)?.id.clone(),
                descending: s.descending,
            })
        })
        .collect()
}

fn date_unit(s: &str) -> ToolResult<DateUnit> {
    one_of(
        "date unit",
        s,
        &[
            (DateUnit::Day, "day"),
            (DateUnit::Week, "week"),
            (DateUnit::Month, "month"),
            (DateUnit::Year, "year"),
        ],
    )
}

fn grouping(schema: &Schema, by: &str, unit: Option<&str>) -> ToolResult<Grouping> {
    let def = property_def(schema, by)?;
    let date = matches!(
        def.kind,
        PropertyKind::Date | PropertyKind::CreatedTime | PropertyKind::EditedTime
    );
    Ok(Grouping {
        property: def.id.clone(),
        hidden: Vec::new(),
        hide_empty: false,
        date_unit: match unit {
            Some(u) => Some(date_unit(u)?),
            None if date => Some(DateUnit::Month),
            None => None,
        },
    })
}

fn shown(schema: &Schema, names: &[String]) -> ToolResult<Vec<ViewProperty>> {
    let mut out: Vec<ViewProperty> = Vec::new();
    // The title always shows first, as in the app.
    out.push(ViewProperty {
        id: TITLE.to_owned(),
        width: None,
        wrap: None,
    });
    for n in names {
        let id = property_def(schema, n)?.id.clone();
        if !out.iter().any(|p| p.id == id) {
            out.push(ViewProperty {
                id,
                width: None,
                wrap: None,
            });
        }
    }
    Ok(out)
}

/// A view's filter, sorts and groups in words, for query_database.
pub(crate) fn describe_view(schema: &Schema, v: &View) -> String {
    let name = |id: &str| {
        schema
            .property(id)
            .map_or_else(|| id.to_owned(), |p| p.name.clone())
    };
    let mut parts = Vec::new();
    if let Some(f) = &v.filter {
        let (join, list) = match f {
            Filter::And { filters } => (" and ", filters.clone()),
            Filter::Or { filters } => (" or ", filters.clone()),
            c @ Filter::Condition(_) => (" and ", vec![c.clone()]),
        };
        let words: Vec<String> = list
            .iter()
            .map(|f| match f {
                Filter::Condition(c) => {
                    let value = match &c.value {
                        Some(FilterValue::Id(id)) => schema
                            .property(&c.property)
                            .and_then(|p| p.options.iter().find(|o| o.id == *id))
                            .map_or_else(|| id.clone(), |o| o.name.clone()),
                        Some(FilterValue::Text(t)) => t.clone(),
                        Some(FilterValue::Number(n)) => n.to_string(),
                        Some(FilterValue::Checkbox(b)) => b.to_string(),
                        Some(FilterValue::Date(d)) => d.to_string(),
                        Some(FilterValue::Relative(r)) => serde_name(r),
                        None => String::new(),
                    };
                    format!("{} {} {value}", name(&c.property), serde_name(&c.op))
                        .trim()
                        .to_owned()
                }
                _ => "(a nested group)".to_owned(),
            })
            .collect();
        parts.push(format!("filter: {}", words.join(join)));
    }
    if !v.sorts.is_empty() {
        let s: Vec<String> = v
            .sorts
            .iter()
            .map(|s| {
                format!(
                    "{}{}",
                    name(&s.property),
                    if s.descending { " descending" } else { "" }
                )
            })
            .collect();
        parts.push(format!("sorted by {}", s.join(", then ")));
    }
    if let Some(g) = &v.group {
        parts.push(format!("grouped by {}", name(&g.property)));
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
        let name = new_property(&mut at.ws, at.node.id, &a.property)?;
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
        put_property(&mut at.ws, db, def.clone(), None)?;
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
        let before = at.ws.version();
        if let PropertyKind::Relation {
            database,
            twin: Some(twin),
            ..
        } = &def.kind
            && at.ws.is_database(*database)
        {
            at.ws.delete_property(*database, twin)?;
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
            Some(f) => filter(&schema, f)?,
            None => None,
        };
        v.sorts = sorts(&schema, a.sorts.as_deref().unwrap_or_default())?;
        v.group = match &a.group_by {
            Some(g) => Some(grouping(&schema, g, a.date_unit.as_deref())?),
            None if v.layout == Layout::Board => schema
                .properties
                .iter()
                .find(|p| matches!(p.kind, PropertyKind::Status))
                .or_else(|| {
                    schema
                        .properties
                        .iter()
                        .find(|p| matches!(p.kind, PropertyKind::Select))
                })
                .map(|p| Grouping {
                    property: p.id.clone(),
                    hidden: Vec::new(),
                    hide_empty: false,
                    date_unit: None,
                }),
            None => None,
        };
        if v.layout == Layout::Board && v.group.is_none() {
            return Err(ToolError::Invalid(
                "a board groups its rows: say which property (group_by)".to_owned(),
            ));
        }
        v.date_property = match &a.date_property {
            Some(d) => Some(property_def(&schema, d)?.id.clone()),
            None if v.layout == Layout::Calendar => schema
                .properties
                .iter()
                .find(|p| matches!(p.kind, PropertyKind::Date))
                .map(|p| p.id.clone()),
            None => None,
        };
        if v.layout == Layout::Calendar && v.date_property.is_none() {
            return Err(ToolError::Invalid(
                "a calendar needs a date property; add one first (add_property)".to_owned(),
            ));
        }
        v.properties = match &a.properties {
            Some(names) => shown(&schema, names)?,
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
            Some(Some(f)) => v.filter = filter(&schema, f)?,
            Some(None) => v.filter = None,
            None => {}
        }
        if let Some(s) = &a.sorts {
            v.sorts = sorts(&schema, s)?;
        }
        match &a.group_by {
            Some(Some(g)) => v.group = Some(grouping(&schema, g, a.date_unit.as_deref())?),
            Some(None) => v.group = None,
            None => {
                if let (Some(u), Some(g)) = (&a.date_unit, v.group.as_mut()) {
                    g.date_unit = Some(date_unit(u)?);
                }
            }
        }
        if v.layout == Layout::Board && v.group.is_none() {
            return Err(ToolError::Invalid(
                "a board groups its rows: say which property (group_by)".to_owned(),
            ));
        }
        if let Some(d) = &a.date_property {
            v.date_property = Some(property_def(&schema, d)?.id.clone());
        }
        if let Some(p) = &a.properties {
            v.properties = shown(&schema, p)?;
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
        let before = at.ws.version();
        at.ws.trash_page(at.node.id, crate::tools::now_ms())?;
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
) -> ToolResult<()> {
    for s in specs {
        new_property(ws, db, s)?;
    }
    Ok(())
}
