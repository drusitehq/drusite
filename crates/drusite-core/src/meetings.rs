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
    ATTENDEES_COLUMN, DATE_COLUMN, DURATION_COLUMN, EVENT_PROPERTY, MEETINGS_PARENT_SETTING,
    MEETINGS_TITLE, STATUS_COLUMN, TITLE_PREFIX,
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
            self.upgrade_meetings(id)?;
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

    /// Turns the meetings database's columns into their types, if it was made before 0.7.4.
    pub(crate) fn upgrade_meetings(&mut self, db: PageId) -> Result<(), ApiError> {
        if layout::upgrade(&mut self.workspace, db)? {
            self.save_workspace()?;
        }
        Ok(())
    }

    /// Whether `db` is the meetings database, made before 0.7.4 and not upgraded yet.
    pub(crate) fn old_meetings(&self, db: PageId) -> bool {
        self.settings().ok().and_then(|s| s.meetings_parent) == Some(db)
            && self
                .workspace
                .schema(db)
                .ok()
                .and_then(|s| s.property(STATUS_COLUMN).map(|p| p.kind.clone()))
                .is_some_and(|k| matches!(k, PropertyKind::Text))
    }

    /// Date, Attendees, Duration, Status and Event (fixed IDs, which the server finds them by),
    /// a table of meetings, newest first, and a calendar.
    pub(crate) fn meetings_template(
        &mut self,
        db: PageId,
        schema: &mut drusite_model::database::Schema,
    ) -> Result<(), ApiError> {
        let mut date = crate::database::def("Date", PropertyKind::Date, 1.0);
        date.id = DATE_COLUMN.into();
        self.workspace.put_property(db, &date)?;
        for p in layout::columns() {
            self.workspace.put_property(db, &p)?;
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
        let people: Vec<drusite_model::database::Person> = if event.people.is_empty() {
            event
                .attendees
                .iter()
                .filter_map(|a| drusite_model::meeting::person(Some(a), None))
                .collect()
        } else {
            event
                .people
                .iter()
                .filter_map(|p| {
                    drusite_model::meeting::person(p.name.as_deref(), p.email.as_deref())
                })
                .collect()
        };
        let mut unique: Vec<drusite_model::database::Person> = Vec::new();
        for p in people {
            if !unique.iter().any(|u| u.id.eq_ignore_ascii_case(&p.id)) {
                unique.push(p);
            }
        }
        let url = |u: &Option<String>| {
            u.as_deref()
                .map(str::trim)
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                .map(str::to_owned)
        };
        layout::set_event(
            &mut self.workspace,
            page.id,
            url(&event.link).as_deref(),
            url(&event.meeting_url).as_deref(),
        )?;
        layout::set_attendees(&mut self.workspace, page.id, &unique)?;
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
    pub(crate) fn page_copy_any(&self, id: PageId) -> Result<Page, ApiError> {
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
        // The copy writes as a writer of its own, and that's this device.
        self.own_peer(&id.to_string(), copy.peer());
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

    /// Writes what a meeting is doing: its row's Status, and the words in its page's progress.
    pub fn set_meeting_status(
        &mut self,
        page: PageId,
        status: Option<&str>,
    ) -> Result<(), ApiError> {
        if self.workspace.database_of(page).is_none() {
            return Ok(());
        }
        layout::set_progress(&mut self.workspace, page, status)?;
        self.save_workspace()
    }

    /// The Notes tab's text, for the summary to go by.
    pub fn meeting_notes(&self, page: PageId) -> Result<String, ApiError> {
        Ok(layout::notes(&self.page_copy_any(page)?)?)
    }

    /// What a meeting is doing, in the words [`Core::set_meeting_status`] takes: its progress,
    /// else its status's choice (Transcribed, Done), else nothing.
    pub fn meeting_status(&self, page: PageId) -> Option<String> {
        if let Ok(Some(p)) = layout::progress(&self.workspace, page) {
            return Some(p);
        }
        let db = self.workspace.database_of(page)?;
        let schema = self.workspace.schema(db).ok()?;
        match self
            .workspace
            .row(page, &schema)
            .ok()?
            .values
            .remove(STATUS_COLUMN)?
        {
            Value::Status(id) => drusite_model::meeting::STATUS_CHOICES
                .iter()
                .find(|c| c.0 == id && c.0 != drusite_model::meeting::status::NOT_STARTED)
                .map(|c| c.1.to_owned()),
            _ => None,
        }
    }

    /// The Transcript tab's text, for the summary to go by.
    pub fn meeting_transcript(&self, page: PageId) -> Result<String, ApiError> {
        Ok(layout::transcript(&self.page_copy_any(page)?)?)
    }

    /// Notes that the server took `job` for `page` of encrypted workspace `ws`: to transcribe
    /// recording `blob`, to write a summary, or both. Only what was asked for here is written here
    /// ([`Self::sealed_meeting_arrived`]).
    pub fn meeting_asked(
        &mut self,
        ws: drusite_model::WorkspaceId,
        job: uuid::Uuid,
        page: PageId,
        blob: Option<&str>,
        summary: bool,
    ) -> Result<(), ApiError> {
        Ok(self.store.put_meeting_job(
            &ws.to_string(),
            &job.to_string(),
            &crate::store::MeetingJob {
                page: page.to_string(),
                blob: blob.map(str::to_owned),
                summary,
                written: false,
            },
        )?)
    }

    /// Whether this device asked for `job`, about `page` of the open workspace. The server lists
    /// the jobs and says which page each is for, so neither is taken on its word. One asked for by
    /// another of the account's devices is that one's to write.
    pub fn asked_for_meeting(&self, page: PageId, job: uuid::Uuid) -> Result<bool, ApiError> {
        Ok(self
            .store
            .meeting_job(&job.to_string())?
            .is_some_and(|j| j.page == page.to_string()))
    }

    /// What a job this device asked for is doing, in its meeting's Status. Answers whether it was.
    pub fn sealed_meeting_status(
        &mut self,
        page: PageId,
        job: uuid::Uuid,
        status: &str,
    ) -> Result<bool, ApiError> {
        if !self.asked_for_meeting(page, job)? {
            return Ok(false);
        }
        self.set_meeting_status(page, Some(status))?;
        Ok(true)
    }

    /// The server has let go of `job` of workspace `ws`.
    pub fn meeting_over(
        &mut self,
        ws: drusite_model::WorkspaceId,
        job: uuid::Uuid,
    ) -> Result<(), ApiError> {
        Ok(self
            .store
            .delete_meeting_job(&ws.to_string(), &job.to_string())?)
    }

    /// Writes what the server made of a meeting in an encrypted workspace into its page, once
    /// this device has opened it (docs/phase11.md §6): a recording's transcript, a summary, or
    /// (from servers before 0.7.4) both. Only for a job this device asked for, into the page it
    /// asked about, and once: the seal says who it's for, not who made it. Answers whether it was
    /// this device's to write.
    pub fn sealed_meeting_arrived(
        &mut self,
        page: PageId,
        job: uuid::Uuid,
        version: u32,
        wrapped: &[u8],
        sealed: &[u8],
    ) -> Result<bool, ApiError> {
        let Some(mut asked) = self
            .store
            .meeting_job(&job.to_string())?
            .filter(|j| j.page == page.to_string())
        else {
            return Ok(false);
        };
        if asked.written {
            return Ok(true);
        }
        let ws = *self.workspace.id().as_uuid();
        let bytes = crate::e2ee::open_result(&self.store, &ws, &job, version, wrapped, sealed)?;
        let notes: drusite_model::meeting::SealedNotes = serde_json::from_slice(&bytes)
            .map_err(|e| ApiError::new(ErrorCode::Invalid, format!("the meeting notes: {e}")))?;
        let wanted = match notes.part.as_deref() {
            Some("transcript") => asked.blob.is_some() && notes.blob == asked.blob,
            Some("summary") => asked.summary,
            _ => asked.blob.is_some() && asked.summary,
        };
        if !wanted {
            return Err(bad("The server answered something this device didn't ask."));
        }
        let lines: Vec<layout::Line> = notes
            .transcript
            .into_iter()
            .map(|l| layout::Line {
                at: l.at,
                speaker: l.speaker,
                text: l.text,
            })
            .collect();
        let summary = layout::Summary {
            paragraphs: notes.paragraphs,
            decisions: notes.decisions,
            actions: notes.actions,
        };
        match (notes.part.as_deref(), notes.blob.as_deref()) {
            (Some("transcript"), Some(blob)) => {
                self.write_transcript(
                    page,
                    blob,
                    &layout::Transcript {
                        lines,
                        footer: notes.footer,
                        message: notes.message,
                    },
                    notes.seconds,
                )?;
            }
            (Some("summary"), _) => {
                self.write_summary(
                    page,
                    &summary,
                    notes.footer,
                    notes.message,
                    notes.title.as_deref(),
                    &notes.attendees,
                )?;
            }
            _ => {
                let content = layout::Content {
                    summary,
                    transcript: lines,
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
            }
        }
        if let Some(why) = notes.failed {
            self.set_meeting_status(page, Some(&why))?;
        }
        asked.written = true;
        self.store
            .put_meeting_job(&ws.to_string(), &job.to_string(), &asked)?;
        Ok(true)
    }

    /// A meeting's transcript and summary at once, as servers before 0.7.4 made them.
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
        self.rename_meeting(page, title)?;
        layout::heard_attendees(&mut self.workspace, page, attendees)?;
        layout::set_duration(&mut self.workspace, page, seconds)?;
        self.set_meeting_status(page, Some("Done"))
    }

    /// A meeting's title from its summary, unless the person named it.
    fn rename_meeting(&mut self, page: PageId, title: Option<&str>) -> Result<(), ApiError> {
        if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty())
            && self.workspace.title(page)?.starts_with(TITLE_PREFIX)
        {
            self.workspace.set_title(page, t)?;
        }
        Ok(())
    }

    /// A recording's transcript, under it in the Transcript tab; the meeting's duration counts
    /// it the first time. Its status says Transcribed (or Done, when it has a summary).
    pub fn write_transcript(
        &mut self,
        page: PageId,
        blob: &str,
        transcript: &layout::Transcript,
        seconds: f64,
    ) -> Result<(), ApiError> {
        let before = self.page_copy_any(page)?;
        let again = layout::transcribed(&before, blob)?;
        let summarised = layout::has_summary(&before)?;
        let t = transcript.clone();
        let blob_ = blob.to_owned();
        self.change_page(page, move |p| Ok(layout::fill_transcript(p, &blob_, &t)?))?;
        if !again {
            let total = self.meeting_seconds(page) + seconds;
            layout::set_duration(&mut self.workspace, page, total)?;
        }
        self.set_meeting_status(page, Some(if summarised { "Done" } else { "Transcribed" }))
    }

    /// The Duration a meeting has so far, in seconds.
    fn meeting_seconds(&self, page: PageId) -> f64 {
        let Some(db) = self.workspace.database_of(page) else {
            return 0.0;
        };
        self.workspace
            .schema(db)
            .and_then(|s| self.workspace.row(page, &s))
            .ok()
            .and_then(|mut r| r.values.remove(DURATION_COLUMN))
            .and_then(|v| match v {
                Value::Number(n) => Some(n),
                _ => None,
            })
            .unwrap_or(0.0)
    }

    /// A summary, in place of the Summary tab's; the title (unless renamed) and attendees (when
    /// there are none) from it too.
    pub fn write_summary(
        &mut self,
        page: PageId,
        summary: &layout::Summary,
        footer: Option<String>,
        message: Option<String>,
        title: Option<&str>,
        attendees: &[String],
    ) -> Result<(), ApiError> {
        let s = summary.clone();
        self.change_page(page, move |p| {
            Ok(layout::fill_summary(p, &s, footer, message)?)
        })?;
        self.rename_meeting(page, title)?;
        layout::heard_attendees(&mut self.workspace, page, attendees)?;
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
