// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tools: what each one takes, says about itself, and does.

use std::collections::HashSet;
use std::sync::Arc;

use drusite_crdt::merge::{self, Wanted};
use drusite_crdt::{PageNode, Workspace};
use drusite_markdown::encode_block_id;
use drusite_model::{BlockKind, Day, PageId, PageKind, Property, PropertyValue, Span, WorkspaceId};
use rmcp::model::JsonObject;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::markdown::{self, page_to_markdown};
use crate::schema::Touches;
use crate::{Activity, Agent, Change, Effect, Notes, ToolError, ToolResult, WorkspaceInfo};

/// How a tool presents itself.
#[derive(Debug, Clone, Copy)]
pub struct ToolSpec {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// It never changes anything.
    pub read_only: bool,
    /// It can take something out of a page (undoable, but the agent should know).
    pub destructive: bool,
    pub schema: fn() -> Arc<JsonObject>,
}

fn schema<T: JsonSchema + 'static>() -> Arc<JsonObject> {
    rmcp::handler::server::common::schema_for_type::<T>()
}

/// Every tool, in the order agents see them.
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "list_workspaces",
        title: "List workspaces",
        description: "Lists the Drusite workspaces you can see, with their IDs and whether you \
                      may change them. Most people have one; the other tools pick it when you \
                      leave `workspace` out.",
        read_only: true,
        destructive: false,
        schema: schema::<NoArgs>,
    },
    ToolSpec {
        name: "list_pages",
        title: "List pages",
        description: "Lists the pages in a workspace as a tree (title and page ID), or only \
                      the pages under `parent`. Journal entries show their date.",
        read_only: true,
        destructive: false,
        schema: schema::<ListPages>,
    },
    ToolSpec {
        name: "read_page",
        title: "Read a page",
        description: "Reads a page as Markdown. The frontmatter holds its title, tags and \
                      properties. Every block ends with its ID as a block reference \
                      (` ^01J…`): cite a block by it, and keep the references when you send the \
                      page back to update_page, so the blocks keep their identity. A table is \
                      a GFM pipe table, its reference on a line of its own after it. Pictures \
                      and files show as `![caption](<drusite:file/…>)`: open one with \
                      read_file.",
        read_only: true,
        destructive: false,
        schema: schema::<ReadPage>,
    },
    ToolSpec {
        name: "read_file",
        title: "Open a picture or file",
        description: "Opens a picture or file on a page, named as read_page shows it \
                      (`drusite:file/<id>`, in an image's link or the page's icon or cover). A \
                      picture (PNG, JPEG, GIF or WebP, up to 5 MB; HEIC, as a Mac or iPhone \
                      saves them, sent as JPEG) comes back as an image you can see; a text file (plain text, Markdown, CSV, JSON, SVG, code…) as its \
                      text; anything else as its name, type and size.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::files::ReadFile>,
    },
    ToolSpec {
        name: "read_journal",
        title: "Read a journal entry",
        description: "Reads the journal entry for a day (YYYY-MM-DD, in the person's own time \
                      zone), as read_page does.",
        read_only: true,
        destructive: false,
        schema: schema::<ReadJournal>,
    },
    ToolSpec {
        name: "search",
        title: "Search",
        description: "Searches pages by their words, best matches first, or by their `tags`, or \
                      both. Each result names the page and, where it can, the block (as in \
                      read_page's block references). With tags and no words, every page that \
                      has them all, the newest first.",
        read_only: true,
        destructive: false,
        schema: schema::<Search>,
    },
    ToolSpec {
        name: "list_tags",
        title: "List tags",
        description: "Lists the tags pages have, with how many pages have each.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::tags::ListTags>,
    },
    ToolSpec {
        name: "list_page_properties",
        title: "List page properties",
        description: "Lists the properties pages have of their own (not a database's columns), with each one's type, the options to choose from, and how many pages have it.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::pages::ListPageProperties>,
    },
    ToolSpec {
        name: "create_page",
        title: "Create a page",
        description: "Creates a page with a title and, optionally, Markdown content, at the \
                      top level or under `parent`. Returns its page ID. It shows in the sidebar \
                      under its parent; nothing is added to the parent's text. To link to it \
                      there, add a line `![Title](drusite:page/<id>)` or a mention.",
        read_only: false,
        destructive: false,
        schema: schema::<CreatePage>,
    },
    ToolSpec {
        name: "append_to_page",
        title: "Add to a page",
        description: "Adds Markdown to the end of a page. Nothing already there changes. The \
                      safest way to add notes.",
        read_only: false,
        destructive: false,
        schema: schema::<AppendToPage>,
    },
    ToolSpec {
        name: "update_page",
        title: "Edit a page",
        description: "Replaces a page's content with `markdown`, and/or renames it. Read the \
                      page first and edit what read_page gave you: blocks keep their identity \
                      by their ` ^…` references, and a block left out is removed. Frontmatter, \
                      if you send it, sets the page's properties and tags (and title). Anything the \
                      person changed meanwhile is kept. The person can undo any of your edits.",
        read_only: false,
        destructive: true,
        schema: schema::<UpdatePage>,
    },
    ToolSpec {
        name: "publish_page",
        title: "Publish a page to the web",
        description: "Shares a page as a read-only link anyone can open (`publish: true`), \
                      changes how (with its subpages; findable by search engines), or takes it \
                      down (`publish: false`). Returns the link. Only works if the person \
                      allowed you to publish (in Drusite, Settings → Agents); ask them first, \
                      since a published page is public.",
        read_only: false,
        destructive: false,
        schema: schema::<PublishPage>,
    },
    ToolSpec {
        name: "delete_page",
        title: "Move a page to the trash",
        description: "Moves a page, with the pages inside it, to the trash. Nothing is deleted \
                      for good: the person can restore it from the trash, or undo this. Only \
                      works if the person allowed you to (in Drusite, Settings → Agents).",
        read_only: false,
        destructive: true,
        schema: schema::<DeletePage>,
    },
    ToolSpec {
        name: "query_database",
        title: "Read a database",
        description: "Reads a database (a page whose rows are pages, as in Notion): its \
                      properties and their types, then its rows as a table, through one of its \
                      views (its filter, sorts and groups; a board's columns are its groups). \
                      It says in words what the view filters, sorts and groups by. Formulas \
                      and rollups are computed. Each row has its page ID, for read_page and \
                      update_row. A filter on today or this week reads the day in UTC unless \
                      you give the person's `utc_offset`.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::databases::QueryDatabase>,
    },
    ToolSpec {
        name: "add_row",
        title: "Add a row to a database",
        description: "Adds a row (a page) to a database, with values by property name as you \
                      would type them: an option's name (\"In progress\"), several joined with \
                      \", \", a date as YYYY-MM-DD (or YYYY-MM-DDTHH:MM, or \"start → end\"), \
                      true/false, a number, \"[[Row title]]\" for a relation. Optional \
                      Markdown is its content.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::databases::AddRow>,
    },
    ToolSpec {
        name: "update_row",
        title: "Change a row's values",
        description: "Sets values on a database row, by property name, as add_row reads them; \
                      null clears one. Computed properties can't be set. Moving a task to \
                      another column of a board is setting its status.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::databases::UpdateRow>,
    },
    ToolSpec {
        name: "create_database",
        title: "Create a database",
        description: "Creates a database at the top level or under `parent`: an empty one (a \
                      title and a table), or `template: \"tasks\"` for tasks with status, due \
                      date, priority and assignee, and a board.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::databases::CreateDatabase>,
    },
    ToolSpec {
        name: "rename_page",
        title: "Rename a page",
        description: "Gives a page (or database, or canvas) a new title.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::RenamePage>,
    },
    ToolSpec {
        name: "move_page",
        title: "Move a page",
        description: "Moves a page under another page, or to the top level (`parent` left out), at a place among its siblings (`index`, from 0; last if left out). Its subpages go with it. To move a row to another database, add it there instead.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::MovePage>,
    },
    ToolSpec {
        name: "duplicate_page",
        title: "Duplicate a page",
        description: "Copies a page, canvas or database (its properties and views; its rows too with `include_subpages`), with its icon, cover and description, next to the original. Returns the copy's page ID.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::DuplicatePage>,
    },
    ToolSpec {
        name: "list_trash",
        title: "List the trash",
        description: "Lists the pages in the trash, most recent first, with their page IDs, for restore_page.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::pages::ListTrash>,
    },
    ToolSpec {
        name: "restore_page",
        title: "Restore a page from the trash",
        description: "Takes a page out of the trash, with the pages that went with it, back where it was (at the top level if the page it was under is still in the trash). Only works if the person allowed you to use the trash (Settings → Agents).",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::RestorePage>,
    },
    ToolSpec {
        name: "set_page_property",
        title: "Set one property of a page",
        description: "Sets one property of a page by name, or removes it (`value` null), leaving the others. `type` is needed only to make a new kind of property, or change one's type. On a row of a database it sets that column, as set_row_value does.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::SetPageProperty>,
    },
    ToolSpec {
        name: "set_page_icon",
        title: "Set a page's icon",
        description: "Gives a page an icon (one emoji, an icon of the workspace's library as `:name:`, or a picture already on the page as `drusite:file/<id>`), shown before its title everywhere; null takes it away.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::SetPageIcon>,
    },
    ToolSpec {
        name: "set_page_cover",
        title: "Set a page's cover",
        description: "Gives a page a cover (a banner above its title): a gradient by name or a picture already on the page (`drusite:file/<id>`); `position` moves a picture up or down (0 to 100); null takes the cover away.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::SetPageCover>,
    },
    ToolSpec {
        name: "set_page_description",
        title: "Set a page's description",
        description: "Sets the line or two under a page's title; empty takes it away.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::SetPageDescription>,
    },
    ToolSpec {
        name: "set_page_tags",
        title: "Set a page's tags",
        description: "Sets a page's tags to the ones given: names that find pages together wherever they are (search takes `tags`). Prefer tags there are already (list_tags) over new ones that mean the same.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::tags::SetPageTags>,
    },
    ToolSpec {
        name: "set_page_template",
        title: "Mark a page as a template",
        description: "Marks a page or a database's row as a template, which new journal entries can start from (the person picks which in Settings → Journal), or takes the mark away (`template: false`). read_page shows `drusite-template: true` on one. A template in the journal's database isn't a journal entry.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::pages::SetPageTemplate>,
    },
    ToolSpec {
        name: "insert_blocks",
        title: "Insert blocks into a page",
        description: "Adds Markdown to a page at a place: after a block (by its reference from read_page), at the start, or at the end. Nothing already there changes.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::blocks::InsertBlocks>,
    },
    ToolSpec {
        name: "replace_blocks",
        title: "Replace blocks of a page",
        description: "Replaces one block, or a run of blocks from `from` to `to` (references from read_page), with Markdown, leaving the rest of the page alone. Empty Markdown takes them out. The person can undo it.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::blocks::ReplaceBlocks>,
    },
    ToolSpec {
        name: "replace_section",
        title: "Replace a section of a page",
        description: "Rewrites what's under a heading (by its reference or its text), up to the next heading of the same or a higher level, leaving the rest of the page alone. The person can undo it.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::blocks::ReplaceSection>,
    },
    ToolSpec {
        name: "delete_blocks",
        title: "Take blocks out of a page",
        description: "Takes blocks out of a page, by their references from read_page. The person can undo it.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::blocks::DeleteBlocks>,
    },
    ToolSpec {
        name: "delete_row",
        title: "Move a row to the trash",
        description: "Moves a database's row (a page) to the trash, where the person can restore it. Only works if the person allowed you to use the trash (Settings → Agents).",
        read_only: false,
        destructive: true,
        schema: schema::<crate::schema::DeleteRow>,
    },
    ToolSpec {
        name: "set_row_value",
        title: "Set one value of a row",
        description: "Sets one property of a database row, by name, as add_row reads values (null clears it). The title column renames the row.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::schema::SetRowValue>,
    },
    ToolSpec {
        name: "add_property",
        title: "Add a property to a database",
        description: "Adds a property (a column) to a database: its name and type, with what the type needs (options for a select or status, an expression for a formula, the database a relation links to…). It shows in every view.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::schema::AddProperty>,
    },
    ToolSpec {
        name: "update_property",
        title: "Change a database property",
        description: "Renames a property, changes its type (values that fit the new type stay), or its options: all of them (`options`), or some (`add_options`, `remove_options`, `rename_options`). Rows keep an option they have when it's renamed.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::schema::UpdateProperty>,
    },
    ToolSpec {
        name: "delete_property",
        title: "Take a property out of a database",
        description: "Takes a property out of a database's schema. Its values stay hidden in the rows, so undoing this brings them back. The title, and the journal's Date and Mood, stay.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::schema::DeleteProperty>,
    },
    ToolSpec {
        name: "add_view",
        title: "Add a view to a database",
        description: "Adds a view: a table, board, calendar, list or gallery, with an optional filter (conditions that must all, or any, hold), sorts, grouping and the properties it shows. A condition takes the operators of its property's type: text contains, a number is greater, a date is before a day, between two, or in this_week, this_month or this_year, a person is someone by name or email. One that doesn't fit the type, or lacks its value, is refused with the ones that do.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::schema::AddView>,
    },
    ToolSpec {
        name: "update_view",
        title: "Change a database view",
        description: "Changes a view's name, layout, filter (null takes it away), sorts, grouping (null stops it, but for a board, which always groups), hidden groups or the properties it shows. What you leave out stays as it is, with the widths the person gave its columns and the groups they hid. Conditions are checked as add_view checks them.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::schema::UpdateView>,
    },
    ToolSpec {
        name: "delete_view",
        title: "Take a view out of a database",
        description: "Takes a view out of a database; it keeps at least one. Its rows stay, and the person can undo it.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::schema::DeleteView>,
    },
    ToolSpec {
        name: "write_journal",
        title: "Write in the journal",
        description: "Writes Markdown in the journal for a day: added to the end of its entry, or (`mode: \"replace\"`) as the whole entry. Makes the day's entry if it has none, from the journal's template. Only works if the person allowed you to change journal entries (Settings → Agents).",
        read_only: false,
        destructive: false,
        schema: schema::<crate::journal::WriteJournal>,
    },
    ToolSpec {
        name: "read_canvas",
        title: "Read a canvas",
        description: "Lists a canvas's shapes (notes, text, shapes, connectors, frames, page cards, pictures and pen strokes), bottom to top, with each one's ID, place, size, colour and text.",
        read_only: true,
        destructive: false,
        schema: schema::<crate::canvas::ReadCanvas>,
    },
    ToolSpec {
        name: "add_canvas_shapes",
        title: "Add shapes to a canvas",
        description: "Draws shapes on a canvas: sticky notes, text, rectangles, ellipses, diamonds, triangles, lines, connectors between shapes (`from`, `to`), frames, and cards showing a page. Returns their IDs.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::canvas::AddCanvasShapes>,
    },
    ToolSpec {
        name: "update_canvas_shape",
        title: "Change a shape on a canvas",
        description: "Moves, resizes, recolours, retexts or reconnects one shape on a canvas; what's left out stays.",
        read_only: false,
        destructive: false,
        schema: schema::<crate::canvas::UpdateCanvasShape>,
    },
    ToolSpec {
        name: "delete_canvas_shapes",
        title: "Take shapes off a canvas",
        description: "Takes shapes off a canvas, by their IDs. The person can undo it.",
        read_only: false,
        destructive: true,
        schema: schema::<crate::canvas::DeleteCanvasShapes>,
    },
];

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct NoArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ListPages {
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
    /// Only the pages under this one.
    pub(crate) parent: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReadPage {
    /// The page's ID (or a `drusite:page/…` link to it).
    pub(crate) page: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct PublishPage {
    /// The page's ID (or a `drusite:page/…` link to it).
    pub(crate) page: String,
    /// True to publish it (or keep it published with these options), false to take it down.
    pub(crate) publish: bool,
    /// Share the pages inside it too, as a small site.
    #[serde(default)]
    pub(crate) include_subpages: Option<bool>,
    /// Let search engines index it.
    #[serde(default)]
    pub(crate) allow_search_engines: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct DeletePage {
    /// The page's ID (or a `drusite:page/…` link to it).
    pub(crate) page: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct ReadJournal {
    /// The day, as YYYY-MM-DD.
    pub(crate) date: String,
    /// The workspace's ID; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct Search {
    /// The words to look for; with `tags`, leave them out to list every page with those tags.
    #[serde(default)]
    pub(crate) query: String,
    /// Only pages that have all of these tags, by name (list_tags says which there are).
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    /// The workspace's ID; leave it out to search every one you can see.
    pub(crate) workspace: Option<String>,
    /// At most this many results (10 if left out, at most 50).
    pub(crate) limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct CreatePage {
    pub(crate) title: String,
    /// The content, as Markdown (not for a canvas). A GFM pipe table makes a table block.
    pub(crate) markdown: Option<String>,
    /// "page" (if left out) or "canvas" (a whiteboard; draw on it with add_canvas_shapes).
    pub(crate) kind: Option<String>,
    /// Its icon: one emoji.
    pub(crate) icon: Option<String>,
    /// Its description, under the title.
    pub(crate) description: Option<String>,
    /// The page to put it under; leave it out for the top level.
    pub(crate) parent: Option<String>,
    /// The workspace's ID, for a top-level page; leave it out when there is one.
    pub(crate) workspace: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct AppendToPage {
    /// The page's ID.
    pub(crate) page: String,
    /// What to add, as Markdown. A GFM pipe table makes a table block.
    pub(crate) markdown: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub(crate) struct UpdatePage {
    /// The page's ID.
    pub(crate) page: String,
    /// The whole new content, as Markdown (start from read_page's). A GFM pipe table makes a
    /// table block.
    pub(crate) markdown: Option<String>,
    /// A new title.
    pub(crate) title: Option<String>,
}

fn args<T: DeserializeOwned>(value: serde_json::Value) -> ToolResult<T> {
    // A call with no arguments at all may arrive as null.
    let value = if value.is_null() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        value
    };
    serde_json::from_value(value).map_err(|e| ToolError::Invalid(format!("bad arguments: {e}")))
}

/// What a tool gives the agent: text, or a picture it can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Text(String),
    /// A picture: its bytes, their media type, and a line about it.
    Image {
        data: Vec<u8>,
        mime: String,
        about: String,
    },
}

impl Output {
    /// As text only, for a caller that can't show a picture: the line about it.
    pub fn into_text(self) -> String {
        match self {
            Self::Text(t) => t,
            Self::Image { about, .. } => about,
        }
    }
}

/// Runs tool `name`, with what it gives back as it is: a picture stays a picture.
pub async fn run<N: Notes>(
    notes: &N,
    agent: &Agent,
    name: &str,
    arguments: serde_json::Value,
) -> ToolResult<Output> {
    if name == "read_file" {
        let tools = Tools { notes, agent };
        return tools.read_file(args(arguments)?).await;
    }
    call(notes, agent, name, arguments).await.map(Output::Text)
}

/// Runs tool `name`. The text that comes back is what the agent reads.
pub async fn call<N: Notes>(
    notes: &N,
    agent: &Agent,
    name: &str,
    arguments: serde_json::Value,
) -> ToolResult<String> {
    let tools = Tools { notes, agent };
    match name {
        "list_workspaces" => tools.list_workspaces().await,
        "list_pages" => tools.list_pages(args(arguments)?).await,
        "read_page" => tools.read_page(args(arguments)?).await,
        "read_file" => tools
            .read_file(args(arguments)?)
            .await
            .map(Output::into_text),
        "read_journal" => tools.read_journal(args(arguments)?).await,
        "search" => tools.search(args(arguments)?).await,
        "create_page" => tools.create_page(args(arguments)?).await,
        "append_to_page" => tools.append_to_page(args(arguments)?).await,
        "update_page" => tools.update_page(args(arguments)?).await,
        "publish_page" => tools.publish_page(args(arguments)?).await,
        "delete_page" => tools.delete_page(args(arguments)?).await,
        "query_database" => tools.query_database(args(arguments)?).await,
        "add_row" => tools.add_row(args(arguments)?).await,
        "update_row" => tools.update_row(args(arguments)?).await,
        "create_database" => tools.create_database(args(arguments)?).await,
        "rename_page" => tools.rename_page(args(arguments)?).await,
        "move_page" => tools.move_page(args(arguments)?).await,
        "duplicate_page" => tools.duplicate_page(args(arguments)?).await,
        "list_trash" => tools.list_trash(args(arguments)?).await,
        "restore_page" => tools.restore_page(args(arguments)?).await,
        "set_page_property" => tools.set_page_property(args(arguments)?).await,
        "list_page_properties" => tools.list_page_properties(args(arguments)?).await,
        "set_page_icon" => tools.set_page_icon(args(arguments)?).await,
        "set_page_cover" => tools.set_page_cover(args(arguments)?).await,
        "set_page_description" => tools.set_page_description(args(arguments)?).await,
        "set_page_tags" => tools.set_page_tags(args(arguments)?).await,
        "list_tags" => tools.list_tags(args(arguments)?).await,
        "set_page_template" => tools.set_page_template(args(arguments)?).await,
        "insert_blocks" => tools.insert_blocks(args(arguments)?).await,
        "replace_blocks" => tools.replace_blocks(args(arguments)?).await,
        "replace_section" => tools.replace_section(args(arguments)?).await,
        "delete_blocks" => tools.delete_blocks(args(arguments)?).await,
        "delete_row" => tools.delete_row(args(arguments)?).await,
        "set_row_value" => tools.set_row_value(args(arguments)?).await,
        "add_property" => tools.add_property(args(arguments)?).await,
        "update_property" => tools.update_property(args(arguments)?).await,
        "delete_property" => tools.delete_property(args(arguments)?).await,
        "add_view" => tools.add_view(args(arguments)?).await,
        "update_view" => tools.update_view(args(arguments)?).await,
        "delete_view" => tools.delete_view(args(arguments)?).await,
        "write_journal" => tools.write_journal(args(arguments)?).await,
        "read_canvas" => tools.read_canvas(args(arguments)?).await,
        "add_canvas_shapes" => tools.add_canvas_shapes(args(arguments)?).await,
        "update_canvas_shape" => tools.update_canvas_shape(args(arguments)?).await,
        "delete_canvas_shapes" => tools.delete_canvas_shapes(args(arguments)?).await,
        other => Err(ToolError::NotFound(format!(
            "there is no tool called {other}"
        ))),
    }
}

/// Reads a page ID, bare or as a link.
pub(crate) fn page_id(s: &str) -> ToolResult<PageId> {
    let s = s.trim();
    let s = s.strip_prefix("drusite:page/").unwrap_or(s);
    s.parse()
        .map_err(|_| ToolError::Invalid(format!("{s:?} isn't a page ID")))
}

pub(crate) fn workspace_id(s: &str) -> ToolResult<WorkspaceId> {
    s.trim()
        .parse()
        .map_err(|_| ToolError::Invalid(format!("{s:?} isn't a workspace ID")))
}

pub(crate) fn quote(title: &str) -> String {
    if title.is_empty() {
        "an untitled page".to_owned()
    } else {
        format!("“{title}”")
    }
}

fn locked(kind: PageKind, title: &str) -> ToolError {
    let what = match kind {
        PageKind::Database => "Lock database",
        PageKind::Canvas => "Lock canvas",
        PageKind::Page | PageKind::Journal => "Lock page",
    };
    ToolError::Forbidden(format!(
        "{} is locked (\"{what}\" in its ⋯ menu in Drusite); the person can unlock it there",
        quote(title)
    ))
}

pub(crate) fn journal_closed() -> ToolError {
    ToolError::Forbidden(
        "journal entries are read-only to you unless the person allows it in Drusite \
         (Settings → Agents → Edit permissions)"
            .to_owned(),
    )
}

/// A list of at most `MOST`, a longer one refused as it's read: a few bytes of a request can
/// stand for hundreds in memory.
struct Few<T, const MOST: usize>(Vec<T>);

impl<'de, T: Deserialize<'de>, const MOST: usize> Deserialize<'de> for Few<T, MOST> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Items<T, const MOST: usize>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>, const MOST: usize> serde::de::Visitor<'de> for Items<T, MOST> {
            type Value = Vec<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "a list of at most {MOST}")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Vec<T>, A::Error> {
                let mut out = Vec::new();
                while let Some(item) = seq.next_element()? {
                    if out.len() == MOST {
                        return Err(serde::de::Error::custom(format!(
                            "at most {MOST} at a time: send the rest in another call"
                        )));
                    }
                    out.push(item);
                }
                Ok(out)
            }
        }

        d.deserialize_seq(Items::<T, MOST>(std::marker::PhantomData))
            .map(Self)
    }
}

/// Reads a field that's a list of at most `MOST`.
pub(crate) fn few<'de, D, T, const MOST: usize>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Few::<T, MOST>::deserialize(d).map(|f| f.0)
}

/// The same for one that may be left out.
pub(crate) fn few_if_any<'de, D, T, const MOST: usize>(d: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Few<T, MOST>>::deserialize(d)?.map(|f| f.0))
}

/// A page the agent may look at: where it is, and its place in the tree.
pub(crate) struct Located {
    pub(crate) info: WorkspaceInfo,
    pub(crate) ws: Workspace,
    pub(crate) node: PageNode,
}

pub(crate) struct Tools<'a, N> {
    pub(crate) notes: &'a N,
    pub(crate) agent: &'a Agent,
}

impl<N: Notes> Tools<'_, N> {
    pub(crate) async fn visible(&self) -> ToolResult<Vec<WorkspaceInfo>> {
        let mut all = self.notes.workspaces(self.agent).await?;
        all.retain(|w| self.agent.access.sees(w.id));
        Ok(all)
    }

    /// The workspace named, or the only one.
    pub(crate) async fn pick(&self, workspace: Option<&str>) -> ToolResult<WorkspaceInfo> {
        let mut visible = self.visible().await?;
        if let Some(s) = workspace
            && let Some(there) = visible
                .iter()
                .find(|w| workspace_id(s).is_ok_and(|id| id == w.id))
                .and_then(|w| w.elsewhere.clone())
        {
            return Err(ToolError::Invalid(format!(
                "that workspace is end-to-end encrypted: {there}"
            )));
        }
        visible.retain(|w| w.elsewhere.is_none());
        match workspace {
            Some(s) => {
                let id = workspace_id(s)?;
                visible
                    .into_iter()
                    .find(|w| w.id == id)
                    .ok_or_else(|| ToolError::NotFound("no such workspace".to_owned()))
            }
            None => match visible.len() {
                0 => Err(ToolError::NotFound(
                    "there are no workspaces you can see".to_owned(),
                )),
                1 => Ok(visible
                    .into_iter()
                    .next()
                    .ok_or_else(|| ToolError::Server("a workspace went missing".to_owned()))?),
                _ => Err(ToolError::Invalid(
                    "there is more than one workspace: say which (list_workspaces)".to_owned(),
                )),
            },
        }
    }

    pub(crate) async fn locate(&self, page: &str) -> ToolResult<Located> {
        let id = page_id(page)?;
        let missing = || ToolError::NotFound("no such page".to_owned());
        let ws_id = self
            .notes
            .find_page(self.agent, id)
            .await?
            .ok_or_else(missing)?;
        let info = self
            .visible()
            .await?
            .into_iter()
            .find(|w| w.id == ws_id)
            .ok_or_else(missing)?;
        let ws = self.notes.workspace(self.agent, ws_id).await?;
        // Pages in the trash are as good as gone to an agent.
        let node = ws
            .pages()?
            .into_iter()
            .find(|n| n.id == id)
            .ok_or_else(missing)?;
        Ok(Located { info, ws, node })
    }

    /// Refuses a change the agent may not make to `node` (or under it, for a new page),
    /// including one to a page the person locked.
    pub(crate) fn may_write(
        &self,
        info: &WorkspaceInfo,
        node: Option<&PageNode>,
    ) -> ToolResult<()> {
        self.may_add_rows(info, node)?;
        if let Some(n) = node.filter(|n| n.locked) {
            return Err(locked(n.kind, &n.title));
        }
        Ok(())
    }

    /// Refuses a change to database `db` that the call reaches by way of another, or that
    /// changes what its rows say: a locked one keeps its columns, and the journal's rows are its
    /// entries.
    pub(crate) fn may_change_database(
        &self,
        ws: &Workspace,
        db: PageId,
        touches: Touches,
    ) -> ToolResult<()> {
        if ws.locked(db)? {
            return Err(locked(PageKind::Database, &ws.title(db)?));
        }
        if touches == Touches::Values
            && !self.agent.access.journal
            && (crate::databases::journal_database(ws, db)
                || ws
                    .rows(db)?
                    .iter()
                    .any(|r| ws.kind(*r).is_ok_and(|k| k == PageKind::Journal)))
        {
            return Err(journal_closed());
        }
        Ok(())
    }

    /// Refuses a change that took journal entries, or the journal itself, out of the pages
    /// `before`, or brought any back: what goes to the trash or comes from it takes everything
    /// under it along.
    pub(crate) fn may_change_shown(&self, before: &[PageNode], ws: &Workspace) -> ToolResult<()> {
        if self.agent.access.journal {
            return Ok(());
        }
        let journal = |nodes: &[PageNode]| -> HashSet<PageId> {
            nodes
                .iter()
                .filter(|n| {
                    n.kind == PageKind::Journal
                        || (n.kind == PageKind::Database
                            && crate::databases::journal_database(ws, n.id))
                })
                .map(|n| n.id)
                .collect()
        };
        if journal(before) != journal(&ws.pages()?) {
            return Err(journal_closed());
        }
        Ok(())
    }

    /// Refuses a change the agent may not make to `node`, but lets a locked database take new
    /// rows: as in Notion, a database's lock keeps its properties and views as they are, not
    /// its data (each row has its own lock).
    pub(crate) fn may_add_rows(
        &self,
        info: &WorkspaceInfo,
        node: Option<&PageNode>,
    ) -> ToolResult<()> {
        if !self.agent.access.write {
            return Err(ToolError::Forbidden(
                "you may only read; the person can let you edit in Drusite (Settings → Agents → \
                 Edit permissions)"
                    .to_owned(),
            ));
        }
        if !info.writable {
            return Err(ToolError::Forbidden(
                "the person can only read this workspace".to_owned(),
            ));
        }
        if node.is_some_and(|n| n.kind == PageKind::Journal) && !self.agent.access.journal {
            return Err(journal_closed());
        }
        Ok(())
    }

    async fn publish_page(&self, a: PublishPage) -> ToolResult<String> {
        if !self.agent.access.publish {
            return Err(ToolError::Forbidden(
                "you weren't allowed to publish pages; the person can allow it in Drusite \
                 (Settings → Agents → Edit permissions)"
                    .to_owned(),
            ));
        }
        let at = self.locate(&a.page).await?;
        self.may_write(&at.info, None)?;
        let request = if a.publish {
            crate::ShareRequest::Publish {
                include_subpages: a.include_subpages,
                allow_search_engines: a.allow_search_engines,
            }
        } else {
            crate::ShareRequest::Unpublish
        };
        self.notes
            .share(self.agent, at.info.id, at.node.id, request)
            .await
    }

    async fn delete_page(&self, a: DeletePage) -> ToolResult<String> {
        if !self.agent.access.delete {
            return Err(ToolError::Forbidden(
                "you weren't allowed to move pages to the trash; the person can allow it in \
                 Drusite (Settings → Agents → Edit permissions)"
                    .to_owned(),
            ));
        }
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let (before, shown) = (at.ws.version(), at.ws.pages()?);
        at.ws.trash_page(at.node.id, now_ms())?;
        self.may_change_shown(&shown, &at.ws)?;
        let after = at.ws.version();
        let title = at.ws.title(at.node.id)?;
        let change = Change {
            created: Vec::new(),
            pages: Vec::new(),
            workspace: Some(at.ws.export_updates(&before)?),
        };
        let activity = Activity {
            tool: "delete_page".to_owned(),
            summary: format!("Moved {} to the trash", quote(&title)),
            effects: vec![Effect::Workspace {
                before: before.encode(),
                after: after.encode(),
            }],
        };
        self.notes
            .commit(self.agent, at.info.id, change, activity)
            .await?;
        Ok(format!(
            "Moved {} to the trash. The person can restore it from there.",
            quote(&title)
        ))
    }

    async fn list_workspaces(&self) -> ToolResult<String> {
        let mut out = String::new();
        for info in self.visible().await? {
            if let Some(there) = &info.elsewhere {
                out.push_str(&format!("- {} (end-to-end encrypted: {there})\n", info.id));
                continue;
            }
            let ws = self.notes.workspace(self.agent, info.id).await?;
            let count = ws.pages()?.len();
            let access = if info.writable && self.agent.access.write {
                "read and write"
            } else {
                "read only"
            };
            out.push_str(&format!("- {} ({count} pages, {access})\n", info.id));
        }
        if out.is_empty() {
            out.push_str("There are no workspaces you can see.");
        }
        Ok(out)
    }

    async fn list_pages(&self, a: ListPages) -> ToolResult<String> {
        const MAX: usize = 2000;
        let (ws, under) = match &a.parent {
            Some(p) => {
                let at = self.locate(p).await?;
                (at.ws, Some(at.node.id))
            }
            None => {
                let info = self.pick(a.workspace.as_deref()).await?;
                (self.notes.workspace(self.agent, info.id).await?, None)
            }
        };
        let nodes = ws.pages()?;
        // Parents come before their children, so depth is the parent's plus one.
        let mut depth = std::collections::HashMap::new();
        let mut out = String::new();
        let mut shown = 0;
        for n in &nodes {
            let d = match (n.parent, under) {
                (Some(p), _) if Some(p) == under => 0,
                (Some(p), _) => match depth.get(&p) {
                    Some(d) => d + 1,
                    None => continue,
                },
                (None, None) => 0,
                (None, Some(_)) => continue,
            };
            depth.insert(n.id, d);
            shown += 1;
            if shown > MAX {
                out.push_str("… and more; list under a page to see them.\n");
                break;
            }
            let date = ws
                .entry_day(n)
                .map(|d| format!(", journal {d}"))
                .unwrap_or_default();
            let title = if n.title.is_empty() {
                "Untitled"
            } else {
                &n.title
            };
            let icon = match &n.icon {
                Some(drusite_model::PageIcon::Emoji { emoji }) => format!("{emoji} "),
                _ => String::new(),
            };
            let kind = match n.kind {
                PageKind::Database => ", database",
                PageKind::Canvas => ", canvas",
                _ if ws.node_is_template(n) => ", template",
                _ => "",
            };
            out.push_str(&format!(
                "{}- {icon}{title} (page {}{kind}{date})\n",
                "  ".repeat(d),
                n.id
            ));
        }
        if out.is_empty() {
            out.push_str("No pages.");
        }
        Ok(out)
    }

    async fn read_page(&self, a: ReadPage) -> ToolResult<String> {
        let at = self.locate(&a.page).await?;
        self.render(at.info.id, &at.node).await
    }

    async fn render(&self, ws: WorkspaceId, node: &PageNode) -> ToolResult<String> {
        if node.kind == PageKind::Database {
            return self
                .query_database(crate::databases::QueryDatabase {
                    database: node.id.to_string(),
                    view: None,
                    utc_offset: None,
                })
                .await;
        }
        let page = self.notes.page(self.agent, ws, node.id).await?;
        // A row's values are its frontmatter, as in the Markdown folder.
        let doc = self.notes.workspace(self.agent, ws).await?;
        let mut properties = node.properties.clone();
        properties.extend(crate::databases::row_values(&doc, node.id));
        if node.kind == PageKind::Canvas {
            return self
                .read_canvas(crate::canvas::ReadCanvas {
                    canvas: node.id.to_string(),
                })
                .await;
        }
        let blocks = page.blocks()?;
        let titles = blocks
            .iter()
            .flat_map(drusite_model::Block::links)
            .filter_map(|p| Some((p, doc.title(p).ok()?)))
            .collect();
        let front = drusite_markdown::Frontmatter {
            id: Some(node.id),
            kind: node.kind,
            title: Some(node.title.clone()),
            // In `extra`, with the page's icon and cover.
            template: false,
            tags: node.tags.iter().map(|t| t.name.clone()).collect(),
            tags_apart: doc.tags_name_taken(node.id),
            properties,
            extra: crate::pages::look_yaml(&doc, node.id),
            ..Default::default()
        };
        Ok(page_to_markdown(&front, &blocks, titles))
    }

    async fn read_journal(&self, a: ReadJournal) -> ToolResult<String> {
        let day: Day = a
            .date
            .trim()
            .parse()
            .map_err(|_| ToolError::Invalid("the date must be YYYY-MM-DD".to_owned()))?;
        let info = self.pick(a.workspace.as_deref()).await?;
        let ws = self.notes.workspace(self.agent, info.id).await?;
        let pages = ws.pages()?;
        let Some(node) = pages
            .into_iter()
            .filter(|n| ws.entry_day(n) == Some(day))
            .min_by_key(|n| n.id)
        else {
            return Ok(format!("There is no journal entry for {day}."));
        };
        self.render(info.id, &node).await
    }

    async fn search(&self, a: Search) -> ToolResult<String> {
        let limit = a.limit.unwrap_or(10).clamp(1, 50) as usize;
        let spaces = match &a.workspace {
            Some(w) => vec![self.pick(Some(w)).await?],
            None => self.visible().await?,
        };
        let mut out = String::new();
        let mut found = 0;
        for info in spaces {
            let only = if a.tags.is_empty() {
                None
            } else {
                let nodes = self.notes.workspace(self.agent, info.id).await?.pages()?;
                let tagged = crate::tags::tagged(&nodes, &a.tags);
                if a.query.trim().is_empty() {
                    for n in tagged.iter().take(limit - found) {
                        let tags: Vec<&str> = n.tags.iter().map(|t| t.name.as_str()).collect();
                        out.push_str(&format!(
                            "- {} (page {}): tags {}\n",
                            quote(&n.title),
                            n.id,
                            tags.join(", ")
                        ));
                        found += 1;
                    }
                    if found >= limit {
                        break;
                    }
                    continue;
                }
                if tagged.is_empty() {
                    continue;
                }
                Some(tagged.iter().map(|n| n.id).collect::<Vec<_>>())
            };
            for hit in self
                .notes
                .search(
                    self.agent,
                    info.id,
                    &a.query,
                    only.as_deref(),
                    limit - found,
                )
                .await?
            {
                let block = hit
                    .block
                    .map(|b| format!(", block ^{}", encode_block_id(b)))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "- {} (page {}{block}): {}\n",
                    quote(&hit.title),
                    hit.page,
                    hit.snippet.replace('\n', " ")
                ));
                found += 1;
            }
            if found >= limit {
                break;
            }
        }
        if out.is_empty() {
            out.push_str("Nothing matches.");
        }
        Ok(out)
    }

    async fn create_page(&self, a: CreatePage) -> ToolResult<String> {
        let (info, mut ws, parent) = match &a.parent {
            Some(p) => {
                let at = self.locate(p).await?;
                self.may_write(&at.info, Some(&at.node))?;
                (at.info, at.ws, Some(at.node.id))
            }
            None => {
                let info = self.pick(a.workspace.as_deref()).await?;
                self.may_write(&info, None)?;
                let ws = self.notes.workspace(self.agent, info.id).await?;
                (info, ws, None)
            }
        };
        let kind = match a.kind.as_deref().map(str::trim) {
            None | Some("" | "page") => PageKind::Page,
            Some("canvas" | "whiteboard") => PageKind::Canvas,
            Some("database") => {
                return Err(ToolError::Invalid(
                    "make a database with create_database".to_owned(),
                ));
            }
            Some(other) => {
                return Err(ToolError::Invalid(format!(
                    "no kind {}: use page or canvas",
                    quote(other)
                )));
            }
        };
        if parent.is_some_and(|p| ws.is_database(p)) {
            return Err(ToolError::Invalid(
                "a page in a database is a row: add one with add_row".to_owned(),
            ));
        }
        let ws_before = ws.version();
        let mut page = ws.create_page_of(parent, a.title.trim(), kind, &[])?;
        let id = page.id();
        ws.note_author(id, Some(&self.by()))?;
        if kind == PageKind::Canvas && a.markdown.as_deref().is_some_and(|m| !m.trim().is_empty()) {
            return Err(ToolError::Invalid(
                "a canvas has shapes, not text: make it, then use add_canvas_shapes".to_owned(),
            ));
        }
        if let Some(md) = &a.markdown {
            let mut read = markdown::read(md, &[]);
            read.front.take_tags();
            let mut wanted = markdown::wanted(&read);
            for w in &mut wanted {
                w.id = None;
            }
            if !wanted.is_empty() {
                merge::apply(&mut page, &wanted)?;
            }
            for p in read
                .front
                .properties
                .iter()
                .filter(|p| !p.name.starts_with("drusite-"))
            {
                set_own(&mut ws, id, p, &read.front)?;
            }
            ws.set_tags(id, &read.front.tags)?;
        }
        if let Some(i) = a.icon.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
            ws.set_icon(
                id,
                Some(&drusite_model::PageIcon::Emoji {
                    emoji: i.to_owned(),
                }),
            )?;
        }
        if let Some(d) = &a.description {
            ws.set_description(id, d)?;
        }
        let mut change = Change {
            created: vec![(id, page.export_snapshot()?)],
            pages: Vec::new(),
            workspace: Some(ws.export_updates(&ws_before)?),
        };
        let mut effects = vec![Effect::Created { page: id }];
        let edit = match parent {
            Some(parent) => crate::pages::subpage_edit(&ws, parent, id, true)?.map(|e| (parent, e)),
            None => None,
        };
        let title = ws.title(id)?;
        drop(ws);
        if let Some((parent, edit)) = edit {
            self.subpage_in_parent(info.id, parent, id, edit, &mut change, &mut effects)
                .await?;
        }
        let activity = Activity {
            tool: "create_page".to_owned(),
            summary: format!("Created {}", quote(&title)),
            effects,
        };
        self.notes
            .commit(self.agent, info.id, change, activity)
            .await?;
        Ok(format!("Created {} (page {id}).", quote(&title)))
    }

    pub(crate) async fn append_to_page(&self, a: AppendToPage) -> ToolResult<String> {
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let mut page = self.notes.page(self.agent, at.info.id, at.node.id).await?;
        let blocks = page.blocks()?;
        let read = markdown::read(&a.markdown, &blocks);
        let added = read.blocks.len();
        if added == 0 {
            return Err(ToolError::Invalid("there is nothing to add".to_owned()));
        }
        let mut wanted: Vec<Wanted> = blocks
            .iter()
            .map(|b| Wanted {
                style: None,
                id: Some(b.id),
                kind: b.kind.clone(),
                indent: b.indent,
                spans: b.spans.clone(),
            })
            .collect();
        // A page that is one empty paragraph is filled, not added to after a blank line.
        if blocks.len() == 1 && is_blank(&blocks[0].kind, &blocks[0].spans) {
            wanted.clear();
        }
        wanted.extend(markdown::wanted(&read).into_iter().map(|mut w| {
            w.id = None;
            w
        }));
        let before = page.version();
        merge::apply(&mut page, &wanted)?;
        let after = page.version();
        let mut change = Change {
            pages: vec![(at.node.id, page.export_updates(&before)?)],
            ..Change::default()
        };
        let what = if added == 1 {
            "a block".to_owned()
        } else {
            format!("{added} blocks")
        };
        let mut effects = vec![Effect::Page {
            page: at.node.id,
            before: before.encode(),
            after: after.encode(),
        }];
        self.touch_content(&mut at.ws, at.node.id, &mut change, &mut effects)?;
        let activity = Activity {
            tool: "append_to_page".to_owned(),
            summary: format!("Added {what} to {}", quote(&at.node.title)),
            effects,
        };
        self.notes
            .commit(self.agent, at.info.id, change, activity)
            .await?;
        Ok(format!("Added {what} to {}.", quote(&at.node.title)))
    }

    pub(crate) async fn update_page(&self, a: UpdatePage) -> ToolResult<String> {
        if a.markdown.is_none() && a.title.is_none() {
            return Err(ToolError::Invalid(
                "send markdown, a title, or both".to_owned(),
            ));
        }
        let mut at = self.locate(&a.page).await?;
        self.may_write(&at.info, Some(&at.node))?;
        let id = at.node.id;
        let mut change = Change::default();
        let mut effects = Vec::new();
        let mut title = a.title.as_deref().map(str::trim).map(str::to_owned);
        let mut properties = None;
        let mut front = drusite_markdown::Frontmatter::default();
        let mut tags = None;

        if let Some(md) = &a.markdown {
            let mut page = self.notes.page(self.agent, at.info.id, id).await?;
            let mut read = markdown::read(md, &page.blocks()?);
            let mut wanted = markdown::wanted(&read);
            if wanted.is_empty() {
                wanted.push(Wanted {
                    style: None,
                    id: None,
                    kind: BlockKind::Paragraph,
                    indent: 0,
                    spans: Vec::new(),
                });
            }
            let before = page.version();
            merge::apply(&mut page, &wanted)?;
            let after = page.version();
            if after != before {
                change.pages.push((id, page.export_updates(&before)?));
                effects.push(Effect::Page {
                    page: id,
                    before: before.encode(),
                    after: after.encode(),
                });
            }
            if markdown::has_frontmatter(md) {
                if !at.ws.tags_name_taken(id) {
                    read.front.take_tags();
                }
                tags = Some(std::mem::take(&mut read.front.tags));
                front = read.front.clone();
                // `drusite-icon` and the like are read_page's, for reading; their own tools set
                // them.
                properties = Some(
                    read.front
                        .properties
                        .iter()
                        .filter(|p| !p.name.starts_with("drusite-"))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                if title.is_none() {
                    title = read.front.title.clone().map(|t| t.trim().to_owned());
                }
            }
        }

        let ws = &mut at.ws;
        let ws_before = ws.version();
        if let Some(t) = &title
            && *t != at.node.title
        {
            ws.may_rename(id, t)?;
            ws.set_title(id, t)?;
        }
        if let Some(props) = &properties {
            // A row's values by property name; the rest are the page's own properties.
            let (values, own) = crate::databases::split_row_values(ws, id, props);
            crate::databases::set_row_values(ws, id, &values)?;
            set_properties(ws, id, &at.node.properties, &own, &front)?;
        }
        if let Some(tags) = &tags {
            ws.set_tags(id, tags)?;
        }
        if !change.pages.is_empty() || ws.version() != ws_before {
            self.touch(ws, id)?;
        }
        let ws_after = ws.version();
        if ws_after != ws_before {
            change.workspace = Some(ws.export_updates(&ws_before)?);
            effects.push(Effect::Workspace {
                before: ws_before.encode(),
                after: ws_after.encode(),
            });
        }

        if change.is_empty() {
            return Ok("Nothing changed: the page already says that.".to_owned());
        }
        let name = quote(&at.node.title);
        let summary = match (
            &title,
            effects.iter().any(|e| matches!(e, Effect::Page { .. })),
        ) {
            (Some(t), false) if *t != at.node.title => {
                format!("Renamed {name} to {}", quote(t))
            }
            _ => format!("Edited {name}"),
        };
        let activity = Activity {
            tool: "update_page".to_owned(),
            summary: summary.clone(),
            effects,
        };
        self.notes
            .commit(self.agent, at.info.id, change, activity)
            .await?;
        Ok(format!("{summary}."))
    }
}

impl<N: Notes> Tools<'_, N> {
    /// Who the agent's changes are by, in a row's Created by and Last edited by: the agent
    /// itself, by the name it goes by, so the person sees what an agent changed and which.
    pub(crate) fn by(&self) -> drusite_model::database::Person {
        drusite_model::database::Person {
            id: format!("agent:{}", self.agent.grant),
            name: self.agent.name.clone(),
            email: None,
            agent: true,
        }
    }

    /// Notes that the agent changed `page` now, when it's a database's row (Last edited by, and
    /// Created by for a new one) or shows that in a property of its own.
    pub(crate) fn touch(&self, ws: &mut Workspace, page: PageId) -> ToolResult<()> {
        ws.note_edit(page, now_ms(), Some(&self.by()))?;
        Ok(())
    }

    /// A row's page content changed: notes it in the row (Last edited by the agent), and adds
    /// that to what the call saves and can undo.
    pub(crate) fn touch_content(
        &self,
        ws: &mut Workspace,
        page: PageId,
        change: &mut Change,
        effects: &mut Vec<Effect>,
    ) -> ToolResult<()> {
        let before = ws.version();
        self.touch(ws, page)?;
        let after = ws.version();
        if after != before {
            change.workspace = Some(ws.export_updates(&before)?);
            effects.push(Effect::Workspace {
                before: before.encode(),
                after: after.encode(),
            });
        }
        Ok(())
    }

    /// Saves what a call changed in the workspace document since `before` (titles, the tree,
    /// properties, schemas), and records it as `tool` did `summary`. Says so when nothing
    /// changed.
    pub(crate) async fn commit_workspace(
        &self,
        ws_id: WorkspaceId,
        ws: Workspace,
        before: &drusite_crdt::VersionVector,
        tool: &str,
        summary: String,
    ) -> ToolResult<String> {
        let after = ws.version();
        if after == *before {
            return Ok("Nothing changed: it's like that already.".to_owned());
        }
        let change = Change {
            workspace: Some(ws.export_updates(before)?),
            ..Change::default()
        };
        drop(ws);
        let activity = Activity {
            tool: tool.to_owned(),
            summary: summary.clone(),
            effects: vec![Effect::Workspace {
                before: before.encode(),
                after: after.encode(),
            }],
        };
        self.notes
            .commit(self.agent, ws_id, change, activity)
            .await?;
        Ok(format!("{summary}."))
    }

    /// Refuses moving pages to the trash, or out of it, unless the person allowed it.
    pub(crate) fn may_trash(&self) -> ToolResult<()> {
        if self.agent.access.delete {
            return Ok(());
        }
        Err(ToolError::Forbidden(
            "you weren't allowed to move pages to the trash or out of it; the person can allow it \
             in Drusite (Settings → Agents → Edit permissions)"
                .to_owned(),
        ))
    }

    /// A page the agent may look at, in the trash or not (for restoring one).
    pub(crate) async fn locate_any(
        &self,
        page: &str,
    ) -> ToolResult<(WorkspaceInfo, Workspace, PageId)> {
        let id = page_id(page)?;
        let missing = || ToolError::NotFound("no such page".to_owned());
        let ws_id = self
            .notes
            .find_page(self.agent, id)
            .await?
            .ok_or_else(missing)?;
        let info = self
            .visible()
            .await?
            .into_iter()
            .find(|w| w.id == ws_id && w.elsewhere.is_none())
            .ok_or_else(missing)?;
        let ws = self.notes.workspace(self.agent, ws_id).await?;
        if !ws.all_pages().contains(&id) {
            return Err(missing());
        }
        Ok((info, ws, id))
    }
}

pub(crate) fn is_blank(kind: &BlockKind, spans: &[Span]) -> bool {
    *kind == BlockKind::Paragraph && spans.iter().all(|s| s.text.is_empty())
}

/// Makes a page's properties `wanted`, changing only what differs.
pub(crate) fn set_properties(
    ws: &mut Workspace,
    page: PageId,
    now: &[Property],
    wanted: &[Property],
    front: &drusite_markdown::Frontmatter,
) -> ToolResult<()> {
    for p in now {
        if !wanted.iter().any(|w| w.name == p.name) {
            ws.set_property(page, &p.name, None)?;
        }
    }
    for w in wanted {
        let same = now
            .iter()
            .any(|p| p.name == w.name && same_value(&p.value, &w.value));
        if !same {
            set_own(ws, page, w, front)?;
        }
    }
    // A journal entry is named after its day, so a new Date renames it.
    ws.keep_entry_title(page)?;
    Ok(())
}

/// Sets a page's own property as `front` writes it: of the type it says, else the one the page
/// or the workspace's other pages have it as.
pub(crate) fn set_own(
    ws: &mut Workspace,
    page: PageId,
    p: &Property,
    front: &drusite_markdown::Frontmatter,
) -> ToolResult<()> {
    let said = drusite_db::markdown::Said {
        kind: front.types.get(&p.name).map(String::as_str),
        items: front.lists.get(&p.name).map(Vec::as_slice),
        as_elsewhere: true,
    };
    if drusite_db::markdown::set_own(ws, page, p, said)? {
        return Ok(());
    }
    Err(ToolError::Invalid(format!(
        "{} can't be read as what {} holds; its type is in read_page's drusite-types",
        quote(&p.value.text()),
        quote(&p.name)
    )))
}

fn same_value(a: &PropertyValue, b: &PropertyValue) -> bool {
    a.compare(b) == std::cmp::Ordering::Equal
        && std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// Now, in Unix milliseconds, for a page put in the trash.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
