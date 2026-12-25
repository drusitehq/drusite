// SPDX-License-Identifier: AGPL-3.0-or-later

//! The journal, page queries and the settings that sync with the account.

use drusite_crdt::SettingValue;
use drusite_model::journal::ASK_JOURNAL_SETTING;
use drusite_model::{Day, PageId, PageKind, PageQuery, Property, PropertyValue, journal, meeting};

use drusite_model::database::{DateTime, DateValue, Value};

use crate::api::{ApiError, ErrorCode, JournalDraft, PageInfo, Setting, Settings};
use crate::database::Template;
use crate::engine::Core;

const JOURNAL_PARENT: &str = journal::JOURNAL_PARENT_SETTING;
/// As the server reads it (`drusite_server::meetings::SUMMARY_INSTRUCTIONS_SETTING`).
const MEETING_INSTRUCTIONS: &str = "meetings.instructions";
const JOURNAL_TEMPLATE: &str = journal::JOURNAL_TEMPLATE_SETTING;
const WEEK_START: &str = "weekStart";

/// The title of the page journal entries go under when nobody has picked one.
pub const JOURNAL_TITLE: &str = "Journal";

impl Core {
    pub fn settings(&self) -> Result<Settings, ApiError> {
        let mut settings = Settings::default();
        // A page in the trash no longer counts.
        let exists = |id: PageId| self.workspace.is_trashed(id).is_ok_and(|t| !t);
        for (key, value) in self.workspace.settings()? {
            match (key.as_str(), value) {
                (JOURNAL_PARENT, SettingValue::Text(id)) => {
                    settings.journal_parent = id.parse().ok().filter(|&id| exists(id));
                }
                // Read below: only a template counts.
                (JOURNAL_TEMPLATE, _) => {}
                (WEEK_START, SettingValue::Int(day)) => {
                    settings.week_start = u8::try_from(day.clamp(0, 6)).unwrap_or(1);
                }
                (ASK_JOURNAL_SETTING, SettingValue::Bool(on)) => settings.ask_journal = on,
                (meeting::MEETINGS_PARENT_SETTING, SettingValue::Text(id)) => {
                    settings.meetings_parent = id.parse().ok().filter(|&id| exists(id));
                }
                (MEETING_INSTRUCTIONS, SettingValue::Text(t)) => {
                    settings.meeting_instructions = Some(t).filter(|t| !t.trim().is_empty());
                }
                _ => {}
            }
        }
        // A page that isn't a template (any more) reads as none.
        settings.journal_template = self.workspace.journal_template()?;
        Ok(settings)
    }

    /// Marks the journal's template, chosen before pages could be marked as templates, as one,
    /// once per workspace (`drusite_crdt`'s `templates` has the rule), so it stays the journal's
    /// template. Only where this device may change the workspace; another device does it
    /// otherwise.
    pub(crate) fn mark_journal_template(&mut self) -> Result<(), ApiError> {
        if self.workspace.is_guest() || !self.may_edit()? {
            return Ok(());
        }
        if self.workspace.mark_journal_template()? {
            self.save_workspace()?;
        }
        Ok(())
    }

    /// Puts right what devices did apart: the same page made on two, renames by an older app
    /// (`drusite_crdt`'s `twins` and `names`). Only where this device may change the workspace.
    pub(crate) fn settle_workspace(&mut self) -> Result<(), ApiError> {
        if self.may_edit()? {
            let twins = self.workspace.merge_twins()?;
            let renamed = self.workspace.take_old_renames()?;
            if twins || renamed {
                self.save_workspace()?;
            }
        }
        // An Obsidian vault brought in before pages had tags (or by an app from before) has
        // them as text.
        let may = self.may_change()?;
        if self.workspace.tags_from_properties(&may)? {
            self.save_workspace()?;
        }
        self.mark_journal_template()
    }

    pub(crate) fn set_setting(&mut self, setting: Setting) -> Result<(), ApiError> {
        let page = |id: Option<PageId>| -> Result<Option<SettingValue>, ApiError> {
            match id {
                Some(id) => {
                    self.workspace.title(id)?;
                    Ok(Some(SettingValue::Text(id.to_string())))
                }
                None => Ok(None),
            }
        };
        let (key, value) = match setting {
            Setting::JournalParent(id) => (JOURNAL_PARENT, page(id)?),
            Setting::JournalTemplate(id) => {
                let value = page(id)?;
                if let Some(id) = id
                    && !self.workspace.is_template(id)?
                {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "the journal's template is a page marked as a template (⋯ → Use as template)",
                    ));
                }
                (JOURNAL_TEMPLATE, value)
            }
            Setting::WeekStart(day) if day <= 6 => {
                (WEEK_START, Some(SettingValue::Int(i64::from(day))))
            }
            // Off is stored as absent: the default, and what an older device knows.
            Setting::AskJournal(on) => {
                (ASK_JOURNAL_SETTING, on.then_some(SettingValue::Bool(true)))
            }
            Setting::MeetingInstructions(text) => {
                let text = text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
                if text.as_ref().is_some_and(|t| t.chars().count() > 1000) {
                    return Err(ApiError::new(
                        ErrorCode::Invalid,
                        "instructions for summaries are up to 1,000 characters",
                    ));
                }
                (MEETING_INSTRUCTIONS, text.map(SettingValue::Text))
            }
            Setting::WeekStart(day) => {
                return Err(ApiError::new(
                    ErrorCode::Invalid,
                    format!("week start {day} isn't a weekday (0-6)"),
                ));
            }
        };
        self.workspace.set_setting(key, value)?;
        self.save_workspace()
    }

    pub(crate) fn query_pages(&self, query: &PageQuery) -> Result<Vec<PageInfo>, ApiError> {
        let mut pages: Vec<PageInfo> = self
            .pages()?
            .into_iter()
            .filter(|p| query.kind.is_none_or(|k| k == p.kind))
            // A template in the journal's database isn't a journal entry.
            .filter(|p| query.kind != Some(PageKind::Journal) || !p.template)
            .filter(|p| {
                query
                    .conditions
                    .iter()
                    .all(|c| c.matches(property(&p.properties, &c.property)))
            })
            .collect();
        if let Some(sort) = &query.sort {
            pages.sort_by(|a, b| {
                let order = if sort.by == "title" {
                    a.title.to_lowercase().cmp(&b.title.to_lowercase())
                } else {
                    // Pages without the property go last, whichever way the sort runs.
                    match (
                        property(&a.properties, &sort.by),
                        property(&b.properties, &sort.by),
                    ) {
                        (Some(x), Some(y)) => {
                            let o = x.compare(y);
                            if sort.descending { o.reverse() } else { o }
                        }
                        (Some(_), None) => return std::cmp::Ordering::Less,
                        (None, Some(_)) => return std::cmp::Ordering::Greater,
                        (None, None) => std::cmp::Ordering::Equal,
                    }
                };
                // Ties keep the order pages were made in.
                let order = if sort.by == "title" && sort.descending {
                    order.reverse()
                } else {
                    order
                };
                order.then(a.id.cmp(&b.id))
            });
        }
        if let Some(limit) = query.limit {
            pages.truncate(limit as usize);
        }
        Ok(pages)
    }

    /// The journal entry for `date`: the oldest one there is (two devices offline can each make
    /// one), or a new one made from the template.
    ///
    /// The entry made is the same page on every device (see [`Self::day_page`]): written in on two
    /// that haven't heard of each other, the day has one entry with both texts.
    pub(crate) fn journal_day(&mut self, date: Day) -> Result<(PageInfo, bool), ApiError> {
        if let Some(page) = self.journal_entry(date)? {
            return Ok((page, false));
        }
        let wanted = PropertyValue::Date(date);

        let settings = self.settings()?;
        let parent = match settings.journal_parent {
            Some(id) => id,
            None => self.make_journal_parent()?,
        };
        let mut blocks = match settings.journal_template {
            Some(id) => self.page_blocks(id)?,
            None => Vec::new(),
        };
        let from = template_mark(&blocks)?;
        for span in blocks.iter_mut().flat_map(|b| &mut b.spans) {
            span.text = fill_in(&span.text, date);
        }
        let page = self.day_page(parent, date, &from, &blocks)?;
        if self.workspace.is_database(parent) {
            // A row of the journal's database, its day in the Date column. A template that's a
            // row of this database gives the entry its other values too.
            let day = Value::Date(DateValue {
                start: DateTime {
                    day: date,
                    minutes: None,
                },
                end: None,
            });
            let mut values = match settings.journal_template {
                Some(t) => self.workspace.template_values(t, parent)?,
                None => Vec::new(),
            };
            values.push((journal::DATE_COLUMN.to_owned(), day));
            self.new_row_of(&page, parent, &date.title(), values, None)?;
            // Its ID says its day, not when it was made.
            self.workspace
                .set_row_history(page.id(), Some(Self::now_ms()), None, None, None)?;
        } else {
            self.workspace.place_page(
                &page,
                Some(parent),
                &date.title(),
                PageKind::Journal,
                &[Property {
                    name: journal::DATE.to_owned(),
                    value: wanted,
                }],
            )?;
            self.workspace
                .set_row_history(page.id(), Some(Self::now_ms()), None, None, None)?;
        }
        self.workspace.note_author(page.id(), self.me().as_ref())?;
        if let Some(t) = settings.journal_template {
            self.copy_look(t, page.id())?;
        }
        self.store.create_page(&page)?;
        self.save_workspace()?;
        let info = self
            .pages()?
            .into_iter()
            .find(|p| p.id == page.id())
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "journal entry vanished"))?;
        Ok((info, true))
    }

    /// A new page for `date`'s entry under `parent`, starting as `blocks`. Its ID comes from the
    /// journal, the day and the template (`from`), so every device makes the same page. Where the
    /// template isn't the same on two (it was changed, and one hasn't heard), they make two: one
    /// page with both templates' headings in it would be neither. One that was there before
    /// (deleted, or moved to another day) keeps its ID, and the next one along is taken.
    fn day_page(
        &self,
        parent: PageId,
        date: Day,
        from: &[u8],
        blocks: &[drusite_model::Block],
    ) -> Result<drusite_crdt::Page, ApiError> {
        let day = date.to_string();
        let mut n = 0_u64;
        loop {
            let id = PageId::derived(
                date.start_ms() + n,
                &[
                    b"journal entry",
                    parent.as_uuid().as_bytes(),
                    day.as_bytes(),
                    from,
                    &n.to_le_bytes(),
                ],
            );
            if !self.workspace.knew_page(id) && self.store.load(&id.to_string())?.is_none() {
                return Ok(drusite_crdt::Page::create_same(id, blocks)?);
            }
            n += 1;
        }
    }

    /// The entry for `date`, if there is one: the oldest (two devices offline can each make one).
    pub(crate) fn journal_entry(&self, date: Day) -> Result<Option<PageInfo>, ApiError> {
        let wanted = PropertyValue::Date(date);
        Ok(self
            .pages()?
            .into_iter()
            .filter(|p| p.kind == PageKind::Journal && !p.template)
            .filter(|p| property(&p.properties, journal::DATE) == Some(&wanted))
            .min_by_key(|p| p.id))
    }

    /// Gives `page` the icon, cover and tags of `template`.
    fn copy_look(&mut self, template: PageId, page: PageId) -> Result<(), ApiError> {
        let icon = self.workspace.icon(template)?;
        let cover = self.workspace.cover(template)?;
        self.workspace.set_icon(page, icon.as_ref())?;
        self.workspace.set_cover(page, cover.as_ref())?;
        for tag in self.workspace.tags(template)? {
            self.workspace.set_tag(page, &tag, true)?;
        }
        Ok(())
    }

    /// How a new entry for `date` would start, made as [`Self::journal_day`] makes one but kept
    /// in memory: nothing is stored, not even the journal itself.
    pub(crate) fn journal_draft(&mut self, date: Day) -> Result<JournalDraft, ApiError> {
        let mut page = drusite_crdt::Page::create()?;
        let (mut icon, mut cover, mut tags) = (None, None, Vec::new());
        if let Some(template) = self.settings()?.journal_template {
            let blocks = self.page_blocks(template)?;
            page.fill_from(&blocks, |text| fill_in(text, date))?;
            icon = self.workspace.icon(template)?;
            cover = self.workspace.cover(template)?;
            tags = self
                .workspace
                .pages()?
                .into_iter()
                .find(|p| p.id == template)
                .map(|p| p.tags)
                .unwrap_or_default();
        }
        Ok(JournalDraft {
            title: date.title(),
            icon,
            cover,
            tags,
            blocks: page.blocks()?,
        })
    }

    /// A top-level "Journal" database, remembered in the settings. The first one is the same page
    /// on every device of the account, as a day's entry is, so two devices that each write in a
    /// workspace without a journal don't make two.
    fn make_journal_parent(&mut self) -> Result<PageId, ApiError> {
        let made = match self.store.account_user()? {
            Some(user) => {
                let ws = *self.workspace.id().as_uuid();
                let id = PageId::derived(0, &[b"the journal", ws.as_bytes(), user.as_bytes()]);
                (!self.workspace.knew_page(id) && self.store.load(&id.to_string())?.is_none())
                    .then(|| drusite_crdt::Page::create_same(id, &[]))
                    .transpose()?
            }
            None => None,
        };
        let (page, _) =
            self.create_database_of(made, None, JOURNAL_TITLE, false, Template::Journal)?;
        self.workspace.set_setting(
            JOURNAL_PARENT,
            Some(SettingValue::Text(page.id.to_string())),
        )?;
        self.save_workspace()?;
        Ok(page.id)
    }

    /// A journal entry that's a row of a database keeps its date and mood in the Date and Mood
    /// columns; they're shown as its `Date` and `Mood`, as an entry under a page has them.
    pub(crate) fn entry_properties(&self, pages: &mut [PageInfo]) -> Result<(), ApiError> {
        let mut schemas = std::collections::HashMap::new();
        for page in pages.iter_mut().filter(|p| p.kind == PageKind::Journal) {
            let Some(db) = page.parent.filter(|&p| self.workspace.is_database(p)) else {
                continue;
            };
            let schema = match schemas.entry(db) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(self.workspace.schema(db)?)
                }
            };
            let mut values = self.workspace.row(page.id, schema)?.values;
            page.properties
                .retain(|p| p.name != journal::DATE && p.name != journal::MOOD);
            if let Some(Value::Date(d)) = values.remove(journal::DATE_COLUMN) {
                page.properties.push(Property {
                    name: journal::DATE.to_owned(),
                    value: PropertyValue::Date(d.start.day),
                });
            }
            if let Some(Value::Number(n)) = values.remove(journal::MOOD_COLUMN) {
                page.properties.push(Property {
                    name: journal::MOOD.to_owned(),
                    value: PropertyValue::Number(n),
                });
            }
            page.properties.sort_by(|a, b| a.name.cmp(&b.name));
        }
        Ok(())
    }

    /// Sets a page's property. An entry's `Date` and `Mood`, when it's a row, are its columns.
    pub(crate) fn set_page_property(
        &mut self,
        page: PageId,
        name: &str,
        value: Option<&PropertyValue>,
    ) -> Result<(), ApiError> {
        let column = match name {
            journal::DATE => journal::DATE_COLUMN,
            journal::MOOD => journal::MOOD_COLUMN,
            _ => "",
        };
        let row = !column.is_empty()
            && self.workspace.database_of(page).is_some()
            && self.workspace.kind(page)? == PageKind::Journal;
        if !row {
            self.workspace.set_property(page, name, value)?;
            // A journal entry is named after its day, so a new Date renames it.
            self.workspace.keep_entry_title(page)?;
            self.save_workspace()?;
            self.row_touched(page);
            return Ok(());
        }
        let value = match value {
            None => None,
            Some(PropertyValue::Date(day)) => Some(Value::Date(DateValue {
                start: DateTime {
                    day: *day,
                    minutes: None,
                },
                end: None,
            })),
            Some(PropertyValue::Number(n)) => Some(Value::Number(*n)),
            Some(_) => {
                return Err(ApiError::new(
                    ErrorCode::Invalid,
                    format!("an entry's {name} can't hold that"),
                ));
            }
        };
        self.set_cell(page, column, value)
    }

    /// A page's blocks, from its open copy if it's open.
    pub(crate) fn page_blocks(
        &mut self,
        id: PageId,
    ) -> Result<Vec<drusite_model::Block>, ApiError> {
        if let Some(open) = self.open.get(&id) {
            return Ok(open.page.blocks()?);
        }
        Ok(self.store.load_page(id)?.0.blocks()?)
    }
}

fn property<'a>(properties: &'a [Property], name: &str) -> Option<&'a PropertyValue> {
    properties.iter().find(|p| p.name == name).map(|p| &p.value)
}

/// Tells a template from any other, and from itself once it's changed; empty for none. It ends up in
/// a page's ID, which a server that can't read the workspace sees. The first block's ID, which it
/// doesn't, keeps it from being used to check a guess at what the template says.
fn template_mark(blocks: &[drusite_model::Block]) -> Result<Vec<u8>, ApiError> {
    let Some(first) = blocks.first() else {
        return Ok(Vec::new());
    };
    let mut parts = vec![first.id.as_uuid().as_bytes().to_vec()];
    for b in blocks {
        parts.push(
            serde_json::to_vec(&(&b.kind, &b.spans, b.indent, b.style))
                .map_err(|e| ApiError::new(ErrorCode::Internal, e.to_string()))?,
        );
    }
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    Ok(drusite_model::derive(&parts).to_vec())
}

/// Fills in a template's placeholders for `date`.
fn fill_in(text: &str, date: Day) -> String {
    if !text.contains("{{") {
        return text.to_owned();
    }
    text.replace("{{date}}", &date.to_string())
        .replace("{{title}}", &date.title())
        .replace("{{weekday}}", date.weekday())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::{Arc, Mutex};

    use drusite_model::{BlockKind, Comparison, Condition, HeadingLevel, Sort};

    use super::*;
    use crate::StoreKey;
    use crate::api::{Command, Edit, Event, Response};

    struct Fixture {
        core: Core,
        events: Arc<Mutex<Vec<Event>>>,
        _dir: tempfile::TempDir,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let core = Core::open(
            dir.path(),
            &StoreKey::generate().unwrap(),
            Box::new(move |e| sink.lock().unwrap().push(e)),
        )
        .unwrap();
        Fixture {
            core,
            events,
            _dir: dir,
        }
    }

    fn day(s: &str) -> Day {
        s.parse().unwrap()
    }

    fn open_day(core: &mut Core, date: &str) -> (PageInfo, bool) {
        match core
            .handle(Command::OpenJournalDay { date: day(date) })
            .unwrap()
        {
            Response::JournalDay { page, created } => (page, created),
            other => panic!("{other:?}"),
        }
    }

    fn set_mood(core: &mut Core, page: PageId, mood: f64) {
        core.handle(Command::SetProperty {
            page,
            name: journal::MOOD.into(),
            value: Some(PropertyValue::Number(mood)),
        })
        .unwrap();
    }

    fn settings(core: &mut Core) -> Settings {
        match core.handle(Command::Settings).unwrap() {
            Response::Settings { settings } => settings,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_day_is_made_once_under_the_journal() {
        let mut f = fixture();
        let (entry, created) = open_day(&mut f.core, "2026-11-26");
        assert!(created);
        assert_eq!(entry.kind, PageKind::Journal);
        assert_eq!(entry.title, "Thursday, 26 November 2026");
        assert_eq!(
            entry.properties,
            [Property {
                name: "Date".into(),
                value: PropertyValue::Date(day("2026-11-26")),
            }]
        );
        let parent = settings(&mut f.core).journal_parent.unwrap();
        assert_eq!(entry.parent, Some(parent));
        assert_eq!(f.core.workspace.title(parent).unwrap(), JOURNAL_TITLE);

        let (again, created) = open_day(&mut f.core, "2026-11-26");
        assert!(!created);
        assert_eq!(again.id, entry.id);
        let (next, _) = open_day(&mut f.core, "2026-11-27");
        assert_eq!(next.parent, Some(parent));
        assert_ne!(next.id, entry.id);
    }

    fn listed(core: &mut Core, page: PageId) -> PageInfo {
        let Response::Pages { pages } = core.handle(Command::ListPages).unwrap() else {
            panic!()
        };
        pages.into_iter().find(|p| p.id == page).unwrap()
    }

    #[test]
    fn an_entry_lists_its_day_from_its_date_not_its_title() {
        let mut f = fixture();
        let (entry, _) = open_day(&mut f.core, "2026-11-26");
        assert_eq!(entry.day, Some(day("2026-11-26")));
        let parent = settings(&mut f.core).journal_parent.unwrap();
        assert_eq!(listed(&mut f.core, parent).day, None);

        // An entry is named after its day: it can't be renamed (but its own name is fine)...
        let e = f
            .core
            .handle(Command::RenamePage {
                page: entry.id,
                title: "Rain".into(),
            })
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid, "{}", e.message);
        assert!(e.message.contains("named after its day"), "{}", e.message);
        f.core
            .handle(Command::RenamePage {
                page: entry.id,
                title: "Thursday, 26 November 2026".into(),
            })
            .unwrap();
        assert_eq!(
            listed(&mut f.core, entry.id).title,
            "Thursday, 26 November 2026"
        );
        // ...and a new Date moves it and renames it.
        f.core
            .handle(Command::SetProperty {
                page: entry.id,
                name: journal::DATE.into(),
                value: Some(PropertyValue::Date(day("2025-02-03"))),
            })
            .unwrap();
        let moved = listed(&mut f.core, entry.id);
        assert_eq!(moved.day, Some(day("2025-02-03")));
        assert_eq!(moved.title, "Monday, 3 February 2025");
    }

    #[test]
    fn a_template_in_the_journal_keeps_any_name() {
        let mut f = fixture();
        let (entry, _) = open_day(&mut f.core, "2026-11-26");
        mark(&mut f.core, entry.id, true);
        f.core
            .handle(Command::RenamePage {
                page: entry.id,
                title: "Daily template".into(),
            })
            .unwrap();
        assert_eq!(listed(&mut f.core, entry.id).title, "Daily template");
    }

    #[test]
    fn the_journal_is_a_database_and_entries_are_its_rows() {
        let mut f = fixture();
        let (entry, _) = open_day(&mut f.core, "2026-11-26");
        let db = settings(&mut f.core).journal_parent.unwrap();
        assert!(f.core.workspace.is_database(db));
        let schema = f.core.workspace.schema(db).unwrap();
        let names: Vec<_> = schema
            .properties
            .iter()
            .map(|p| (p.id.as_str(), p.name.as_str()))
            .collect();
        assert!(names.contains(&(journal::DATE_COLUMN, "Date")));
        assert!(names.contains(&(journal::MOOD_COLUMN, "Mood")));
        assert!(
            schema
                .views
                .iter()
                .any(|v| v.date_property.as_deref() == Some(journal::DATE_COLUMN))
        );

        // The day is in the Date column; the mood picker's Mood lands in the Mood column.
        set_mood(&mut f.core, entry.id, 4.0);
        let row = f.core.workspace.row(entry.id, &schema).unwrap();
        assert!(
            matches!(row.values.get(journal::DATE_COLUMN), Some(Value::Date(d)) if d.start.day == day("2026-11-26"))
        );
        assert_eq!(
            row.values.get(journal::MOOD_COLUMN),
            Some(&Value::Number(4.0))
        );
        // ...and both read back as the entry's Date and Mood.
        let (again, created) = open_day(&mut f.core, "2026-11-26");
        assert!(!created);
        assert_eq!(
            again.properties,
            [
                Property {
                    name: "Date".into(),
                    value: PropertyValue::Date(day("2026-11-26"))
                },
                Property {
                    name: "Mood".into(),
                    value: PropertyValue::Number(4.0)
                },
            ]
        );
        set_mood_none(&mut f.core, entry.id);
        assert_eq!(
            f.core
                .workspace
                .row(entry.id, &schema)
                .unwrap()
                .values
                .get(journal::MOOD_COLUMN),
            None
        );

        // Other columns are the database's own.
        let mut sleep = schema.properties[0].clone();
        sleep.id = "sleep".into();
        sleep.name = "Sleep".into();
        sleep.kind = drusite_model::database::PropertyKind::Number {
            format: Default::default(),
        };
        f.core.put_property(db, sleep, None).unwrap();
        f.core
            .set_cell(entry.id, "sleep", Some(Value::Number(7.5)))
            .unwrap();
        let schema = f.core.workspace.schema(db).unwrap();
        assert_eq!(
            f.core
                .workspace
                .row(entry.id, &schema)
                .unwrap()
                .values
                .get("sleep"),
            Some(&Value::Number(7.5))
        );

        // A row made in the database's views is an entry too, found by its day.
        let made = f
            .core
            .create_row(
                db,
                "",
                vec![(
                    journal::DATE_COLUMN.into(),
                    Value::Date(DateValue {
                        start: DateTime {
                            day: day("2026-11-20"),
                            minutes: None,
                        },
                        end: None,
                    }),
                )],
                None,
            )
            .unwrap();
        assert_eq!(made.kind, PageKind::Journal);
        let (found, created) = open_day(&mut f.core, "2026-11-20");
        assert!(!created);
        assert_eq!(found.id, made.id);

        // Date and Mood stay.
        assert!(f.core.delete_property(db, journal::DATE_COLUMN).is_err());
        assert!(f.core.delete_property(db, journal::MOOD_COLUMN).is_err());
    }

    fn set_mood_none(core: &mut Core, page: PageId) {
        core.handle(Command::SetProperty {
            page,
            name: journal::MOOD.into(),
            value: None,
        })
        .unwrap();
    }

    /// A template page: a heading with a placeholder, then an empty to-do. Set as the journal's.
    fn make_template(core: &mut Core) -> PageId {
        let Response::PageCreated { page: template } = core
            .handle(Command::CreatePage {
                parent: None,
                title: "Daily template".into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        let Response::Opened { view } = core
            .handle(Command::OpenPage { page: template.id })
            .unwrap()
        else {
            panic!()
        };
        let first = view.blocks[0].id;
        core.handle(Command::Edit {
            page: template.id,
            edits: vec![
                Edit::SetKind {
                    block: first,
                    kind: BlockKind::Heading {
                        level: HeadingLevel::H2,
                    },
                },
                Edit::InsertText {
                    block: first,
                    pos: 0,
                    text: "How was {{weekday}}?".into(),
                },
                Edit::Split {
                    block: first,
                    pos: 20,
                    kind: BlockKind::Todo { checked: false },
                },
            ],
        })
        .unwrap();
        core.handle(Command::ClosePage { page: template.id })
            .unwrap();
        mark(core, template.id, true);
        core.handle(Command::SetSetting {
            setting: Setting::JournalTemplate(Some(template.id)),
        })
        .unwrap();
        template.id
    }

    fn mark(core: &mut Core, page: PageId, template: bool) {
        core.handle(Command::SetPageTemplate { page, template })
            .unwrap();
    }

    fn open_view(core: &mut Core, page: PageId) -> crate::api::PageView {
        let Response::Opened { view } = core.handle(Command::OpenPage { page }).unwrap() else {
            panic!()
        };
        view
    }

    fn peek(core: &mut Core, date: &str) -> (Option<PageInfo>, Option<JournalDraft>) {
        match core
            .handle(Command::PeekJournalDay { date: day(date) })
            .unwrap()
        {
            Response::JournalPeek { page, draft } => (page, draft),
            other => panic!("{other:?}"),
        }
    }

    fn entries(core: &mut Core, date: &str) -> Vec<PageInfo> {
        let wanted = PropertyValue::Date(day(date));
        core.pages()
            .unwrap()
            .into_iter()
            .filter(|p| p.kind == PageKind::Journal)
            .filter(|p| property(&p.properties, journal::DATE) == Some(&wanted))
            .collect()
    }

    #[test]
    fn a_day_is_made_from_the_template() {
        let mut f = fixture();
        make_template(&mut f.core);
        let (entry, _) = open_day(&mut f.core, "2026-11-26");
        let view = open_view(&mut f.core, entry.id);
        let texts: Vec<_> = view.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(texts, ["How was Thursday?", ""]);
        assert_eq!(view.blocks[1].kind, BlockKind::Todo { checked: false });
    }

    /// Opening a day without writing in it stores nothing: no entry, and not even the journal.
    #[test]
    fn peeking_at_a_day_stores_nothing() {
        let mut f = fixture();
        // Without a template: the date as the title and one empty paragraph.
        let before = f.core.pages().unwrap();
        let (page, draft) = peek(&mut f.core, "2026-11-26");
        assert!(page.is_none());
        let draft = draft.unwrap();
        assert_eq!(draft.title, "Thursday, 26 November 2026");
        assert_eq!(draft.blocks.len(), 1);
        assert_eq!(draft.blocks[0].kind, BlockKind::Paragraph);
        assert_eq!(draft.blocks[0].text(), "");
        assert_eq!(f.core.pages().unwrap(), before);
        assert_eq!(settings(&mut f.core).journal_parent, None);

        // With one: its blocks, filled in for the day, as the entry would have them.
        make_template(&mut f.core);
        let before = f.core.pages().unwrap();
        f.events.lock().unwrap().clear();
        let (page, draft) = peek(&mut f.core, "2026-11-27");
        assert!(page.is_none());
        let draft = draft.unwrap();
        let texts: Vec<_> = draft.blocks.iter().map(|b| b.text()).collect();
        assert_eq!(texts, ["How was Friday?", ""]);
        assert_eq!(
            draft.blocks[0].kind,
            BlockKind::Heading {
                level: HeadingLevel::H2
            }
        );
        assert_eq!(draft.blocks[1].kind, BlockKind::Todo { checked: false });
        // Peeking again, and at other days, still stores nothing and tells nobody of a change.
        peek(&mut f.core, "2026-11-27");
        peek(&mut f.core, "2026-12-01");
        assert_eq!(f.core.pages().unwrap(), before);
        assert!(entries(&mut f.core, "2026-11-27").is_empty());
        assert_eq!(settings(&mut f.core).journal_parent, None);
        assert!(
            !f.events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, Event::PagesChanged { .. })),
            "a peek changed the page tree"
        );

        // A day that has an entry answers with it, and no draft.
        let (entry, _) = open_day(&mut f.core, "2026-11-28");
        let (page, draft) = peek(&mut f.core, "2026-11-28");
        assert_eq!(page.map(|p| p.id), Some(entry.id));
        assert!(draft.is_none());
    }

    /// The UI's first change makes the entry, once: from the template, with the draft's blocks
    /// in the draft's order, so the change lands where it was made.
    #[test]
    fn the_first_edit_makes_one_entry_from_the_template() {
        let mut f = fixture();
        make_template(&mut f.core);
        let (_, draft) = peek(&mut f.core, "2026-11-26");
        let draft = draft.unwrap();

        // The first keystroke: the UI makes the entry, opens it and types into the block at
        // the draft block's place.
        let (entry, created) = open_day(&mut f.core, "2026-11-26");
        assert!(created);
        assert_eq!(entry.title, draft.title);
        let view = open_view(&mut f.core, entry.id);
        let shape = |blocks: &[drusite_model::Block]| -> Vec<(BlockKind, String)> {
            blocks.iter().map(|b| (b.kind.clone(), b.text())).collect()
        };
        assert_eq!(shape(&view.blocks), shape(&draft.blocks));
        let todo = view.blocks[1].id;
        f.core
            .handle(Command::Edit {
                page: entry.id,
                edits: vec![Edit::InsertText {
                    block: todo,
                    pos: 0,
                    text: "Walk".into(),
                }],
            })
            .unwrap();

        // Later changes, and opening the day again, find that entry: still only the one.
        let (again, created) = open_day(&mut f.core, "2026-11-26");
        assert!(!created);
        assert_eq!(again.id, entry.id);
        set_mood(&mut f.core, entry.id, 4.0);
        let (page, draft) = peek(&mut f.core, "2026-11-26");
        assert_eq!(page.map(|p| p.id), Some(entry.id));
        assert!(draft.is_none());
        assert_eq!(entries(&mut f.core, "2026-11-26").len(), 1);
        let texts: Vec<_> = open_view(&mut f.core, entry.id)
            .blocks
            .iter()
            .map(|b| b.text())
            .collect();
        assert_eq!(texts, ["How was Thursday?", "Walk"]);
    }

    #[test]
    fn queries_filter_sort_and_limit() {
        let mut f = fixture();
        for (date, mood) in [
            ("2026-11-20", 2.0),
            ("2026-11-21", 5.0),
            ("2026-11-22", 4.0),
            ("2026-11-23", 1.0),
        ] {
            let (page, _) = open_day(&mut f.core, date);
            set_mood(&mut f.core, page.id, mood);
        }
        open_day(&mut f.core, "2026-11-24"); // no mood yet
        let query = PageQuery {
            kind: Some(PageKind::Journal),
            conditions: vec![Condition {
                property: journal::MOOD.into(),
                comparison: Comparison::GreaterOrEqual,
                value: Some(PropertyValue::Number(4.0)),
            }],
            sort: Some(Sort {
                by: journal::DATE.into(),
                descending: true,
            }),
            limit: None,
        };
        let Response::Pages { pages } = f.core.handle(Command::QueryPages { query }).unwrap()
        else {
            panic!()
        };
        let titles: Vec<_> = pages.iter().map(|p| p.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Sunday, 22 November 2026", "Saturday, 21 November 2026"]
        );

        // Sorting by mood puts the entry without one last; the limit applies after sorting.
        let query = PageQuery {
            kind: Some(PageKind::Journal),
            conditions: vec![],
            sort: Some(Sort {
                by: journal::MOOD.into(),
                descending: false,
            }),
            limit: Some(5),
        };
        let Response::Pages { pages } = f.core.handle(Command::QueryPages { query }).unwrap()
        else {
            panic!()
        };
        let moods: Vec<_> = pages
            .iter()
            .map(|p| property(&p.properties, journal::MOOD).and_then(PropertyValue::as_number))
            .collect();
        assert_eq!(moods, [Some(1.0), Some(2.0), Some(4.0), Some(5.0), None]);
        // The Journal page itself isn't a journal entry.
        assert!(pages.iter().all(|p| p.kind == PageKind::Journal));
    }

    #[test]
    fn settings_are_checked_and_announced() {
        let mut f = fixture();
        assert_eq!(settings(&mut f.core), Settings::default());
        f.core
            .handle(Command::SetSetting {
                setting: Setting::WeekStart(0),
            })
            .unwrap();
        assert_eq!(settings(&mut f.core).week_start, 0);
        assert!(
            f.events.lock().unwrap().iter().any(
                |e| matches!(e, Event::SettingsChanged { settings } if settings.week_start == 0)
            )
        );
        assert!(
            f.core
                .handle(Command::SetSetting {
                    setting: Setting::WeekStart(7)
                })
                .is_err()
        );
        assert!(
            f.core
                .handle(Command::SetSetting {
                    setting: Setting::JournalTemplate(Some(PageId::new()))
                })
                .is_err()
        );
        // The journal page, an entry or a database can't be the template.
        let (entry, _) = open_day(&mut f.core, "2026-02-02");
        let entry = entry.id;
        let journal = settings(&mut f.core).journal_parent.unwrap();
        for id in [journal, entry] {
            assert!(
                f.core
                    .handle(Command::SetSetting {
                        setting: Setting::JournalTemplate(Some(id))
                    })
                    .is_err(),
                "{id}"
            );
        }
        // A template that is later deleted reads as none.
        let Response::PageCreated { page } = f
            .core
            .handle(Command::CreatePage {
                parent: None,
                title: "t".into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        // Only once it's marked as a template.
        assert!(
            f.core
                .handle(Command::SetSetting {
                    setting: Setting::JournalTemplate(Some(page.id)),
                })
                .is_err()
        );
        mark(&mut f.core, page.id, true);
        f.core
            .handle(Command::SetSetting {
                setting: Setting::JournalTemplate(Some(page.id)),
            })
            .unwrap();
        f.core
            .handle(Command::DeletePage { page: page.id })
            .unwrap();
        assert_eq!(settings(&mut f.core).journal_template, None);
        // ...and a day still gets made without it.
        assert!(open_day(&mut f.core, "2026-01-01").1);
    }

    /// The commands exactly as the UI's JSON has them.
    #[test]
    fn commands_from_the_ui_parse() {
        let mut f = fixture();
        let call = |core: &mut Core, json: &str| -> Response {
            let command: Command = serde_json::from_str(json).unwrap();
            core.handle(command).unwrap()
        };
        let Response::JournalDay { page, .. } = call(
            &mut f.core,
            r#"{"type":"openJournalDay","date":"2026-11-26"}"#,
        ) else {
            panic!()
        };
        call(
            &mut f.core,
            &format!(
                r#"{{"type":"setProperty","page":"{}","name":"Mood","value":{{"type":"number","value":4}}}}"#,
                page.id
            ),
        );
        call(
            &mut f.core,
            &format!(
                r#"{{"type":"setProperty","page":"{}","name":"Mood","value":null}}"#,
                page.id
            ),
        );
        call(
            &mut f.core,
            r#"{"type":"setSetting","setting":{"type":"weekStart","value":0}}"#,
        );
        call(
            &mut f.core,
            r#"{"type":"setSetting","setting":{"type":"journalTemplate","value":null}}"#,
        );
        let Response::Pages { pages } = call(
            &mut f.core,
            r#"{"type":"queryPages","query":{"kind":"journal","conditions":[{"property":"Date","comparison":"equals","value":{"type":"date","value":"2026-11-26"}}],"sort":{"by":"Date","descending":true},"limit":10}}"#,
        ) else {
            panic!()
        };
        assert_eq!(pages.len(), 1);
        let json = serde_json::to_value(&pages[0]).unwrap();
        assert_eq!(json["kind"], "journal");
        assert_eq!(
            json["properties"],
            serde_json::json!([{"name": "Date", "value": {"type": "date", "value": "2026-11-26"}}])
        );
        assert!(
            serde_json::from_str::<Command>(r#"{"type":"openJournalDay","date":"2026-2-30"}"#)
                .is_err()
        );
        let Response::JournalPeek { page, draft } = call(
            &mut f.core,
            r#"{"type":"peekJournalDay","date":"2026-11-27"}"#,
        ) else {
            panic!()
        };
        assert!(page.is_none());
        let json = serde_json::to_value(draft.unwrap()).unwrap();
        assert_eq!(json["title"], "Friday, 27 November 2026");
        assert_eq!(json["blocks"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn properties_can_be_removed() {
        let mut f = fixture();
        let (page, _) = open_day(&mut f.core, "2026-11-26");
        set_mood(&mut f.core, page.id, 3.0);
        f.core
            .handle(Command::SetProperty {
                page: page.id,
                name: journal::MOOD.into(),
                value: None,
            })
            .unwrap();
        let (page, _) = open_day(&mut f.core, "2026-11-26");
        assert!(property(&page.properties, journal::MOOD).is_none());
        assert!(
            f.core
                .handle(Command::SetProperty {
                    page: page.id,
                    name: " ".into(),
                    value: Some(PropertyValue::Checkbox(true)),
                })
                .is_err()
        );
    }

    #[test]
    fn placeholders() {
        let d: Day = "2026-11-26".parse().unwrap();
        assert_eq!(
            fill_in("{{weekday}} {{date}}: {{title}}", d),
            "Thursday 2026-11-26: Thursday, 26 November 2026"
        );
        assert_eq!(fill_in("{{nope}}", d), "{{nope}}");
    }

    fn create_page(core: &mut Core, parent: Option<PageId>, title: &str) -> PageId {
        let Response::PageCreated { page } = core
            .handle(Command::CreatePage {
                parent,
                title: title.into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        page.id
    }

    fn write(core: &mut Core, page: PageId, text: &str) {
        let first = open_view(core, page).blocks[0].id;
        core.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: first,
                pos: 0,
                text: text.into(),
            }],
        })
        .unwrap();
        core.handle(Command::ClosePage { page }).unwrap();
    }

    fn texts(core: &mut Core, page: PageId) -> Vec<String> {
        open_view(core, page)
            .blocks
            .iter()
            .map(|b| b.text())
            .collect()
    }

    fn use_template(core: &mut Core, page: PageId) {
        core.handle(Command::SetSetting {
            setting: Setting::JournalTemplate(Some(page)),
        })
        .unwrap();
    }

    /// The user's own Templates database: its rows are templates, and the journal's can be one.
    /// An entry made from it has its text, icon, cover and tags, and none of its values.
    #[test]
    fn a_row_of_any_database_can_be_the_template() {
        let mut f = fixture();
        let (db, _) = f
            .core
            .create_database(None, "Templates", false, Template::Empty)
            .unwrap();
        let mut kind = f.core.workspace.schema(db.id).unwrap().properties[0].clone();
        kind.id = "kind".into();
        kind.name = "Kind".into();
        kind.kind = drusite_model::database::PropertyKind::Text;
        f.core.put_property(db.id, kind, None).unwrap();
        let daily = f.core.create_row(db.id, "Daily", vec![], None).unwrap();
        f.core
            .set_cell(daily.id, "kind", Some(Value::Text("day".into())))
            .unwrap();
        write(&mut f.core, daily.id, "Grateful for {{weekday}}");
        let icon = drusite_model::PageIcon::Emoji {
            emoji: "🌅".into()
        };
        f.core
            .handle(Command::SetPageIcon {
                page: daily.id,
                icon: Some(icon.clone()),
            })
            .unwrap();
        let cover = drusite_model::PageCover {
            image: drusite_model::CoverImage::Gradient { name: "sea".into() },
            position: 50,
        };
        f.core
            .handle(Command::SetPageCover {
                page: daily.id,
                cover: Some(cover.clone()),
            })
            .unwrap();

        f.core
            .handle(Command::SetPageTag {
                page: daily.id,
                tag: "diary".into(),
                on: true,
            })
            .unwrap();
        let tags = listed(&mut f.core, daily.id).tags;
        assert_eq!(tags.len(), 1);

        // Unmarked, it can't be the journal's template; marked, it can, and is listed as one.
        assert!(
            f.core
                .handle(Command::SetSetting {
                    setting: Setting::JournalTemplate(Some(daily.id)),
                })
                .is_err()
        );
        assert!(!listed(&mut f.core, daily.id).template);
        mark(&mut f.core, daily.id, true);
        assert!(listed(&mut f.core, daily.id).template);
        use_template(&mut f.core, daily.id);
        assert_eq!(settings(&mut f.core).journal_template, Some(daily.id));
        // The database itself can't be one.
        assert!(
            f.core
                .handle(Command::SetPageTemplate {
                    page: db.id,
                    template: true
                })
                .is_err()
        );

        let (_, draft) = peek(&mut f.core, "2026-11-26");
        let draft = draft.unwrap();
        assert_eq!(draft.icon, Some(icon.clone()));
        assert_eq!(draft.tags, tags);
        assert_eq!(draft.cover, Some(cover.clone()));
        let (entry, _) = open_day(&mut f.core, "2026-11-26");
        assert_eq!(texts(&mut f.core, entry.id), ["Grateful for Thursday"]);
        assert_eq!(entry.icon, Some(icon));
        assert_eq!(entry.tags, tags);
        assert_eq!(entry.cover, Some(cover));
        // The journal's own database has no Kind: nothing of the row's values came along.
        let journal = settings(&mut f.core).journal_parent.unwrap();
        let schema = f.core.workspace.schema(journal).unwrap();
        let values = f.core.workspace.row(entry.id, &schema).unwrap().values;
        assert_eq!(values.keys().collect::<Vec<_>>(), [journal::DATE_COLUMN]);

        // Taking the mark off leaves the journal without a template.
        mark(&mut f.core, daily.id, false);
        assert_eq!(settings(&mut f.core).journal_template, None);
    }

    /// A template in the journal's own database: no entry (not on any day, not in the journal's
    /// lists), and an entry made from it gets its values, as Notion's database templates do.
    #[test]
    fn a_template_in_the_journal_gives_its_values_and_is_no_entry() {
        let mut f = fixture();
        open_day(&mut f.core, "2026-11-25");
        let db = settings(&mut f.core).journal_parent.unwrap();
        let mut sleep = f.core.workspace.schema(db).unwrap().properties[0].clone();
        sleep.id = "sleep".into();
        sleep.name = "Sleep".into();
        sleep.kind = drusite_model::database::PropertyKind::Number {
            format: Default::default(),
        };
        f.core.put_property(db, sleep, None).unwrap();

        // A row made in the journal's views, on a day, is an entry until it's marked.
        let template = f
            .core
            .create_row(
                db,
                "Daily",
                vec![(
                    journal::DATE_COLUMN.into(),
                    Value::Date(DateValue {
                        start: DateTime {
                            day: day("2026-11-26"),
                            minutes: None,
                        },
                        end: None,
                    }),
                )],
                None,
            )
            .unwrap();
        assert_eq!(template.day, Some(day("2026-11-26")));
        f.core
            .set_cell(template.id, "sleep", Some(Value::Number(8.0)))
            .unwrap();
        write(&mut f.core, template.id, "Slept {{date}}");
        mark(&mut f.core, template.id, true);
        let info = listed(&mut f.core, template.id);
        assert!(info.template);
        assert_eq!(info.day, None);
        assert_eq!(f.core.journal_entry(day("2026-11-26")).unwrap(), None);
        let (page, draft) = peek(&mut f.core, "2026-11-26");
        assert!(page.is_none() && draft.is_some(), "its day has no entry");
        let query = PageQuery {
            kind: Some(PageKind::Journal),
            conditions: vec![],
            sort: None,
            limit: None,
        };
        let Response::Pages { pages } = f.core.handle(Command::QueryPages { query }).unwrap()
        else {
            panic!()
        };
        assert!(pages.iter().all(|p| p.id != template.id));
        // Nor do the journal database's own views list it (its calendar, All entries).
        let view = f
            .core
            .query_view(db, None, crate::database::Clock::utc(), None)
            .unwrap();
        let listed_rows: Vec<PageId> = view
            .groups
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.id))
            .collect();
        assert!(!listed_rows.contains(&template.id));
        assert!(!listed_rows.is_empty());

        // Today on its day makes an entry, from it: its text and its values, the day its own.
        use_template(&mut f.core, template.id);
        let (entry, created) = open_day(&mut f.core, "2026-11-26");
        assert!(created);
        assert_ne!(entry.id, template.id);
        assert_eq!(texts(&mut f.core, entry.id), ["Slept 2026-11-26"]);
        let schema = f.core.workspace.schema(db).unwrap();
        let values = f.core.workspace.row(entry.id, &schema).unwrap().values;
        assert_eq!(values.get("sleep"), Some(&Value::Number(8.0)));
        assert!(
            matches!(values.get(journal::DATE_COLUMN), Some(Value::Date(d)) if d.start.day == day("2026-11-26"))
        );
        assert!(!listed(&mut f.core, entry.id).template);
        // The template keeps its own day: it was never changed.
        let values = f.core.workspace.row(template.id, &schema).unwrap().values;
        assert!(
            matches!(values.get(journal::DATE_COLUMN), Some(Value::Date(d)) if d.start.day == day("2026-11-26"))
        );
    }

    /// A journal template chosen before pages could be marked is marked when the app opens, once.
    #[test]
    fn an_existing_template_is_marked_on_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let key = StoreKey::generate().unwrap();
        let open = || Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
        let page = {
            let mut core = open();
            let page = create_page(&mut core, None, "Daily");
            // As an app before templates left it: the setting, no mark.
            core.workspace
                .set_setting(JOURNAL_TEMPLATE, Some(SettingValue::Text(page.to_string())))
                .unwrap();
            core.save_workspace().unwrap();
            assert_eq!(settings(&mut core).journal_template, None);
            page
        };
        let mut core = open();
        assert!(listed(&mut core, page).template);
        assert_eq!(settings(&mut core).journal_template, Some(page));

        // Once: unmarked, it stays so after another start.
        mark(&mut core, page, false);
        drop(core);
        let mut core = open();
        assert!(!listed(&mut core, page).template);
        assert_eq!(settings(&mut core).journal_template, None);
    }
}
