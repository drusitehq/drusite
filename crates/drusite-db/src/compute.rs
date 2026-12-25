// SPDX-License-Identifier: AGPL-3.0-or-later

//! Computing what a database shows: every cell of every row, formulas, rollups and the far
//! side of two-way relations included, then a view's filter, sorts and groups.
//!
//! Nothing computed is stored: it is worked out from the workspace document when a view is
//! shown, so it can never disagree with the values it comes from, on any device.

use std::cell::{Cell as Count, RefCell};
use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use drusite_crdt::{RowData, Workspace};
use drusite_formula::{self as formula, Budget, Expr, PageRef, Value as F};
use drusite_model::database::{
    Color, DateTime, DateUnit, DateValue, Filter, FilterCondition, FilterOp, FilterValue, Grouping,
    Layout, Person, PropertyDef, PropertyKind, RelativeDay, RollupFunction, Schema, Value, View,
};
use drusite_model::{Day, PageId};
use serde::{Deserialize, Serialize};
use specta::Type;

/// One cell, ready to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    pub property: String,
    /// The stored value, for a property that stores one (and the far side of a relation).
    pub value: Option<Value>,
    /// The computed value, for a formula, rollup, created or edited property.
    pub computed: Option<F>,
    /// The pages a relation links to, with their titles.
    pub pages: Vec<PageRef>,
    /// What the cell shows, as text.
    pub text: String,
    /// Why a formula couldn't be computed, when it couldn't.
    pub error: Option<String>,
}

/// A row, ready to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RowView {
    pub id: PageId,
    pub title: String,
    /// One per property, in schema order.
    pub cells: Vec<Cell>,
}

/// A group of rows: a board's column, a section of a grouped table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RowGroup {
    /// What its rows have: an option's ID, a person's ID, `"true"`; `""` for none.
    pub key: String,
    pub label: String,
    pub color: Color,
    /// The value a row dropped into this group gets; none for the empty group.
    pub value: Option<Value>,
    pub rows: Vec<RowView>,
    /// Hidden by the view (still listed, so the UI can offer to show it).
    pub hidden: bool,
}

/// What a view shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ViewResult {
    pub schema: Schema,
    pub view: View,
    /// One group, keyed `""`, when the view isn't grouped.
    pub groups: Vec<RowGroup>,
    /// Rows the filter let through.
    pub shown: u32,
    /// Rows in the database.
    pub total: u32,
}

/// For each row, the rows that link to it through one relation.
type Links = HashMap<PageId, Vec<PageId>>;

/// One database, loaded for a computation.
pub struct Loaded {
    schema: Schema,
    rows: Vec<PageId>,
    data: HashMap<PageId, RowData>,
    titles: HashMap<PageId, String>,
    /// The formulas read so far, by property.
    formulas: RefCell<HashMap<String, Rc<Result<Expr, String>>>>,
}

/// One computation over the workspace: it loads the databases it needs once, and remembers each
/// computed cell.
impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded")
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Db<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Db")
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// The time now in UTC, for computations without a person's clock (agents).
pub fn utc_now() -> DateTime {
    let now = time::OffsetDateTime::now_utc();
    let day = Day::new(now.year(), now.month().into(), now.day()).unwrap_or_else(|| {
        Day::new(1970, 1, 1).unwrap_or_else(|| unreachable!("1970-01-01 is a day"))
    });
    DateTime {
        day,
        minutes: Some(u16::from(now.hour()) * 60 + u16::from(now.minute())),
    }
}

/// One computation over a workspace.
pub struct Db<'a> {
    ws: &'a Workspace,
    loaded: RefCell<HashMap<PageId, Rc<Loaded>>>,
    memo: RefCell<HashMap<(PageId, String), Result<F, String>>>,
    busy: RefCell<HashSet<(PageId, String)>>,
    /// `twin` index: (database, property) → row → the rows that link to it.
    back: RefCell<HashMap<(PageId, String), Rc<Links>>>,
    pub now: DateTime,
    pub utc_offset: i32,
    /// The day weeks start on, as the workspace's settings have it: 0 Sunday to 6 Saturday.
    week_start: u8,
    /// Who is looking, when the device is signed in: the person a filter's "Me" is.
    me: Option<Person>,
    /// What the formulas and rollups may cost together.
    budget: Budget,
    /// The bytes of rows and cells there is still room for. A few long titles and options, each
    /// named by thousands of rows, would otherwise fill any memory.
    room: Count<u64>,
    /// Whether they ran out, so that what was computed isn't all there is.
    full: Count<bool>,
}

/// The bytes of rows and cells one computation may hold: on a device, and on a server many share.
const ROOM: u64 = 1 << 30;
const SERVER_ROOM: u64 = 256 << 20;
/// A server's limits for the formulas of one computation: some seconds, and a part of its memory.
const SERVER_STEPS: u64 = 100_000_000;
const SERVER_BYTES: u64 = 96 << 20;
/// The bytes one cell's rollup, or its list of pages or options, may come to.
const LIST_BYTES: u64 = 64 << 20;
/// Why a cell with more than that shows nothing.
const TOO_LONG: &str = "too much to show in one cell";
/// Why a cell shows nothing once the formulas have used what they may.
const TOO_MUCH: &str = "the formulas here make too much text to compute together";
/// The longest error a cell shows, in characters: some quote what they couldn't read.
const ERROR_CHARS: usize = 300;

/// The ID a person filter holds for "Me": whoever is looking at the view.
pub const ME: &str = "me";

/// The workspace setting for the day weeks start on (the journal's, read by `drusite_core` under
/// the same name): "this week" and groups by week follow it.
const WEEK_START_SETTING: &str = "weekStart";

/// When a page was made, from its ID (a UUIDv7 holds its creation time).
pub fn id_time(id: PageId) -> i64 {
    id.as_uuid().get_timestamp().map_or(0, |t| {
        let (s, n) = t.to_unix();
        i64::try_from(s).unwrap_or(0) * 1000 + i64::from(n / 1_000_000)
    })
}

fn local(ms: i64, offset: i32) -> DateTime {
    let secs = ms.div_euclid(1000) + i64::from(offset) * 60;
    let t =
        time::OffsetDateTime::from_unix_timestamp(secs).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let day = Day::new(t.year(), t.month().into(), t.day()).unwrap_or_else(|| {
        Day::new(1970, 1, 1).unwrap_or_else(|| unreachable!("1970-01-01 is a day"))
    });
    DateTime {
        day,
        minutes: Some(u16::from(t.hour()) * 60 + u16::from(t.minute())),
    }
}

impl<'a> Db<'a> {
    pub fn new(ws: &'a Workspace, now: DateTime, utc_offset: i32) -> Self {
        Self {
            ws,
            loaded: RefCell::default(),
            memo: RefCell::default(),
            busy: RefCell::default(),
            back: RefCell::default(),
            now,
            utc_offset,
            week_start: week_start(ws),
            me: None,
            budget: Budget::default(),
            room: Count::new(ROOM),
            full: Count::new(false),
        }
    }

    /// Keeps the computation within what one request or one indexed document may take of a
    /// server that others are using too.
    #[must_use]
    pub fn on_server(mut self) -> Self {
        self.budget = Budget::new(SERVER_STEPS, SERVER_BYTES);
        self.room = Count::new(SERVER_ROOM);
        self
    }

    /// Whether the rows came to more than one computation may hold, and some were left out.
    pub fn is_full(&self) -> bool {
        self.full.get()
    }

    /// Counts `bytes` of rows; false once there's no room for them.
    fn take(&self, bytes: u64) -> bool {
        match self.room.get().checked_sub(bytes) {
            Some(left) if !self.full.get() => {
                self.room.set(left);
                true
            }
            _ => {
                self.full.set(true);
                false
            }
        }
    }

    /// Texts with `, ` between them, as far as there's room for them.
    fn joined(&self, texts: impl Iterator<Item = String>) -> String {
        let mut out = String::new();
        for (i, t) in texts.enumerate() {
            if (out.len() + t.len()) as u64 > self.room.get().min(LIST_BYTES) {
                break;
            }
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&t);
        }
        out
    }

    /// Says who is looking, for the filters that ask for "Me".
    #[must_use]
    pub fn seen_by(mut self, me: Option<Person>) -> Self {
        self.me = me;
        self
    }

    /// When `row` was made and last edited, in Unix milliseconds.
    fn times(&self, row: PageId, l: &Loaded) -> (i64, i64) {
        let data = l.data.get(&row);
        let created = data.and_then(|d| d.created).unwrap_or_else(|| id_time(row));
        (created, data.and_then(|d| d.edited).unwrap_or(created))
    }

    fn load(&self, db: PageId) -> Option<Rc<Loaded>> {
        if let Some(l) = self.loaded.borrow().get(&db) {
            return Some(l.clone());
        }
        let schema = self.ws.schema(db).ok()?;
        let rows = self.ws.rows(db).ok()?;
        let mut data = HashMap::new();
        let mut titles = HashMap::new();
        for &r in &rows {
            data.insert(r, self.ws.row(r, &schema).unwrap_or_default());
            titles.insert(r, self.ws.title(r).unwrap_or_default());
        }
        let l = Rc::new(Loaded {
            schema,
            rows,
            data,
            titles,
            formulas: RefCell::default(),
        });
        self.loaded.borrow_mut().insert(db, l.clone());
        Some(l)
    }

    pub fn schema(&self, db: PageId) -> Option<Schema> {
        self.load(db).map(|l| l.schema.clone())
    }

    fn title_of(&self, page: PageId) -> String {
        if let Some(db) = self.ws.database_of(page)
            && let Some(l) = self.load(db)
            && let Some(t) = l.titles.get(&page)
        {
            return t.clone();
        }
        self.ws.title(page).unwrap_or_default()
    }

    fn page_ref(&self, page: PageId) -> PageRef {
        PageRef {
            id: page,
            title: self.title_of(page),
        }
    }

    /// The rows of `db` whose `prop` links to each row: the far side of a two-way relation.
    fn backlinks(&self, db: PageId, prop: &str) -> Rc<HashMap<PageId, Vec<PageId>>> {
        let key = (db, prop.to_owned());
        if let Some(b) = self.back.borrow().get(&key) {
            return b.clone();
        }
        let mut map: HashMap<PageId, Vec<PageId>> = HashMap::new();
        if let Some(l) = self.load(db) {
            for r in &l.rows {
                if let Some(Value::Relation(targets)) =
                    l.data.get(r).and_then(|d| d.values.get(prop))
                {
                    for t in targets {
                        map.entry(*t).or_default().push(*r);
                    }
                }
            }
        }
        let map = Rc::new(map);
        self.back.borrow_mut().insert(key, map.clone());
        map
    }

    /// The rows of `db` whose `prop` links to `row`.
    pub fn far_side(&self, row: PageId, db: PageId, prop: &str) -> Vec<PageId> {
        self.backlinks(db, prop)
            .get(&row)
            .cloned()
            .unwrap_or_default()
    }

    /// The stored value of `prop` on `row`, the far side of a mirrored relation included.
    fn stored(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Option<Value> {
        if let PropertyKind::Relation {
            database,
            twin: Some(twin),
            mirror: true,
            ..
        } = &def.kind
        {
            let links = self.backlinks(*database, twin);
            return links
                .get(&row)
                .filter(|v| !v.is_empty())
                .map(|v| Value::Relation(v.clone()));
        }
        if matches!(def.kind, PropertyKind::Title) {
            return Some(Value::Text(l.titles.get(&row).cloned().unwrap_or_default()));
        }
        l.data
            .get(&row)
            .and_then(|d| d.values.get(&def.id))
            .cloned()
    }

    /// `prop` of `row`, as a formula sees it.
    fn formula_value(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Result<F, String> {
        let data = l.data.get(&row);
        let option_name = |id: &str| {
            def.options
                .iter()
                .find(|o| o.id == id)
                .map_or_else(String::new, |o| o.name.clone())
        };
        Ok(match &def.kind {
            PropertyKind::Formula { .. } | PropertyKind::Rollup { .. } => {
                return self.computed(row, def, l);
            }
            PropertyKind::CreatedTime => F::Date(DateValue {
                start: local(self.times(row, l).0, self.utc_offset),
                end: None,
            }),
            PropertyKind::EditedTime => F::Date(DateValue {
                start: local(self.times(row, l).1, self.utc_offset),
                end: None,
            }),
            PropertyKind::CreatedBy => person(data.and_then(|d| d.created_by.clone())),
            PropertyKind::EditedBy => person(data.and_then(|d| d.edited_by.clone())),
            PropertyKind::Checkbox => F::Bool(matches!(
                self.stored(row, def, l),
                Some(Value::Checkbox(true))
            )),
            PropertyKind::MultiSelect
            | PropertyKind::Relation { .. }
            | PropertyKind::People
            | PropertyKind::Files => match self.stored(row, def, l) {
                Some(Value::MultiSelect(ids)) => {
                    listed(ids.iter().map(|i| F::Text(option_name(i))))?
                }
                Some(Value::Relation(pages)) => {
                    listed(pages.iter().map(|p| F::Page(self.page_ref(*p))))?
                }
                Some(Value::People(people)) => F::List(people.into_iter().map(F::Person).collect()),
                Some(Value::Files(files)) => {
                    F::List(files.into_iter().map(|f| F::Text(f.name)).collect())
                }
                _ => F::List(Vec::new()),
            },
            _ => match self.stored(row, def, l) {
                None => F::Empty,
                Some(Value::Text(s) | Value::Url(s) | Value::Email(s) | Value::Phone(s)) => {
                    if s.is_empty() { F::Empty } else { F::Text(s) }
                }
                Some(Value::Number(n)) => F::Number(n),
                Some(Value::Select(id) | Value::Status(id)) => F::Text(option_name(&id)),
                Some(Value::Date(d)) => F::Date(d),
                Some(Value::Checkbox(b)) => F::Bool(b),
                Some(Value::UniqueId(n)) => F::Number(f64::from(n)),
                Some(_) => F::Empty,
            },
        })
    }

    /// A formula's or rollup's value on `row`, computed once.
    fn computed(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Result<F, String> {
        let key = (row, def.id.clone());
        if let Some(v) = self.memo.borrow().get(&key) {
            return v.clone();
        }
        // What a memory of it takes: the key, and the value here, in its cell and as text.
        let kept = |v: &Result<F, String>| {
            let value = v.as_ref().map_or(ERROR_CHARS as u64, F::bytes);
            (size_of::<(PageId, String)>() + def.id.len()) as u64 + 3 * value
        };
        let short = |e: String| match e.char_indices().nth(ERROR_CHARS) {
            Some((at, _)) => format!("{}…", &e[..at]),
            None => e,
        };
        if !self.busy.borrow_mut().insert(key.clone()) {
            return Err(short(format!("“{}” depends on itself", def.name)));
        }
        let out = self.compute(row, def, l).map_err(short);
        self.busy.borrow_mut().remove(&key);
        if !self.budget.hold(kept(&out)) {
            return Err(TOO_MUCH.into());
        }
        self.memo.borrow_mut().insert(key, out.clone());
        out
    }

    fn compute(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Result<F, String> {
        let _nested = self.budget.hop().map_err(|e| e.message)?;
        match &def.kind {
            PropertyKind::Formula { expression } => {
                let known = l.formulas.borrow().get(&def.id).cloned();
                let read = known.unwrap_or_else(|| {
                    let read = Rc::new(formula::parse(expression).map_err(|e| e.message));
                    l.formulas.borrow_mut().insert(def.id.clone(), read.clone());
                    read
                });
                let expr = read.as_ref().as_ref().map_err(Clone::clone)?;
                formula::eval_within(expr, &RowCtx { db: self, row, l }, &self.budget)
                    .map_err(|e| e.message)
            }
            PropertyKind::Rollup {
                relation,
                target,
                function,
            } => self.rollup(row, l, relation, target, *function),
            _ => Ok(F::Empty),
        }
    }

    fn rollup(
        &self,
        row: PageId,
        l: &Loaded,
        relation: &str,
        target: &str,
        function: RollupFunction,
    ) -> Result<F, String> {
        let Some(rel) = l.schema.property(relation) else {
            return Err("the rollup's relation is gone".into());
        };
        let PropertyKind::Relation { database, .. } = &rel.kind else {
            return Err("a rollup needs a relation".into());
        };
        let pages = match self.stored(row, rel, l) {
            Some(Value::Relation(p)) => p,
            _ => Vec::new(),
        };
        let Some(other) = self.load(*database) else {
            return Err("the related database is gone".into());
        };
        let Some(tdef) = other.schema.property(target).cloned() else {
            return Err("the rolled-up property is gone".into());
        };
        // A rollup of rollups multiplies: each is counted while it's put together.
        let mut values = Vec::new();
        let mut held = 0;
        let mut fits = true;
        for p in &pages {
            let v = self.formula_value(*p, &tdef, &other).unwrap_or(F::Empty);
            let bytes = v.bytes();
            fits = held + bytes <= LIST_BYTES
                && self.budget.step(1 + bytes / 64)
                && self.budget.hold(bytes);
            if !fits {
                break;
            }
            held += bytes;
            values.push(v);
        }
        let out = fits.then(|| roll(function, &values));
        self.budget.back(held);
        out.ok_or_else(|| TOO_LONG.into())
    }

    /// Every cell of `row`.
    fn row_view(&self, row: PageId, l: &Loaded) -> RowView {
        self.take(row_bytes(&l.titles, row));
        let cells = l
            .schema
            .properties
            .iter()
            .map_while(|def| (!self.is_full()).then(|| self.cell(row, def, l)))
            .collect();
        RowView {
            id: row,
            title: l.titles.get(&row).cloned().unwrap_or_default(),
            cells,
        }
    }

    fn cell(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Cell {
        let mut cell = Cell {
            property: def.id.clone(),
            value: None,
            computed: None,
            pages: Vec::new(),
            text: String::new(),
            error: None,
        };
        match &def.kind {
            PropertyKind::Formula { .. }
            | PropertyKind::Rollup { .. }
            | PropertyKind::CreatedTime
            | PropertyKind::EditedTime
            | PropertyKind::CreatedBy
            | PropertyKind::EditedBy => match self.formula_value(row, def, l) {
                Ok(v) => {
                    cell.text = show_computed(&v, def);
                    cell.computed = Some(v);
                }
                Err(e) => {
                    cell.error = Some(e);
                }
            },
            _ => {
                let v = self.stored(row, def, l);
                cell.text = match &v {
                    Some(v) => show_value(v, def, self),
                    None => String::new(),
                };
                if let Some(Value::Relation(pages)) = &v {
                    // Their titles are the cell's text, which has found room for them or not.
                    let mut left = self.room.get().min(LIST_BYTES);
                    cell.pages = pages
                        .iter()
                        .map_while(|p| {
                            let page = self.page_ref(*p);
                            left = left.checked_sub(page.title.len() as u64)?;
                            Some(page)
                        })
                        .collect();
                }
                cell.value = v;
            }
        }
        self.take(cell_bytes(&cell));
        cell
    }

    /// What `filter` says of `row`: whether it passes, or nothing when no condition in it has
    /// an opinion. A condition has none while it's unfinished (no value chosen yet) or when its
    /// property is gone, and one with no opinion is left out of the `and` or `or` around it:
    /// counted as passing, it would let every row through an `or`; counted as failing, a rule
    /// someone is still filling in would empty the view.
    fn verdict(&self, row: PageId, filter: &Filter, l: &Loaded, days: &Days) -> Option<bool> {
        match filter {
            Filter::And { filters } => {
                let mut out = None;
                for f in filters {
                    match self.verdict(row, f, l, days) {
                        Some(false) => return Some(false),
                        Some(true) => out = Some(true),
                        None => {}
                    }
                }
                out
            }
            Filter::Or { filters } => {
                let mut out = None;
                for f in filters {
                    match self.verdict(row, f, l, days) {
                        Some(true) => return Some(true),
                        Some(false) => out = Some(false),
                        None => {}
                    }
                }
                out
            }
            Filter::Condition(c) => {
                let def = l.schema.property(&c.property)?;
                if unfinished(c) {
                    return None;
                }
                let stored = if def.kind.is_stored()
                    || matches!(
                        def.kind,
                        PropertyKind::Title | PropertyKind::Relation { .. }
                    ) {
                    self.stored(row, def, l)
                } else {
                    None
                };
                let fv = self.formula_value(row, def, l).unwrap_or(F::Empty);
                let shown = match &stored {
                    Some(v) => show_value(v, def, self),
                    None => show_computed(&fv, def),
                };
                if !self.budget.step(1 + (fv.bytes() + shown.len() as u64) / 64) {
                    return None;
                }
                // "Me" on a person property is whoever is looking: the same view shows each
                // person their own rows. With nobody signed in it names no one.
                let mine;
                let c = match (&c.value, &self.me) {
                    (Some(FilterValue::Id(id)), Some(me))
                        if id == ME
                            && matches!(
                                def.kind,
                                PropertyKind::People
                                    | PropertyKind::CreatedBy
                                    | PropertyKind::EditedBy
                            ) =>
                    {
                        mine = FilterCondition {
                            value: Some(FilterValue::Id(me.id.clone())),
                            ..c.clone()
                        };
                        &mine
                    }
                    _ => c,
                };
                Some(condition(c, def, stored.as_ref(), &fv, &shown, days))
            }
        }
    }

    /// Whether `row` passes `filter`: a filter with no opinion passes every row.
    fn passes(&self, row: PageId, filter: &Filter, l: &Loaded, days: &Days) -> bool {
        self.verdict(row, filter, l, days).unwrap_or(true)
    }

    /// The order key of a cell for sorting: options sort by their place, others by value.
    fn sort_key(&self, row: PageId, def: &PropertyDef, l: &Loaded) -> Key {
        let place = |id: &str| def.options.iter().position(|o| o.id == id);
        match (&def.kind, self.stored(row, def, l)) {
            (_, Some(Value::Select(id) | Value::Status(id))) => {
                place(&id).map_or(Key::Empty, |i| Key::Number(i as f64))
            }
            // Each of a row's options in turn, by its place.
            (_, Some(Value::MultiSelect(ids))) => Key::list(
                ids.iter()
                    .filter_map(|i| place(i))
                    .map(|i| Key::Number(i as f64))
                    .collect(),
            ),
            // To the millisecond: a cell shows the minute, but rows made within one still have
            // an order.
            (PropertyKind::CreatedTime, _) => Key::Number(self.times(row, l).0 as f64),
            // To the minute a cell shows, which is all an edited time is good for: an edit soon
            // after another isn't recorded (`touch_row`), so the milliseconds say when a run of
            // edits began, not which row was edited last.
            (PropertyKind::EditedTime, _) => {
                Key::Number(self.times(row, l).1.div_euclid(60_000) as f64)
            }
            _ => Key::of(&self.formula_value(row, def, l).unwrap_or(F::Empty)),
        }
    }

    /// What `view` of `db` shows, on `today`; nothing when `db` isn't a database, or when it is
    /// too large to show ([`Self::is_full`]).
    pub fn query(&self, db: PageId, view: &View, today: Day) -> Option<ViewResult> {
        let l = self.load(db)?;
        let days = Days {
            today,
            week_start: self.week_start,
        };
        // A template in the journal's database is no entry: its views leave it out.
        let rows: Vec<PageId> = l
            .rows
            .iter()
            .copied()
            .filter(|r| !self.ws.is_journal_template(*r))
            .collect();
        let total = rows.len();
        let mut rows: Vec<PageId> = rows
            .into_iter()
            .filter(|r| {
                view.filter
                    .as_ref()
                    .is_none_or(|f| self.passes(*r, f, &l, &days))
            })
            .collect();
        if !view.sorts.is_empty() {
            let keys: HashMap<PageId, Vec<Key>> = rows
                .iter()
                .map(|r| {
                    let k = view
                        .sorts
                        .iter()
                        .map_while(|s| {
                            let k = l
                                .schema
                                .property(&s.property)
                                .map_or(Key::Empty, |d| self.sort_key(*r, d, &l));
                            self.take(k.bytes()).then_some(k)
                        })
                        .collect();
                    (*r, k)
                })
                .collect();
            if self.is_full() {
                return None;
            }
            // Stable: rows that tie keep the order they had.
            rows.sort_by(|a, b| {
                for (i, s) in view.sorts.iter().enumerate() {
                    let (x, y) = (&keys[a][i], &keys[b][i]);
                    // Empty values go last, whichever way the sort runs.
                    let o = match (matches!(x, Key::Empty), matches!(y, Key::Empty)) {
                        (true, true) => Ordering::Equal,
                        (true, false) => return Ordering::Greater,
                        (false, true) => return Ordering::Less,
                        _ => x.compare(y),
                    };
                    let o = if s.descending { o.reverse() } else { o };
                    if o != Ordering::Equal {
                        return o;
                    }
                }
                Ordering::Equal
            });
        }
        let shown = rows.len();
        let group_by = match (&view.group, view.layout) {
            (Some(g), _) => Some(g.clone()),
            // A board with no grouping groups by its first status or select property.
            (None, Layout::Board) => l
                .schema
                .properties
                .iter()
                .find(|p| matches!(p.kind, PropertyKind::Status))
                .or_else(|| {
                    l.schema
                        .properties
                        .iter()
                        .find(|p| matches!(p.kind, PropertyKind::Select))
                })
                .map(|p| Grouping {
                    property: p.id.clone(),
                    hidden: Vec::new(),
                    hide_empty: false,
                    date_unit: None,
                    collapsed: Vec::new(),
                }),
            _ => None,
        };
        let groups =
            match group_by.and_then(|g| l.schema.property(&g.property).cloned().map(|d| (g, d))) {
                None => vec![RowGroup {
                    key: String::new(),
                    label: String::new(),
                    color: Color::Default,
                    value: None,
                    rows: rows.iter().map(|r| self.row_view(*r, &l)).collect(),
                    hidden: false,
                }],
                Some((g, def)) => self.group(&rows, &g, &def, &l),
            };
        if self.is_full() {
            return None;
        }
        Some(ViewResult {
            schema: l.schema.clone(),
            view: view.clone(),
            groups,
            shown: u32::try_from(shown).unwrap_or(u32::MAX),
            total: u32::try_from(total).unwrap_or(u32::MAX),
        })
    }

    fn group(&self, rows: &[PageId], g: &Grouping, def: &PropertyDef, l: &Loaded) -> Vec<RowGroup> {
        // Each group with what it's ordered by, and where each is, by its key.
        let mut groups: Vec<(RowGroup, Key)> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        // A person's group is keyed by their ID in lower case, and a view saved before that
        // may have hidden the group under the ID as it was written.
        let people = matches!(
            def.kind,
            PropertyKind::People | PropertyKind::CreatedBy | PropertyKind::EditedBy
        );
        let as_keyed = |h: &str| {
            if people {
                h.to_ascii_lowercase()
            } else {
                h.to_owned()
            }
        };
        let hidden: HashSet<String> = g.hidden.iter().map(|h| as_keyed(h)).collect();
        let hidden = |key: &str| hidden.contains(&as_keyed(key));
        let mut add = |groups: &mut Vec<(RowGroup, Key)>, slot: Slot, color: Color| {
            if let Some(at) = places.get(&slot.key) {
                return Some(*at);
            }
            let bytes = size_of::<RowGroup>() + 2 * slot.key.len() + slot.label.len();
            self.take(bytes as u64 + slot.order.bytes()).then(|| {
                places.insert(slot.key.clone(), groups.len());
                groups.push((
                    RowGroup {
                        hidden: hidden(&slot.key),
                        key: slot.key,
                        label: slot.label,
                        color,
                        value: slot.value,
                        rows: Vec::new(),
                    },
                    slot.order,
                ));
                groups.len() - 1
            })
        };
        let none = || Slot {
            key: String::new(),
            label: format!("No {}", def.name),
            value: None,
            order: Key::Empty,
        };
        // The groups a property's options make come first, in the options' order.
        match &def.kind {
            PropertyKind::Select | PropertyKind::Status | PropertyKind::MultiSelect => {
                add(&mut groups, none(), Color::Default);
                for o in &def.options {
                    let value = match def.kind {
                        PropertyKind::Status => Value::Status(o.id.clone()),
                        PropertyKind::MultiSelect => Value::MultiSelect(vec![o.id.clone()]),
                        _ => Value::Select(o.id.clone()),
                    };
                    let slot = Slot {
                        key: o.id.clone(),
                        label: o.name.clone(),
                        value: Some(value),
                        order: Key::Empty,
                    };
                    add(&mut groups, slot, o.color);
                }
            }
            PropertyKind::Checkbox => {
                add(&mut groups, checked(true, true), Color::Default);
                add(&mut groups, checked(false, true), Color::Default);
            }
            _ => {
                add(&mut groups, none(), Color::Default);
            }
        }
        let fixed = def.kind.has_options() || matches!(def.kind, PropertyKind::Checkbox);
        let options: HashSet<String> = groups.iter().map(|(x, _)| x.key.clone()).collect();
        for r in rows {
            if self.is_full() {
                break;
            }
            let mut slots = self.slots(*r, def, g, l);
            if fixed {
                // A row whose option is gone (deleted on another device as it was chosen here)
                // has no group of its own to go to: it goes with the rows that have none.
                slots.retain(|s| options.contains(&s.key));
            }
            if slots.is_empty() {
                slots.push(none());
            }
            let mut seen: HashSet<usize> = HashSet::new();
            for slot in slots {
                let Some(at) = add(&mut groups, slot, Color::Default) else {
                    break;
                };
                if seen.insert(at) {
                    groups[at].0.rows.push(self.row_view(*r, l));
                }
            }
        }
        if g.hide_empty {
            groups.retain(|(x, _)| !x.rows.is_empty());
        }
        if !fixed {
            // By what a person reads (a name, a number, a day), not by the key; the group
            // without a value last.
            groups.sort_by(
                |(a, x), (b, y)| match (a.key.is_empty(), b.key.is_empty()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    _ => x.compare(y).then_with(|| a.key.cmp(&b.key)),
                },
            );
        }
        groups.into_iter().map(|(x, _)| x).collect()
    }

    /// The groups a row falls in: one, or one per item of a multi-valued property; none when it
    /// has no value.
    fn slots(&self, row: PageId, def: &PropertyDef, g: &Grouping, l: &Loaded) -> Vec<Slot> {
        let unit = g.date_unit.unwrap_or(DateUnit::Month);
        let option = |id: String, value: Value| Slot {
            key: id,
            label: String::new(),
            value: Some(value),
            order: Key::Empty,
        };
        match self.stored(row, def, l) {
            Some(Value::Select(id)) => vec![option(id.clone(), Value::Select(id))],
            Some(Value::Status(id)) => vec![option(id.clone(), Value::Status(id))],
            Some(Value::MultiSelect(ids)) => ids
                .into_iter()
                .map(|i| option(i.clone(), Value::MultiSelect(vec![i])))
                .collect(),
            Some(Value::Checkbox(b)) => vec![checked(b, true)],
            None if matches!(def.kind, PropertyKind::Checkbox) => vec![checked(false, true)],
            Some(Value::People(people)) => people
                .into_iter()
                .map(|p| Slot {
                    key: person_key(&p),
                    label: p.name.clone(),
                    order: Key::text(&p.name),
                    value: Some(Value::People(vec![p])),
                })
                .collect(),
            Some(Value::Relation(pages)) => pages
                .into_iter()
                .map(|p| {
                    let title = self.title_of(p);
                    Slot {
                        key: p.to_string(),
                        order: Key::text(&title),
                        label: title,
                        value: Some(Value::Relation(vec![p])),
                    }
                })
                .collect(),
            // A row made in the group, or dropped on it, gets the group's first day.
            Some(Value::Date(d)) => vec![date_slot(d.start.day, unit, self.week_start, true)],
            Some(v) if !v.is_empty() => {
                let text = show_value(&v, def, self);
                let (order, value) = match v {
                    Value::Number(n) => (Key::number(n), Some(v)),
                    // A row's ID is its own: none can be handed to a row put in the group.
                    Value::UniqueId(n) => (Key::Number(f64::from(n)), None),
                    // Nor is a title a value a group gives.
                    _ if matches!(def.kind, PropertyKind::Title) => (Key::text(&text), None),
                    v => (Key::text(&text), Some(v)),
                };
                vec![Slot {
                    key: text.clone(),
                    label: text,
                    value,
                    order,
                }]
            }
            Some(_) => Vec::new(),
            None if def.kind.is_stored() => Vec::new(),
            // Computed: by what the value is, so a created time groups as a date does and a
            // formula's number as a number does. Nothing can be set on these, so no value.
            None => {
                let v = self.formula_value(row, def, l).unwrap_or(F::Empty);
                let mut out = Vec::new();
                self.computed_slots(&v, def, unit, &mut out);
                out
            }
        }
    }

    fn computed_slots(&self, v: &F, def: &PropertyDef, unit: DateUnit, out: &mut Vec<Slot>) {
        let slot = |key: String, label: String, order: Key| Slot {
            key,
            label,
            value: None,
            order,
        };
        match v {
            F::Empty => {}
            F::Text(s) if s.is_empty() => {}
            F::Text(s) => out.push(slot(s.clone(), s.clone(), Key::text(s))),
            // 0 and false are values: a count of none is not "no count".
            F::Number(n) if n.is_nan() => {}
            F::Number(n) => {
                let text = show_computed(v, def);
                out.push(slot(text.clone(), text, Key::Number(*n)));
            }
            F::Bool(b) => out.push(checked(*b, false)),
            F::Date(d) => out.push(date_slot(d.start.day, unit, self.week_start, false)),
            F::Person(p) => out.push(slot(person_key(p), p.name.clone(), Key::text(&p.name))),
            F::Page(p) => out.push(slot(p.id.to_string(), p.title.clone(), Key::text(&p.title))),
            F::List(items) => {
                for i in items {
                    self.computed_slots(i, def, unit, out);
                }
            }
        }
    }

    /// One row's cells, for its page.
    pub fn row(&self, row: PageId) -> Option<(Schema, RowView)> {
        let db = self.ws.database_of(row)?;
        let l = self.load(db)?;
        Some((l.schema.clone(), self.row_view(row, &l)))
    }

    /// Every row's cells, for the search index and the Markdown folder: each computed as it's
    /// asked for, so that they needn't all be held at once. It stops when their text alone is
    /// too much ([`Self::is_full`]).
    pub fn all_rows(&self, db: PageId) -> impl Iterator<Item = RowView> {
        let l = self.load(db);
        let count = l.as_ref().map_or(0, |l| l.rows.len());
        (0..count).map_while(move |i| {
            let l = l.as_ref()?;
            let before = self.room.get();
            let row = self.row_view(l.rows[i], l);
            if self.is_full() {
                return None;
            }
            // Whoever reads them keeps the text at most.
            let text: usize = row.cells.iter().map(|c| c.text.len()).sum();
            self.room
                .set(before.saturating_sub((text + size_of::<RowView>()) as u64));
            Some(row)
        })
    }
}

fn row_bytes(titles: &HashMap<PageId, String>, row: PageId) -> u64 {
    (size_of::<RowView>() + titles.get(&row).map_or(0, String::len)) as u64
}

/// About what a cell takes in memory. A stored value takes about as much as the text it shows.
fn cell_bytes(c: &Cell) -> u64 {
    let pages: usize = c
        .pages
        .iter()
        .map(|p| size_of::<PageRef>() + p.title.len())
        .sum();
    let text = c.text.len() * if c.value.is_some() { 2 } else { 1 };
    (size_of::<Cell>() + c.property.len() + text + pages) as u64
        + c.error.as_ref().map_or(0, String::len) as u64
}

/// A list of `items`, or why it's too long to be one value.
fn listed(items: impl Iterator<Item = F>) -> Result<F, String> {
    let mut out = Vec::new();
    let mut bytes = 0;
    for i in items {
        bytes += i.bytes();
        if bytes > LIST_BYTES {
            return Err(TOO_LONG.into());
        }
        out.push(i);
    }
    Ok(F::List(out))
}

fn person(p: Option<Person>) -> F {
    p.map_or(F::Empty, F::Person)
}

/// A computed value as its cell shows it: a rollup's share as a percentage.
fn show_computed(v: &F, def: &PropertyDef) -> String {
    match (&def.kind, v) {
        (PropertyKind::Rollup { function, .. }, F::Number(n)) if is_percent(*function) => {
            format!("{}%", formula::show_number((n * 1000.0).round() / 10.0))
        }
        _ => v.show(),
    }
}

/// The day weeks start on in `ws`: Monday unless its settings say another.
fn week_start(ws: &Workspace) -> u8 {
    ws.settings()
        .unwrap_or_default()
        .into_iter()
        .find_map(|(key, value)| match value {
            drusite_crdt::SettingValue::Int(day) if key == WEEK_START_SETTING => {
                u8::try_from(day.clamp(0, 6)).ok()
            }
            _ => None,
        })
        .unwrap_or(1)
}

/// What a cell is ordered by, in a sort and among groups. One order for every pair of keys, so
/// a column that mixes kinds of value (a formula giving a number on one row and text on another)
/// still sorts the same way every time. The in-memory core (`ui/src/core/memory-db.ts`) has the
/// same keys and the same order.
#[derive(Debug, Clone, PartialEq)]
enum Key {
    Empty,
    Number(f64),
    /// Lower-cased.
    Text(String),
    Bool(bool),
    Date(DateValue),
    /// The items of a multi-valued cell, compared in turn.
    List(Vec<Self>),
}

impl Key {
    fn number(n: f64) -> Self {
        if n.is_nan() {
            Self::Empty
        } else {
            Self::Number(n)
        }
    }

    fn text(s: &str) -> Self {
        if s.is_empty() {
            Self::Empty
        } else {
            Self::Text(s.to_lowercase())
        }
    }

    fn list(items: Vec<Self>) -> Self {
        let items: Vec<Self> = items
            .into_iter()
            .filter(|k| !matches!(k, Self::Empty))
            .collect();
        if items.is_empty() {
            Self::Empty
        } else {
            Self::List(items)
        }
    }

    fn of(v: &F) -> Self {
        match v {
            F::Empty => Self::Empty,
            F::Number(n) => Self::number(*n),
            F::Text(s) => Self::text(s),
            // Unchecked is a value, before checked: the direction of the sort turns it round.
            F::Bool(b) => Self::Bool(*b),
            F::Date(d) => Self::Date(*d),
            F::Person(p) => Self::text(&p.name),
            F::Page(p) => Self::text(&p.title),
            F::List(items) => Self::list(items.iter().map(Self::of).collect()),
        }
    }

    /// About what it takes in memory.
    fn bytes(&self) -> u64 {
        let more = match self {
            Self::Text(s) => s.len() as u64,
            Self::List(items) => items.iter().map(Self::bytes).sum(),
            _ => 0,
        };
        size_of::<Self>() as u64 + more
    }

    /// Where a kind of key comes among the others.
    const fn rank(&self) -> u8 {
        match self {
            Self::Empty => 0,
            Self::Number(_) => 1,
            Self::Text(_) => 2,
            Self::Bool(_) => 3,
            Self::Date(_) => 4,
            Self::List(_) => 5,
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(x), Self::Number(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
            (Self::Text(x), Self::Text(y)) => natural(x, y),
            (Self::Bool(x), Self::Bool(y)) => x.cmp(y),
            // By when it starts, then by when it ends (a day before a range from that day).
            (Self::Date(x), Self::Date(y)) => x.start.cmp(&y.start).then(x.end.cmp(&y.end)),
            (Self::List(x), Self::List(y)) => x
                .iter()
                .zip(y)
                .map(|(a, b)| a.compare(b))
                .find(|o| *o != Ordering::Equal)
                .unwrap_or_else(|| x.len().cmp(&y.len())),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// Text in the order a person expects: a run of digits counts as its number, so "Item 2" comes
/// before "Item 10"; everything else by character. Both sides are already lower-cased.
fn natural(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    // The digits from `at` on, without leading zeros, and where they end.
    let digits = |s: &[char], at: usize| {
        let end = s[at..]
            .iter()
            .position(|c| !c.is_ascii_digit())
            .map_or(s.len(), |n| at + n);
        let start = s[at..end]
            .iter()
            .position(|c| *c != '0')
            .map_or(end, |n| at + n);
        (start, end)
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (x, i_end) = digits(&a, i);
            let (y, j_end) = digits(&b, j);
            let (x, y) = (&a[x..i_end], &b[y..j_end]);
            let o = x.len().cmp(&y.len()).then_with(|| x.cmp(y));
            if o != Ordering::Equal {
                return o;
            }
            (i, j) = (i_end, j_end);
        } else {
            let o = a[i].cmp(&b[j]);
            if o != Ordering::Equal {
                return o;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

/// A group a row goes in: its key and label, the value a row put in it gets, and what orders it
/// among the groups.
struct Slot {
    key: String,
    label: String,
    value: Option<Value>,
    order: Key,
}

/// The group of a checkbox's (or a formula's) checked or unchecked rows, checked first.
fn checked(on: bool, stored: bool) -> Slot {
    Slot {
        key: on.to_string(),
        label: if on { "Checked" } else { "Unchecked" }.into(),
        value: stored.then_some(Value::Checkbox(on)),
        order: Key::Number(if on { 0.0 } else { 1.0 }),
    }
}

/// The group a date falls in by `unit`, oldest first among its groups. `stored` says a row can
/// be given the date: the group's first day.
fn date_slot(day: Day, unit: DateUnit, week_start: u8, stored: bool) -> Slot {
    let (key, label, first) = date_group(day, unit, week_start);
    let first = DateValue {
        start: DateTime::day(first),
        end: None,
    };
    Slot {
        key,
        label,
        value: stored.then_some(Value::Date(first)),
        order: Key::Date(first),
    }
}

fn is_percent(f: RollupFunction) -> bool {
    use RollupFunction as R;
    matches!(
        f,
        R::PercentEmpty | R::PercentNotEmpty | R::PercentChecked | R::PercentUnchecked
    )
}

/// Hashes `v` so that equal values hash the same.
fn hash_value(v: &F, h: &mut impl Hasher) {
    std::mem::discriminant(v).hash(h);
    match v {
        F::Empty => {}
        // 0 and -0 are equal.
        F::Number(n) => (n + 0.0).to_bits().hash(h),
        F::Text(s) => s.hash(h),
        F::Bool(b) => b.hash(h),
        F::Date(d) => d.hash(h),
        F::Person(p) => p.hash(h),
        F::Page(p) => p.hash(h),
        F::List(items) => {
            items.len().hash(h);
            for i in items {
                hash_value(i, h);
            }
        }
    }
}

/// A rollup's function over the values it reached.
pub fn roll(function: RollupFunction, values: &[F]) -> F {
    use RollupFunction as R;
    let flat: Vec<&F> = values
        .iter()
        .flat_map(|v| match v {
            F::List(items) => items.as_slice(),
            other => std::slice::from_ref(other),
        })
        .collect();
    let filled: Vec<&F> = flat
        .iter()
        .copied()
        .filter(|v| !matches!(v, F::Empty) && !matches!(v, F::Text(s) if s.is_empty()))
        .collect();
    let nums: Vec<f64> = flat
        .iter()
        .filter_map(|v| match v {
            F::Number(n) => Some(*n),
            _ => None,
        })
        .collect();
    let dates: Vec<DateValue> = flat
        .iter()
        .filter_map(|v| match v {
            F::Date(d) => Some(*d),
            _ => None,
        })
        .collect();
    let count = |n: usize| F::Number(n as f64);
    let empties = values
        .iter()
        .filter(|v| v.is_empty() && !matches!(v, F::Bool(false)))
        .count();
    let checked = flat.iter().filter(|v| matches!(v, F::Bool(true))).count();
    let frac = |n: usize| {
        if values.is_empty() {
            F::Number(0.0)
        } else {
            F::Number(n as f64 / values.len() as f64)
        }
    };
    let unique = || {
        let mut out: Vec<F> = Vec::new();
        let mut places: HashMap<u64, Vec<usize>> = HashMap::new();
        for v in &filled {
            let mut hasher = DefaultHasher::new();
            hash_value(v, &mut hasher);
            let same = places.entry(hasher.finish()).or_default();
            if !same.iter().any(|i| out[*i] == **v) {
                same.push(out.len());
                out.push((*v).clone());
            }
        }
        out
    };
    match function {
        R::ShowOriginal => F::List(filled.into_iter().cloned().collect()),
        R::ShowUnique => F::List(unique()),
        R::CountAll => count(values.len()),
        R::CountValues => count(filled.len()),
        R::CountUniqueValues => count(unique().len()),
        R::CountEmpty => count(empties),
        R::CountNotEmpty => count(values.len() - empties),
        R::PercentEmpty => frac(empties),
        R::PercentNotEmpty => frac(values.len() - empties),
        R::Sum => F::Number(nums.iter().sum()),
        R::Average if nums.is_empty() => F::Empty,
        R::Average => F::Number(nums.iter().sum::<f64>() / nums.len() as f64),
        R::Median | R::Min | R::Max | R::Range if nums.is_empty() => F::Empty,
        R::Median => {
            let mut v = nums.clone();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            let m = v.len() / 2;
            F::Number(if v.len().is_multiple_of(2) {
                f64::midpoint(v[m - 1], v[m])
            } else {
                v[m]
            })
        }
        R::Min => F::Number(nums.iter().copied().fold(f64::INFINITY, f64::min)),
        R::Max => F::Number(nums.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        R::Range => F::Number(
            nums.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                - nums.iter().copied().fold(f64::INFINITY, f64::min),
        ),
        R::EarliestDate | R::LatestDate | R::DateRange if dates.is_empty() => F::Empty,
        R::EarliestDate => F::Date(DateValue {
            start: dates
                .iter()
                .map(|d| d.start)
                .min()
                .unwrap_or(dates[0].start),
            end: None,
        }),
        R::LatestDate => F::Date(DateValue {
            start: dates
                .iter()
                .map(|d| d.end.unwrap_or(d.start))
                .max()
                .unwrap_or(dates[0].start),
            end: None,
        }),
        R::DateRange => F::Date(DateValue {
            start: dates
                .iter()
                .map(|d| d.start)
                .min()
                .unwrap_or(dates[0].start),
            end: dates.iter().map(|d| d.end.unwrap_or(d.start)).max(),
        }),
        R::Checked => count(checked),
        R::Unchecked => count(values.len().saturating_sub(checked)),
        R::PercentChecked => frac(checked),
        R::PercentUnchecked => frac(values.len().saturating_sub(checked)),
    }
}

/// A stored value as its cell shows it.
pub fn show_value(v: &Value, def: &PropertyDef, db: &Db<'_>) -> String {
    let opt = |id: &str| {
        def.options
            .iter()
            .find(|o| o.id == id)
            .map_or_else(String::new, |o| o.name.clone())
    };
    match v {
        Value::Text(s) | Value::Url(s) | Value::Email(s) | Value::Phone(s) => s.clone(),
        Value::Number(n) => match def.kind {
            PropertyKind::Number { format } => format.show(*n),
            _ => formula::show_number(*n),
        },
        Value::Select(id) | Value::Status(id) => opt(id),
        Value::MultiSelect(ids) => db.joined(ids.iter().map(|i| opt(i))),
        Value::Date(d) => formula::show_date(d),
        Value::Checkbox(b) => if *b { "Yes" } else { "" }.to_owned(),
        Value::Files(f) => f
            .iter()
            .map(|f| f.name.clone())
            .collect::<Vec<_>>()
            .join(", "),
        Value::People(p) => p
            .iter()
            .map(|p| p.name.clone())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Relation(pages) => db.joined(pages.iter().map(|p| db.title_of(*p))),
        Value::UniqueId(n) => match &def.kind {
            PropertyKind::UniqueId { prefix: Some(p) } => format!("{p}-{n}"),
            _ => n.to_string(),
        },
    }
}

/// The group `day` falls in by `unit`: its key, its label (the day as a cell shows one), and its
/// first day.
fn date_group(day: Day, unit: DateUnit, week_start: u8) -> (String, String, Day) {
    let show = |d: Day| {
        formula::show_date(&DateValue {
            start: DateTime::day(d),
            end: None,
        })
    };
    match unit {
        DateUnit::Day => (day.to_string(), show(day), day),
        DateUnit::Week => {
            let first = week_of(day, week_start);
            (first.to_string(), format!("Week of {}", show(first)), first)
        }
        DateUnit::Month => (
            format!("{:04}-{:02}", day.year(), day.month()),
            format!("{} {}", day.month_name(), day.year()),
            Day::new(day.year(), day.month(), 1).unwrap_or(day),
        ),
        DateUnit::Year => (
            day.year().to_string(),
            day.year().to_string(),
            Day::new(day.year(), 1, 1).unwrap_or(day),
        ),
    }
}

fn calendar(day: Day) -> Option<time::Date> {
    let month = time::Month::try_from(day.month()).ok()?;
    time::Date::from_calendar_date(day.year(), month, day.day()).ok()
}

/// `day` moved by a number of days (the same day when that leaves the calendar).
pub fn shift(day: Day, days: i64) -> Day {
    calendar(day)
        .and_then(|d| d.checked_add(time::Duration::days(days)))
        .and_then(|d| Day::new(d.year(), d.month().into(), d.day()))
        .unwrap_or(day)
}

/// The same day a number of months on (or back), or the month's last day when it has no such
/// day: a month after 31 January is the end of February.
fn shift_months(day: Day, months: i32) -> Day {
    let at = day.year() * 12 + i32::from(day.month()) - 1 + months;
    let (year, month) = (at.div_euclid(12), at.rem_euclid(12) + 1);
    let Ok(month) = u8::try_from(month) else {
        return day;
    };
    (28..=day.day().max(28))
        .rev()
        .find_map(|d| Day::new(year, month, d.min(day.day())))
        .unwrap_or(day)
}

/// The first day of the week `day` is in, for weeks starting on `week_start` (0 Sunday).
fn week_of(day: Day, week_start: u8) -> Day {
    let weekday = calendar(day).map_or(0, |d| d.weekday().number_days_from_sunday());
    shift(day, -i64::from((weekday + 7 - week_start % 7) % 7))
}

/// The days a view's date conditions count from.
struct Days {
    today: Day,
    /// 0 Sunday to 6 Saturday.
    week_start: u8,
}

impl Days {
    fn relative(&self, r: RelativeDay) -> Day {
        let today = self.today;
        match r {
            RelativeDay::Today => today,
            RelativeDay::Tomorrow => shift(today, 1),
            RelativeDay::Yesterday => shift(today, -1),
            RelativeDay::OneWeekAgo => shift(today, -7),
            RelativeDay::OneWeekFromNow => shift(today, 7),
            RelativeDay::OneMonthAgo => shift_months(today, -1),
            RelativeDay::OneMonthFromNow => shift_months(today, 1),
        }
    }

    /// The days an operator such as "past month" or "this week" spans, both ends counted in.
    /// Months and years are the calendar's: the past month runs from this day last month.
    fn window(&self, op: FilterOp) -> Option<(Day, Day)> {
        use FilterOp as O;
        let today = self.today;
        let first_of = |month: u8| Day::new(today.year(), month, 1).unwrap_or(today);
        Some(match op {
            O::PastWeek => (shift(today, -7), today),
            O::PastMonth => (shift_months(today, -1), today),
            O::PastYear => (shift_months(today, -12), today),
            O::NextWeek => (today, shift(today, 7)),
            O::NextMonth => (today, shift_months(today, 1)),
            O::NextYear => (today, shift_months(today, 12)),
            O::ThisWeek => {
                let first = week_of(today, self.week_start);
                (first, shift(first, 6))
            }
            O::ThisMonth => {
                let first = first_of(today.month());
                (first, shift(shift_months(first, 1), -1))
            }
            O::ThisYear => {
                let first = first_of(1);
                (first, shift(shift_months(first, 12), -1))
            }
            _ => return None,
        })
    }
}

/// Whether a condition is still being filled in: its operator compares with a value and it has
/// none yet (or a blank one).
fn unfinished(c: &FilterCondition) -> bool {
    use FilterOp as O;
    let takes_none = matches!(
        c.op,
        O::IsEmpty
            | O::IsNotEmpty
            | O::PastWeek
            | O::PastMonth
            | O::PastYear
            | O::NextWeek
            | O::NextMonth
            | O::NextYear
            | O::ThisWeek
            | O::ThisMonth
            | O::ThisYear
    );
    !takes_none
        && match &c.value {
            None => true,
            Some(FilterValue::Text(s)) => s.trim().is_empty(),
            Some(FilterValue::Id(s)) => s.is_empty(),
            Some(_) => false,
        }
}

/// A number as someone types one: digits, with an optional sign and decimals. (Not everything
/// Rust or JavaScript would read as a number: both cores must read the same ones.)
fn typed_number(s: &str) -> Option<f64> {
    let s = s.trim();
    let digits = s.strip_prefix('-').unwrap_or(s);
    let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
    let all_digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    (all_digits(whole) && all_digits(part))
        .then(|| s.parse().ok())
        .flatten()
}

/// The key of a person's group: their ID with its ASCII letters in lower case, since a filter
/// takes `Ada@Example.com` and `ada@example.com` for one person and their rows belong in one
/// group. The group's value stays the person as the first of those rows holds them.
fn person_key(p: &Person) -> String {
    p.id.to_ascii_lowercase()
}

/// Whether `p` is the person a filter names by `id`: their ID or their email, in any case.
fn is_person(p: &Person, id: &str) -> bool {
    p.id.eq_ignore_ascii_case(id)
        || p.email
            .as_deref()
            .is_some_and(|e| e.eq_ignore_ascii_case(id))
}

/// Whether the cell has what a filter names by ID: an option (or, for a status, a whole group of
/// them), a person, a row. None when the cell holds nothing that goes by an ID.
fn has_id(def: &PropertyDef, stored: Option<&Value>, fv: &F, want: &str) -> Option<bool> {
    if def.kind.has_options() {
        let ids: Vec<&str> = match stored {
            Some(Value::Select(i) | Value::Status(i)) => vec![i.as_str()],
            Some(Value::MultiSelect(i)) => i.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        return Some(
            ids.contains(&want)
                // A status filter may name a whole group.
                || def.options.iter().any(|o| {
                    ids.contains(&o.id.as_str()) && o.group.is_some_and(|g| g.key() == want)
                }),
        );
    }
    let items = match fv {
        F::List(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    let by_id = matches!(
        def.kind,
        PropertyKind::People
            | PropertyKind::CreatedBy
            | PropertyKind::EditedBy
            | PropertyKind::Relation { .. }
    ) || items.iter().any(|i| matches!(i, F::Person(_) | F::Page(_)));
    by_id.then(|| {
        items.iter().any(|i| match i {
            F::Person(p) => is_person(p, want),
            F::Page(p) => p.id.to_string().eq_ignore_ascii_case(want),
            _ => false,
        })
    })
}

/// A date condition. A row's date may be a range: "is" and the spans ("this week") hold when
/// the range touches the day or span, "before" and "on or before" go by its start, "after" and
/// "on or after" by its end. So "on or after A" and "on or before B" together hold exactly when
/// the range overlaps A to B, which is how a filter says "between". A row with no date fails
/// them all but "is not".
fn date_condition(c: &FilterCondition, fv: &F, days: &Days) -> bool {
    use FilterOp as O;
    let items = match fv {
        F::List(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    let ranges: Vec<(Day, Day)> = items
        .iter()
        .filter_map(|i| match i {
            F::Date(d) => {
                let start = d.start.day;
                Some((start, d.end.map_or(start, |e| e.day.max(start))))
            }
            _ => None,
        })
        .collect();
    let any = |test: &dyn Fn(Day, Day) -> bool| ranges.iter().any(|(s, e)| test(*s, *e));
    if let Some((lo, hi)) = days.window(c.op) {
        return any(&|s, e| s <= hi && e >= lo);
    }
    let want = match &c.value {
        Some(FilterValue::Date(d)) => *d,
        Some(FilterValue::Relative(r)) => days.relative(*r),
        // A day written out, as an agent may send one.
        Some(FilterValue::Text(s)) => match s.trim().parse() {
            Ok(d) => d,
            Err(_) => return false,
        },
        _ => return false,
    };
    match c.op {
        O::Equals => any(&|s, e| s <= want && want <= e),
        O::NotEquals => !any(&|s, e| s <= want && want <= e),
        O::Before => any(&|s, _| s < want),
        O::After => any(&|_, e| e > want),
        O::OnOrBefore => any(&|s, _| s <= want),
        O::OnOrAfter => any(&|_, e| e >= want),
        _ => false,
    }
}

/// Whether one finished condition holds: `stored` is the stored value (with option IDs), `fv`
/// the value as a formula sees it (with names), `shown` what the cell shows.
fn condition(
    c: &FilterCondition,
    def: &PropertyDef,
    stored: Option<&Value>,
    fv: &F,
    shown: &str,
    days: &Days,
) -> bool {
    use FilterOp as O;
    let empty = match stored {
        Some(v) => v.is_empty(),
        // 0 and unchecked are values.
        None => match fv {
            F::Empty => true,
            F::Text(s) => s.is_empty(),
            F::List(items) => items.is_empty(),
            _ => false,
        },
    };
    match c.op {
        O::IsEmpty => return empty,
        O::IsNotEmpty => return !empty,
        _ => {}
    }
    // By the operator and the value's type, not by what the cell happens to hold: "in the past
    // week" is a date condition on a row with no date too (and fails there).
    let dated = matches!(
        c.op,
        O::Before
            | O::After
            | O::OnOrBefore
            | O::OnOrAfter
            | O::PastWeek
            | O::PastMonth
            | O::PastYear
            | O::NextWeek
            | O::NextMonth
            | O::NextYear
            | O::ThisWeek
            | O::ThisMonth
            | O::ThisYear
    ) || matches!(
        c.value,
        Some(FilterValue::Date(_) | FilterValue::Relative(_))
    );
    if dated {
        return date_condition(c, fv, days);
    }
    match &c.value {
        // Options, people and rows, by ID.
        Some(FilterValue::Id(want)) => {
            if let Some(has) = has_id(def, stored, fv, want) {
                return match c.op {
                    O::Equals | O::Contains => has,
                    O::NotEquals | O::NotContains => !has,
                    _ => false,
                };
            }
            text_condition(c.op, want, def, fv, shown)
        }
        Some(FilterValue::Number(want)) => {
            let have = match fv {
                F::Number(n) => *n,
                _ => return matches!(c.op, O::NotEquals),
            };
            match c.op {
                O::Equals => have == *want,
                O::NotEquals => have != *want,
                O::Greater => have > *want,
                O::Less => have < *want,
                O::GreaterOrEqual => have >= *want,
                O::LessOrEqual => have <= *want,
                _ => false,
            }
        }
        Some(FilterValue::Checkbox(want)) => {
            let have = matches!(fv, F::Bool(true));
            match c.op {
                O::NotEquals => have != *want,
                _ => have == *want,
            }
        }
        Some(FilterValue::Text(want)) => text_condition(c.op, want, def, fv, shown),
        // Dates went above, and a condition with no value never gets here.
        Some(FilterValue::Date(_) | FilterValue::Relative(_)) | None => true,
    }
}

/// A condition comparing with text, whatever case either is in. A cell with several items (tags,
/// people, rows) is each of its items as well as the whole it shows, so "is Ada" finds Ada among
/// three people; a person is their name and their email; a number is what the cell shows and the
/// bare number, so a unique ID answers to "TASK-12" and to "12", and typed digits compare as a
/// number.
fn text_condition(op: FilterOp, want: &str, def: &PropertyDef, fv: &F, shown: &str) -> bool {
    use FilterOp as O;
    let want = want.to_lowercase();
    let mut have = vec![shown.to_lowercase()];
    let items = match fv {
        F::List(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    for i in items {
        match i {
            F::Person(p) => {
                have.push(p.name.to_lowercase());
                have.extend(p.email.iter().map(|e| e.to_lowercase()));
            }
            other => have.push(other.show().to_lowercase()),
        }
    }
    let number = match fv {
        F::Number(n) => {
            let typed = match &def.kind {
                // "TASK-12" is 12.
                PropertyKind::UniqueId { prefix: Some(p) } => want
                    .trim()
                    .strip_prefix(&format!("{}-", p.to_lowercase()))
                    .unwrap_or(want.as_str()),
                _ => want.as_str(),
            };
            typed_number(typed).map(|w| (*n, w))
        }
        _ => None,
    };
    let equals = number.is_some_and(|(n, w)| n == w) || have.contains(&want);
    match op {
        O::Equals => equals,
        O::NotEquals => !equals,
        O::Contains => have.iter().any(|h| h.contains(&want)),
        O::NotContains => !have.iter().any(|h| h.contains(&want)),
        O::StartsWith => have.iter().any(|h| h.starts_with(&want)),
        O::EndsWith => have.iter().any(|h| h.ends_with(&want)),
        O::Greater => number.is_some_and(|(n, w)| n > w),
        O::Less => number.is_some_and(|(n, w)| n < w),
        O::GreaterOrEqual => number.is_some_and(|(n, w)| n >= w),
        O::LessOrEqual => number.is_some_and(|(n, w)| n <= w),
        _ => false,
    }
}

struct RowCtx<'b, 'a> {
    db: &'b Db<'a>,
    row: PageId,
    l: &'b Loaded,
}

impl formula::Context for RowCtx<'_, '_> {
    fn prop(&self, page: Option<PageId>, name: &str) -> Result<F, formula::Error> {
        let fail = |m: String| formula::Error {
            at: None,
            message: m,
        };
        let (row, l) = match page {
            None => (self.row, None),
            Some(p) => {
                let db = self
                    .db
                    .ws
                    .database_of(p)
                    .ok_or_else(|| fail("that page isn't in a database".into()))?;
                (p, self.db.load(db))
            }
        };
        let l = l.as_deref().unwrap_or(self.l);
        let def = l
            .schema
            .property_named(name)
            .ok_or_else(|| fail(format!("there's no property called “{name}”")))?;
        self.db.formula_value(row, def, l).map_err(fail)
    }

    fn this_page(&self) -> PageRef {
        self.db.page_ref(self.row)
    }

    fn now(&self) -> DateTime {
        self.db.now
    }

    fn utc_offset(&self) -> i32 {
        self.db.utc_offset
    }
}

/// The formula types of a database's properties, for the checker.
#[derive(Debug)]
pub struct Types<'a>(pub &'a Schema);

impl formula::TypeEnv for Types<'_> {
    fn prop(&self, name: &str) -> Option<formula::Type> {
        use formula::Type as T;
        let def = self.0.property_named(name)?;
        Some(match &def.kind {
            PropertyKind::Title
            | PropertyKind::Text
            | PropertyKind::Select
            | PropertyKind::Status
            | PropertyKind::Url
            | PropertyKind::Email
            | PropertyKind::Phone => T::Text,
            PropertyKind::Number { .. } | PropertyKind::UniqueId { .. } => T::Number,
            PropertyKind::MultiSelect | PropertyKind::Files => T::List(Box::new(T::Text)),
            PropertyKind::Date | PropertyKind::CreatedTime | PropertyKind::EditedTime => T::Date,
            PropertyKind::Checkbox => T::Bool,
            PropertyKind::People => T::List(Box::new(T::Person)),
            PropertyKind::CreatedBy | PropertyKind::EditedBy => T::Person,
            PropertyKind::Relation { .. } => T::List(Box::new(T::Page)),
            PropertyKind::Rollup { function, .. } => match function {
                RollupFunction::ShowOriginal | RollupFunction::ShowUnique => {
                    T::List(Box::new(T::Any))
                }
                RollupFunction::EarliestDate
                | RollupFunction::LatestDate
                | RollupFunction::DateRange => T::Date,
                _ => T::Number,
            },
            // A formula's type is its own formula's, as far as it can be told without looping.
            PropertyKind::Formula { expression } => formula::parse(expression)
                .ok()
                .and_then(|e| formula::check(&e, &NoFormulas(self.0)).ok())
                .unwrap_or(T::Any),
        })
    }
}

/// Like [`Types`], but formulas are `Any`, so formulas naming each other can't loop.
#[derive(Debug)]
struct NoFormulas<'a>(&'a Schema);

impl formula::TypeEnv for NoFormulas<'_> {
    fn prop(&self, name: &str) -> Option<formula::Type> {
        let def = self.0.property_named(name)?;
        match def.kind {
            PropertyKind::Formula { .. } => Some(formula::Type::Any),
            _ => Types(self.0).prop(name),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    //! The parts of the view engine the shared cases (`tests/view-cases.json`, run by
    //! `drusite-core`'s tests and by the in-memory core's) can't reach: who made and edited a
    //! row, times to the second and in the person's own time, and the arithmetic underneath.

    use drusite_crdt::SettingValue;
    use drusite_model::database::ViewSort;

    use super::*;

    fn day(s: &str) -> Day {
        s.parse().unwrap()
    }

    fn at(s: &str) -> i64 {
        let secs = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
            .unwrap()
            .unix_timestamp();
        secs * 1000
    }

    fn person(id: &str, name: &str, email: Option<&str>) -> Person {
        Person {
            id: id.into(),
            name: name.into(),
            email: email.map(str::to_owned),
            agent: id.starts_with("agent:"),
        }
    }

    fn prop(id: &str, name: &str, kind: PropertyKind) -> PropertyDef {
        PropertyDef {
            id: id.into(),
            name: name.into(),
            kind,
            options: Vec::new(),
            position: 1.0,
            description: None,
        }
    }

    /// Three rows: Ada made the first and an agent edited it, Grace (from Notion, with an ID
    /// that is no email) made the second seconds later, nobody is known to have made the third,
    /// a month before.
    fn history() -> (Workspace, PageId, [PageId; 3]) {
        let mut ws = Workspace::create().unwrap();
        let (db, _) = ws.create_database(None, "Notes", false).unwrap();
        let db = db.id();
        for (id, name, kind) in [
            ("made", "Created", PropertyKind::CreatedTime),
            ("by", "Created by", PropertyKind::CreatedBy),
            ("edited", "Edited", PropertyKind::EditedTime),
            ("editor", "Edited by", PropertyKind::EditedBy),
        ] {
            ws.put_property(db, &prop(id, name, kind)).unwrap();
        }
        let rows = ["One", "Two", "Three"].map(|t| ws.create_page(Some(db), t).unwrap().id());
        let ada = person("Ada@Example.com", "Ada Lovelace", Some("Ada@Example.com"));
        let grace = person("notion-user-1", "grace hopper", Some("grace@example.org"));
        let agent = person("agent:claude", "Claude", None);
        ws.set_row_history(
            rows[0],
            Some(at("2026-11-27T10:00:05Z")),
            Some(&ada),
            Some(at("2026-11-27T22:30:00Z")),
            Some(&agent),
        )
        .unwrap();
        ws.set_row_history(
            rows[1],
            Some(at("2026-11-27T10:00:40Z")),
            Some(&grace),
            None,
            None,
        )
        .unwrap();
        ws.set_row_history(rows[2], Some(at("2026-10-01T08:00:00Z")), None, None, None)
            .unwrap();
        (ws, db, rows)
    }

    fn cond(property: &str, op: FilterOp, value: Option<FilterValue>) -> Filter {
        Filter::Condition(FilterCondition {
            property: property.into(),
            op,
            value,
        })
    }

    fn id(s: &str) -> Option<FilterValue> {
        Some(FilterValue::Id(s.into()))
    }

    fn text(s: &str) -> Option<FilterValue> {
        Some(FilterValue::Text(s.into()))
    }

    /// The titles a view shows, group by group.
    fn shown(ws: &Workspace, db: PageId, view: &View, offset: i32) -> Vec<(String, Vec<String>)> {
        let now = DateTime::parse("2026-11-27T12:00").unwrap();
        Db::new(ws, now, offset)
            .query(db, view, now.day)
            .unwrap()
            .groups
            .into_iter()
            .map(|g| (g.label, g.rows.into_iter().map(|r| r.title).collect()))
            .collect()
    }

    fn filtered(ws: &Workspace, db: PageId, filter: Filter) -> Vec<String> {
        let mut view = View::new("v".into(), "View", Layout::Table);
        view.filter = Some(filter);
        shown(ws, db, &view, 0).remove(0).1
    }

    #[test]
    fn me_is_whoever_is_looking() {
        use FilterOp as O;
        let (ws, db, _) = history();
        let now = DateTime::parse("2026-11-27T12:00").unwrap();
        let seen = |me: Option<Person>, filter| -> Vec<String> {
            let mut view = View::new("v".into(), "View", Layout::Table);
            view.filter = Some(filter);
            let groups = Db::new(&ws, now, 0)
                .seen_by(me)
                .query(db, &view, now.day)
                .unwrap()
                .groups;
            groups
                .into_iter()
                .flat_map(|g| g.rows)
                .map(|r| r.title)
                .collect()
        };
        let ada = person("ada@example.com", "Ada", Some("ada@example.com"));
        let grace = person("grace@example.org", "Grace", Some("grace@example.org"));
        // The same filter shows each person their own rows.
        assert_eq!(
            seen(Some(ada.clone()), cond("by", O::Equals, id(ME))),
            ["One"]
        );
        assert_eq!(seen(Some(grace), cond("by", O::Equals, id(ME))), ["Two"]);
        assert_eq!(
            seen(Some(ada), cond("by", O::NotEquals, id(ME))),
            ["Two", "Three"]
        );
        // Nobody signed in: "Me" is no one.
        assert!(seen(None, cond("by", O::Equals, id(ME))).is_empty());
        assert_eq!(seen(None, cond("by", O::NotEquals, id(ME))).len(), 3);
    }

    #[test]
    fn created_by_and_edited_by_filter_as_people() {
        use FilterOp as O;
        let (ws, db, _) = history();
        let f = |filter| filtered(&ws, db, filter);
        // By ID, whatever its case, and by email when the ID is something else.
        assert_eq!(f(cond("by", O::Equals, id("ada@example.com"))), ["One"]);
        assert_eq!(f(cond("by", O::Contains, id("ADA@EXAMPLE.COM"))), ["One"]);
        assert_eq!(f(cond("by", O::Equals, id("Grace@Example.org"))), ["Two"]);
        assert_eq!(f(cond("by", O::Equals, id("notion-user-1"))), ["Two"]);
        assert_eq!(
            f(cond("by", O::NotEquals, id("ada@example.com"))),
            ["Two", "Three"]
        );
        assert_eq!(f(cond("editor", O::Equals, id("agent:claude"))), ["One"]);
        assert_eq!(
            f(cond("editor", O::NotContains, id("agent:claude"))),
            ["Two", "Three"]
        );
        // Typed text finds a name or an email, never an ID that is neither.
        assert_eq!(f(cond("by", O::Contains, text("HOPPER"))), ["Two"]);
        assert_eq!(f(cond("by", O::Equals, text("ada lovelace"))), ["One"]);
        assert_eq!(f(cond("by", O::Contains, text("example.org"))), ["Two"]);
        assert!(f(cond("by", O::Contains, text("notion-user"))).is_empty());
        assert_eq!(f(cond("by", O::IsEmpty, None)), ["Three"]);
        assert_eq!(f(cond("editor", O::IsNotEmpty, None)), ["One"]);
        // Nobody chosen yet: every row.
        assert_eq!(f(cond("by", O::Equals, id(""))).len(), 3);
    }

    #[test]
    fn created_by_sorts_and_groups_by_name() {
        let (ws, db, _) = history();
        let mut view = View::new("v".into(), "View", Layout::Table);
        view.sorts = vec![ViewSort {
            property: "by".into(),
            descending: true,
        }];
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["Two", "One", "Three"]);
        view.sorts.clear();
        view.group = Some(Grouping {
            property: "by".into(),
            hidden: vec!["notion-user-1".into()],
            hide_empty: false,
            date_unit: None,
            collapsed: Vec::new(),
        });
        let now = DateTime::parse("2026-11-27T12:00").unwrap();
        let groups = Db::new(&ws, now, 0)
            .query(db, &view, now.day)
            .unwrap()
            .groups;
        let seen: Vec<_> = groups
            .iter()
            .map(|g| (g.key.as_str(), g.label.as_str(), g.hidden, g.rows.len()))
            .collect();
        assert_eq!(
            seen,
            [
                ("ada@example.com", "Ada Lovelace", false, 1),
                ("notion-user-1", "grace hopper", true, 1),
                ("", "No Created by", false, 1),
            ]
        );
        // Nobody can be handed a row's maker: these groups give no value.
        assert!(groups.iter().all(|g| g.value.is_none()));
    }

    #[test]
    fn edited_time_sorts_to_the_minute_a_cell_shows() {
        let (mut ws, db, rows) = history();
        // An edit soon after another isn't recorded, so within a minute the stored times don't
        // say which row was edited last: One and Two, edited in the same minute, keep their
        // order both ways. Three was edited the minute after.
        for (row, when) in [
            (rows[0], "2026-11-27T22:30:10Z"),
            (rows[1], "2026-11-27T22:30:50Z"),
            (rows[2], "2026-11-27T22:31:00Z"),
        ] {
            ws.set_row_history(row, None, None, Some(at(when)), None)
                .unwrap();
        }
        let mut view = View::new("v".into(), "View", Layout::Table);
        view.sorts = vec![ViewSort {
            property: "edited".into(),
            descending: true,
        }];
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["Three", "One", "Two"]);
        view.sorts[0].descending = false;
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["One", "Two", "Three"]);
    }

    #[test]
    fn created_time_sorts_to_the_second_and_groups_by_date() {
        let (ws, db, _) = history();
        let mut view = View::new("v".into(), "View", Layout::Table);
        // One and Two were made in the same minute: the cells show the same time, the sort
        // still knows which came first.
        view.sorts = vec![ViewSort {
            property: "made".into(),
            descending: true,
        }];
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["Two", "One", "Three"]);
        view.sorts[0].descending = false;
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["Three", "One", "Two"]);
        // A row never edited was last edited when it was made.
        view.sorts[0].property = "edited".into();
        assert_eq!(shown(&ws, db, &view, 0)[0].1, ["Three", "Two", "One"]);

        view.sorts.clear();
        let mut by = |unit| {
            view.group = Some(Grouping {
                property: "made".into(),
                hidden: Vec::new(),
                hide_empty: true,
                date_unit: unit,
                collapsed: Vec::new(),
            });
            shown(&ws, db, &view, 0)
        };
        let rows = |r: &[&str]| r.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        // By month unless the view says otherwise, oldest first: not a group per minute.
        assert_eq!(
            by(None),
            [
                ("October 2026".to_owned(), rows(&["Three"])),
                ("November 2026".to_owned(), rows(&["One", "Two"])),
            ]
        );
        assert_eq!(
            by(Some(DateUnit::Year)),
            [("2026".to_owned(), rows(&["One", "Two", "Three"]))]
        );
        assert_eq!(
            by(Some(DateUnit::Day))[1],
            ("November 27, 2026".to_owned(), rows(&["One", "Two"]))
        );
    }

    #[test]
    fn created_and_edited_times_filter_in_the_persons_own_time() {
        use FilterOp as O;
        let (ws, db, _) = history();
        let on = |property: &str, day_: &str, offset: i32| {
            let mut view = View::new("v".into(), "View", Layout::Table);
            view.filter = Some(cond(
                property,
                O::Equals,
                Some(FilterValue::Date(day(day_))),
            ));
            shown(&ws, db, &view, offset).remove(0).1
        };
        assert_eq!(on("made", "2026-11-27", 0), ["One", "Two"]);
        // Edited at 22:30 UTC: the next day already, two hours east.
        assert_eq!(on("edited", "2026-11-27", 0), ["One", "Two"]);
        assert_eq!(on("edited", "2026-11-28", 120), ["One"]);
        assert_eq!(
            filtered(&ws, db, cond("made", O::PastWeek, None)),
            ["One", "Two"]
        );
        assert_eq!(
            filtered(
                &ws,
                db,
                cond(
                    "made",
                    O::Before,
                    Some(FilterValue::Relative(RelativeDay::OneMonthAgo))
                )
            ),
            ["Three"]
        );
    }

    #[test]
    fn weeks_start_where_the_workspace_says() {
        let mut ws = Workspace::create().unwrap();
        assert_eq!(week_start(&ws), 1);
        ws.set_setting(WEEK_START_SETTING, Some(SettingValue::Int(0)))
            .unwrap();
        assert_eq!(week_start(&ws), 0);
        // 29 November 2026 is a Sunday.
        let sunday = day("2026-11-29");
        assert_eq!(week_of(sunday, 1), day("2026-11-23"));
        assert_eq!(week_of(sunday, 0), sunday);
        assert_eq!(week_of(day("2026-11-28"), 0), day("2026-11-22"));
        assert_eq!(week_of(day("2026-11-28"), 6), day("2026-11-28"));
        let days = Days {
            today: sunday,
            week_start: 0,
        };
        assert_eq!(
            days.window(FilterOp::ThisWeek),
            Some((sunday, day("2026-12-05")))
        );
    }

    #[test]
    fn months_and_years_are_the_calendars() {
        assert_eq!(shift(day("2026-12-31"), 1), day("2027-01-01"));
        assert_eq!(shift(day("2024-03-01"), -1), day("2024-02-29"));
        assert_eq!(shift_months(day("2026-03-31"), -1), day("2026-02-28"));
        assert_eq!(shift_months(day("2026-01-31"), 1), day("2026-02-28"));
        assert_eq!(shift_months(day("2028-01-31"), 1), day("2028-02-29"));
        assert_eq!(shift_months(day("2026-11-27"), 2), day("2027-01-27"));
        assert_eq!(shift_months(day("2026-01-15"), -1), day("2025-12-15"));
        assert_eq!(shift_months(day("2028-02-29"), -12), day("2027-02-28"));
        let days = Days {
            today: day("2028-02-10"),
            week_start: 1,
        };
        assert_eq!(
            days.window(FilterOp::ThisMonth),
            Some((day("2028-02-01"), day("2028-02-29")))
        );
        assert_eq!(
            days.window(FilterOp::ThisYear),
            Some((day("2028-01-01"), day("2028-12-31")))
        );
        assert_eq!(
            days.window(FilterOp::PastMonth),
            Some((day("2028-01-10"), day("2028-02-10")))
        );
        assert_eq!(days.window(FilterOp::Equals), None);
        assert_eq!(
            days.relative(RelativeDay::OneWeekFromNow),
            day("2028-02-17")
        );
    }

    #[test]
    fn text_sorts_as_a_person_reads_it() {
        let mut names = vec![
            "item 10", "item 2", "item 02b", "item", "z", "é", "item 2a", "10", "9",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "9", "10", "item", "item 2", "item 2a", "item 02b", "item 10", "z", "é"
            ]
        );
        assert_eq!(natural("a007", "a7"), Ordering::Equal);
        assert_eq!(natural("", "a"), Ordering::Less);
    }

    #[test]
    fn keys_have_one_order_whatever_they_mix() {
        let date = |s: &str| {
            Key::Date(DateValue {
                start: DateTime::parse(s).unwrap(),
                end: None,
            })
        };
        // In order: numbers, text, checkboxes, dates, lists.
        let keys = [
            Key::Number(-1.0),
            Key::Number(2.0),
            Key::text("Apple"),
            Key::text("apple 2"),
            Key::Bool(false),
            Key::Bool(true),
            date("2026-11-27"),
            date("2026-11-27T09:00"),
            Key::list(vec![Key::Number(0.0)]),
            Key::list(vec![Key::Number(0.0), Key::Number(2.0)]),
            Key::list(vec![Key::Number(1.0)]),
        ];
        for (i, a) in keys.iter().enumerate() {
            for (j, b) in keys.iter().enumerate() {
                assert_eq!(a.compare(b), i.cmp(&j), "{a:?} and {b:?}");
            }
        }
        // Nothing to order by is no key, alone or in a list.
        assert_eq!(Key::number(f64::NAN), Key::Empty);
        assert_eq!(Key::text(""), Key::Empty);
        assert_eq!(Key::list(vec![Key::Empty]), Key::Empty);
        assert_eq!(Key::of(&F::Bool(false)), Key::Bool(false));
    }

    #[test]
    fn typed_numbers_are_plain_digits() {
        assert_eq!(typed_number(" 12 "), Some(12.0));
        assert_eq!(typed_number("-2.50"), Some(-2.5));
        for not in [
            "", "-", "1.", ".5", "1e3", "inf", "NaN", "0x10", "1,000", "+1", "12 pts",
        ] {
            assert_eq!(typed_number(not), None, "{not:?}");
        }
    }

    #[test]
    fn a_condition_is_unfinished_until_it_has_what_it_compares_with() {
        use FilterOp as O;
        let c = |op, value| FilterCondition {
            property: "p".into(),
            op,
            value,
        };
        assert!(unfinished(&c(O::Contains, None)));
        assert!(unfinished(&c(O::NotContains, text(" \t"))));
        assert!(unfinished(&c(O::Equals, id(""))));
        assert!(unfinished(&c(O::Before, None)));
        assert!(!unfinished(&c(O::Equals, text("x"))));
        assert!(!unfinished(&c(O::Equals, Some(FilterValue::Number(0.0)))));
        assert!(!unfinished(&c(
            O::Equals,
            Some(FilterValue::Checkbox(false))
        )));
        // These compare with nothing.
        for op in [
            O::IsEmpty,
            O::IsNotEmpty,
            O::PastWeek,
            O::NextYear,
            O::ThisMonth,
        ] {
            assert!(!unfinished(&c(op, None)));
        }
    }
}
