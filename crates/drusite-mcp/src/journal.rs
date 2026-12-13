// SPDX-License-Identifier: AGPL-3.0-or-later

//! Writing a day of the journal: adding to its entry, or replacing it, making the entry first if
//! the day has none (from the journal's template, as the app makes one).

use drusite_crdt::merge::{self, Wanted};
use drusite_crdt::{SettingValue, Workspace};
use drusite_model::database::{DateTime, DateValue, Value};
use drusite_model::journal::JOURNAL_PARENT_SETTING;
use drusite_model::journal::{DATE, DATE_COLUMN};
use drusite_model::{BlockKind, Day, PageId, PageKind, Property, PropertyValue};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::markdown;
use crate::tools::{Tools, quote};
use crate::{Activity, Change, Effect, Notes, ToolError, ToolResult};

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct WriteJournal {
    /// The day, as YYYY-MM-DD (the person's own day).
    pub(crate) date: String,
    /// What to write, as Markdown. A GFM pipe table makes a table block.
    pub(crate) markdown: String,
    /// "append" (if left out) adds to the end of the day's entry; "replace" makes the entry
    /// this, as update_page does (keep read_journal's block references to keep blocks).
    pub(crate) mode: Option<String>,
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

fn setting(ws: &Workspace, key: &str) -> Option<PageId> {
    ws.settings().ok()?.into_iter().find_map(|(k, v)| match v {
        SettingValue::Text(t) if k == key => t.parse().ok(),
        _ => None,
    })
}

/// A template's `{{date}}`, `{{title}}` and `{{weekday}}`, for `day` (as the app fills them).
fn fill_in(text: &str, day: Day) -> String {
    if !text.contains("{{") {
        return text.to_owned();
    }
    text.replace("{{date}}", &day.to_string())
        .replace("{{title}}", &day.title())
        .replace("{{weekday}}", day.weekday())
}

impl<N: Notes> Tools<'_, N> {
    pub(crate) async fn write_journal(&self, a: WriteJournal) -> ToolResult<String> {
        if !self.agent.access.journal {
            return Err(ToolError::Forbidden(
                "journal entries are read-only to you unless the person allows it in Drusite \
                 (Settings → Agents → Edit permissions)"
                    .to_owned(),
            ));
        }
        let replace = match a.mode.as_deref().map(str::trim) {
            None | Some("" | "append") => false,
            Some("replace") => true,
            Some(other) => {
                return Err(ToolError::Invalid(format!(
                    "no mode {}: use append or replace",
                    quote(other)
                )));
            }
        };
        let day: Day = a
            .date
            .trim()
            .parse()
            .map_err(|_| ToolError::Invalid("the date must be YYYY-MM-DD".to_owned()))?;
        let info = self.pick(a.workspace.as_deref()).await?;
        self.may_write(&info, None)?;
        let mut ws = self.notes.workspace(self.agent, info.id).await?;
        let existing = ws
            .pages()?
            .into_iter()
            .filter(|n| ws.entry_day(n) == Some(day))
            .min_by_key(|n| n.id);
        if let Some(node) = existing {
            return if replace {
                self.update_page(crate::tools::UpdatePage {
                    page: node.id.to_string(),
                    markdown: Some(a.markdown),
                    title: None,
                })
                .await
            } else {
                self.append_to_page(crate::tools::AppendToPage {
                    page: node.id.to_string(),
                    markdown: a.markdown,
                })
                .await
            };
        }

        // No entry for the day yet: made as the app makes one.
        let parent = setting(&ws, JOURNAL_PARENT_SETTING)
            .filter(|p| ws.all_pages().contains(p) && !ws.is_trashed(*p).unwrap_or(true));
        let Some(parent) = parent else {
            return Err(ToolError::Invalid(
                "this workspace has no journal yet; the person makes it by opening Today in Drusite once"
                    .to_owned(),
            ));
        };
        let ws_before = ws.version();
        // Only a page marked as a template counts (drusite_crdt's templates).
        let template = ws.journal_template()?;
        let mut page = if ws.is_database(parent) {
            let page = ws.create_page_of(Some(parent), &day.title(), PageKind::Journal, &[])?;
            // A template that's a row of the journal's database gives its values too.
            if let Some(t) = template {
                for (prop, value) in ws.template_values(t, parent)? {
                    ws.set_value(page.id(), &prop, Some(&value))?;
                }
            }
            ws.set_value(
                page.id(),
                DATE_COLUMN,
                Some(&Value::Date(DateValue {
                    start: DateTime { day, minutes: None },
                    end: None,
                })),
            )?;
            page
        } else {
            ws.create_page_of(
                Some(parent),
                &day.title(),
                PageKind::Journal,
                &[Property {
                    name: DATE.to_owned(),
                    value: PropertyValue::Date(day),
                }],
            )?
        };
        let id = page.id();
        if let Some(template) = template {
            let blocks = self
                .notes
                .page(self.agent, info.id, template)
                .await?
                .blocks()?;
            page.fill_from(&blocks, |t| fill_in(t, day))?;
            let (icon, cover) = (ws.icon(template)?, ws.cover(template)?);
            ws.set_icon(id, icon.as_ref())?;
            ws.set_cover(id, cover.as_ref())?;
        }
        let blocks = page.blocks()?;
        let read = markdown::read(&a.markdown, &blocks);
        let mut wanted: Vec<Wanted> =
            if blocks.len() == 1 && crate::tools::is_blank(&blocks[0].kind, &blocks[0].spans) {
                Vec::new()
            } else {
                blocks
                    .iter()
                    .map(|b| Wanted {
                        style: None,
                        id: Some(b.id),
                        kind: b.kind.clone(),
                        indent: b.indent,
                        spans: b.spans.clone(),
                    })
                    .collect()
            };
        if replace {
            wanted.clear();
        }
        wanted.extend(markdown::wanted(&read).into_iter().map(|mut w| {
            w.id = None;
            w
        }));
        if wanted.is_empty() {
            wanted.push(Wanted {
                style: None,
                id: None,
                kind: BlockKind::Paragraph,
                indent: 0,
                spans: Vec::new(),
            });
        }
        merge::apply(&mut page, &wanted)?;
        let change = Change {
            created: vec![(id, page.export_snapshot()?)],
            pages: Vec::new(),
            workspace: Some(ws.export_updates(&ws_before)?),
        };
        let summary = format!("Wrote the journal for {day}");
        let activity = Activity {
            tool: "write_journal".to_owned(),
            summary: summary.clone(),
            effects: vec![Effect::Created { page: id }],
        };
        self.notes
            .commit(self.agent, info.id, change, activity)
            .await?;
        Ok(format!("{summary} (a new entry, page {id})."))
    }
}
