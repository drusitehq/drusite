// SPDX-License-Identifier: AGPL-3.0-or-later

//! Templates: pages marked "Use as template", which new journal entries can start from.
//!
//! The mark is a key of the page's entry in the workspace document (as its icon is), so it syncs
//! and merges like the rest of the page's facts; an app from before templates ignores it. These
//! rules are the one place that decides what can be a template and what then counts as a
//! journal entry: the app's core and the agents' tools both follow them.
//!
//! - An ordinary page can be a template, and so can a row of any database, the journal's own
//!   included. A database, a canvas, the page journal entries go under and an entry under a page
//!   (not a row) can't.
//! - A row of the journal's database marked as a template isn't a journal entry: no day, so it's
//!   on no calendar and in no list of entries, the journal database's own views included.
//! - The journal's template (the `journal.template` setting) is a template or nothing: a page
//!   that stops being one stops being the journal's template too.

use drusite_model::database::Value;
use drusite_model::journal::{
    DATE_COLUMN, JOURNAL_PARENT_SETTING, JOURNAL_TEMPLATE_SETTING, TEMPLATE_MARKED_SETTING,
};
use drusite_model::{PageId, PageKind};

use super::{SettingValue, Workspace};
use crate::{Error, Result};

impl Workspace {
    /// A setting that names a page.
    fn page_setting(&self, key: &str) -> Result<Option<PageId>> {
        Ok(self.settings()?.into_iter().find_map(|(k, v)| match v {
            SettingValue::Text(t) if k == key => t.parse().ok(),
            _ => None,
        }))
    }

    /// Whether `page` can be marked as a template: an ordinary page, or a row of a database
    /// (the journal's too); not a database, a canvas, the page journal entries go under, or a
    /// journal entry that isn't a row.
    pub fn may_be_template(&self, page: PageId) -> Result<bool> {
        if self.page_setting(JOURNAL_PARENT_SETTING)? == Some(page) {
            return Ok(false);
        }
        Ok(match self.kind(page)? {
            PageKind::Page => true,
            PageKind::Journal => self.database_of(page).is_some(),
            PageKind::Database | PageKind::Canvas => false,
        })
    }

    /// Whether `page` is a template: marked as one, and a page that can be.
    pub fn is_template(&self, page: PageId) -> Result<bool> {
        Ok(self.template_mark(page)? && self.may_be_template(page)?)
    }

    /// Whether a page listed by [`Workspace::pages`] is a template, as [`Workspace::is_template`]
    /// says, without reading its mark again.
    pub fn node_is_template(&self, node: &super::PageNode) -> bool {
        node.template && self.may_be_template(node.id).unwrap_or(false)
    }

    /// Whether `row` is a template in the journal's database: no entry, so the journal's views
    /// (its calendar and its list of entries) leave it out. It's still in the page tree.
    pub fn is_journal_template(&self, row: PageId) -> bool {
        self.database_of(row)
            .is_some_and(|db| self.page_setting(JOURNAL_PARENT_SETTING).ok().flatten() == Some(db))
            && self.is_template(row).unwrap_or(false)
    }

    /// Marks `page` as a template, or takes the mark away. A page that can't be one is refused.
    /// Taking the mark off the journal's template leaves the journal without one.
    pub fn set_template(&mut self, page: PageId, on: bool) -> Result<()> {
        if on && !self.may_be_template(page)? {
            return Err(Error::Invalid(
                "a template is a page or a database's row: not a database, a canvas, the journal \
                 or a journal entry"
                    .to_owned(),
            ));
        }
        self.set_template_mark(page, on)?;
        if !on && self.page_setting(JOURNAL_TEMPLATE_SETTING)? == Some(page) {
            self.set_setting(JOURNAL_TEMPLATE_SETTING, None)?;
        }
        Ok(())
    }

    /// The page new journal entries start from: the `journal.template` setting, if it names a
    /// template that isn't in the trash.
    pub fn journal_template(&self) -> Result<Option<PageId>> {
        let Some(page) = self.page_setting(JOURNAL_TEMPLATE_SETTING)? else {
            return Ok(None);
        };
        if !self.all_pages().contains(&page) || self.is_trashed(page)? {
            return Ok(None);
        }
        Ok(self.is_template(page)?.then_some(page))
    }

    /// The values an entry made from `template` takes when it's a row of `journal`, the
    /// journal's database, as a database's template gives a new row its values in Notion: all of
    /// them but the day, which is the entry's own. None for a template anywhere else.
    pub fn template_values(
        &self,
        template: PageId,
        journal: PageId,
    ) -> Result<Vec<(String, Value)>> {
        if self.database_of(template) != Some(journal) {
            return Ok(Vec::new());
        }
        let schema = self.schema(journal)?;
        let mut values: Vec<(String, Value)> = self
            .row(template, &schema)?
            .values
            .into_iter()
            .filter(|(prop, _)| prop != DATE_COLUMN)
            .collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(values)
    }

    /// Marks the journal's template as a template, once per workspace: it was chosen before
    /// pages could be marked, and only templates can be the journal's now. Answers whether it
    /// changed anything (the page it marked, and the note that it's done, which syncs so no
    /// device does it again).
    pub fn mark_journal_template(&mut self) -> Result<bool> {
        let done = self
            .settings()?
            .into_iter()
            .any(|(k, _)| k == TEMPLATE_MARKED_SETTING);
        if done {
            return Ok(false);
        }
        let Some(page) = self.page_setting(JOURNAL_TEMPLATE_SETTING)? else {
            return Ok(false);
        };
        if !self.all_pages().contains(&page) || !self.may_be_template(page)? {
            return Ok(false);
        }
        self.set_template_mark(page, true)?;
        self.set_setting(TEMPLATE_MARKED_SETTING, Some(SettingValue::Bool(true)))?;
        Ok(true)
    }
}
