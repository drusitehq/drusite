// SPDX-License-Identifier: AGPL-3.0-or-later

//! Databases through the Core API: making them (from a template, for tasks), changing their
//! schemas and views, setting cells, and showing views ([`compute`]).

pub use drusite_db::{compute, markdown};
pub mod notion;
#[cfg(feature = "net")]
pub mod notion_api;
pub mod zip;

use drusite_model::database::{
    Color, DateTime, Layout, Person, PropertyDef, PropertyKind, Schema, SelectOption, StatusGroup,
    TITLE, Value, View, ViewProperty, short_id,
};
use drusite_model::journal::{DATE_COLUMN, MOOD_COLUMN};
use drusite_model::{BlockKind, Day, PageId, PageKind};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::api::{ApiError, ErrorCode, PageInfo};
use crate::engine::Core;
pub use compute::{Cell, RowGroup, RowView, ViewResult};

/// What a new database starts with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum Template {
    /// A title and a table.
    #[default]
    Empty,
    /// Tasks: status, due date, priority and assignee, with a board to work from.
    Tasks,
    /// The journal: an entry per day, with its date and mood, and a calendar.
    Journal,
    /// Meetings: their date, attendees, duration and status, and a calendar.
    Meetings,
}

/// The person's clock, which formulas and relative filters ("today") use.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Clock {
    /// The local date and time, `YYYY-MM-DDTHH:MM`.
    pub now: DateTime,
    /// Minutes ahead of UTC.
    pub utc_offset: i32,
}

impl Clock {
    /// UTC, for callers without a person's clock (agents, the Markdown folder).
    pub fn utc() -> Self {
        let now = time::OffsetDateTime::now_utc();
        let day = Day::new(now.year(), now.month().into(), now.day())
            .unwrap_or_else(|| unreachable!("today is a day"));
        Self {
            now: DateTime {
                day,
                minutes: Some(u16::from(now.hour()) * 60 + u16::from(now.minute())),
            },
            utc_offset: 0,
        }
    }
}

/// How a formula checks out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FormulaCheck {
    /// Its type, when Notion would accept it.
    pub result: Option<drusite_formula::Type>,
    pub error: Option<drusite_formula::Error>,
}

fn invalid(m: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Invalid, m)
}

/// Why property `def` won't take `value` (`None` clears it), if it won't: a computed property
/// takes nothing, and a stored one only a value of its type, an option only one it has.
fn refusal(def: &PropertyDef, value: Option<&Value>) -> Option<ApiError> {
    match &def.kind {
        PropertyKind::Title
        | PropertyKind::Relation {
            twin: Some(_),
            mirror: true,
            ..
        } => None,
        kind if kind.is_stored() => match value {
            Some(v) if !v.fits(kind) => Some(invalid(format!(
                "a {} property can't hold that value ({v:?})",
                kind.name()
            ))),
            Some(Value::Select(id) | Value::Status(id))
                if !def.options.iter().any(|o| &o.id == id) =>
            {
                Some(invalid("no such option"))
            }
            _ => None,
        },
        _ => Some(invalid("that property is computed, not set")),
    }
}

fn option(name: &str, color: Color, group: Option<StatusGroup>, position: f64) -> SelectOption {
    SelectOption {
        id: short_id(),
        name: name.into(),
        color,
        group,
        position,
    }
}

pub(crate) fn def(name: &str, kind: PropertyKind, position: f64) -> PropertyDef {
    PropertyDef {
        id: short_id(),
        name: name.into(),
        kind,
        options: Vec::new(),
        position,
        description: None,
    }
}

/// The default status options Notion gives a new status property.
pub fn default_status_options() -> Vec<SelectOption> {
    vec![
        option("Not started", Color::Default, Some(StatusGroup::ToDo), 0.0),
        option(
            "In progress",
            Color::Blue,
            Some(StatusGroup::InProgress),
            1.0,
        ),
        option("Done", Color::Green, Some(StatusGroup::Complete), 2.0),
    ]
}

impl Core {
    pub(crate) fn now_ms() -> i64 {
        crate::trash::now_ms()
    }

    /// The person this device acts as, for created-by and edited-by: its account, if signed in.
    pub(crate) fn me(&self) -> Option<Person> {
        let email = self.store.signed_in_email().ok().flatten()?;
        Some(Person {
            id: email.clone(),
            name: email.split('@').next().unwrap_or(&email).to_owned(),
            email: Some(email),
            agent: false,
        })
    }

    pub(crate) fn create_database(
        &mut self,
        parent: Option<PageId>,
        title: &str,
        inline: bool,
        template: Template,
    ) -> Result<(PageInfo, Schema), ApiError> {
        self.create_database_of(None, parent, title, inline, template)
    }

    /// [`Self::create_database`], from a page made for it (`Page::create_same`).
    pub(crate) fn create_database_of(
        &mut self,
        made: Option<drusite_crdt::Page>,
        parent: Option<PageId>,
        title: &str,
        inline: bool,
        template: Template,
    ) -> Result<(PageInfo, Schema), ApiError> {
        let (page, mut schema) = match made {
            Some(page) => self
                .workspace
                .create_database_of(page, parent, title, inline)?,
            None => self.workspace.create_database(parent, title, inline)?,
        };
        let db = page.id();
        self.store.create_page(&page)?;
        match template {
            Template::Empty => {}
            Template::Tasks => self.tasks_template(db, &mut schema)?,
            Template::Journal => self.journal_template(db, &mut schema)?,
            Template::Meetings => self.meetings_template(db, &mut schema)?,
        }
        self.save_workspace()?;
        let info = self
            .pages()?
            .into_iter()
            .find(|p| p.id == db)
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "database vanished"))?;
        Ok((info, self.workspace.schema(db)?))
    }

    fn tasks_template(&mut self, db: PageId, schema: &mut Schema) -> Result<(), ApiError> {
        let mut title = schema
            .property(TITLE)
            .cloned()
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "no title"))?;
        title.name = "Task".into();
        self.workspace.put_property(db, &title)?;
        let mut status = def("Status", PropertyKind::Status, 1.0);
        status.options = default_status_options();
        let due = def("Due", PropertyKind::Date, 2.0);
        let mut priority = def("Priority", PropertyKind::Select, 3.0);
        priority.options = vec![
            option("High", Color::Red, None, 0.0),
            option("Medium", Color::Yellow, None, 1.0),
            option("Low", Color::Gray, None, 2.0),
        ];
        let assignee = def("Assignee", PropertyKind::People, 4.0);
        for p in [&status, &due, &priority, &assignee] {
            self.workspace.put_property(db, p)?;
        }
        let shown = |ids: &[&str]| {
            ids.iter()
                .map(|id| ViewProperty {
                    id: (*id).to_owned(),
                    width: None,
                    wrap: None,
                })
                .collect::<Vec<_>>()
        };
        // The table the database came with becomes "All tasks"; the board comes first.
        let mut table = schema.views[0].clone();
        table.name = "All tasks".into();
        table.position = 1.0;
        table.properties = shown(&[TITLE, &status.id, &due.id, &priority.id, &assignee.id]);
        self.workspace.put_view(db, &table)?;
        let mut board = View::new(short_id(), "Board", Layout::Board);
        board.group = Some(drusite_model::database::Grouping {
            property: status.id.clone(),
            hidden: vec![String::new()],
            hide_empty: false,
            date_unit: None,
            collapsed: Vec::new(),
        });
        board.properties = shown(&[TITLE, &due.id, &priority.id, &assignee.id]);
        self.workspace.put_view(db, &board)?;
        let mut calendar = View::new(short_id(), "Calendar", Layout::Calendar);
        calendar.position = 2.0;
        calendar.date_property = Some(due.id.clone());
        calendar.properties = shown(&[TITLE]);
        self.workspace.put_view(db, &calendar)?;
        *schema = self.workspace.schema(db)?;
        Ok(())
    }

    /// The journal: Date and Mood (fixed IDs, which the journal finds them by), a calendar of the
    /// entries, and a table of them, newest first.
    fn journal_template(&mut self, db: PageId, schema: &mut Schema) -> Result<(), ApiError> {
        let mut date = def("Date", PropertyKind::Date, 1.0);
        date.id = DATE_COLUMN.into();
        let mut mood = def(
            "Mood",
            PropertyKind::Number {
                format: drusite_model::database::NumberFormat::Number,
            },
            2.0,
        );
        mood.id = MOOD_COLUMN.into();
        for p in [&date, &mood] {
            self.workspace.put_property(db, p)?;
        }
        let shown = |ids: &[&str]| {
            ids.iter()
                .map(|id| ViewProperty {
                    id: (*id).to_owned(),
                    width: None,
                    wrap: None,
                })
                .collect::<Vec<_>>()
        };
        let mut table = schema.views[0].clone();
        table.name = "All entries".into();
        table.position = 1.0;
        table.properties = shown(&[TITLE, DATE_COLUMN, MOOD_COLUMN]);
        table.sorts = vec![drusite_model::database::ViewSort {
            property: DATE_COLUMN.into(),
            descending: true,
        }];
        self.workspace.put_view(db, &table)?;
        // An ID of its own, for the one journal two devices make at once.
        let mut calendar = View::new("calendar".into(), "Calendar", Layout::Calendar);
        calendar.date_property = Some(DATE_COLUMN.into());
        calendar.properties = shown(&[TITLE]);
        self.workspace.put_view(db, &calendar)?;
        *schema = self.workspace.schema(db)?;
        Ok(())
    }

    /// Whether `db` is the journal's database, whose rows are journal entries.
    pub(crate) fn is_journal_database(&self, db: PageId) -> Result<bool, ApiError> {
        Ok(self.workspace.is_database(db) && self.settings()?.journal_parent == Some(db))
    }

    pub(crate) fn query_view(
        &self,
        db: PageId,
        view: Option<&str>,
        clock: Clock,
        adjust: Option<crate::api::ViewAdjust>,
    ) -> Result<ViewResult, ApiError> {
        let schema = self.workspace.schema(db)?;
        let mut view = match view {
            Some(id) => schema
                .views
                .iter()
                .find(|v| v.id == id)
                .cloned()
                .ok_or_else(|| invalid("no such view"))?,
            None => schema.views.first().cloned().unwrap_or_else(|| {
                let mut v = View::new(short_id(), "Table", Layout::Table);
                v.properties = schema
                    .properties
                    .iter()
                    .map(|p| ViewProperty {
                        id: p.id.clone(),
                        width: None,
                        wrap: None,
                    })
                    .collect();
                v
            }),
        };
        // Only this answer's copy changes: nothing is saved.
        if let Some(a) = adjust {
            view.filter = a.filter;
            view.sorts = a.sorts;
        }
        let db_ = compute::Db::new(&self.workspace, clock.now, clock.utc_offset).seen_by(self.me());
        db_.query(db, &view, clock.now.day).ok_or_else(|| {
            invalid(if db_.is_full() {
                "this database is too large to show"
            } else {
                "that page isn't a database"
            })
        })
    }

    pub(crate) fn row_cells(
        &self,
        row: PageId,
        clock: Clock,
    ) -> Result<Option<(Schema, RowView)>, ApiError> {
        let db = compute::Db::new(&self.workspace, clock.now, clock.utc_offset);
        Ok(db.row(row))
    }

    /// Adds or changes a property. A new relation with `twin_name` gets its other side in the
    /// related database too.
    pub(crate) fn put_property(
        &mut self,
        db: PageId,
        mut prop: PropertyDef,
        twin_name: Option<String>,
    ) -> Result<Schema, ApiError> {
        let schema = self.workspace.schema(db)?;
        let old = schema.property(&prop.id).cloned();
        if let PropertyKind::Formula { expression } = &prop.kind {
            // Refused here as Notion's editor refuses it.
            let expr = drusite_formula::parse(expression).map_err(|e| invalid(e.message))?;
            let mut with = schema.clone();
            with.properties.retain(|p| p.id != prop.id);
            with.properties.push(prop.clone());
            drusite_formula::check(&expr, &compute::Types(&with))
                .map_err(|e| invalid(e.message))?;
        }
        if prop.kind.has_options()
            && prop.options.is_empty()
            && old.is_none()
            && matches!(prop.kind, PropertyKind::Status)
        {
            prop.options = default_status_options();
        }
        if let PropertyKind::Relation {
            database: other,
            twin: None,
            mirror: false,
            single,
        } = prop.kind.clone()
            && let Some(name) = twin_name
        {
            if !self.workspace.is_database(other) {
                return Err(invalid("a relation must point at a database"));
            }
            let twin_id = short_id();
            let position = self
                .workspace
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
                    name
                },
                kind: PropertyKind::Relation {
                    database: db,
                    twin: Some(prop.id.clone()),
                    mirror: true,
                    single: false,
                },
                options: Vec::new(),
                position,
                description: None,
            };
            self.workspace.put_property(other, &twin)?;
            prop.kind = PropertyKind::Relation {
                database: other,
                twin: Some(twin_id),
                mirror: false,
                single,
            };
        }
        self.workspace.put_property(db, &prop)?;
        // A new property shows in every view that lists properties.
        if old.is_none() {
            for mut v in self.workspace.schema(db)?.views {
                if !v.properties.iter().any(|p| p.id == prop.id) {
                    v.properties.push(ViewProperty {
                        id: prop.id.clone(),
                        width: None,
                        wrap: None,
                    });
                    self.workspace.put_view(db, &v)?;
                }
            }
        }
        self.save_workspace()?;
        Ok(self.workspace.schema(db)?)
    }

    pub(crate) fn delete_property(&mut self, db: PageId, prop: &str) -> Result<Schema, ApiError> {
        if (prop == DATE_COLUMN || prop == MOOD_COLUMN) && self.is_journal_database(db)? {
            return Err(invalid("the journal keeps its Date and Mood"));
        }
        let schema = self.workspace.schema(db)?;
        if let Some(PropertyDef {
            kind:
                PropertyKind::Relation {
                    database,
                    twin: Some(twin),
                    ..
                },
            ..
        }) = schema.property(prop)
            && self.workspace.is_database(*database)
        {
            self.workspace.delete_property(*database, twin)?;
        }
        self.workspace.delete_property(db, prop)?;
        self.save_workspace()?;
        Ok(self.workspace.schema(db)?)
    }

    pub(crate) fn put_view(&mut self, db: PageId, view: &View) -> Result<Schema, ApiError> {
        self.workspace.put_view(db, view)?;
        self.save_workspace()?;
        Ok(self.workspace.schema(db)?)
    }

    pub(crate) fn delete_view(&mut self, db: PageId, view: &str) -> Result<Schema, ApiError> {
        if self.workspace.schema(db)?.views.len() <= 1 {
            return Err(invalid("a database keeps at least one view"));
        }
        self.workspace.delete_view(db, &view.to_owned())?;
        self.save_workspace()?;
        Ok(self.workspace.schema(db)?)
    }

    /// Sets one cell without saving (for imports and batches).
    pub(crate) fn set_cell_unsaved(
        &mut self,
        row: PageId,
        prop: &str,
        value: Option<Value>,
    ) -> Result<(), ApiError> {
        let db = self
            .workspace
            .database_of(row)
            .ok_or_else(|| invalid("that page isn't a row of a database"))?;
        let schema = self.workspace.schema(db)?;
        let def = schema
            .property(prop)
            .ok_or_else(|| invalid("no such property"))?
            .clone();
        let value = value.filter(|v| !v.is_empty());
        if let Some(e) = refusal(&def, value.as_ref()) {
            return Err(e);
        }
        match &def.kind {
            PropertyKind::Title => {
                let title = match &value {
                    Some(Value::Text(s)) => s.clone(),
                    _ => String::new(),
                };
                self.workspace.may_rename(row, &title)?;
                self.workspace.set_title(row, &title)?;
            }
            PropertyKind::Relation {
                database,
                twin: Some(twin),
                mirror: true,
                ..
            } => {
                // The far side: change the rows on the other end.
                let have = compute::Db::new(&self.workspace, Clock::utc().now, 0)
                    .far_side(row, *database, twin);
                let want = match &value {
                    Some(Value::Relation(p)) => p.clone(),
                    _ => Vec::new(),
                };
                let other = self.workspace.schema(*database)?;
                for p in have
                    .iter()
                    .filter(|p| !want.contains(p))
                    .chain(want.iter().filter(|p| !have.contains(p)))
                {
                    let mut links = match self.workspace.row(*p, &other)?.values.remove(twin) {
                        Some(Value::Relation(l)) => l,
                        _ => Vec::new(),
                    };
                    if want.contains(p) {
                        links.push(row);
                    } else {
                        links.retain(|x| *x != row);
                    }
                    self.workspace
                        .set_value(*p, twin, Some(&Value::Relation(links)))?;
                }
            }
            kind if kind.is_stored() => {
                let mut value = value;
                if let (PropertyKind::Relation { single: true, .. }, Some(Value::Relation(p))) =
                    (kind, &mut value)
                {
                    p.truncate(1);
                }
                self.workspace.set_value(row, prop, value.as_ref())?;
                // A journal entry is named after its day, so a new Date renames it.
                if prop == drusite_model::journal::DATE_COLUMN {
                    self.workspace.keep_entry_title(row)?;
                }
            }
            _ => return Err(invalid("that property is computed, not set")),
        }
        let me = self.me();
        self.workspace.touch_row(row, Self::now_ms(), me.as_ref())?;
        Ok(())
    }

    pub(crate) fn set_cell(
        &mut self,
        row: PageId,
        prop: &str,
        value: Option<Value>,
    ) -> Result<(), ApiError> {
        self.set_cell_unsaved(row, prop, value)?;
        self.save_workspace()
    }

    /// Makes a row, after `after` (or last), with `values`. New rows get the next unique ID and
    /// a status property's first to-do option, as in Notion.
    pub(crate) fn create_row(
        &mut self,
        db: PageId,
        title: &str,
        values: Vec<(String, Value)>,
        after: Option<PageId>,
    ) -> Result<PageInfo, ApiError> {
        let page = self.new_row(db, title, values, after)?;
        let row = page.id();
        self.store.create_page(&page)?;
        self.save_workspace()?;
        self.pages()?
            .into_iter()
            .find(|p| p.id == row)
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "row vanished"))
    }

    /// A copy of `row`, after it in its database: the same values (but its own ID number and
    /// its own created and edited history), the same icon and cover, and the same content. An
    /// inline database or a canvas on its page is copied too, under the copy, so the copy's page
    /// shows its own (as Notion's Duplicate does), not the row's. It's made whole or not at
    /// all.
    pub(crate) fn duplicate_row(&mut self, row: PageId) -> Result<PageInfo, ApiError> {
        let db = self.workspace.database_of(row).ok_or_else(|| {
            ApiError::new(ErrorCode::UnknownPage, "that page isn't a database's row")
        })?;
        if self.is_journal_database(db)? {
            return Err(ApiError::new(
                ErrorCode::Invalid,
                "a journal has one entry a day: it can't be copied",
            ));
        }
        let schema = self.workspace.schema(db)?;
        let values: Vec<(String, Value)> = self
            .values_to_copy(row, &schema)?
            .into_iter()
            .filter(|(id, v)| {
                // Its own number comes next; a value its property no longer takes (an option
                // deleted since) shows as nothing, and the copy leaves it out.
                schema.property(id).is_some_and(|p| {
                    !matches!(p.kind, PropertyKind::UniqueId { .. })
                        && refusal(p, Some(v)).is_none()
                })
            })
            .collect();
        let title = format!("{} (copy)", self.workspace.title(row)?);
        let mut page = self.new_row(db, &title, values, Some(row))?;
        let copy = page.id();
        if let Err(e) = self.copy_into(row, &mut page) {
            self.take_back_row(db, copy);
            return Err(e);
        }
        self.save_workspace()?;
        self.pages()?
            .into_iter()
            .find(|p| p.id == copy)
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "row vanished"))
    }

    /// A row's values as a copy of it takes them: a two-way relation's links held on the other
    /// side too (they aren't stored on this row).
    fn values_to_copy(
        &self,
        row: PageId,
        schema: &Schema,
    ) -> Result<Vec<(String, Value)>, ApiError> {
        let mut values: Vec<(String, Value)> = self
            .workspace
            .row(row, schema)?
            .values
            .into_iter()
            .collect();
        let db = compute::Db::new(&self.workspace, Clock::utc().now, 0);
        for p in &schema.properties {
            if let PropertyKind::Relation {
                database,
                twin: Some(twin),
                mirror: true,
                ..
            } = &p.kind
            {
                let links = db.far_side(row, *database, twin);
                if !links.is_empty() {
                    values.push((p.id.clone(), Value::Relation(links)));
                }
            }
        }
        // In schema order, so a copy is made the same way every time.
        values.sort_by_key(|(id, _)| schema.properties.iter().position(|p| &p.id == id));
        Ok(values)
    }

    /// Gives `to` (a new page) what's on `from`'s page: its icon, cover and tags, its content, and a
    /// copy of each inline database and canvas that content shows from under `from`; then
    /// stores `to` and every page made for it. A database or canvas shown from elsewhere stays
    /// a view of that one, as does a page card or a link to a page.
    fn copy_into(&mut self, from: PageId, to: &mut drusite_crdt::Page) -> Result<(), ApiError> {
        let mut made = Vec::new();
        self.copy_content(from, to, &mut made)?;
        self.store.create_page(to)?;
        for page in &made {
            self.store.create_page(page)?;
        }
        Ok(())
    }

    fn copy_content(
        &mut self,
        from: PageId,
        to: &mut drusite_crdt::Page,
        made: &mut Vec<drusite_crdt::Page>,
    ) -> Result<(), ApiError> {
        let mut blocks = self.page_blocks(from)?;
        let mut gone = Vec::new();
        for b in &mut blocks {
            let shown = match &b.kind {
                BlockKind::Database { database: p, .. } | BlockKind::Canvas { canvas: p, .. } => *p,
                _ => continue,
            };
            if self.workspace.parent(shown).ok().flatten() != Some(from) {
                continue;
            }
            if self.workspace.is_trashed(shown)? {
                // Nothing to show: the copy leaves the line out.
                gone.push(b.id);
                continue;
            }
            match &mut b.kind {
                BlockKind::Database { database, .. } => {
                    *database = self.copy_database(shown, to.id(), made)?;
                }
                BlockKind::Canvas { canvas, .. } => {
                    *canvas = self.copy_canvas(shown, to.id(), made)?;
                }
                _ => {}
            }
        }
        blocks.retain(|b| !gone.contains(&b.id));
        to.fill_from(&blocks, str::to_owned)?;
        let icon = self.workspace.icon(from)?;
        let cover = self.workspace.cover(from)?;
        self.workspace.set_icon(to.id(), icon.as_ref())?;
        for tag in self.workspace.tags(from)? {
            self.workspace.set_tag(to.id(), &tag, true)?;
        }
        self.workspace.set_cover(to.id(), cover.as_ref())?;
        Ok(())
    }

    /// A copy of canvas `from` under `parent`: its shapes, their text included.
    fn copy_canvas(
        &mut self,
        from: PageId,
        parent: PageId,
        made: &mut Vec<drusite_crdt::Page>,
    ) -> Result<PageId, ApiError> {
        let title = self.workspace.title(from)?;
        let mut page =
            self.workspace
                .create_page_of(Some(parent), &title, PageKind::Canvas, &[])?;
        let shapes = self.page_copy_any(from)?.shapes()?;
        let edits: Vec<_> = shapes
            .into_iter()
            .map(|s| drusite_model::canvas::ShapeEdit::Put { shape: Box::new(s) })
            .collect();
        page.edit_shapes(&edits)?;
        let id = page.id();
        made.push(page);
        Ok(id)
    }

    /// A copy of database `from` under `parent`: its properties, views and rows (each with its
    /// values and content). A relation to its own rows links the copy's rows; a two-way relation
    /// with another database becomes a one-way one holding the same links, since that
    /// database's side can only show the original.
    fn copy_database(
        &mut self,
        from: PageId,
        parent: PageId,
        made: &mut Vec<drusite_crdt::Page>,
    ) -> Result<PageId, ApiError> {
        let old = self.workspace.schema(from)?;
        let inline = self.workspace.is_inline(from)?;
        let (page, fresh) = self
            .workspace
            .create_database(Some(parent), &old.title, inline)?;
        let db = page.id();
        made.push(page);
        for v in &fresh.views {
            self.workspace.delete_view(db, &v.id)?;
        }
        let icon = self.workspace.icon(from)?;
        let cover = self.workspace.cover(from)?;
        self.workspace.set_icon(db, icon.as_ref())?;
        self.workspace.set_cover(db, cover.as_ref())?;
        let mut schema = old.clone();
        for p in &mut schema.properties {
            if let PropertyKind::Relation {
                database,
                twin,
                mirror,
                ..
            } = &mut p.kind
            {
                if *database == from {
                    *database = db;
                } else if twin.is_some() {
                    *twin = None;
                    *mirror = false;
                }
            }
            self.workspace.put_property(db, p)?;
        }
        for v in &old.views {
            self.workspace.put_view(db, v)?;
        }
        let rows = self.workspace.rows(from)?;
        let mut copies: Vec<drusite_crdt::Page> = Vec::with_capacity(rows.len());
        for r in &rows {
            let title = self.workspace.title(*r)?;
            let kind = self.workspace.kind(*r)?;
            copies.push(self.workspace.create_page_of(Some(db), &title, kind, &[])?);
        }
        let ids: std::collections::HashMap<PageId, PageId> = rows
            .iter()
            .copied()
            .zip(copies.iter().map(|c| c.id()))
            .collect();
        let new_id = |r: &PageId| ids.get(r).copied();
        let me = self.me();
        for (r, mut page) in rows.iter().zip(copies) {
            let to = page.id();
            for (prop, value) in self.values_to_copy(*r, &old)? {
                let Some(def) = schema.property(&prop) else {
                    continue;
                };
                let value = match (&def.kind, value) {
                    // A two-way relation among its own rows: the side that holds the links is
                    // copied, and this one shows them.
                    (PropertyKind::Relation { mirror: true, .. }, _) => continue,
                    // Links among its own rows go to their copies.
                    (PropertyKind::Relation { database, .. }, Value::Relation(links))
                        if *database == db =>
                    {
                        Value::Relation(links.iter().filter_map(new_id).collect())
                    }
                    (_, value) => value,
                };
                if prop != TITLE {
                    self.workspace.set_value(to, &prop, Some(&value))?;
                }
            }
            self.workspace.set_row_history(
                to,
                None,
                me.as_ref(),
                Some(Self::now_ms()),
                me.as_ref(),
            )?;
            if self.workspace.is_template(*r)? {
                self.workspace.set_template(to, true)?;
            }
            self.copy_content(*r, &mut page, made)?;
            made.push(page);
        }
        Ok(db)
    }

    /// A new row's page, with its values set, not yet stored or saved. A row of the journal's
    /// database is a journal entry. Values are checked before anything is made, and should
    /// setting one fail anyway, the row is taken back: there's no half-made row.
    pub(crate) fn new_row(
        &mut self,
        db: PageId,
        title: &str,
        values: Vec<(String, Value)>,
        after: Option<PageId>,
    ) -> Result<drusite_crdt::Page, ApiError> {
        let page = drusite_crdt::Page::create()?;
        self.new_row_of(&page, db, title, values, after)?;
        Ok(page)
    }

    /// [`Self::new_row`], for a page made already.
    pub(crate) fn new_row_of(
        &mut self,
        page: &drusite_crdt::Page,
        db: PageId,
        title: &str,
        mut values: Vec<(String, Value)>,
        after: Option<PageId>,
    ) -> Result<(), ApiError> {
        let schema = self.workspace.schema(db)?;
        for (prop, value) in &values {
            let def = schema
                .property(prop)
                .ok_or_else(|| invalid("no such property"))?;
            if let Some(e) = refusal(def, Some(value).filter(|v| !v.is_empty())) {
                return Err(e);
            }
        }
        // The title first: a journal entry's may be refused before anything else is set.
        values.sort_by_key(|(id, _)| id != TITLE);
        let kind = if self.is_journal_database(db)? {
            PageKind::Journal
        } else {
            PageKind::Page
        };
        self.workspace
            .place_page(page, Some(db), title, kind, &[])?;
        let row = page.id();
        self.fill_row(db, row, &schema, values, after)
            .inspect_err(|_| self.take_back_row(db, row))
    }

    /// Takes a row being made back out of the workspace, its subpages with it, after something
    /// failed: the links other databases' rows were given to it go first. Best effort, as the
    /// failure is what gets reported.
    fn take_back_row(&mut self, db: PageId, row: PageId) {
        if let Ok(schema) = self.workspace.schema(db) {
            for p in &schema.properties {
                if matches!(p.kind, PropertyKind::Relation { mirror: true, .. }) {
                    let _ = self.set_cell_unsaved(row, &p.id, None);
                }
            }
        }
        let _ = self.workspace.delete_page(row);
    }

    fn fill_row(
        &mut self,
        db: PageId,
        row: PageId,
        schema: &Schema,
        values: Vec<(String, Value)>,
        after: Option<PageId>,
    ) -> Result<(), ApiError> {
        if let Some(after) = after
            && self.workspace.database_of(after) == Some(db)
        {
            self.workspace.move_page_after(row, after)?;
        }
        let me = self.me();
        self.workspace.set_row_history(
            row,
            None,
            me.as_ref(),
            Some(Self::now_ms()),
            me.as_ref(),
        )?;
        for p in &schema.properties {
            match &p.kind {
                PropertyKind::UniqueId { .. } => {
                    let next = self.workspace.next_unique_id(db, &p.id)?;
                    self.workspace
                        .set_value(row, &p.id, Some(&Value::UniqueId(next)))?;
                }
                PropertyKind::Status if !values.iter().any(|(id, _)| id == &p.id) => {
                    if let Some(o) = p
                        .options
                        .iter()
                        .find(|o| o.group == Some(StatusGroup::ToDo))
                        .or(p.options.first())
                    {
                        self.workspace
                            .set_value(row, &p.id, Some(&Value::Status(o.id.clone())))?;
                    }
                }
                _ => {}
            }
        }
        for (prop, value) in values {
            self.set_cell_unsaved(row, &prop, Some(value))?;
        }
        Ok(())
    }

    pub(crate) fn check_formula(
        &self,
        db: PageId,
        expression: &str,
    ) -> Result<FormulaCheck, ApiError> {
        let schema = self.workspace.schema(db)?;
        Ok(
            match drusite_formula::parse(expression)
                .and_then(|e| drusite_formula::check(&e, &compute::Types(&schema)))
            {
                Ok(t) => FormulaCheck {
                    result: Some(t),
                    error: None,
                },
                Err(e) => FormulaCheck {
                    result: None,
                    error: Some(e),
                },
            },
        )
    }

    /// Gives `db`'s rows that have no unique ID one, as a database is shown (`drusite_crdt`'s
    /// `database` has the rule). Adding the property numbers the rows there already, but one
    /// added before this app did, or a row made on a device that hadn't seen the property yet,
    /// is filled in here. Only where this device may change the workspace; another device does
    /// it otherwise.
    pub(crate) fn number_rows(&mut self, db: PageId) -> Result<(), ApiError> {
        if self.workspace.is_guest() || !self.workspace.is_database(db) || !self.may_edit()? {
            return Ok(());
        }
        if self.workspace.number_all_rows(db)? > 0 {
            self.save_workspace()?;
        }
        Ok(())
    }

    /// A page was edited: note when, and by whom, if it's a row or shows that itself.
    pub(crate) fn row_touched(&mut self, page: PageId) {
        let me = self.me();
        let before = self.workspace.version();
        if self
            .workspace
            .note_edit(page, Self::now_ms(), me.as_ref())
            .is_ok()
            && self.workspace.version() != before
        {
            let _ = self.save_workspace();
        }
    }
}

impl Core {
    /// A database row's frontmatter (its values), or a database's schema block, for its file.
    pub(crate) fn database_front(
        &self,
        page: PageId,
        db: &compute::Db<'_>,
    ) -> (Vec<drusite_model::Property>, String) {
        if self.workspace.is_database(page) {
            return match self.workspace.schema(page) {
                Ok(s) => (Vec::new(), markdown::schema_yaml(&s)),
                Err(_) => (Vec::new(), String::new()),
            };
        }
        match db.row(page) {
            Some((schema, row)) => (markdown::row_properties(&schema, &row), String::new()),
            None => (Vec::new(), String::new()),
        }
    }

    /// A property read from a page's file, set on the page: a row's column when the database has
    /// one of that name, else its own, of the type `front` says or the page has it as.
    pub(crate) fn property_from_file(
        &mut self,
        page: PageId,
        p: &drusite_model::Property,
        front: &drusite_markdown::Frontmatter,
        as_elsewhere: bool,
    ) -> Result<(), ApiError> {
        if !self.row_property_from_file(page, &p.name, Some(&p.value))? {
            let said = markdown::Said {
                kind: front.types.get(&p.name).map(String::as_str),
                items: front.lists.get(&p.name).map(Vec::as_slice),
                as_elsewhere,
            };
            // One that can't be read as its type is left as it was, as a row's is.
            markdown::set_own(&mut self.workspace, page, p, said)?;
        }
        Ok(())
    }

    /// A property read from a row's file: its value when the database has a property of that
    /// name (true when it was taken as one), else nothing (it's the page's own property).
    pub(crate) fn row_property_from_file(
        &mut self,
        row: PageId,
        name: &str,
        value: Option<&drusite_model::PropertyValue>,
    ) -> Result<bool, ApiError> {
        let Some(db) = self.workspace.database_of(row) else {
            return Ok(false);
        };
        let schema = self.workspace.schema(db)?;
        let Some(def) = schema.property_named(name).cloned() else {
            return Ok(false);
        };
        if !def.kind.is_stored() || def.id == TITLE {
            // Computed values in the file are for reading; the title is the file's name.
            return Ok(true);
        }
        let parsed = match value {
            None => Some(None),
            Some(v) => markdown::value_from_property(&def, v, &self.workspace),
        };
        // A value that can't be read (an option that doesn't exist) is left as it was.
        if let Some(v) = parsed {
            self.workspace.set_value(row, &def.id, v.as_ref())?;
        }
        Ok(true)
    }
}
