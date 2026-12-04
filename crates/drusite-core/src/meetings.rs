// SPDX-License-Identifier: AGPL-3.0-or-later

//! Meetings on this device: the meetings database (made with the first meeting, like the
//! journal's), a new meeting's page with its Summary, Notes and Transcript tabs, its recording,
//! and its status. Transcribing runs on the server ([`Command::TranscribeMeeting`] goes there)
//! or, for a model kept on this device, here (`crate::ai::transcribe_meeting`).

use drusite_crdt::meeting as layout;
use drusite_crdt::merge::apply;
use drusite_crdt::{Page, SettingValue};
use drusite_model::database::{DateTime, DateValue, PropertyKind, Value, View, ViewProperty};
use drusite_model::meeting::{
    ATTENDEES_COLUMN, DATE_COLUMN, DURATION_COLUMN, EVENT_COLUMN, EVENT_PROPERTY,
    MEETINGS_PARENT_SETTING, MEETINGS_TITLE, STATUS_COLUMN, TITLE_PREFIX, duration_words,
};
use drusite_model::{BlockKind, PageId};

use crate::api::{ApiError, ErrorCode, PageInfo};
use crate::database::Template;
use crate::engine::Core;

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Invalid, message.into())
}

impl Core {
    /// The meetings database, made the first time.
    fn meetings_parent(&mut self) -> Result<PageId, ApiError> {
        if let Some(id) = self.settings()?.meetings_parent
            && self.workspace.is_database(id)
        {
            return Ok(id);
        }
        let (page, _) = self.create_database(None, MEETINGS_TITLE, false, Template::Meetings)?;
        self.workspace.set_setting(
            MEETINGS_PARENT_SETTING,
            Some(SettingValue::Text(page.id.to_string())),
        )?;
        self.save_workspace()?;
        Ok(page.id)
    }

    /// Date, Attendees, Duration and Status (fixed IDs, which the server finds them by), a
    /// table of meetings, newest first, and a calendar.
    pub(crate) fn meetings_template(
        &mut self,
        db: PageId,
        schema: &mut drusite_model::database::Schema,
    ) -> Result<(), ApiError> {
        let columns = [
            (DATE_COLUMN, "Date", PropertyKind::Date, 1.0),
            (ATTENDEES_COLUMN, "Attendees", PropertyKind::Text, 2.0),
            (DURATION_COLUMN, "Duration", PropertyKind::Text, 3.0),
            (STATUS_COLUMN, "Status", PropertyKind::Text, 4.0),
        ];
        for (id, name, kind, position) in columns {
            let mut p = crate::database::def(name, kind, position);
            p.id = id.into();
            self.workspace.put_property(db, &p)?;
        }
        let shown = |ids: &[&str]| {
            ids.iter()
                .map(|id| ViewProperty {
                    id: (*id).to_owned(),
                    width: None,
                })
                .collect::<Vec<_>>()
        };
        let title = drusite_model::database::TITLE;
        let mut table = schema.views[0].clone();
        table.name = "All meetings".into();
        table.properties = shown(&[
            title,
            DATE_COLUMN,
            ATTENDEES_COLUMN,
            DURATION_COLUMN,
            STATUS_COLUMN,
        ]);
        table.sorts = vec![drusite_model::database::ViewSort {
            property: DATE_COLUMN.into(),
            descending: true,
        }];
        self.workspace.put_view(db, &table)?;
        let mut calendar = View::new(
            drusite_model::database::short_id(),
            "Calendar",
            drusite_model::database::Layout::Calendar,
        );
        calendar.position = 1.0;
        calendar.date_property = Some(DATE_COLUMN.into());
        calendar.properties = shown(&[title]);
        self.workspace.put_view(db, &calendar)?;
        *schema = self.workspace.schema(db)?;
        Ok(())
    }

    /// A new meeting: a row of the meetings database, with its tabs.
    pub(crate) fn start_meeting(
        &mut self,
        title: &str,
        at: DateTime,
    ) -> Result<PageInfo, ApiError> {
        let title = title.trim();
        let title = if title.is_empty() { "Meeting" } else { title };
        let db = self.meetings_parent()?;
        let date = Value::Date(DateValue {
            start: at,
            end: None,
        });
        let mut page = self.new_row(db, title, vec![(DATE_COLUMN.to_owned(), date)], None)?;
        // A new row is one empty line: the tabs replace it.
        let blocks = page.blocks()?;
        let mut wanted = layout::blank();
        if let (Some(first), Some(w)) = (blocks.first(), wanted.get_mut(1)) {
            // Keep the row's first block as the first line of the Summary, so nothing is lost.
            w.id = Some(first.id);
        }
        page.set_label(Some(&drusite_crdt::history::Kind::Meeting));
        apply(&mut page, &wanted)?;
        page.set_label(None);
        self.store.create_page(&page)?;
        self.save_workspace()?;
        self.pages()?
            .into_iter()
            .find(|p| p.id == page.id())
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "the meeting vanished"))
    }

    /// The meeting notes for a calendar event: the row made for it before (wherever it was
    /// moved to in the meetings database, as long as it's not in the trash), or a new meeting
    /// with the event's title, times, attendees and the event's own column.
    pub(crate) fn event_note(
        &mut self,
        event: &crate::api::CalendarEvent,
    ) -> Result<PageInfo, ApiError> {
        let id = event.id.trim();
        if id.is_empty() || id.len() > 500 {
            return Err(bad("not a calendar event"));
        }
        let made = self.pages()?.into_iter().find(|p| {
            p.properties.iter().any(|x| {
                x.name == EVENT_PROPERTY
                    && matches!(&x.value, drusite_model::PropertyValue::Text(t) if t == id)
            })
        });
        if let Some(page) = made {
            return Ok(page);
        }
        let page = self.start_meeting(&event.title, event.start)?;
        let db = self.meetings_parent()?;
        // Meetings databases made before 1.3 have no Event column yet.
        let schema = self.workspace.schema(db)?;
        if schema.property(EVENT_COLUMN).is_none() {
            let position = schema
                .properties
                .iter()
                .map(|p| p.position)
                .fold(0.0, f64::max)
                + 1.0;
            let mut p = crate::database::def("Event", PropertyKind::Text, position);
            p.id = EVENT_COLUMN.into();
            self.workspace.put_property(db, &p)?;
            for mut v in self.workspace.schema(db)?.views {
                if v.layout == drusite_model::database::Layout::Table
                    && !v.properties.iter().any(|x| x.id == EVENT_COLUMN)
                {
                    v.properties.push(ViewProperty {
                        id: EVENT_COLUMN.into(),
                        width: None,
                    });
                    self.workspace.put_view(db, &v)?;
                }
            }
        }
        let text = |s: &str| Value::Text(s.to_owned());
        let event_text = match &event.meeting_url {
            Some(u) => format!("{} · {u}", event.title.trim()),
            None => event.title.trim().to_owned(),
        };
        self.workspace
            .set_value(page.id, EVENT_COLUMN, Some(&text(&event_text)))?;
        let names: Vec<&str> = event
            .attendees
            .iter()
            .map(|a| a.trim())
            .filter(|a| !a.is_empty())
            .collect();
        if !names.is_empty() {
            self.workspace
                .set_value(page.id, ATTENDEES_COLUMN, Some(&text(&names.join(", "))))?;
        }
        self.workspace.set_value(
            page.id,
            DATE_COLUMN,
            Some(&Value::Date(DateValue {
                start: event.start,
                end: event.end.filter(|e| *e != event.start),
            })),
        )?;
        self.workspace.set_property(
            page.id,
            EVENT_PROPERTY,
            Some(&drusite_model::PropertyValue::Text(id.to_owned())),
        )?;
        self.save_workspace()?;
        self.pages()?
            .into_iter()
            .find(|p| p.id == page.id)
            .ok_or_else(|| ApiError::new(ErrorCode::Internal, "the meeting vanished"))
    }

    /// A copy of a page, from the open one if it's open.
    fn page_copy_any(&self, id: PageId) -> Result<Page, ApiError> {
        if let Some(open) = self.open.get(&id) {
            return Ok(Page::load(&open.page.export_snapshot()?)?);
        }
        Ok(self.store.load_page(id)?.0)
    }

    /// Takes in an update to a page, open or not: an open editor shows it, and it syncs.
    fn import_page_update(&mut self, id: PageId, update: &[u8]) -> Result<(), ApiError> {
        if let Some(open) = self.open.get_mut(&id) {
            let patch = open.page.import(update)?;
            self.store.save_page(&open.page, &mut open.at)?;
            let view = crate::engine::patch_for(&open.page, &patch.updated, &patch.removed)?;
            if !view.is_empty() {
                (self.events)(crate::api::Event::PageChanged {
                    page: id,
                    patch: view,
                });
            }
        } else {
            let (mut page, mut at) = self.store.load_page(id)?;
            page.import(update)?;
            self.store.save_page(&page, &mut at)?;
        }
        self.changed(*id.as_uuid());
        Ok(())
    }

    /// Changes a page, open or not, as an edit from elsewhere: an open editor shows it.
    pub(crate) fn change_page(
        &mut self,
        id: PageId,
        change: impl FnOnce(&mut Page) -> Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        let mut copy = self.page_copy_any(id)?;
        let before = copy.version();
        change(&mut copy)?;
        if copy.version() == before {
            return Ok(());
        }
        let update = copy.export_updates(&before)?;
        self.import_page_update(id, &update)
    }

    /// Adds a meeting's recording to the top of its Transcript tab.
    pub(crate) fn attach_meeting_audio(
        &mut self,
        page: PageId,
        name: &str,
        mime: &str,
        data: &str,
    ) -> Result<BlockKind, ApiError> {
        check_audio(mime)?;
        let kind = self.add_attachment(name, mime, data)?;
        self.place_meeting_audio(page, kind)
    }

    /// Adds a meeting's recording from a file, to the top of its Transcript tab.
    pub(crate) fn attach_meeting_recording(
        &mut self,
        page: PageId,
        path: &std::path::Path,
        name: &str,
        mime: &str,
    ) -> Result<BlockKind, ApiError> {
        check_audio(mime)?;
        let bytes = std::fs::read(path).map_err(|e| {
            ApiError::new(
                crate::api::ErrorCode::Storage,
                format!("the recording couldn't be read: {e}"),
            )
        })?;
        if bytes.is_empty() {
            return Err(bad("The recording is empty: nothing was heard."));
        }
        let kind = self.attach(name, mime, &bytes)?;
        self.place_meeting_audio(page, kind)
    }

    fn place_meeting_audio(
        &mut self,
        page: PageId,
        kind: BlockKind,
    ) -> Result<BlockKind, ApiError> {
        let block = kind.clone();
        self.change_page(page, move |p| Ok(layout::add_audio(p, block)?))?;
        Ok(kind)
    }

    /// Writes what a meeting is doing into its row's Status.
    pub fn set_meeting_status(
        &mut self,
        page: PageId,
        status: Option<&str>,
    ) -> Result<(), ApiError> {
        if self.workspace.database_of(page).is_none() {
            return Ok(());
        }
        let value = status
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Value::Text(s.chars().take(300).collect()));
        self.set_cell(page, STATUS_COLUMN, value)
    }

    /// The Notes tab's text, for the summary to go by.
    pub fn meeting_notes(&self, page: PageId) -> Result<String, ApiError> {
        Ok(layout::notes(&self.page_copy_any(page)?)?)
    }

    /// Puts a transcript and summary in a meeting's page, and its title (unless renamed),
    /// attendees, duration and status in its row.
    /// Writes what the server made of a meeting in an encrypted workspace into its page, once
    /// this device has opened it (docs/phase11.md §6).
    pub fn sealed_meeting_arrived(
        &mut self,
        page: PageId,
        job: uuid::Uuid,
        version: u32,
        wrapped: &[u8],
        sealed: &[u8],
    ) -> Result<(), ApiError> {
        let ws = *self.workspace.id().as_uuid();
        let bytes = crate::e2ee::open_result(&self.store, &ws, &job, version, wrapped, sealed)?;
        let notes: drusite_model::meeting::SealedNotes = serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::new(ErrorCode::Invalid, format!("the meeting notes: {e}")))?;
        let content = drusite_crdt::meeting::Content {
            summary: drusite_crdt::meeting::Summary {
                paragraphs: notes.paragraphs,
                decisions: notes.decisions,
                actions: notes.actions,
            },
            transcript: notes
                .transcript
                .into_iter()
                .map(|l| drusite_crdt::meeting::Line {
                    at: l.at,
                    speaker: l.speaker,
                    text: l.text,
                })
                .collect(),
            footer: notes.footer,
            message: notes.message,
        };
        self.finish_meeting(
            page,
            &content,
            notes.title.as_deref(),
            &notes.attendees,
            notes.seconds,
        )?;
        if let Some(why) = notes.failed {
            self.set_meeting_status(page, Some(&why))?;
        }
        Ok(())
    }

    pub fn finish_meeting(
        &mut self,
        page: PageId,
        content: &layout::Content,
        title: Option<&str>,
        attendees: &[String],
        seconds: f64,
    ) -> Result<(), ApiError> {
        let content = content.clone();
        self.change_page(page, move |p| Ok(layout::fill(p, &content)?))?;
        if let Some(t) = title
            && self.workspace.title(page)?.starts_with(TITLE_PREFIX)
        {
            self.workspace.set_title(page, t)?;
            self.save_workspace()?;
        }
        if self.workspace.database_of(page).is_some() {
            if !attendees.is_empty() {
                self.set_cell(
                    page,
                    ATTENDEES_COLUMN,
                    Some(Value::Text(attendees.join(", "))),
                )?;
            }
            if seconds > 0.0 {
                self.set_cell(
                    page,
                    DURATION_COLUMN,
                    Some(Value::Text(duration_words(seconds))),
                )?;
            }
        }
        self.set_meeting_status(page, Some("Done"))
    }
}

/// Refuses what isn't a recording.
fn check_audio(mime: &str) -> Result<(), ApiError> {
    if mime.starts_with("audio/") || mime.starts_with("video/") {
        Ok(())
    } else {
        Err(bad(
            "A meeting's recording is audio, or a video to take the sound from.",
        ))
    }
}
