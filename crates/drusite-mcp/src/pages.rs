// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pages as a person handles them in the sidebar and above a title: renaming, moving, duplicating,
//! the trash, a page's own properties, and its icon, cover and description.

use std::collections::HashSet;

use drusite_crdt::{Page, Workspace};
use drusite_model::{
    BlockKind, CoverImage, PageCover, PageFile, PageIcon, PageId, PageKind, Property, PropertyValue,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::tools::{Tools, journal_closed, page_id, quote};
use crate::{Activity, Change, Effect, Notes, ToolError, ToolResult};

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct RenamePage {
    /// The page's ID (or a `drusite:page/…` link to it).
    pub(crate) page: String,
    /// Its new title.
    pub(crate) title: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct MovePage {
    /// The page to move.
    pub(crate) page: String,
    /// The page to put it under; leave it out (or null) for the top level of its workspace.
    pub(crate) parent: Option<String>,
    /// Its place among its new siblings, from 0 (first); leave it out to put it last.
    pub(crate) index: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DuplicatePage {
    /// The page to copy: a page, a canvas or a database.
    pub(crate) page: String,
    /// The copy's title; "<title> (copy)" if left out.
    pub(crate) title: Option<String>,
    /// Copy the pages inside it too (a database's rows); false if left out.
    #[serde(default)]
    pub(crate) include_subpages: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ListTrash {
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct RestorePage {
    /// A page in the trash (list_trash names them).
    pub(crate) page: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageProperty {
    /// The page's ID. For a row of a database, this sets one of the row's values, as
    /// set_row_value does.
    pub(crate) page: String,
    /// The property's name.
    pub(crate) name: String,
    /// Its value as text: a date as YYYY-MM-DD (with a time, YYYY-MM-DDTHH:MM; a range,
    /// start → end), true/false, a number, an option's name (several separated by commas), an
    /// email for a person, a link, or text. Empty leaves it there with nothing in it. Null
    /// removes it.
    pub(crate) value: Option<String>,
    /// Its type, for a property the page doesn't have yet or to change it: text, number,
    /// checkbox, date, select, multi_select, status, url, email, phone_number, people, files,
    /// created_time, created_by, last_edited_time or last_edited_by. Left out, it's the type it
    /// has here or on other pages (see list_page_properties), else what the value looks like.
    #[serde(default, rename = "type")]
    pub(crate) kind: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ListPageProperties {
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageIcon {
    /// The page's ID.
    pub(crate) page: String,
    /// One emoji ("🚀"), an icon of the workspace's library by its name (`:rocket_ship:`), or a
    /// picture already on the page (`drusite:file/<id>`, as read_page shows its images). Null
    /// takes the icon away.
    pub(crate) icon: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageCover {
    /// The page's ID.
    pub(crate) page: String,
    /// A gradient by name (amethyst, dusk, sea, moss, sand, ember, slate, blush, sky, night), or
    /// a picture already on the page (`drusite:file/<id>`). Null takes the cover away. Leave it
    /// out to keep the cover and only move it.
    #[serde(default, deserialize_with = "some")]
    pub(crate) cover: Option<Option<String>>,
    /// Which part of a picture shows, as a percentage of the way down: 0 its top, 50 its
    /// middle (if left out for a new cover), 100 its bottom.
    pub(crate) position: Option<u8>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageDescription {
    /// The page's ID.
    pub(crate) page: String,
    /// A line or two shown under the title; empty takes it away.
    pub(crate) description: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct SetPageTemplate {
    /// The page's ID: a page or a database's row.
    pub(crate) page: String,
    /// true marks it as a template, false takes the mark away.
    pub(crate) template: bool,
}

/// A field that's there as null reads as `Some(None)`, apart from one left out (`None`).
fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// The gradients a cover can be (`ui/src/lib/page/covers.ts`).
pub(crate) const GRADIENTS: [&str; 10] = [
    "amethyst", "dusk", "sea", "moss", "sand", "ember", "slate", "blush", "sky", "night",
];

/// A picture on `page`, named as read_page shows it.
fn picture_on(page: &Page, link: &str) -> ToolResult<PageFile> {
    let blob = link.trim().strip_prefix("drusite:file/").ok_or_else(|| {
        ToolError::Invalid(
            "a picture is named as read_page shows it: drusite:file/<id>, of an image already on \
             the page"
                .to_owned(),
        )
    })?;
    page.blocks()?
        .into_iter()
        .find_map(|b| match b.kind {
            BlockKind::Attachment {
                blob: id,
                mime,
                sealed,
                ..
            } if id == blob => Some(PageFile {
                blob: id,
                mime,
                sealed,
            }),
            _ => None,
        })
        .ok_or_else(|| ToolError::NotFound("that picture isn't on the page".to_owned()))
}

/// A page's icon, cover and description, for its frontmatter in read_page.
pub(crate) fn look_yaml(ws: &Workspace, page: PageId) -> String {
    let json = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let mut out = String::new();
    match ws.icon(page).ok().flatten() {
        Some(PageIcon::Emoji { emoji }) => {
            out.push_str(&format!("drusite-icon: {}\n", json(&emoji)))
        }
        Some(PageIcon::Image { file }) => {
            // An icon of the workspace's library by its name, which set_page_icon takes back.
            let named = ws
                .icons()
                .unwrap_or_default()
                .into_iter()
                .find(|i| i.file.blob == file.blob)
                .map(|i| format!(":{}:", i.name));
            out.push_str(&format!(
                "drusite-icon: {}\n",
                json(&named.unwrap_or_else(|| format!("drusite:file/{}", file.blob)))
            ));
        }
        None => {}
    }
    if let Some(c) = ws.cover(page).ok().flatten() {
        let what = match &c.image {
            CoverImage::Gradient { name } => name.clone(),
            CoverImage::Image { file } => format!("drusite:file/{}", file.blob),
        };
        out.push_str(&format!("drusite-cover: {}\n", json(&what)));
        out.push_str(&format!("drusite-cover-position: {}\n", c.position));
    }
    let d = ws.description(page).unwrap_or_default();
    if !d.is_empty() {
        out.push_str(&format!("drusite-description: {}\n", json(&d)));
    }
    if ws.is_template(page).unwrap_or(false) {
        out.push_str("drusite-template: true\n");
    }
    if ws.locked(page).unwrap_or(false) {
        out.push_str("drusite-locked: true\n");
    }
    out
}

/// Reads a typed value the way a person types one: a date, true/false, a number, else text.
pub(crate) fn typed_value(s: &str) -> PropertyValue {
    let t = s.trim();
    if let Ok(d) = t.parse::<drusite_model::Day>() {
        return PropertyValue::Date(d);
    }
    match t {
        "true" => return PropertyValue::Checkbox(true),
        "false" => return PropertyValue::Checkbox(false),
        _ => {}
    }
    if let Ok(n) = t.parse::<f64>()
        && n.is_finite()
    {
        return PropertyValue::Number(n);
    }
    PropertyValue::Text(s.to_owned())
}

/// What [`Tools::subpage_in_parent`] should do in `parent` for `child`, made or moved there
/// (`add`) or moved away: `None` for nothing (anything but an inline database, whose block is
/// part of its parent's text; a page whose text doesn't hold them), else the block to add
/// (`Some(kind)`) or to take out (`None`).
pub(crate) fn subpage_edit(
    ws: &Workspace,
    parent: PageId,
    child: PageId,
    add: bool,
) -> ToolResult<Option<Option<BlockKind>>> {
    if !ws.shows_subpages(parent)? {
        return Ok(None);
    }
    if !add {
        return Ok(Some(None));
    }
    Ok(ws.subpage_block(child)?.map(Some))
}

impl<N: Notes> Tools<'_, N> {
    /// Adds inline database `child`'s block at the end of `parent`'s text (`edit` is
    /// `Some(kind)`), or takes it out (`None`), as the app does when one is made or moved
    /// (`drusite_core::children`); the change and its undo go into `change` and `effects`. A
    /// parent whose text this agent can't load is left as it is. See [`subpage_edit`] for what to do.
    pub(crate) async fn subpage_in_parent(
        &self,
        ws_id: drusite_model::WorkspaceId,
        parent: PageId,
        child: PageId,
        edit: Option<BlockKind>,
        change: &mut Change,
        effects: &mut Vec<Effect>,
    ) -> ToolResult<()> {
        let Ok(mut page) = self.notes.page(self.agent, ws_id, parent).await else {
            return Ok(());
        };
        let before = page.version();
        match edit {
            Some(k) => {
                page.show_subpage(k)?;
            }
            None => {
                page.unshow_subpage(child)?;
            }
        }
        let after = page.version();
        if after == before {
            return Ok(());
        }
        change.pages.push((parent, page.export_updates(&before)?));
        effects.push(Effect::Page {
            page: parent,
            before: before.encode(),
            after: after.encode(),
        });
        Ok(())
    }

    pub(crate) async fn rename_page(&self, a: RenamePage) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let before = at.ws.version();
        at.ws.may_rename(at.node.id, a.title.trim())?;
        at.ws.set_title(at.node.id, a.title.trim())?;
        if at.ws.version() != before {
            self.touch(&mut at.ws, at.node.id)?;
        }
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "rename_page",
            format!(
                "Renamed {} to {}",
                quote(&at.node.title),
                quote(a.title.trim())
            ),
        )
        .await
    }

    pub(crate) async fn move_page(&self, a: MovePage) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let parent = match a.parent.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(p) => {
                let id = page_id(p)?;
                let node = at
                    .ws
                    .pages()?
                    .into_iter()
                    .find(|n| n.id == id)
                    .ok_or_else(|| {
                        ToolError::NotFound(
                            "no such page to move it under, in the same workspace".to_owned(),
                        )
                    })?;
                self.may_write(&at.info, Some(&node))?;
                if node.kind == PageKind::Database {
                    return Err(ToolError::Invalid(
                        "a page under a database is a row: use add_row to make one".to_owned(),
                    ));
                }
                Some(id)
            }
        };
        let siblings = match parent {
            Some(p) => at
                .ws
                .pages()?
                .into_iter()
                .find(|n| n.id == p)
                .map_or(0, |n| n.children.len()),
            None => at.ws.roots().len(),
        };
        let index = a.index.map_or(siblings, |i| i as usize);
        let before = at.ws.version();
        let old = at.ws.parent(at.node.id)?;
        // An inline database's block goes from the text of the page it was under.
        if let Some(from) = old.filter(|_| old != parent)
            && at.ws.shows_subpages(from)?
            && at.ws.subpage_block(at.node.id)?.is_some()
        {
            let from = at.ws.pages()?.into_iter().find(|n| n.id == from);
            self.may_write(&at.info, from.as_ref())?;
        }
        at.ws
            .move_page(at.node.id, parent, index)
            .map_err(|e| match e {
                drusite_crdt::Error::Cycle => ToolError::Invalid(
                    "a page can't go under itself or its own subpages".to_owned(),
                ),
                other => other.into(),
            })?;
        let where_to = match parent {
            Some(p) => format!("under {}", quote(&at.ws.title(p)?)),
            None => "to the top level".to_owned(),
        };
        let summary = format!("Moved {} {where_to}", quote(&at.node.title));
        if old == parent {
            return self
                .commit_workspace(at.info.id, at.ws, &before, "move_page", summary)
                .await;
        }
        // Its block goes with it, from the old parent's text to the new one's.
        let after = at.ws.version();
        let mut change = Change {
            workspace: Some(at.ws.export_updates(&before)?),
            ..Change::default()
        };
        let mut effects = vec![Effect::Workspace {
            before: before.encode(),
            after: after.encode(),
        }];
        let mut edits = Vec::new();
        if let Some(old) = old
            && let Some(edit) = subpage_edit(&at.ws, old, at.node.id, false)?
        {
            edits.push((old, edit));
        }
        if let Some(new) = parent
            && let Some(edit) = subpage_edit(&at.ws, new, at.node.id, true)?
        {
            edits.push((new, edit));
        }
        let (ws_id, moved) = (at.info.id, at.node.id);
        drop(at);
        for (page, edit) in edits {
            self.subpage_in_parent(ws_id, page, moved, edit, &mut change, &mut effects)
                .await?;
        }
        let activity = Activity {
            tool: "move_page".to_owned(),
            summary: summary.clone(),
            effects,
        };
        self.notes
            .commit(self.agent, ws_id, change, activity)
            .await?;
        Ok(format!("{summary}."))
    }

    pub(crate) async fn duplicate_page(&self, a: DuplicatePage) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(
            &at.info,
            at.node
                .parent
                .and_then(|p| at.ws.pages().ok()?.into_iter().find(|n| n.id == p))
                .as_ref(),
        )?;
        if at.node.kind == PageKind::Journal {
            return Err(ToolError::Invalid(
                "a journal entry is one per day; write to another day with write_journal"
                    .to_owned(),
            ));
        }
        if a.include_subpages && !self.agent.access.journal {
            let nodes = at.ws.pages()?;
            // A page comes before those under it.
            let mut inside = HashSet::from([at.node.id]);
            for n in &nodes {
                if n.parent.is_some_and(|p| inside.contains(&p)) {
                    inside.insert(n.id);
                    if n.kind == PageKind::Journal {
                        return Err(journal_closed());
                    }
                }
            }
        }
        let title = a
            .title
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} (copy)", at.node.title));
        let ws_before = at.ws.version();
        let mut created = Vec::new();
        let copy = self
            .copy_page(
                &mut at.ws,
                at.info.id,
                at.node.id,
                at.node.parent,
                &title,
                a.include_subpages,
                &mut created,
            )
            .await?;
        // Next to the original, as a person's copy would be.
        let siblings = match at.node.parent {
            Some(p) => at
                .ws
                .pages()?
                .into_iter()
                .find(|n| n.id == p)
                .map(|n| n.children)
                .unwrap_or_default(),
            None => at.ws.roots(),
        };
        if let Some(i) = siblings.iter().position(|&s| s == at.node.id) {
            at.ws.move_page(copy, at.node.parent, i + 1)?;
        }
        let change = Change {
            created: created.clone(),
            pages: Vec::new(),
            workspace: Some(at.ws.export_updates(&ws_before)?),
        };
        let summary = format!("Duplicated {} as {}", quote(&at.node.title), quote(&title));
        let activity = Activity {
            tool: "duplicate_page".to_owned(),
            summary: summary.clone(),
            effects: vec![Effect::Created { page: copy }],
        };
        self.notes
            .commit(self.agent, at.info.id, change, activity)
            .await?;
        let more = if created.len() > 1 {
            format!(", with {} pages inside it", created.len() - 1)
        } else {
            String::new()
        };
        Ok(format!("{summary} (page {copy}{more})."))
    }

    /// Copies `from` (and, with `deep`, what's under it) under `parent`, adding each new page's
    /// document to `created`. Returns the copy.
    #[allow(clippy::too_many_arguments)]
    async fn copy_page(
        &self,
        ws: &mut Workspace,
        ws_id: drusite_model::WorkspaceId,
        from: PageId,
        parent: Option<PageId>,
        title: &str,
        deep: bool,
        created: &mut Vec<(PageId, Vec<u8>)>,
    ) -> ToolResult<PageId> {
        let node = ws
            .pages()?
            .into_iter()
            .find(|n| n.id == from)
            .ok_or_else(|| ToolError::NotFound("no such page".to_owned()))?;
        let source = self.notes.page(self.agent, ws_id, from).await?;
        let (mut page, id) = if node.kind == PageKind::Database {
            let (page, mut schema) = ws.create_database(parent, title, false)?;
            let id = page.id();
            let old = ws.schema(from)?;
            for v in &schema.views.clone() {
                ws.delete_view(id, &v.id)?;
            }
            for p in &old.properties {
                ws.put_property(id, p)?;
            }
            for v in &old.views {
                ws.put_view(id, v)?;
            }
            schema = ws.schema(id)?;
            let _ = schema;
            (page, id)
        } else {
            let page = ws.create_page_of(parent, title, node.kind, &node.properties)?;
            let id = page.id();
            ws.note_author(id, Some(&self.by()))?;
            (page, id)
        };
        // A row keeps its values.
        if let Some(db) = parent.filter(|p| ws.is_database(*p))
            && let Ok(schema) = ws.schema(db)
            && let Ok(row) = ws.row(from, &schema)
        {
            for (prop, value) in &row.values {
                ws.set_value(id, prop, Some(value))?;
            }
        }
        if let Some(icon) = &node.icon {
            ws.set_icon(id, Some(icon))?;
        }
        if let Some(cover) = &node.cover {
            ws.set_cover(id, Some(cover))?;
        }
        ws.set_description(id, &node.description)?;
        for tag in &node.tags {
            ws.set_tag(id, &tag.name, true)?;
        }
        if node.kind == PageKind::Canvas {
            let edits: Vec<_> = source
                .shapes()?
                .into_iter()
                .map(|s| drusite_model::canvas::ShapeEdit::Put { shape: Box::new(s) })
                .collect();
            page.edit_shapes(&edits)?;
        } else {
            page.fill_from(&source.blocks()?, str::to_owned)?;
        }
        created.push((id, page.export_snapshot()?));
        if deep {
            for child in node.children {
                let t = ws.title(child)?;
                Box::pin(self.copy_page(ws, ws_id, child, Some(id), &t, true, created)).await?;
            }
        }
        Ok(id)
    }

    pub(crate) async fn list_trash(&self, a: ListTrash) -> ToolResult<String> {
        let info = self.pick(a.workspace.as_deref()).await?;
        let ws = self.notes.workspace(self.agent, info.id).await?;
        let mut out = String::new();
        for t in ws.trash()? {
            let with = match t.subpages {
                0 => String::new(),
                1 => ", with 1 page inside it".to_owned(),
                n => format!(", with {n} pages inside it"),
            };
            out.push_str(&format!("- {} (page {}{with})\n", quote(&t.title), t.id));
        }
        if out.is_empty() {
            out.push_str("The trash is empty.");
        }
        Ok(out)
    }

    pub(crate) async fn restore_page(&self, a: RestorePage) -> ToolResult<String> {
        self.may_trash()?;
        let (info, mut ws, id) = self.locate_any(&a.page).await?;
        self.may_write(&info, None)?;
        if !ws.trash()?.iter().any(|t| t.id == id) {
            return Err(ToolError::Invalid(
                "that page isn't in the trash (a page inside one that is comes back with it)"
                    .to_owned(),
            ));
        }
        let (before, shown) = (ws.version(), ws.pages()?);
        ws.restore_page(id)?;
        self.may_change_shown(&shown, &ws)?;
        let title = ws.title(id)?;
        self.commit_workspace(
            info.id,
            ws,
            &before,
            "restore_page",
            format!("Restored {} from the trash", quote(&title)),
        )
        .await
    }

    pub(crate) async fn set_page_property(&self, a: SetPageProperty) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let id = at.node.id;
        let name = a.name.trim();
        if name.starts_with("drusite-") {
            return Err(ToolError::Invalid(
                "that's not a property: use set_page_icon, set_page_cover or set_page_description"
                    .to_owned(),
            ));
        }
        let before = at.ws.version();
        let is_row_value = at
            .ws
            .database_of(id)
            .and_then(|db| at.ws.schema(db).ok())
            .is_some_and(|s| s.property_named(name).is_some());
        if is_row_value {
            let value = Property {
                name: name.to_owned(),
                value: PropertyValue::Text(a.value.clone().unwrap_or_default()),
            };
            crate::databases::set_row_values(&mut at.ws, id, &[value])?;
            if at.ws.version() != before {
                self.touch(&mut at.ws, id)?;
            }
        } else {
            match a.value.as_deref() {
                None => at.ws.set_property(id, name, None)?,
                Some(text) => {
                    if let Some(kind) = a.kind.as_deref()
                        && drusite_model::own::kind_named(kind).is_none()
                    {
                        return Err(ToolError::Invalid(format!(
                            "a page has no property of type {}",
                            quote(kind)
                        )));
                    }
                    let p = Property {
                        name: name.to_owned(),
                        value: typed_value(text),
                    };
                    let mut front = drusite_markdown::Frontmatter::default();
                    front
                        .types
                        .extend(a.kind.clone().map(|k| (name.to_owned(), k)));
                    crate::tools::set_own(&mut at.ws, id, &p, &front)?;
                }
            }
            at.ws.keep_entry_title(id)?;
            if at.ws.version() != before {
                self.touch(&mut at.ws, id)?;
            }
        }
        let what = if a.value.is_some() { "Set" } else { "Cleared" };
        self.commit_workspace(
            at.info.id,
            at.ws,
            &before,
            "set_page_property",
            format!("{what} {} on {}", quote(name), quote(&at.node.title)),
        )
        .await
    }

    pub(crate) async fn list_page_properties(&self, a: ListPageProperties) -> ToolResult<String> {
        let info = self.pick(a.workspace.as_deref()).await?;
        let ws = self.notes.workspace(self.agent, info.id).await?;
        let props = ws.own_properties(None)?;
        if props.is_empty() {
            return Ok("No page has a property of its own.".to_owned());
        }
        Ok(props
            .iter()
            .map(|p| {
                let options: Vec<String> = p.options.iter().map(|o| quote(&o.name)).collect();
                let options = match p.kind.has_options() {
                    true if options.is_empty() => "; no options yet".to_owned(),
                    true => format!("; options: {}", options.join(", ")),
                    false => String::new(),
                };
                let s = if p.pages == 1 { "" } else { "s" };
                format!(
                    "- {} ({}, {} page{s}{options})\n",
                    p.name,
                    p.kind.name(),
                    p.pages
                )
            })
            .collect())
    }

    pub(crate) async fn set_page_icon(&self, a: SetPageIcon) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let icon = match a.icon.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(s) if s.starts_with("drusite:file/") => {
                let page = self.notes.page(self.agent, at.info.id, at.node.id).await?;
                Some(PageIcon::Image {
                    file: picture_on(&page, s)?,
                })
            }
            // An icon of the workspace's library, by its name.
            Some(s) if s.len() > 2 && s.starts_with(':') && s.ends_with(':') => {
                let name = &s[1..s.len() - 1];
                let icons = at.ws.icons()?;
                let Some(icon) = icons.into_iter().find(|i| i.name == name) else {
                    return Err(ToolError::NotFound(format!(
                        "the workspace has no icon called :{name}:"
                    )));
                };
                Some(PageIcon::Image { file: icon.file })
            }
            Some(s) => Some(PageIcon::Emoji {
                emoji: s.to_owned(),
            }),
        };
        let before = at.ws.version();
        at.ws.set_icon(at.node.id, icon.as_ref())?;
        let summary = match &icon {
            Some(PageIcon::Emoji { emoji }) => {
                format!("Gave {} the icon {emoji}", quote(&at.node.title))
            }
            Some(PageIcon::Image { .. }) => match a.icon.as_deref().map(str::trim) {
                Some(n) if n.starts_with(':') => {
                    format!("Gave {} the workspace icon {n}", quote(&at.node.title))
                }
                _ => format!("Gave {} a picture as its icon", quote(&at.node.title)),
            },
            None => format!("Took the icon off {}", quote(&at.node.title)),
        };
        self.commit_workspace(at.info.id, at.ws, &before, "set_page_icon", summary)
            .await
    }

    pub(crate) async fn set_page_cover(&self, a: SetPageCover) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let id = at.node.id;
        let now = at.ws.cover(id)?;
        let cover = match a.cover.as_ref().map(|c| c.as_deref().map(str::trim)) {
            // Only moved.
            None => {
                let Some(mut c) = now else {
                    return Err(ToolError::Invalid(
                        "the page has no cover to move".to_owned(),
                    ));
                };
                c.position = a.position.ok_or_else(|| {
                    ToolError::Invalid("send a cover, a position, or both".to_owned())
                })?;
                Some(c)
            }
            Some(None | Some("")) => None,
            Some(Some(s)) if s.starts_with("drusite:file/") => {
                let page = self.notes.page(self.agent, at.info.id, id).await?;
                Some(PageCover {
                    image: CoverImage::Image {
                        file: picture_on(&page, s)?,
                    },
                    position: a.position.unwrap_or(50),
                })
            }
            Some(Some(name)) => {
                let name = name.to_ascii_lowercase();
                if !GRADIENTS.contains(&name.as_str()) {
                    return Err(ToolError::Invalid(format!(
                        "no gradient {}: use one of {}, or a picture on the page",
                        quote(&name),
                        GRADIENTS.join(", ")
                    )));
                }
                Some(PageCover {
                    image: CoverImage::Gradient { name },
                    position: a.position.unwrap_or(50),
                })
            }
        };
        let before = at.ws.version();
        at.ws.set_cover(id, cover.as_ref())?;
        let summary = match (&cover, a.cover.is_none()) {
            (Some(_), true) => format!("Moved the cover of {}", quote(&at.node.title)),
            (Some(_), false) => format!("Gave {} a cover", quote(&at.node.title)),
            (None, _) => format!("Took the cover off {}", quote(&at.node.title)),
        };
        self.commit_workspace(at.info.id, at.ws, &before, "set_page_cover", summary)
            .await
    }

    pub(crate) async fn set_page_template(&self, a: SetPageTemplate) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let before = at.ws.version();
        at.ws.set_template(at.node.id, a.template)?;
        let summary = if a.template {
            format!("Made {} a template", quote(&at.node.title))
        } else {
            format!("{} is no longer a template", quote(&at.node.title))
        };
        self.commit_workspace(at.info.id, at.ws, &before, "set_page_template", summary)
            .await
    }

    pub(crate) async fn set_page_description(&self, a: SetPageDescription) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let before = at.ws.version();
        at.ws.set_description(at.node.id, &a.description)?;
        let summary = if a.description.trim().is_empty() {
            format!("Took the description off {}", quote(&at.node.title))
        } else {
            format!("Described {}", quote(&at.node.title))
        };
        self.commit_workspace(at.info.id, at.ws, &before, "set_page_description", summary)
            .await
    }
}
