// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tools against an in-memory set of documents: what agents read, what they may change,
//! and that every change can be undone without losing anything the person did meanwhile.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::Mutex;

use drusite_crdt::{Page, Workspace};
use drusite_markdown::encode_block_id;
use drusite_mcp::{
    Access, Activity, Agent, Change, Hit, Notes, Output, ToolError, ToolResult, WorkspaceInfo,
    call_tool, run_tool, undo,
};
use drusite_model::{
    BlockKind, Day, PageId, PageKind, Property, PropertyValue, WorkspaceId, journal,
};
use serde_json::json;

/// One workspace, its pages, and what agents did.
struct Memory {
    ws: Mutex<Workspace>,
    pages: Mutex<HashMap<PageId, Page>>,
    log: Mutex<Vec<Activity>>,
    /// The workspace's files, by attachment ID.
    files: Mutex<HashMap<String, Vec<u8>>>,
    writable: bool,
}

fn copy_page(p: &Page) -> Page {
    Page::load(&p.export_snapshot().unwrap()).unwrap()
}

impl Memory {
    fn new() -> Self {
        Self {
            ws: Mutex::new(Workspace::create().unwrap()),
            pages: Mutex::new(HashMap::new()),
            log: Mutex::new(Vec::new()),
            files: Mutex::new(HashMap::new()),
            writable: true,
        }
    }

    fn id(&self) -> WorkspaceId {
        self.ws.lock().unwrap().id()
    }

    /// A page the person made, with a paragraph per text.
    fn add(&self, parent: Option<PageId>, title: &str, texts: &[&str]) -> PageId {
        let mut page = self.ws.lock().unwrap().create_page(parent, title).unwrap();
        let mut last = page.order()[0];
        page.insert_text(last, 0, texts[0]).unwrap();
        for t in &texts[1..] {
            let (id, _) = page
                .insert_block_after(Some(last), BlockKind::Paragraph)
                .unwrap();
            page.insert_text(id, 0, t).unwrap();
            last = id;
        }
        let id = page.id();
        self.pages.lock().unwrap().insert(id, page);
        id
    }

    fn texts(&self, id: PageId) -> Vec<String> {
        self.pages.lock().unwrap()[&id]
            .blocks()
            .unwrap()
            .iter()
            .map(drusite_model::Block::text)
            .collect()
    }

    /// Undoes the latest activity, as the app would.
    fn undo_last(&self) {
        let activity = self.log.lock().unwrap().pop().unwrap();
        let mut ws = self.ws.lock().unwrap();
        let mut pages = self.pages.lock().unwrap();
        let mut loaded: HashMap<PageId, Page> = activity
            .pages()
            .into_iter()
            .map(|p| (p, copy_page(&pages[&p])))
            .collect();
        let change = undo(&activity, &mut ws, &mut loaded, 1).unwrap();
        for (id, bytes) in change.pages {
            pages.get_mut(&id).unwrap().import(&bytes).unwrap();
        }
    }
}

impl Notes for Memory {
    async fn share(
        &self,
        _: &Agent,
        _: WorkspaceId,
        page: PageId,
        request: drusite_mcp::ShareRequest,
    ) -> ToolResult<String> {
        Ok(format!("{request:?} {page}"))
    }

    async fn workspaces(&self, _: &Agent) -> ToolResult<Vec<WorkspaceInfo>> {
        Ok(vec![WorkspaceInfo {
            id: self.id(),
            writable: self.writable,
            elsewhere: None,
        }])
    }

    async fn workspace(&self, _: &Agent, ws: WorkspaceId) -> ToolResult<Workspace> {
        assert_eq!(ws, self.id());
        let ws = self.ws.lock().unwrap();
        Ok(Workspace::load(&ws.export_snapshot().unwrap()).unwrap())
    }

    async fn find_page(&self, _: &Agent, page: PageId) -> ToolResult<Option<WorkspaceId>> {
        Ok(self
            .pages
            .lock()
            .unwrap()
            .contains_key(&page)
            .then(|| self.id()))
    }

    async fn page(&self, _: &Agent, _: WorkspaceId, page: PageId) -> ToolResult<Page> {
        Ok(copy_page(&self.pages.lock().unwrap()[&page]))
    }

    async fn search(
        &self,
        _: &Agent,
        _: WorkspaceId,
        query: &str,
        limit: usize,
    ) -> ToolResult<Vec<Hit>> {
        let ws = self.ws.lock().unwrap();
        let mut hits = Vec::new();
        for (id, page) in self.pages.lock().unwrap().iter() {
            for b in page.blocks().unwrap() {
                if b.text().contains(query) {
                    hits.push(Hit {
                        page: *id,
                        block: Some(b.id),
                        title: ws.title(*id).unwrap(),
                        snippet: b.text(),
                    });
                }
            }
        }
        hits.truncate(limit);
        Ok(hits)
    }

    async fn file(
        &self,
        _: &Agent,
        ws: WorkspaceId,
        blob: &str,
        _: Option<&drusite_model::SealedFile>,
    ) -> ToolResult<Vec<u8>> {
        assert_eq!(ws, self.id());
        self.files
            .lock()
            .unwrap()
            .get(blob)
            .cloned()
            .ok_or_else(|| ToolError::NotFound("no such file".to_owned()))
    }

    async fn commit(
        &self,
        _: &Agent,
        _: WorkspaceId,
        change: Change,
        activity: Activity,
    ) -> ToolResult<()> {
        let mut pages = self.pages.lock().unwrap();
        for (id, snapshot) in change.created {
            pages.insert(id, Page::load(&snapshot).unwrap());
        }
        for (id, bytes) in change.pages {
            pages.get_mut(&id).unwrap().import(&bytes).unwrap();
        }
        if let Some(bytes) = change.workspace {
            self.ws.lock().unwrap().import(&bytes).unwrap();
        }
        self.log.lock().unwrap().push(activity);
        Ok(())
    }
}

fn agent(write: bool, journal: bool) -> Agent {
    Agent {
        name: "Test agent".into(),
        access: Access {
            write,
            journal,
            publish: false,
            delete: false,
            workspaces: None,
        },
        user: None,
        grant: uuid::Uuid::nil(),
        unlock: None,
    }
}

async fn run(
    notes: &Memory,
    agent: &Agent,
    tool: &str,
    args: serde_json::Value,
) -> ToolResult<String> {
    call_tool(notes, agent, tool, args).await
}

#[tokio::test]
async fn agents_read_pages_as_markdown_with_block_ids() {
    let notes = Memory::new();
    let plans = notes.add(None, "Plans", &["Buy a kettle", "Call the plumber"]);
    let _sub = notes.add(Some(plans), "Kitchen", &["Tiles"]);
    let a = agent(false, false);

    let tree = run(&notes, &a, "list_pages", json!({})).await.unwrap();
    assert!(tree.contains(&format!("- Plans (page {plans})")), "{tree}");
    assert!(tree.contains("  - Kitchen"), "{tree}");

    let md = run(
        &notes,
        &a,
        "read_page",
        json!({ "page": plans.to_string() }),
    )
    .await
    .unwrap();
    assert!(md.contains("drusite-title: Plans"), "{md}");
    let first = notes.pages.lock().unwrap()[&plans].order()[0];
    assert!(
        md.contains(&format!("Buy a kettle ^{}", encode_block_id(first))),
        "{md}"
    );

    let found = run(&notes, &a, "search", json!({ "query": "plumber" }))
        .await
        .unwrap();
    assert!(found.contains("“Plans”"), "{found}");

    // Links work as IDs too.
    let again = run(
        &notes,
        &a,
        "read_page",
        json!({ "page": format!("drusite:page/{plans}") }),
    )
    .await
    .unwrap();
    assert_eq!(again, md);
}

#[tokio::test]
async fn an_appended_note_is_undone_and_the_persons_typing_stays() {
    let notes = Memory::new();
    let page = notes.add(None, "Inbox", &["first"]);
    let a = agent(true, false);
    let said = run(
        &notes,
        &a,
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "- milk\n- eggs\n" }),
    )
    .await
    .unwrap();
    assert_eq!(said, "Added 2 blocks to “Inbox”.");
    assert_eq!(notes.texts(page), ["first", "milk", "eggs"]);
    assert_eq!(
        notes.log.lock().unwrap()[0].summary,
        "Added 2 blocks to “Inbox”"
    );

    // The person types after the agent did.
    {
        let mut pages = notes.pages.lock().unwrap();
        let p = pages.get_mut(&page).unwrap();
        let first = p.order()[0];
        p.insert_text(first, 5, " thing").unwrap();
    }
    notes.undo_last();
    assert_eq!(notes.texts(page), ["first thing"]);
}

#[tokio::test]
async fn an_edit_keeps_blocks_by_reference_and_can_set_properties() {
    let notes = Memory::new();
    let page = notes.add(None, "Draft", &["keep me", "drop me", "change me"]);
    let a = agent(true, false);
    let md = run(&notes, &a, "read_page", json!({ "page": page.to_string() }))
        .await
        .unwrap();
    let ids_before = notes.pages.lock().unwrap()[&page].order();
    let edited = md
        .replace("drop me", "DELETE")
        .lines()
        .filter(|l| !l.starts_with("DELETE"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("change me", "changed")
        .replace("drusite-title: Draft", "drusite-title: Final\nStatus: done");
    let said = run(
        &notes,
        &a,
        "update_page",
        json!({ "page": page.to_string(), "markdown": edited }),
    )
    .await
    .unwrap();
    assert_eq!(said, "Edited “Draft”.");
    assert_eq!(notes.texts(page), ["keep me", "changed"]);
    let ids_after = notes.pages.lock().unwrap()[&page].order();
    assert_eq!(
        ids_after,
        [ids_before[0], ids_before[2]],
        "blocks keep their IDs"
    );
    let ws = notes.ws.lock().unwrap();
    assert_eq!(ws.title(page).unwrap(), "Final");
    assert_eq!(
        ws.properties(page).unwrap(),
        [Property {
            name: "Status".into(),
            value: PropertyValue::Text("done".into())
        }]
    );
    drop(ws);

    notes.undo_last();
    assert_eq!(notes.texts(page), ["keep me", "drop me", "change me"]);
    let ws = notes.ws.lock().unwrap();
    assert_eq!(ws.title(page).unwrap(), "Draft");
    assert!(ws.properties(page).unwrap().is_empty());
}

#[tokio::test]
async fn a_created_page_is_trashed_on_undo() {
    let notes = Memory::new();
    let parent = notes.add(None, "Projects", &["…"]);
    let a = agent(true, false);
    let said = run(
        &notes,
        &a,
        "create_page",
        json!({ "title": "Garden", "parent": parent.to_string(), "markdown": "# Plan\n\nDig." }),
    )
    .await
    .unwrap();
    let id: PageId = said
        .rsplit("page ")
        .next()
        .unwrap()
        .trim_end_matches(").")
        .parse()
        .unwrap();
    assert_eq!(notes.texts(id), ["Plan", "Dig."]);
    {
        let ws = notes.ws.lock().unwrap();
        let node = ws
            .pages()
            .unwrap()
            .into_iter()
            .find(|n| n.id == id)
            .unwrap();
        assert_eq!(node.parent, Some(parent));
    }
    notes.undo_last();
    assert!(notes.ws.lock().unwrap().is_trashed(id).unwrap());
}

#[tokio::test]
async fn read_only_agents_and_the_journal_are_refused() {
    let notes = Memory::new();
    let page = notes.add(None, "Notes", &["x"]);
    let day: Day = "2026-11-26".parse().unwrap();
    let entry = {
        let mut ws = notes.ws.lock().unwrap();
        let p = ws
            .create_page_of(
                None,
                &day.title(),
                PageKind::Journal,
                &[Property {
                    name: journal::DATE.into(),
                    value: PropertyValue::Date(day),
                }],
            )
            .unwrap();
        let id = p.id();
        notes.pages.lock().unwrap().insert(id, p);
        id
    };

    let reader = agent(false, false);
    let err = run(
        &notes,
        &reader,
        "append_to_page",
        json!({ "page": page.to_string(), "markdown": "y" }),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ToolError::Forbidden(_)), "{err}");

    let writer = agent(true, false);
    let journal = run(
        &notes,
        &writer,
        "read_journal",
        json!({ "date": "2026-11-26" }),
    )
    .await
    .unwrap();
    assert!(journal.contains("drusite-kind: journal"), "{journal}");
    let err = run(
        &notes,
        &writer,
        "append_to_page",
        json!({ "page": entry.to_string(), "markdown": "y" }),
    )
    .await
    .unwrap_err();
    assert!(
        err.to_string().contains("journal entries are read-only"),
        "{err}"
    );

    let trusted = agent(true, true);
    run(
        &notes,
        &trusted,
        "append_to_page",
        json!({ "page": entry.to_string(), "markdown": "y" }),
    )
    .await
    .unwrap();

    // A workspace the sign-in doesn't name is invisible.
    let mut elsewhere = agent(true, true);
    elsewhere.access.workspaces = Some(vec![WorkspaceId::new()]);
    let err = run(
        &notes,
        &elsewhere,
        "read_page",
        json!({ "page": page.to_string() }),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ToolError::NotFound(_)), "{err}");

    // Nothing deletes for good: the tools that take things out say they're destructive, and the
    // ones for pages and rows move them to the trash.
    for t in drusite_mcp::TOOLS
        .iter()
        .filter(|t| t.name.contains("delete"))
    {
        assert!(t.destructive && !t.read_only, "{}", t.name);
        if matches!(t.name, "delete_page" | "delete_row") {
            assert!(t.description.contains("trash"), "{}", t.name);
        } else {
            assert!(t.description.contains("undo"), "{}", t.name);
        }
    }
}

#[tokio::test]
async fn a_page_goes_to_the_trash_only_if_allowed_and_comes_back_on_undo() {
    let notes = Memory::new();
    let page = notes.add(None, "Old notes", &["keep"]);
    let args = json!({ "page": page.to_string() });

    // Without the permission, or read only: refused, and nothing changes.
    let err = run(&notes, &agent(true, true), "delete_page", args.clone())
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::Forbidden(_)), "{err:?}");
    let mut reader = agent(false, false);
    reader.access.delete = true;
    let err = run(&notes, &reader, "delete_page", args.clone())
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::Forbidden(_)), "{err:?}");
    assert!(!notes.ws.lock().unwrap().is_trashed(page).unwrap());

    // Allowed: in the trash, recorded, and out of the agent's sight.
    let mut a = agent(true, false);
    a.access.delete = true;
    let said = run(&notes, &a, "delete_page", args.clone()).await.unwrap();
    assert!(said.contains("trash"), "{said}");
    assert!(notes.ws.lock().unwrap().is_trashed(page).unwrap());
    assert_eq!(
        notes.log.lock().unwrap().last().unwrap().tool,
        "delete_page"
    );
    let tree = run(&notes, &a, "list_pages", json!({})).await.unwrap();
    assert_eq!(tree, "No pages.");

    // Undone, it's back, with its content.
    notes.undo_last();
    assert!(!notes.ws.lock().unwrap().is_trashed(page).unwrap());
    assert_eq!(notes.texts(page), ["keep"]);
}

#[tokio::test]
async fn trashed_pages_are_out_of_sight() {
    let notes = Memory::new();
    let page = notes.add(None, "Old", &["x"]);
    notes.ws.lock().unwrap().trash_page(page, 1).unwrap();
    let a = agent(true, false);
    let err = run(&notes, &a, "read_page", json!({ "page": page.to_string() }))
        .await
        .unwrap_err();
    assert!(matches!(err, ToolError::NotFound(_)));
    let tree = run(&notes, &a, "list_pages", json!({})).await.unwrap();
    assert_eq!(tree, "No pages.");
}

fn id_in(said: &str) -> PageId {
    said.rsplit("page ")
        .next()
        .unwrap()
        .split(')')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn agents_make_a_task_board_add_tasks_and_move_them() {
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Tasks", "template": "tasks" }),
    )
    .await
    .unwrap();
    let db = id_in(&made);
    let added = run(
        &notes,
        &a,
        "add_row",
        json!({
            "database": db.to_string(),
            "title": "Water the seedlings",
            "values": { "Priority": "High", "Due": "2026-11-28" },
            "markdown": "Twice a day."
        }),
    )
    .await
    .unwrap();
    let row = id_in(&added);
    assert_eq!(notes.texts(row), ["Twice a day."]);

    let board = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db.to_string() }),
    )
    .await
    .unwrap();
    assert!(
        board.contains("Status (status): Not started | In progress | Done"),
        "{board}"
    );
    assert!(board.contains("## Not started (1)"), "{board}");
    assert!(
        board.contains(&format!(
            "| Water the seedlings | November 28, 2026 | High |  | {row} |"
        )),
        "{board}"
    );

    // A value that isn't an option is refused, saying what is.
    let bad = run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Status": "Someday" } }),
    )
    .await
    .unwrap_err();
    assert!(
        bad.to_string()
            .contains("one of: Not started, In progress, Done"),
        "{bad}"
    );

    run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Status": "Done" } }),
    )
    .await
    .unwrap();
    let board = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db.to_string(), "view": "Board" }),
    )
    .await
    .unwrap();
    assert!(board.contains("## Done (1)"), "{board}");

    // read_page gives a row its values as frontmatter, and update_page can set them.
    let md = run(&notes, &a, "read_page", json!({ "page": row.to_string() }))
        .await
        .unwrap();
    assert!(
        md.contains("Status: Done") && md.contains("Priority: High"),
        "{md}"
    );
    run(
        &notes,
        &a,
        "update_page",
        json!({ "page": row.to_string(), "markdown": md.replace("Status: Done", "Status: In progress") }),
    )
    .await
    .unwrap();
    let md = run(&notes, &a, "read_page", json!({ "page": row.to_string() }))
        .await
        .unwrap();
    assert!(md.contains("Status: In progress"), "{md}");

    // Undo takes the status back.
    notes.undo_last();
    let md = run(&notes, &a, "read_page", json!({ "page": row.to_string() }))
        .await
        .unwrap();
    assert!(md.contains("Status: Done"), "{md}");

    // Read-only agents can read it but not change it.
    let r = agent(false, false);
    assert!(
        run(
            &notes,
            &r,
            "query_database",
            json!({ "database": db.to_string() })
        )
        .await
        .is_ok()
    );
    assert!(
        run(
            &notes,
            &r,
            "update_row",
            json!({ "row": row.to_string(), "values": { "Status": "Done" } })
        )
        .await
        .is_err()
    );
}

/// The title column is the row's title: update_row renames the row with it, as update_page does,
/// alone or with other values, and says nothing changed only when nothing did.
#[tokio::test]
async fn update_row_sets_the_title_column() {
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Tasks", "template": "tasks" }),
    )
    .await
    .unwrap();
    let db = id_in(&made);
    let added = run(
        &notes,
        &a,
        "add_row",
        json!({ "database": db.to_string(), "title": "Water the seedlings" }),
    )
    .await
    .unwrap();
    let row = id_in(&added);

    let renamed = run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Task": "Water the tomatoes" } }),
    )
    .await
    .unwrap();
    assert!(!renamed.contains("Nothing changed"), "{renamed}");
    let board = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db.to_string() }),
    )
    .await
    .unwrap();
    assert!(board.contains("| Water the tomatoes |"), "{board}");
    assert!(!board.contains("seedlings"), "{board}");
    let md = run(&notes, &a, "read_page", json!({ "page": row.to_string() }))
        .await
        .unwrap();
    assert!(md.contains("Water the tomatoes"), "{md}");

    // With another value too; and a bad value changes neither.
    run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Task": "Water everything", "Status": "Done" } }),
    )
    .await
    .unwrap();
    assert!(
        run(
            &notes,
            &a,
            "update_row",
            json!({ "row": row.to_string(), "values": { "Task": "Never", "Status": "Someday" } }),
        )
        .await
        .is_err()
    );
    let board = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db.to_string(), "view": "Board" }),
    )
    .await
    .unwrap();
    assert!(board.contains("## Done (1)"), "{board}");
    assert!(board.contains("Water everything"), "{board}");
    assert!(!board.contains("Never"), "{board}");

    // The same title again is no change.
    let same = run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Task": "Water everything" } }),
    )
    .await
    .unwrap();
    assert!(same.contains("Nothing changed"), "{same}");
}

fn agent_with(write: bool, journal: bool, delete: bool) -> Agent {
    let mut a = agent(write, journal);
    a.access.delete = delete;
    a
}

/// A block's reference, as read_page shows it.
fn block_ref(notes: &Memory, page: PageId, text: &str) -> String {
    let pages = notes.pages.lock().unwrap();
    let b = pages[&page]
        .blocks()
        .unwrap()
        .into_iter()
        .find(|b| b.text() == text)
        .unwrap();
    format!("^{}", encode_block_id(b.id))
}

fn node(notes: &Memory, page: PageId) -> drusite_crdt::PageNode {
    notes
        .ws
        .lock()
        .unwrap()
        .pages()
        .unwrap()
        .into_iter()
        .find(|n| n.id == page)
        .unwrap()
}

#[tokio::test]
async fn every_tool_has_a_unique_name_and_an_object_schema() {
    let mut names = std::collections::HashSet::new();
    for t in drusite_mcp::TOOLS {
        assert!(names.insert(t.name), "{} twice", t.name);
        let schema = (t.schema)();
        assert_eq!(
            schema.get("type").and_then(|v| v.as_str()),
            Some("object"),
            "{}",
            t.name
        );
        assert!(
            !t.description.is_empty() && !t.title.is_empty(),
            "{}",
            t.name
        );
    }
    // The tools 1.2 had keep their names.
    for old in [
        "list_workspaces",
        "list_pages",
        "read_page",
        "read_journal",
        "search",
        "create_page",
        "append_to_page",
        "update_page",
        "publish_page",
        "delete_page",
        "query_database",
        "add_row",
        "update_row",
        "create_database",
    ] {
        assert!(names.contains(old), "{old} is gone");
    }
    assert_eq!(names.len(), 42);
}

#[tokio::test]
async fn pages_are_renamed_moved_and_duplicated() {
    let notes = Memory::new();
    let a = agent(true, false);
    let home = notes.add(None, "Home", &["Rooms"]);
    let trip = notes.add(None, "Trip", &["Day one", "Day two"]);
    let sub = notes.add(Some(trip), "Packing", &["Boots"]);

    run(
        &notes,
        &a,
        "rename_page",
        json!({ "page": trip.to_string(), "title": "Alps trip" }),
    )
    .await
    .unwrap();
    assert_eq!(node(&notes, trip).title, "Alps trip");

    // Under Home, its subpage with it; never under itself.
    let said = run(
        &notes,
        &a,
        "move_page",
        json!({ "page": trip.to_string(), "parent": home.to_string() }),
    )
    .await
    .unwrap();
    assert!(said.contains("under “Home”"), "{said}");
    assert_eq!(node(&notes, trip).parent, Some(home));
    assert_eq!(node(&notes, sub).parent, Some(trip));
    let e = run(
        &notes,
        &a,
        "move_page",
        json!({ "page": trip.to_string(), "parent": sub.to_string() }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("can't go under itself"), "{e}");
    run(
        &notes,
        &a,
        "move_page",
        json!({ "page": trip.to_string(), "index": 0 }),
    )
    .await
    .unwrap();
    assert_eq!(notes.ws.lock().unwrap().roots()[0], trip);

    // A copy with its content, icon and subpages, beside the original.
    run(
        &notes,
        &a,
        "set_page_icon",
        json!({ "page": trip.to_string(), "icon": "🏔️" }),
    )
    .await
    .unwrap();
    let said = run(
        &notes,
        &a,
        "duplicate_page",
        json!({ "page": trip.to_string(), "include_subpages": true }),
    )
    .await
    .unwrap();
    let copy: PageId = said
        .split("(page ")
        .nth(1)
        .unwrap()
        .split([',', ')'])
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        said.contains("with 1 pages inside it") || said.contains("with 1 page"),
        "{said}"
    );
    let c = node(&notes, copy);
    assert_eq!(c.title, "Alps trip (copy)");
    assert_eq!(
        c.icon,
        Some(drusite_model::PageIcon::Emoji {
            emoji: "🏔️".into()
        })
    );
    assert_eq!(notes.texts(copy), ["Day one", "Day two"]);
    assert_eq!(c.children.len(), 1);
    assert_eq!(notes.texts(c.children[0]), ["Boots"]);
    assert_eq!(
        notes.ws.lock().unwrap().roots()[1],
        copy,
        "right after the original"
    );

    // Undone, the copy goes to the trash.
    notes.undo_last();
    assert!(notes.ws.lock().unwrap().is_trashed(copy).unwrap());
}

#[tokio::test]
async fn the_trash_is_listed_and_pages_come_back_only_if_allowed() {
    let notes = Memory::new();
    let page = notes.add(None, "Old notes", &["Keep me"]);
    let trash = agent_with(true, false, true);
    run(
        &notes,
        &trash,
        "delete_page",
        json!({ "page": page.to_string() }),
    )
    .await
    .unwrap();
    let listed = run(&notes, &agent(false, false), "list_trash", json!({}))
        .await
        .unwrap();
    assert!(
        listed.contains(&format!("“Old notes” (page {page})")),
        "{listed}"
    );

    let e = run(
        &notes,
        &agent(true, false),
        "restore_page",
        json!({ "page": page.to_string() }),
    )
    .await
    .unwrap_err();
    assert!(matches!(e, ToolError::Forbidden(_)), "{e}");
    let said = run(
        &notes,
        &trash,
        "restore_page",
        json!({ "page": page.to_string() }),
    )
    .await
    .unwrap();
    assert!(said.contains("Restored “Old notes”"), "{said}");
    assert!(!notes.ws.lock().unwrap().is_trashed(page).unwrap());
    let e = run(
        &notes,
        &trash,
        "restore_page",
        json!({ "page": page.to_string() }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("isn't in the trash"), "{e}");
}

#[tokio::test]
async fn icon_cover_description_and_one_property_are_set_and_read() {
    let notes = Memory::new();
    let a = agent(true, false);
    let page = notes.add(None, "Garden", &["Tomatoes"]);
    let p = page.to_string();
    run(
        &notes,
        &a,
        "set_page_icon",
        json!({ "page": p, "icon": "🌱" }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "set_page_cover",
        json!({ "page": p, "cover": "moss" }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "set_page_cover",
        json!({ "page": p, "position": 20 }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "set_page_description",
        json!({ "page": p, "description": "What grows where." }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "set_page_property",
        json!({ "page": p, "name": "Planted", "value": "2026-04-01" }),
    )
    .await
    .unwrap();
    let md = run(&notes, &a, "read_page", json!({ "page": p }))
        .await
        .unwrap();
    for want in [
        "drusite-icon: \"🌱\"",
        "drusite-cover: \"moss\"",
        "drusite-cover-position: 20",
        "drusite-description: \"What grows where.\"",
        "Planted: 2026-04-01",
    ] {
        assert!(md.contains(want), "{want} in {md}");
    }
    // Sending the page back with its frontmatter keeps them, and doesn't make properties of them.
    run(
        &notes,
        &a,
        "update_page",
        json!({ "page": p, "markdown": md }),
    )
    .await
    .unwrap();
    let n = node(&notes, page);
    assert!(
        n.properties.iter().all(|p| !p.name.starts_with("drusite-")),
        "{:?}",
        n.properties
    );
    assert_eq!(n.description, "What grows where.");

    // A gradient that isn't one, an icon that isn't an emoji, a picture that isn't on the page.
    for (tool, args) in [
        ("set_page_cover", json!({ "page": p, "cover": "plaid" })),
        (
            "set_page_icon",
            json!({ "page": p, "icon": "not an emoji at all, really" }),
        ),
        (
            "set_page_icon",
            json!({ "page": p, "icon": format!("drusite:file/{}", "a".repeat(64)) }),
        ),
    ] {
        assert!(run(&notes, &a, tool, args).await.is_err(), "{tool}");
    }

    // Each is undone on its own.
    run(
        &notes,
        &a,
        "set_page_property",
        json!({ "page": p, "name": "Planted", "value": null }),
    )
    .await
    .unwrap();
    assert!(node(&notes, page).properties.is_empty());
    notes.undo_last();
    assert_eq!(node(&notes, page).properties.len(), 1);
}

#[tokio::test]
async fn blocks_are_inserted_replaced_and_taken_out_in_place() {
    let notes = Memory::new();
    let a = agent(true, false);
    let page = notes.add(
        None,
        "Plan",
        &[
            "Intro",
            "Next steps",
            "Call Bob",
            "Book flights",
            "Later",
            "Someday",
        ],
    );
    {
        // Make "Next steps" and "Later" headings.
        let mut pages = notes.pages.lock().unwrap();
        let doc = pages.get_mut(&page).unwrap();
        for b in doc.blocks().unwrap() {
            if b.text() == "Next steps" || b.text() == "Later" {
                doc.set_kind(
                    b.id,
                    &BlockKind::Heading {
                        level: drusite_model::HeadingLevel::H2,
                    },
                )
                .unwrap();
            }
        }
    }
    let p = page.to_string();
    let intro = block_ref(&notes, page, "Intro");
    run(
        &notes,
        &a,
        "insert_blocks",
        json!({ "page": p, "after": intro, "markdown": "Written by the agent." }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "insert_blocks",
        json!({ "page": p, "after": "start", "markdown": "# Top" }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.texts(page)[..3],
        ["Top", "Intro", "Written by the agent."]
    );

    run(
        &notes,
        &a,
        "replace_section",
        json!({ "page": p, "heading": "next steps", "markdown": "- [ ] Call Bob\n- [ ] Pack" }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.texts(page),
        [
            "Top",
            "Intro",
            "Written by the agent.",
            "Next steps",
            "Call Bob",
            "Pack",
            "Later",
            "Someday"
        ]
    );

    let from = block_ref(&notes, page, "Intro");
    let to = block_ref(&notes, page, "Written by the agent.");
    run(
        &notes,
        &a,
        "replace_blocks",
        json!({ "page": p, "from": from, "to": to, "markdown": "One line now." }),
    )
    .await
    .unwrap();
    let top = block_ref(&notes, page, "Top");
    run(
        &notes,
        &a,
        "delete_blocks",
        json!({ "page": p, "blocks": [top] }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.texts(page),
        [
            "One line now.",
            "Next steps",
            "Call Bob",
            "Pack",
            "Later",
            "Someday"
        ]
    );

    // Undone, the block comes back; a block that isn't there is refused.
    notes.undo_last();
    assert_eq!(notes.texts(page)[0], "Top");
    let e = run(
        &notes,
        &a,
        "delete_blocks",
        json!({ "page": p, "blocks": [top.clone(), "^not-a-block"] }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("block reference"), "{e}");
}

#[tokio::test]
async fn a_database_is_made_with_properties_and_its_schema_and_views_change() {
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({
            "title": "Reading",
            "properties": [
                { "name": "Author", "type": "text" },
                { "name": "Genre", "type": "select", "options": ["Fiction", { "name": "History", "color": "brown" }] },
                { "name": "Pages", "type": "number" },
                { "name": "Long", "type": "formula", "expression": "prop(\"Pages\") > 400" }
            ]
        }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    let row = id_in(
        &run(&notes, &a, "add_row", json!({ "database": db, "title": "SPQR", "values": { "Genre": "History", "Pages": "600" } }))
            .await
            .unwrap(),
    );

    // A bad formula is refused, as the app refuses it.
    let e = run(&notes, &a, "add_property", json!({ "database": db, "name": "Bad", "type": "formula", "expression": "prop(\"Nope\") +" }))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("formula"), "{e}");

    // Options renamed and added; the row keeps its option through a rename.
    run(
        &notes,
        &a,
        "update_property",
        json!({
            "database": db, "property": "Genre", "name": "Kind",
            "rename_options": { "History": "Non-fiction" }, "add_options": ["Poetry"]
        }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(
        q.contains("Kind (select): Fiction | Non-fiction | Poetry"),
        "{q}"
    );
    assert!(q.contains("| SPQR |"), "{q}");
    assert!(q.contains("Non-fiction"), "{q}");
    run(
        &notes,
        &a,
        "set_row_value",
        json!({ "row": row.to_string(), "property": "Author", "value": "Mary Beard" }),
    )
    .await
    .unwrap();

    // A view with a filter and a sort, changed, then taken out; the last one stays.
    run(
        &notes,
        &a,
        "add_view",
        json!({
            "database": db, "name": "Long reads", "layout": "list",
            "filter": { "conditions": [{ "property": "Pages", "op": "greater", "value": "400" }] },
            "sorts": [{ "property": "Pages", "descending": true }]
        }),
    )
    .await
    .unwrap();
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Long reads" }),
    )
    .await
    .unwrap();
    assert!(q.contains("filter: Pages greater 400"), "{q}");
    assert!(q.contains("sorted by Pages descending"), "{q}");
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Long reads", "filter": null, "group_by": "Kind" }),
    )
    .await
    .unwrap();
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Long reads" }),
    )
    .await
    .unwrap();
    assert!(
        q.contains("grouped by Kind") && !q.contains("filter:"),
        "{q}"
    );
    let views = |q: &str| {
        q.lines()
            .find(|l| l.starts_with("Views:"))
            .unwrap()
            .to_owned()
    };
    run(
        &notes,
        &a,
        "delete_view",
        json!({ "database": db, "view": "Long reads" }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(!views(&q).contains("Long reads"), "{q}");
    let e = run(
        &notes,
        &a,
        "delete_view",
        json!({ "database": db, "view": "Table" }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("at least one view"), "{e}");

    // A property taken out comes back, values and all, on undo.
    run(
        &notes,
        &a,
        "delete_property",
        json!({ "database": db, "property": "Author" }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(!q.contains("Mary Beard"), "{q}");
    notes.undo_last();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(q.contains("Mary Beard"), "{q}");

    // Retyped: Pages becomes text, its numbers kept as they read.
    run(
        &notes,
        &a,
        "update_property",
        json!({ "database": db, "property": "Long", "type": "checkbox" }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(q.contains("Long (checkbox)"), "{q}");
}

#[tokio::test]
async fn an_id_property_numbers_the_rows_already_there() {
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Chores", "properties": [{ "name": "Rank", "type": "number" }] }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    for t in ["Sweep", "Dust", "Mop"] {
        run(&notes, &a, "add_row", json!({ "database": db, "title": t }))
            .await
            .unwrap();
    }
    run(
        &notes,
        &a,
        "add_property",
        json!({ "database": db, "name": "ID", "type": "unique_id", "prefix": "CH" }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "add_row",
        json!({ "database": db, "title": "Polish" }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    for (title, id) in [("Sweep", 1), ("Dust", 2), ("Mop", 3), ("Polish", 4)] {
        let line = q.lines().find(|l| l.contains(title)).unwrap();
        assert!(line.contains(&format!("CH-{id}")), "{q}");
    }

    // A property retyped to an ID numbers them too.
    run(
        &notes,
        &a,
        "update_property",
        json!({ "database": db, "property": "Rank", "type": "unique_id" }),
    )
    .await
    .unwrap();
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    let line = q.lines().find(|l| l.contains("Polish")).unwrap();
    assert!(line.contains("| 4 |"), "{q}");
}

#[tokio::test]
async fn rows_go_to_the_trash_only_if_allowed() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = id_in(
        &run(
            &notes,
            &a,
            "create_database",
            json!({ "title": "Tasks", "template": "tasks" }),
        )
        .await
        .unwrap(),
    );
    let row = id_in(
        &run(
            &notes,
            &a,
            "add_row",
            json!({ "database": db.to_string(), "title": "Old task" }),
        )
        .await
        .unwrap(),
    );
    let e = run(&notes, &a, "delete_row", json!({ "row": row.to_string() }))
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Forbidden(_)), "{e}");
    let said = run(
        &notes,
        &agent_with(true, false, true),
        "delete_row",
        json!({ "row": row.to_string() }),
    )
    .await
    .unwrap();
    assert!(
        said.contains("Moved the row “Old task” of “Tasks” to the trash"),
        "{said}"
    );
    assert!(notes.ws.lock().unwrap().is_trashed(row).unwrap());
    let e = run(
        &notes,
        &agent_with(true, false, true),
        "delete_row",
        json!({ "row": db.to_string() }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("isn't a row"), "{e}");
}

#[tokio::test]
async fn the_journal_is_written_only_with_leave_and_from_its_template() {
    let notes = Memory::new();
    let journal_page = notes.add(None, "Journal", &["All my days"]);
    let template = notes.add(None, "Day template", &["{{weekday}}: gratitude"]);
    {
        let mut ws = notes.ws.lock().unwrap();
        for (k, v) in [
            ("journal.parent", journal_page),
            ("journal.template", template),
        ] {
            ws.set_setting(k, Some(drusite_crdt::SettingValue::Text(v.to_string())))
                .unwrap();
        }
    }
    let day = json!({ "date": "2026-12-01", "markdown": "Walked to the lake." });
    let e = run(&notes, &agent(true, false), "write_journal", day.clone())
        .await
        .unwrap_err();
    assert!(matches!(e, ToolError::Forbidden(_)), "{e}");

    let a = agent(true, true);
    // Only a page marked as a template counts: unmarked, an entry starts empty.
    let said = run(
        &notes,
        &a,
        "write_journal",
        json!({ "date": "2026-11-30", "markdown": "Rain." }),
    )
    .await
    .unwrap();
    assert_eq!(notes.texts(id_in(&said)), ["Rain."]);

    // Marked (with an icon, which the entry gets too), it's the template.
    let t = template.to_string();
    run(
        &notes,
        &a,
        "set_page_icon",
        json!({ "page": t, "icon": "🌅" }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "set_page_template",
        json!({ "page": t, "template": true }),
    )
    .await
    .unwrap();
    let read = run(&notes, &a, "read_page", json!({ "page": t }))
        .await
        .unwrap();
    assert!(read.contains("drusite-template: true"), "{read}");
    let listed = run(&notes, &a, "list_pages", json!({})).await.unwrap();
    assert!(
        listed.contains(&format!("(page {t}, template)")),
        "{listed}"
    );
    // The journal itself can't be one.
    let e = run(
        &notes,
        &a,
        "set_page_template",
        json!({ "page": journal_page.to_string(), "template": true }),
    )
    .await
    .unwrap_err();
    assert!(matches!(e, ToolError::Invalid(_)), "{e}");

    let said = run(&notes, &a, "write_journal", day).await.unwrap();
    let entry = id_in(&said);
    assert_eq!(
        notes.texts(entry),
        ["Tuesday: gratitude", "Walked to the lake."]
    );
    assert_eq!(
        node(&notes, entry).icon,
        Some(drusite_model::PageIcon::Emoji {
            emoji: "🌅".into()
        })
    );
    let read = run(&notes, &a, "read_journal", json!({ "date": "2026-12-01" }))
        .await
        .unwrap();
    assert!(read.contains("Walked to the lake."), "{read}");

    run(
        &notes,
        &a,
        "write_journal",
        json!({ "date": "2026-12-01", "markdown": "Then soup." }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.texts(entry),
        ["Tuesday: gratitude", "Walked to the lake.", "Then soup."]
    );
    run(
        &notes,
        &a,
        "write_journal",
        json!({ "date": "2026-12-01", "markdown": "Only this.", "mode": "replace" }),
    )
    .await
    .unwrap();
    assert_eq!(notes.texts(entry), ["Only this."]);

    // Unmarked, it's no longer the journal's template.
    run(
        &notes,
        &a,
        "set_page_template",
        json!({ "page": t, "template": false }),
    )
    .await
    .unwrap();
    assert_eq!(notes.ws.lock().unwrap().journal_template().unwrap(), None);
    let read = run(&notes, &a, "read_page", json!({ "page": t }))
        .await
        .unwrap();
    assert!(!read.contains("drusite-template"), "{read}");
}

#[tokio::test]
async fn canvases_are_made_drawn_on_and_read() {
    let notes = Memory::new();
    let a = agent(true, false);
    let canvas = id_in(
        &run(
            &notes,
            &a,
            "create_page",
            json!({ "title": "Ideas", "kind": "canvas" }),
        )
        .await
        .unwrap(),
    );
    let c = canvas.to_string();
    let said = run(
        &notes,
        &a,
        "add_canvas_shapes",
        json!({
            "canvas": c,
            "shapes": [
                { "kind": "note", "x": 0, "y": 0, "text": "Plan", "color": "yellow" },
                { "kind": "rect", "x": 400, "y": 0, "text": "Do" }
            ]
        }),
    )
    .await
    .unwrap();
    let ids: Vec<String> = said
        .rsplit("in order: ")
        .next()
        .unwrap()
        .trim_end_matches('.')
        .split(", ")
        .map(str::to_owned)
        .collect();
    assert_eq!(ids.len(), 2);
    run(
        &notes,
        &a,
        "add_canvas_shapes",
        json!({ "canvas": c, "shapes": [{ "kind": "connector", "from": ids[0], "to": ids[1] }] }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "update_canvas_shape",
        json!({ "canvas": c, "shape": ids[1], "text": "Done", "x": 500 }),
    )
    .await
    .unwrap();
    let read = run(&notes, &a, "read_canvas", json!({ "canvas": c }))
        .await
        .unwrap();
    assert!(
        read.contains(&format!("note {} at (0, 0), 200×200, yellow: Plan", ids[0])),
        "{read}"
    );
    assert!(
        read.contains(&format!("rect {} at (500, 0)", ids[1])),
        "{read}"
    );
    assert!(
        read.contains(&format!("from {} to {}", ids[0], ids[1])),
        "{read}"
    );
    assert!(read.contains(": Done"), "{read}");
    // read_page shows a canvas the same way.
    assert_eq!(
        run(&notes, &a, "read_page", json!({ "page": c }))
            .await
            .unwrap(),
        read
    );
    run(
        &notes,
        &a,
        "delete_canvas_shapes",
        json!({ "canvas": c, "shapes": [ids[0]] }),
    )
    .await
    .unwrap();
    assert!(
        !run(&notes, &a, "read_canvas", json!({ "canvas": c }))
            .await
            .unwrap()
            .contains(": Plan")
    );
    notes.undo_last();
    assert!(
        run(&notes, &a, "read_canvas", json!({ "canvas": c }))
            .await
            .unwrap()
            .contains(": Plan")
    );

    // Blocks tools aren't for a canvas; read-only agents only read.
    let e = run(
        &notes,
        &a,
        "insert_blocks",
        json!({ "page": c, "markdown": "hi" }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("canvas"), "{e}");
    let e = run(
        &notes,
        &agent(false, false),
        "add_canvas_shapes",
        json!({ "canvas": c, "shapes": [{ "kind": "note" }] }),
    )
    .await
    .unwrap_err();
    assert!(matches!(e, ToolError::Forbidden(_)), "{e}");
}

#[tokio::test]
async fn a_page_an_agent_makes_or_moves_adds_no_line_to_its_parent() {
    let notes = Memory::new();
    let a = agent(true, false);
    let home = notes.add(None, "AI OS", &["What it does"]);
    let other = notes.add(None, "Archive", &["Old things"]);
    let said = run(
        &notes,
        &a,
        "create_page",
        json!({ "title": "Skills", "parent": home.to_string() }),
    )
    .await
    .unwrap();
    let skills = id_in(&said);
    let shown = |page: PageId| -> Vec<BlockKind> {
        notes.pages.lock().unwrap()[&page]
            .blocks()
            .unwrap()
            .into_iter()
            .filter(|b| b.kind.shown_page().is_some())
            .map(|b| b.kind)
            .collect()
    };
    // In the sidebar under its parent; nothing in the parent's text.
    assert!(shown(home).is_empty());
    run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Tasks", "parent": home.to_string() }),
    )
    .await
    .unwrap();
    assert!(shown(home).is_empty());

    // A line linking to it (Link to page, or an earlier version) stays when it moves.
    run(
        &notes,
        &a,
        "append_to_page",
        json!({ "page": home.to_string(), "markdown": format!("![x](drusite:page/{skills})") }),
    )
    .await
    .unwrap();
    assert_eq!(shown(home), [BlockKind::Page { page: skills }]);
    // Agents read it as an embed of the page, titled.
    let md = run(&notes, &a, "read_page", json!({ "page": home.to_string() }))
        .await
        .unwrap();
    assert!(
        md.contains(&format!("![Skills](<drusite:page/{skills}>) ^")),
        "{md}"
    );
    run(
        &notes,
        &a,
        "move_page",
        json!({ "page": skills.to_string(), "parent": other.to_string() }),
    )
    .await
    .unwrap();
    assert_eq!(shown(home), [BlockKind::Page { page: skills }]);
    assert!(shown(other).is_empty());

    // An agent links to a page by writing an embed of it on a line of its own, and mentions one
    // with a link titled "mention".
    run(
        &notes,
        &a,
        "append_to_page",
        json!({
            "page": other.to_string(),
            "markdown": format!("![x](drusite:page/{home})\n\nSee [AI OS](drusite:page/{home} \"mention\")."),
        }),
    )
    .await
    .unwrap();
    assert_eq!(shown(other), [BlockKind::Page { page: home }]);
    let md = run(
        &notes,
        &a,
        "read_page",
        json!({ "page": other.to_string() }),
    )
    .await
    .unwrap();
    assert!(
        md.contains(&format!("See [AI OS](<drusite:page/{home}> \"mention\")")),
        "{md}"
    );
}

#[tokio::test]
async fn agents_write_and_read_tables_as_pipe_tables() {
    let notes = Memory::new();
    let page = notes.add(None, "Config", &["Keys:"]);
    let a = agent(true, false);
    let said = run(
        &notes,
        &a,
        "append_to_page",
        json!({
            "page": page.to_string(),
            "markdown": "| Key | For |\n|---|---|\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | **search** |\n",
        }),
    )
    .await
    .unwrap();
    assert_eq!(said, "Added a block to “Config”.");
    let table = {
        let pages = notes.pages.lock().unwrap();
        let blocks = pages[&page].blocks().unwrap();
        assert_eq!(
            blocks[1].kind,
            BlockKind::Table {
                header_row: true,
                header_column: false,
                fit_width: false,
                widths: Vec::new(),
            }
        );
        let rows = drusite_model::table::rows(&blocks[1].spans);
        assert_eq!(rows.len(), 3);
        assert!(rows[1][0][0].marks.code);
        assert!(rows[2][1][0].marks.bold);
        blocks[1].id
    };

    // read_page gives it back as a pipe table, its reference on a line after it.
    let md = run(&notes, &a, "read_page", json!({ "page": page.to_string() }))
        .await
        .unwrap();
    let id = encode_block_id(table);
    assert!(
        md.contains(&format!(
            "| Key | For |\n| --- | --- |\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | **search** |\n\n^{id}"
        )),
        "{md}"
    );

    // replace_blocks rewrites a cell; the table keeps its identity.
    run(
        &notes,
        &a,
        "replace_blocks",
        json!({
            "page": page.to_string(),
            "from": id,
            "markdown": format!("| Key | For |\n|---|---|\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | search and Ask |\n\n^{id}\n"),
        }),
    )
    .await
    .unwrap();
    let texts = notes.texts(page);
    assert_eq!(
        drusite_model::table::readable(&texts[1]),
        "Key | For\nALPHA_TOKEN | database URL\nBETA_TOKEN | search and Ask"
    );
    let pages = notes.pages.lock().unwrap();
    assert_eq!(pages[&page].blocks().unwrap()[1].id, table);
}

#[tokio::test]
async fn a_locked_page_is_left_alone_but_a_locked_database_still_takes_rows() {
    let notes = Memory::new();
    let a = agent(true, false);
    let plans = notes.add(None, "Plans", &["Buy a kettle"]);
    notes.ws.lock().unwrap().set_locked(plans, true).unwrap();

    // It reads as locked, and nothing changes it.
    let md = run(
        &notes,
        &a,
        "read_page",
        json!({ "page": plans.to_string() }),
    )
    .await
    .unwrap();
    assert!(md.contains("drusite-locked: true"), "{md}");
    for (tool, args) in [
        (
            "append_to_page",
            json!({ "page": plans.to_string(), "markdown": "More." }),
        ),
        (
            "rename_page",
            json!({ "page": plans.to_string(), "title": "Other" }),
        ),
        (
            "set_page_icon",
            json!({ "page": plans.to_string(), "icon": "🔥" }),
        ),
        (
            "create_page",
            json!({ "parent": plans.to_string(), "title": "Inside" }),
        ),
    ] {
        let e = run(&notes, &a, tool, args).await.unwrap_err();
        assert!(
            matches!(&e, ToolError::Forbidden(m) if m.contains("locked") && m.contains("Lock page")),
            "{tool}: {e}"
        );
    }
    assert_eq!(notes.texts(plans), ["Buy a kettle"]);

    // Unlocked, it's an ordinary page again.
    notes.ws.lock().unwrap().set_locked(plans, false).unwrap();
    run(
        &notes,
        &a,
        "append_to_page",
        json!({ "page": plans.to_string(), "markdown": "More." }),
    )
    .await
    .unwrap();
    assert_eq!(notes.texts(plans), ["Buy a kettle", "More."]);

    // A locked database keeps its properties, but rows still come and change.
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Tasks", "template": "tasks" }),
    )
    .await
    .unwrap();
    let db = id_in(&made);
    notes.ws.lock().unwrap().set_locked(db, true).unwrap();
    let e = run(
        &notes,
        &a,
        "add_property",
        json!({ "database": db.to_string(), "name": "Notes", "type": "text" }),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&e, ToolError::Forbidden(m) if m.contains("Lock database")),
        "{e}"
    );
    let added = run(
        &notes,
        &a,
        "add_row",
        json!({ "database": db.to_string(), "title": "Water the seedlings" }),
    )
    .await
    .unwrap();
    let row = id_in(&added);
    run(
        &notes,
        &a,
        "update_row",
        json!({ "row": row.to_string(), "values": { "Priority": "High" } }),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn a_journal_entry_keeps_its_days_name() {
    let notes = Memory::new();
    let journal_page = notes.add(None, "Journal", &["All my days"]);
    notes
        .ws
        .lock()
        .unwrap()
        .set_setting(
            "journal.parent",
            Some(drusite_crdt::SettingValue::Text(journal_page.to_string())),
        )
        .unwrap();
    let a = agent(true, true);
    let said = run(
        &notes,
        &a,
        "write_journal",
        json!({ "date": "2026-12-01", "markdown": "Rain." }),
    )
    .await
    .unwrap();
    let entry = id_in(&said);
    assert_eq!(node(&notes, entry).title, "Tuesday, 1 December 2026");

    // Renaming it is refused, however it's asked.
    for (tool, args) in [
        (
            "rename_page",
            json!({ "page": entry.to_string(), "title": "Rain" }),
        ),
        (
            "update_page",
            json!({ "page": entry.to_string(), "title": "Rain" }),
        ),
    ] {
        let e = run(&notes, &a, tool, args).await.unwrap_err();
        assert!(e.to_string().contains("named after its day"), "{tool}: {e}");
    }
    assert_eq!(node(&notes, entry).title, "Tuesday, 1 December 2026");

    // A new day renames it.
    run(
        &notes,
        &a,
        "set_page_property",
        json!({ "page": entry.to_string(), "name": "Date", "value": "2026-12-03" }),
    )
    .await
    .unwrap();
    assert_eq!(node(&notes, entry).title, "Thursday, 3 December 2026");
}

impl Memory {
    /// A row's created and edited facts, as the workspace holds them.
    fn row_data(&self, row: PageId) -> drusite_crdt::RowData {
        let ws = self.ws.lock().unwrap();
        let db = ws.database_of(row).unwrap();
        let schema = ws.schema(db).unwrap();
        ws.row(row, &schema).unwrap()
    }

    /// A file on page `page`, after its blocks, as an attachment the person added.
    fn attach(&self, page: PageId, name: &str, mime: &str, bytes: &[u8]) -> String {
        let blob = blake3_like(bytes);
        let mut pages = self.pages.lock().unwrap();
        let p = pages.get_mut(&page).unwrap();
        let last = *p.order().last().unwrap();
        p.insert_block_after(
            Some(last),
            BlockKind::Attachment {
                blob: blob.clone(),
                name: name.to_owned(),
                mime: mime.to_owned(),
                size: u32::try_from(bytes.len()).unwrap(),
                sealed: None,
            },
        )
        .unwrap();
        self.files
            .lock()
            .unwrap()
            .insert(blob.clone(), bytes.to_vec());
        blob
    }
}

/// An attachment ID for `bytes`: 64 hex digits, one per content (the store doesn't check them).
fn blake3_like(bytes: &[u8]) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:064x}", h.finish())
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR picture";

#[tokio::test]
async fn agents_see_a_pages_pictures_and_read_its_text_files() {
    let notes = Memory::new();
    let page = notes.add(None, "Kitchen", &["The new tiles:"]);
    let picture = notes.attach(page, "tiles.png", "image/png", PNG);
    let list = notes.attach(page, "list.csv", "text/csv", b"item,cost\ntiles,40\n");
    let a = agent(false, false);

    // read_page names them, and read_file takes the name as it is.
    let md = run(&notes, &a, "read_page", json!({ "page": page.to_string() }))
        .await
        .unwrap();
    let link = format!("drusite:file/{picture}");
    assert!(md.contains(&link), "{md}");

    let got = run_tool(
        &notes,
        &a,
        "read_file",
        json!({ "file": format!("<{link}>"), "page": page.to_string() }),
    )
    .await
    .unwrap();
    let Output::Image { data, mime, about } = got else {
        panic!("not a picture: {got:?}");
    };
    assert_eq!(mime, "image/png");
    assert_eq!(data, PNG);
    assert!(about.contains("“tiles.png”"), "{about}");

    // Text-only callers get the line about it.
    let said = run(
        &notes,
        &a,
        "read_file",
        json!({ "file": link, "page": page.to_string() }),
    )
    .await
    .unwrap();
    assert!(said.contains("a picture (image/png"), "{said}");

    let csv = run(
        &notes,
        &a,
        "read_file",
        json!({ "file": format!("drusite:file/{list}"), "page": page.to_string() }),
    )
    .await
    .unwrap();
    assert!(csv.ends_with("item,cost\ntiles,40\n"), "{csv}");
}

#[tokio::test]
async fn only_a_file_on_the_page_can_be_read() {
    let notes = Memory::new();
    let page = notes.add(None, "Kitchen", &["Tiles"]);
    let other = notes.add(None, "Garden", &["Seeds"]);
    let elsewhere = notes.attach(other, "seeds.png", "image/png", PNG);
    let a = agent(false, false);

    // A file nobody has.
    let unknown = run_tool(
        &notes,
        &a,
        "read_file",
        json!({ "file": format!("drusite:file/{}", "0".repeat(64)), "page": page.to_string() }),
    )
    .await;
    assert!(
        matches!(unknown, Err(ToolError::NotFound(_))),
        "{unknown:?}"
    );

    // One the workspace has, but named with a page it isn't on.
    let not_here = run_tool(
        &notes,
        &a,
        "read_file",
        json!({ "file": format!("drusite:file/{elsewhere}"), "page": page.to_string() }),
    )
    .await;
    assert!(
        matches!(&not_here, Err(ToolError::NotFound(m)) if m.contains("isn't on “Kitchen”")),
        "{not_here:?}"
    );

    // Not a file's name at all.
    let bad = run_tool(
        &notes,
        &a,
        "read_file",
        json!({ "file": "drusite:file/../secrets", "page": other.to_string() }),
    )
    .await;
    assert!(matches!(bad, Err(ToolError::Invalid(_))), "{bad:?}");
}

#[tokio::test]
async fn a_file_of_a_workspace_the_agent_cant_see_is_refused() {
    let notes = Memory::new();
    let page = notes.add(None, "Kitchen", &["Tiles"]);
    let picture = notes.attach(page, "tiles.png", "image/png", PNG);
    let mut a = agent(false, false);
    a.access.workspaces = Some(vec![WorkspaceId::from_uuid(uuid::Uuid::from_u128(7))]);

    let refused = run_tool(
        &notes,
        &a,
        "read_file",
        json!({ "file": format!("drusite:file/{picture}"), "page": page.to_string() }),
    )
    .await;
    assert!(
        matches!(refused, Err(ToolError::NotFound(_))),
        "{refused:?}"
    );
}

/// What an agent adds or changes in a database is by the agent, in Created by and Last edited
/// by: the person sees which agent it was, not an edit by no one.
#[tokio::test]
async fn an_agents_row_edits_are_by_the_agent() {
    let notes = Memory::new();
    let mut a = agent(true, false);
    a.name = "Hermes".into();
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({ "title": "Tasks", "template": "tasks" }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    for (name, kind) in [("Made by", "created_by"), ("Edited by", "last_edited_by")] {
        run(
            &notes,
            &a,
            "add_property",
            json!({ "database": db, "name": name, "type": kind }),
        )
        .await
        .unwrap();
    }
    let added = run(
        &notes,
        &a,
        "add_row",
        json!({ "database": db, "title": "Water the seedlings" }),
    )
    .await
    .unwrap();
    let row = id_in(&added);
    let data = notes.row_data(row);
    let by = data.edited_by.expect("edited by");
    assert!(by.agent, "{by:?}");
    assert_eq!(by.name, "Hermes");
    assert_eq!(
        data.created_by.as_ref().map(|p| p.name.as_str()),
        Some("Hermes")
    );
    let table = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(table.contains("Hermes"), "{table}");

    // Its page's text, too, is an edit of the row.
    let mut b = agent(true, false);
    b.name = "Scout".into();
    b.grant = uuid::Uuid::from_u128(7);
    run(
        &notes,
        &b,
        "append_to_page",
        json!({ "page": row.to_string(), "markdown": "Every morning." }),
    )
    .await
    .unwrap();
    let data = notes.row_data(row);
    assert_eq!(data.edited_by.map(|p| p.name), Some("Scout".to_owned()));
    assert_eq!(data.created_by.map(|p| p.name), Some("Hermes".to_owned()));
}
