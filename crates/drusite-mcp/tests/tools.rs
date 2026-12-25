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
        only: Option<&[PageId]>,
        limit: usize,
    ) -> ToolResult<Vec<Hit>> {
        let ws = self.ws.lock().unwrap();
        let mut hits = Vec::new();
        for (id, page) in self.pages.lock().unwrap().iter() {
            if only.is_some_and(|o| !o.contains(id)) {
                continue;
            }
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
    assert_eq!(names.len(), 45);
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
                caption: String::new(),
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

impl Memory {
    /// A database's view, as the workspace holds it.
    fn view(&self, db: &str, name: &str) -> drusite_model::database::View {
        let ws = self.ws.lock().unwrap();
        let schema = ws.schema(db.parse().unwrap()).unwrap();
        schema.views.into_iter().find(|v| v.name == name).unwrap()
    }

    /// A property's ID, by its name.
    fn prop(&self, db: &str, name: &str) -> String {
        let ws = self.ws.lock().unwrap();
        let schema = ws.schema(db.parse().unwrap()).unwrap();
        schema.property_named(name).unwrap().id.clone()
    }
}

/// The conditions a view keeps, whether one or a list.
fn conditions_of(v: &drusite_model::database::View) -> Vec<drusite_model::database::Filter> {
    use drusite_model::database::Filter;
    match v.filter.clone() {
        Some(Filter::And { filters } | Filter::Or { filters }) => filters,
        Some(c) => vec![c],
        None => Vec::new(),
    }
}

/// A view's one condition.
fn only_condition(v: &drusite_model::database::View) -> drusite_model::database::FilterCondition {
    match conditions_of(v).as_slice() {
        [drusite_model::database::Filter::Condition(c)] => c.clone(),
        other => panic!("one condition, not {other:?}"),
    }
}

/// A library with a property of every kind a filter treats in its own way.
async fn library(notes: &Memory, a: &Agent) -> String {
    let made = run(
        notes,
        a,
        "create_database",
        json!({
            "title": "Library",
            "properties": [
                { "name": "Kind", "type": "select", "options": ["Fiction", "History"] },
                { "name": "Tags", "type": "multi_select", "options": ["Rome", "Verse"] },
                { "name": "State", "type": "status" },
                { "name": "Pages", "type": "number" },
                { "name": "Read", "type": "checkbox" },
                { "name": "Due", "type": "date" },
                { "name": "Readers", "type": "people" },
                { "name": "Scans", "type": "files" },
                { "name": "Made by", "type": "created_by" },
                { "name": "Double", "type": "formula", "expression": "prop(\"Pages\") * 2" },
                { "name": "Long", "type": "formula", "expression": "prop(\"Pages\") > 400" },
                { "name": "Week after", "type": "formula", "expression": "dateAdd(prop(\"Due\"), 7, \"days\")" }
            ]
        }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    for (title, values) in [
        (
            "SPQR",
            json!({ "Kind": "History", "Tags": "Rome", "Pages": "600", "Read": "true", "Due": "2026-01-10", "Readers": "ana@example.com" }),
        ),
        (
            "Odes",
            json!({ "Kind": "Fiction", "Tags": "Rome, Verse", "Pages": "120", "Due": "2026-03-02", "Readers": "Ben@Example.com" }),
        ),
    ] {
        run(
            notes,
            a,
            "add_row",
            json!({ "database": db, "title": title, "values": values }),
        )
        .await
        .unwrap();
    }
    db
}

/// The view `name` with one condition, and what refusing it says.
async fn filtered(
    notes: &Memory,
    a: &Agent,
    db: &str,
    name: &str,
    condition: serde_json::Value,
) -> ToolResult<String> {
    run(
        notes,
        a,
        "add_view",
        json!({ "database": db, "name": name, "layout": "table", "filter": { "conditions": [condition] } }),
    )
    .await?;
    run(
        notes,
        a,
        "query_database",
        json!({ "database": db, "view": name }),
    )
    .await
}

#[tokio::test]
async fn a_condition_takes_only_its_types_operators_and_needs_its_value() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    // Each of these used to be kept and to match nothing, or everything, without a word.
    for (condition, says) in [
        (
            json!({ "property": "Name", "op": "greater", "value": "3" }),
            "greater doesn't apply to “Name”, which holds text: use one of contains, not_contains, equals",
        ),
        (
            json!({ "property": "Kind", "op": "starts_with", "value": "Fic" }),
            "which holds one option: use one of equals, not_equals, is_empty, is_not_empty",
        ),
        (
            json!({ "property": "Read", "op": "is_empty" }),
            "which holds a checkbox: use one of equals, not_equals",
        ),
        (
            json!({ "property": "Scans", "op": "contains", "value": "pdf" }),
            "which holds files: use one of is_empty, is_not_empty",
        ),
        (
            json!({ "property": "Due", "op": "not_equals", "value": "today" }),
            "this_month, this_year, next_week, next_month, next_year, is_empty, is_not_empty, between",
        ),
        (
            json!({ "property": "Double", "op": "contains", "value": "12" }),
            "which holds a number",
        ),
        (
            json!({ "property": "Pages", "op": "between", "value": "1", "to": "2" }),
            "between doesn't apply to “Pages”",
        ),
        (
            json!({ "property": "Kind", "op": "equals" }),
            "equals on “Kind” needs a value: an option's name",
        ),
        (
            json!({ "property": "Pages", "op": "greater", "value": "  " }),
            "greater on “Pages” needs a value: a number",
        ),
        (
            json!({ "property": "Pages", "op": "greater", "value": "many" }),
            "“many” isn't a number",
        ),
        (
            json!({ "property": "Due", "op": "between", "value": "2026-01-01" }),
            "between needs both days",
        ),
        (
            json!({ "property": "Due", "op": "between", "value": "2026-02-01", "to": "2026-01-01" }),
            "2026-02-01 is after 2026-01-01",
        ),
        (
            json!({ "property": "Due", "op": "before", "value": "today", "to": "tomorrow" }),
            "to is the last day of a between",
        ),
        (
            json!({ "property": "Due", "op": "before", "value": "soon" }),
            "“soon” isn't a date",
        ),
        (
            json!({ "property": "Due", "op": "roughly", "value": "today" }),
            "this_month, this_year, between",
        ),
        (
            json!({ "property": "Read", "op": "equals", "value": "maybe" }),
            "“maybe” isn't a checkbox's value: use true or false",
        ),
        (
            json!({ "property": "Kind", "op": "equals", "value": "Poetry" }),
            "its options are Fiction, History",
        ),
    ] {
        let e = filtered(&notes, &a, &db, "Refused", condition.clone())
            .await
            .unwrap_err();
        assert!(e.to_string().contains(says), "{condition}: {e}");
    }
    // Nothing of a refused view is kept.
    let q = run(&notes, &a, "query_database", json!({ "database": db }))
        .await
        .unwrap();
    assert!(!q.contains("Refused"), "{q}");
    let e = run(
        &notes,
        &a,
        "add_view",
        json!({
            "database": db, "name": "Refused", "layout": "table",
            "filter": { "match": "some", "conditions": [{ "property": "Read", "op": "equals", "value": "true" }] }
        }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("match is \"all\" or \"any\""), "{e}");
}

#[tokio::test]
async fn a_checkbox_filter_reads_true_and_false_however_they_are_cased() {
    use drusite_model::database::FilterValue;
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    for (i, (said, checked)) in [
        ("TRUE", true),
        ("Yes", true),
        ("checked", true),
        ("1", true),
        ("x", true),
        ("False", false),
        ("NO", false),
        ("unchecked", false),
        ("0", false),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("Read {i}");
        let q = filtered(
            &notes,
            &a,
            &db,
            &name,
            json!({ "property": "Read", "op": "equals", "value": said }),
        )
        .await
        .unwrap();
        let c = only_condition(&notes.view(&db, &name));
        assert_eq!(c.value, Some(FilterValue::Checkbox(checked)), "{said}");
        assert_eq!(q.contains("| SPQR |"), checked, "{said}: {q}");
        assert_eq!(q.contains("| Odes |"), !checked, "{said}: {q}");
    }
}

#[tokio::test]
async fn a_formula_is_filtered_as_what_it_works_out() {
    use drusite_model::database::{FilterOp, FilterValue};
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    // As text, a number compared with "greater" matched no row at all.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Thick",
        json!({ "property": "Double", "op": "greater", "value": "1,000" }),
    )
    .await
    .unwrap();
    let c = only_condition(&notes.view(&db, "Thick"));
    assert_eq!(c.value, Some(FilterValue::Number(1000.0)));
    assert!(q.contains("filter: Double greater 1000"), "{q}");
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");

    filtered(
        &notes,
        &a,
        &db,
        "Long ones",
        json!({ "property": "Long", "op": "equals", "value": "Yes" }),
    )
    .await
    .unwrap();
    let c = only_condition(&notes.view(&db, "Long ones"));
    assert_eq!(c.value, Some(FilterValue::Checkbox(true)));

    filtered(
        &notes,
        &a,
        &db,
        "Late",
        json!({ "property": "Week after", "op": "on_or_before", "value": "2026-02-01" }),
    )
    .await
    .unwrap();
    let c = only_condition(&notes.view(&db, "Late"));
    assert_eq!(c.op, FilterOp::OnOrBefore);
    assert_eq!(
        c.value,
        Some(FilterValue::Date("2026-02-01".parse().unwrap()))
    );
}

#[tokio::test]
async fn dates_are_filtered_by_spans_and_ranges_and_said_as_the_tools_spell_them() {
    use drusite_model::database::{Filter, FilterOp, FilterValue, RelativeDay};
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    for (said, op) in [
        ("this_month", FilterOp::ThisMonth),
        ("this_year", FilterOp::ThisYear),
        ("thisWeek", FilterOp::ThisWeek),
        ("past_year", FilterOp::PastYear),
    ] {
        // A span takes no value; one given by mistake isn't kept.
        let q = filtered(
            &notes,
            &a,
            &db,
            said,
            json!({ "property": "Due", "op": said, "value": "today" }),
        )
        .await
        .unwrap();
        let c = only_condition(&notes.view(&db, said));
        assert_eq!((c.op, c.value.clone()), (op, None), "{said}");
        let spelled = serde_json::to_value(op).unwrap();
        let snake = match spelled.as_str().unwrap() {
            "thisMonth" => "this_month",
            "thisYear" => "this_year",
            "thisWeek" => "this_week",
            _ => "past_year",
        };
        assert!(q.contains(&format!("(filter: Due {snake})")), "{q}");
    }

    // A range is the pair of conditions the app keeps for one, both days counted in.
    let q = filtered(
        &notes,
        &a,
        &db,
        "January",
        json!({ "property": "Due", "op": "between", "value": "2026-01-10", "to": "2026-01-31" }),
    )
    .await
    .unwrap();
    let on = |op, day: &str| {
        Filter::Condition(drusite_model::database::FilterCondition {
            property: notes.prop(&db, "Due"),
            op,
            value: Some(FilterValue::Date(day.parse().unwrap())),
        })
    };
    assert_eq!(
        notes.view(&db, "January").filter,
        Some(Filter::And {
            filters: vec![Filter::And {
                filters: vec![
                    on(FilterOp::OnOrAfter, "2026-01-10"),
                    on(FilterOp::OnOrBefore, "2026-01-31")
                ]
            }]
        })
    );
    assert!(
        q.contains("(filter: Due between 2026-01-10 and 2026-01-31)"),
        "{q}"
    );
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");

    // Two operators' names and a day counted from today, in the tools' spelling, and a group
    // inside the filter in brackets.
    run(
        &notes,
        &a,
        "add_view",
        json!({
            "database": db, "name": "Either", "layout": "table",
            "filter": { "match": "any", "conditions": [
                { "property": "Due", "op": "on_or_before", "value": "one_week_from_now" },
                { "property": "Due", "op": "between", "value": "yesterday", "to": "2027-01-01" },
                { "property": "Name", "op": "starts_with", "value": "Od" }
            ] }
        }),
    )
    .await
    .unwrap();
    let v = notes.view(&db, "Either");
    assert!(matches!(v.filter, Some(Filter::Or { .. })), "{v:?}");
    let [Filter::Condition(c), ..] = &conditions_of(&v)[..] else {
        panic!("a condition first");
    };
    assert_eq!(
        c.value,
        Some(FilterValue::Relative(RelativeDay::OneWeekFromNow))
    );
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Either" }),
    )
    .await
    .unwrap();
    assert!(
        q.contains(
            "(filter: Due on_or_before one_week_from_now or Due between yesterday and \
             2027-01-01 or Name starts_with “Od”)"
        ),
        "{q}"
    );
}

#[tokio::test]
async fn options_and_lists_keep_the_one_operator_the_app_shows() {
    use drusite_model::database::{FilterOp, FilterValue};
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    for (name, property, said, kept) in [
        ("One", "Kind", "contains", FilterOp::Equals),
        ("Not one", "Kind", "not_contains", FilterOp::NotEquals),
        ("Some", "Tags", "equals", FilterOp::Contains),
        ("Not some", "Tags", "not_equals", FilterOp::NotContains),
    ] {
        let value = if property == "Kind" {
            "history"
        } else {
            "Verse"
        };
        filtered(
            &notes,
            &a,
            &db,
            name,
            json!({ "property": property, "op": said, "value": value }),
        )
        .await
        .unwrap();
        let c = only_condition(&notes.view(&db, name));
        assert_eq!(c.op, kept, "{name}");
        assert!(matches!(c.value, Some(FilterValue::Id(_))), "{c:?}");
    }
    // A status takes one of its groups for all of that group's options.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Open",
        json!({ "property": "State", "op": "equals", "value": "to_do" }),
    )
    .await
    .unwrap();
    let c = only_condition(&notes.view(&db, "Open"));
    assert_eq!(c.value, Some(FilterValue::Id("toDo".to_owned())));
    assert!(q.contains("(filter: State equals any To-do option)"), "{q}");
}

#[tokio::test]
async fn a_person_filter_keeps_the_persons_id_not_their_name_as_text() {
    use drusite_model::database::{FilterOp, FilterValue};
    let notes = Memory::new();
    let mut a = agent(true, false);
    a.name = "Hermes".into();
    let db = library(&notes, &a).await;
    let condition = |name: &str| {
        let c = only_condition(&notes.view(&db, name));
        c.clone()
    };

    // By name, whatever its case: the ID the row keeps, which is the email as it was typed.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Ben's",
        json!({ "property": "Readers", "op": "equals", "value": "BEN" }),
    )
    .await
    .unwrap();
    let c = condition("Ben's");
    assert_eq!(c.op, FilterOp::Contains);
    assert_eq!(c.value, Some(FilterValue::Id("Ben@Example.com".to_owned())));
    assert!(q.contains("(filter: Readers contains Ben)"), "{q}");
    assert!(q.contains("| Odes |") && !q.contains("| SPQR |"), "{q}");

    // By email in another case: the same person.
    filtered(
        &notes,
        &a,
        &db,
        "Ben's too",
        json!({ "property": "Readers", "op": "contains", "value": "ben@example.com" }),
    )
    .await
    .unwrap();
    assert_eq!(
        condition("Ben's too").value,
        Some(FilterValue::Id("Ben@Example.com".to_owned()))
    );

    // Who made a row is a person too, an agent among them.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Hermes made",
        json!({ "property": "Made by", "op": "equals", "value": "hermes" }),
    )
    .await
    .unwrap();
    let c = condition("Hermes made");
    let Some(FilterValue::Id(id)) = &c.value else {
        panic!("an ID, not text: {c:?}");
    };
    assert!(id.starts_with("agent:"), "{id}");
    assert!(q.contains("(filter: Made by equals Hermes)"), "{q}");

    // Someone no row names yet can still be filtered for, by email.
    filtered(
        &notes,
        &a,
        &db,
        "Cy's",
        json!({ "property": "Readers", "op": "contains", "value": "cy@example.com" }),
    )
    .await
    .unwrap();
    assert_eq!(
        condition("Cy's").value,
        Some(FilterValue::Id("cy@example.com".to_owned()))
    );

    // A name no row has is refused, with the names they do have.
    let e = filtered(
        &notes,
        &a,
        &db,
        "No one's",
        json!({ "property": "Readers", "op": "contains", "value": "Dee" }),
    )
    .await
    .unwrap_err();
    let e = e.to_string();
    assert!(e.contains("name no one called “Dee”"), "{e}");
    assert!(
        e.contains("ana (ana@example.com)") && e.contains("say who by email"),
        "{e}"
    );
    for refused in ["starts_with", "greater"] {
        let e = filtered(
            &notes,
            &a,
            &db,
            "No one's",
            json!({ "property": "Made by", "op": refused, "value": "Hermes" }),
        )
        .await
        .unwrap_err();
        assert!(
            e.to_string()
                .contains("which holds a person: use one of equals, not_equals"),
            "{e}"
        );
    }
}

#[tokio::test]
async fn a_relation_is_filtered_by_a_rows_title_and_said_by_it() {
    use drusite_model::database::{FilterOp, FilterValue};
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(&notes, &a, "create_database", json!({ "title": "Shelves" }))
        .await
        .unwrap();
    let shelves = id_in(&made).to_string();
    let mut shelf = Vec::new();
    for title in ["Top shelf", "Floor", "Floor"] {
        let added = run(
            &notes,
            &a,
            "add_row",
            json!({ "database": shelves, "title": title }),
        )
        .await
        .unwrap();
        shelf.push(id_in(&added));
    }
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({
            "title": "Books",
            "properties": [{ "name": "Shelf", "type": "relation", "database": shelves }]
        }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    for (title, on) in [("SPQR", Some("[[Top shelf]]")), ("Odes", None)] {
        run(
            &notes,
            &a,
            "add_row",
            json!({ "database": db, "title": title, "values": { "Shelf": on } }),
        )
        .await
        .unwrap();
    }
    let q = filtered(
        &notes,
        &a,
        &db,
        "Up high",
        json!({ "property": "Shelf", "op": "contains", "value": "top shelf" }),
    )
    .await
    .unwrap();
    let c = only_condition(&notes.view(&db, "Up high"));
    assert_eq!(c.op, FilterOp::Contains);
    assert_eq!(c.value, Some(FilterValue::Id(shelf[0].to_string())));
    // The row's title, not its ID.
    assert!(q.contains("(filter: Shelf contains “Top shelf”)"), "{q}");
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");

    // By page ID still; a title two rows share, or none has, is refused.
    filtered(
        &notes,
        &a,
        &db,
        "Down low",
        json!({ "property": "Shelf", "op": "contains", "value": shelf[2].to_string() }),
    )
    .await
    .unwrap();
    for (title, says) in [
        ("Floor", "more than one row is titled “Floor”"),
        ("Attic", "no row titled “Attic”"),
    ] {
        let e = filtered(
            &notes,
            &a,
            &db,
            "Nowhere",
            json!({ "property": "Shelf", "op": "contains", "value": title }),
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
    }
}

#[tokio::test]
async fn update_view_keeps_what_it_wasnt_asked_to_change() {
    use drusite_model::database::{Cover, DateUnit};
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    run(
        &notes,
        &a,
        "add_view",
        json!({
            "database": db, "name": "By kind", "layout": "board", "group_by": "Kind",
            "properties": ["Pages", "Due", "Read"]
        }),
    )
    .await
    .unwrap();
    let (kind, pages, due) = (
        notes.prop(&db, "Kind"),
        notes.prop(&db, "Pages"),
        notes.prop(&db, "Due"),
    );
    let fiction = {
        let ws = notes.ws.lock().unwrap();
        let schema = ws.schema(db.parse().unwrap()).unwrap();
        let def = schema.property(&kind).unwrap();
        def.options
            .iter()
            .find(|o| o.name == "Fiction")
            .unwrap()
            .id
            .clone()
    };
    // The person resizes two columns, wraps one, hides two groups and the empty ones.
    {
        let mut v = notes.view(&db, "By kind");
        for p in &mut v.properties {
            if p.id == pages {
                p.width = Some(240);
                p.wrap = Some(true);
            }
            if p.id == drusite_model::database::TITLE {
                p.width = Some(410);
            }
        }
        let g = v.group.as_mut().unwrap();
        g.hidden = vec![String::new(), fiction.clone()];
        g.hide_empty = true;
        v.cover = Cover::PageContent;
        v.wrap = true;
        notes
            .ws
            .lock()
            .unwrap()
            .put_view(db.parse().unwrap(), &v)
            .unwrap();
    }
    let before = notes.view(&db, "By kind");

    // Reordering the columns, hiding one, and naming the same grouping again.
    run(
        &notes,
        &a,
        "update_view",
        json!({
            "database": db, "view": "By kind", "name": "Kinds",
            "properties": ["Due", "Pages", "Tags"], "group_by": "kind",
            "sorts": [{ "property": "Pages" }]
        }),
    )
    .await
    .unwrap();
    let v = notes.view(&db, "Kinds");
    let ids: Vec<&str> = v.properties.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            drusite_model::database::TITLE,
            &due,
            &pages,
            &notes.prop(&db, "Tags")
        ]
    );
    assert_eq!(v.properties[0].width, Some(410));
    assert_eq!(
        (v.properties[2].width, v.properties[2].wrap),
        (Some(240), Some(true))
    );
    assert_eq!(v.properties[3].width, None);
    assert_eq!(v.group, before.group, "the hidden groups stay");
    assert_eq!((v.cover.clone(), v.wrap), (Cover::PageContent, true));
    assert_eq!(
        (v.id.as_str(), v.position),
        (before.id.as_str(), before.position)
    );
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Kinds" }),
    )
    .await
    .unwrap();
    assert!(
        q.contains(
            "sorted by Pages; grouped by Kind, hiding No value, Fiction, leaving out empty groups"
        ),
        "{q}"
    );
    assert!(
        q.contains("## History (1)") && !q.contains("## Fiction"),
        "{q}"
    );

    // Only a rename: nothing else moves.
    let kept = notes.view(&db, "Kinds");
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "name": "Kinds again" }),
    )
    .await
    .unwrap();
    let mut v = notes.view(&db, "Kinds again");
    v.name = kept.name.clone();
    assert_eq!(v, kept);

    // The hidden groups are the agent's to set, by what each is headed.
    run(
        &notes,
        &a,
        "update_view",
        json!({
            "database": db, "view": "Kinds again", "name": "Kinds",
            "hidden_groups": ["history", "No value"], "hide_empty_groups": false
        }),
    )
    .await
    .unwrap();
    let g = notes.view(&db, "Kinds").group.unwrap();
    assert_eq!(g.hidden.len(), 2, "{g:?}");
    assert!(
        g.hidden.contains(&String::new()) && !g.hidden.contains(&fiction),
        "{g:?}"
    );
    assert!(!g.hide_empty);
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "hidden_groups": ["Poetry"] }),
    )
    .await
    .unwrap_err();
    assert!(
        e.to_string().contains("its options are Fiction, History"),
        "{e}"
    );
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "hidden_groups": [] }),
    )
    .await
    .unwrap();
    assert!(notes.view(&db, "Kinds").group.unwrap().hidden.is_empty());

    // Another property is another grouping: the old one's hidden groups don't carry over.
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "hidden_groups": ["Fiction"] }),
    )
    .await
    .unwrap();
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "group_by": "Due" }),
    )
    .await
    .unwrap();
    let g = notes.view(&db, "Kinds").group.unwrap();
    assert_eq!(
        (g.hidden.len(), g.date_unit),
        (0, Some(DateUnit::Month)),
        "{g:?}"
    );
    // The unit alone changes the unit; and only a date is grouped by one.
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "date_unit": "year" }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.view(&db, "Kinds").group.unwrap().date_unit,
        Some(DateUnit::Year)
    );
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Kinds" }),
    )
    .await
    .unwrap();
    assert!(q.contains("grouped by Due by year"), "{q}");
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Kinds", "group_by": "Kind", "date_unit": "week" }),
    )
    .await
    .unwrap_err();
    assert!(
        e.to_string()
            .contains("date_unit is for grouping by a date"),
        "{e}"
    );
    for args in [
        json!({ "database": db, "view": "Table", "date_unit": "week" }),
        json!({ "database": db, "view": "Table", "hidden_groups": ["Fiction"] }),
        json!({ "database": db, "view": "Table", "hide_empty_groups": true }),
    ] {
        let e = run(&notes, &a, "update_view", args).await.unwrap_err();
        assert!(e.to_string().contains("say group_by"), "{e}");
    }
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Table", "sorts": [{ "property": "Pages" }, { "property": "pages", "descending": true }] }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("sorted by twice"), "{e}");
}

#[tokio::test]
async fn a_view_made_a_board_or_a_calendar_gets_what_the_layout_needs_either_way() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    // update_view used to refuse a board without group_by, though add_view picked the status.
    for (name, by) in [("Added", "add"), ("Changed", "update")] {
        if by == "add" {
            run(
                &notes,
                &a,
                "add_view",
                json!({ "database": db, "name": name, "layout": "board" }),
            )
            .await
            .unwrap();
        } else {
            run(
                &notes,
                &a,
                "add_view",
                json!({ "database": db, "name": name, "layout": "list" }),
            )
            .await
            .unwrap();
            run(
                &notes,
                &a,
                "update_view",
                json!({ "database": db, "view": name, "layout": "board" }),
            )
            .await
            .unwrap();
        }
        let v = notes.view(&db, name);
        assert_eq!(
            v.group.map(|g| g.property),
            Some(notes.prop(&db, "State")),
            "{name}"
        );
    }
    for (name, by) in [("Added days", "add"), ("Changed days", "update")] {
        if by == "add" {
            run(
                &notes,
                &a,
                "add_view",
                json!({ "database": db, "name": name, "layout": "calendar" }),
            )
            .await
            .unwrap();
        } else {
            run(
                &notes,
                &a,
                "add_view",
                json!({ "database": db, "name": name, "layout": "table" }),
            )
            .await
            .unwrap();
            run(
                &notes,
                &a,
                "update_view",
                json!({ "database": db, "view": name, "layout": "calendar" }),
            )
            .await
            .unwrap();
        }
        assert_eq!(
            notes.view(&db, name).date_property,
            Some(notes.prop(&db, "Due")),
            "{name}"
        );
    }
    let q = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "view": "Changed days" }),
    )
    .await
    .unwrap();
    assert!(q.contains("(placed by Due)"), "{q}");
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Changed days", "date_property": "Pages" }),
    )
    .await
    .unwrap_err();
    assert!(
        e.to_string().contains("a calendar places rows by a date"),
        "{e}"
    );

    // Where the database has nothing to pick, both say so, and say what to do.
    let bare = id_in(
        &run(&notes, &a, "create_database", json!({ "title": "Bare" }))
            .await
            .unwrap(),
    )
    .to_string();
    for (layout, says) in [
        ("board", "no status or select"),
        ("calendar", "a calendar needs a date property"),
    ] {
        let e = run(
            &notes,
            &a,
            "add_view",
            json!({ "database": bare, "name": "No", "layout": layout }),
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
        let e = run(
            &notes,
            &a,
            "update_view",
            json!({ "database": bare, "view": "Table", "layout": layout }),
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains(says), "{e}");
    }
    // A board the person left without groups can still be renamed.
    {
        let mut v = notes.view(&bare, "Table");
        v.layout = drusite_model::database::Layout::Board;
        notes
            .ws
            .lock()
            .unwrap()
            .put_view(bare.parse().unwrap(), &v)
            .unwrap();
    }
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": bare, "view": "Table", "name": "Cards" }),
    )
    .await
    .unwrap();
    assert!(notes.view(&bare, "Cards").group.is_none());
}

#[tokio::test]
async fn query_database_reads_today_on_the_persons_clock() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    for offset in [-840, 0, 330, 840] {
        run(
            &notes,
            &a,
            "query_database",
            json!({ "database": db, "utc_offset": offset }),
        )
        .await
        .unwrap();
    }
    let e = run(
        &notes,
        &a,
        "query_database",
        json!({ "database": db, "utc_offset": 5 * 60 * 60 }),
    )
    .await
    .unwrap_err();
    assert!(e.to_string().contains("minutes ahead of UTC"), "{e}");
}

/// A view of `db` made with `args` over its database and name.
async fn view_with(
    notes: &Memory,
    a: &Agent,
    db: &str,
    name: &str,
    mut args: serde_json::Value,
) -> ToolResult<String> {
    args["database"] = json!(db);
    args["name"] = json!(name);
    if args.get("layout").is_none() {
        args["layout"] = json!("table");
    }
    run(notes, a, "add_view", args).await?;
    run(
        notes,
        a,
        "query_database",
        json!({ "database": db, "view": name }),
    )
    .await
}

#[tokio::test]
async fn a_hidden_group_is_named_by_its_heading_and_kept_by_its_key() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    let hidden = |name: &str| notes.view(&db, name).group.unwrap().hidden;

    // A month is kept as `2026-01`: kept as typed, "January 2026" hid nothing while the view
    // said it did.
    let q = view_with(
        &notes,
        &a,
        &db,
        "Months",
        json!({ "group_by": "Due", "hidden_groups": ["january 2026"] }),
    )
    .await
    .unwrap();
    assert_eq!(hidden("Months"), ["2026-01"]);
    assert!(
        q.contains("grouped by Due by month, hiding January 2026"),
        "{q}"
    );
    assert!(
        !q.contains("## January 2026") && q.contains("## March 2026"),
        "{q}"
    );
    assert!(!q.contains("| SPQR |") && q.contains("| Odes |"), "{q}");
    // By its key too, and a month no row is in yet.
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Months", "hidden_groups": ["2026-03", "May 2027", "No value"] }),
    )
    .await
    .unwrap();
    assert_eq!(hidden("Months"), ["2026-03", "2027-05", ""]);
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Months", "hidden_groups": ["Smarch 2026"] }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("its groups are January 2026, March 2026") && e.contains("YYYY-MM"),
        "{e}"
    );
    assert_eq!(hidden("Months"), ["2026-03", "2027-05", ""]);
    // Another unit's groups have other keys, so a hidden month doesn't linger as a year's.
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Months", "date_unit": "year" }),
    )
    .await
    .unwrap();
    assert!(hidden("Months").is_empty());
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Months", "hidden_groups": ["2026"] }),
    )
    .await
    .unwrap();
    assert_eq!(hidden("Months"), ["2026"]);

    // Who made a row is grouped by their ID, and named by their name.
    let q = view_with(
        &notes,
        &a,
        &db,
        "Makers",
        json!({ "group_by": "Made by", "hidden_groups": ["test agent"] }),
    )
    .await
    .unwrap();
    let makers = hidden("Makers");
    assert!(
        makers.len() == 1 && makers[0].starts_with("agent:"),
        "{makers:?}"
    );
    assert!(q.contains("grouped by Made by, hiding Test agent"), "{q}");
    assert!(!q.contains("## Test agent"), "{q}");
    assert!(!q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");
    let e = view_with(
        &notes,
        &a,
        &db,
        "Strangers",
        json!({ "group_by": "Made by", "hidden_groups": ["Nobody at all"] }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("name no one called “Nobody at all”"), "{e}");
    // People too, by email however it's cased.
    let q = view_with(
        &notes,
        &a,
        &db,
        "Readers",
        json!({ "group_by": "Readers", "hidden_groups": ["BEN@example.com"] }),
    )
    .await
    .unwrap();
    // Kept by the group's key: the person's ID in lower case.
    assert_eq!(hidden("Readers"), ["ben@example.com"]);
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");

    // A number's groups are what the rows hold: one that isn't there is refused, with those.
    let q = view_with(
        &notes,
        &a,
        &db,
        "Sizes",
        json!({ "group_by": "Pages", "hidden_groups": ["600"] }),
    )
    .await
    .unwrap();
    assert!(!q.contains("| SPQR |") && q.contains("| Odes |"), "{q}");
    let e = view_with(
        &notes,
        &a,
        &db,
        "No size",
        json!({ "group_by": "Pages", "hidden_groups": ["601"] }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("“Pages” has no group “601”"), "{e}");
}

#[tokio::test]
async fn hiding_a_statuss_group_hides_each_of_its_options() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    let state = notes.prop(&db, "State");
    let to_do: Vec<String> = {
        use drusite_model::database::StatusGroup;
        let ws = notes.ws.lock().unwrap();
        let schema = ws.schema(db.parse().unwrap()).unwrap();
        let def = schema.property(&state).unwrap();
        def.options
            .iter()
            .filter(|o| o.group == Some(StatusGroup::ToDo))
            .map(|o| o.id.clone())
            .collect()
    };
    assert!(!to_do.is_empty());
    // A view has a group for each option and none for "to do": kept as a filter keeps it
    // (`toDo`), it hid nothing.
    let q = view_with(
        &notes,
        &a,
        &db,
        "Open",
        json!({ "layout": "board", "group_by": "State", "hidden_groups": ["to_do", "No value"] }),
    )
    .await
    .unwrap();
    let mut want = to_do.clone();
    want.push(String::new());
    assert_eq!(notes.view(&db, "Open").group.unwrap().hidden, want);
    assert!(q.contains("hiding Not started, No value"), "{q}");
    assert!(
        !q.contains("## Not started") && !q.contains("| SPQR |"),
        "{q}"
    );
    assert!(q.contains("## In progress"), "{q}");
}

#[tokio::test]
async fn a_formula_that_reads_a_formula_is_filtered_as_what_it_works_out() {
    use drusite_model::database::FilterValue;
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    for (name, expression) in [
        ("Twice", "prop(\"Double\")"),
        ("Thrice", "prop(\"Twice\") + prop(\"Pages\")"),
        ("Later", "prop(\"Week after\")"),
        ("Ping", "prop(\"Pages\")"),
        ("Pong", "prop(\"Ping\")"),
    ] {
        run(
            &notes,
            &a,
            "add_property",
            json!({ "database": db, "name": name, "type": "formula", "expression": expression }),
        )
        .await
        .unwrap();
    }
    // Formulas that name each other give nothing, and are text.
    run(
        &notes,
        &a,
        "update_property",
        json!({ "database": db, "property": "Ping", "expression": "prop(\"Pong\")" }),
    )
    .await
    .unwrap();
    // Typed one formula deep, "Twice" was text and refused the very operator a number takes.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Thick",
        json!({ "property": "Twice", "op": "greater", "value": 300 }),
    )
    .await
    .unwrap();
    assert_eq!(
        only_condition(&notes.view(&db, "Thick")).value,
        Some(FilterValue::Number(300.0))
    );
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");
    let q = filtered(
        &notes,
        &a,
        &db,
        "Thicker",
        json!({ "property": "Thrice", "op": "less", "value": 400 }),
    )
    .await
    .unwrap();
    assert!(!q.contains("| SPQR |") && q.contains("| Odes |"), "{q}");
    let q = filtered(
        &notes,
        &a,
        &db,
        "Soon",
        json!({ "property": "Later", "op": "before", "value": "2026-02-01" }),
    )
    .await
    .unwrap();
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");
    let e = filtered(
        &notes,
        &a,
        &db,
        "Round",
        json!({ "property": "Ping", "op": "greater", "value": 1 }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("“Ping”, which holds text"), "{e}");
}

#[tokio::test]
async fn a_conditions_value_may_be_a_bare_number_or_true_or_false() {
    use drusite_model::database::FilterValue;
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    // These were refused as "expected a string", naming neither the field nor the condition.
    let q = filtered(
        &notes,
        &a,
        &db,
        "Thick",
        json!({ "property": "Pages", "op": "greater", "value": 300 }),
    )
    .await
    .unwrap();
    assert_eq!(
        only_condition(&notes.view(&db, "Thick")).value,
        Some(FilterValue::Number(300.0))
    );
    assert!(q.contains("filter: Pages greater 300"), "{q}");
    assert!(q.contains("| SPQR |") && !q.contains("| Odes |"), "{q}");
    filtered(
        &notes,
        &a,
        &db,
        "Halves",
        json!({ "property": "Pages", "op": "less", "value": 120.5 }),
    )
    .await
    .unwrap();
    assert_eq!(
        only_condition(&notes.view(&db, "Halves")).value,
        Some(FilterValue::Number(120.5))
    );
    for (name, value, want) in [("Read", json!(true), true), ("Unread", json!(false), false)] {
        let q = filtered(
            &notes,
            &a,
            &db,
            name,
            json!({ "property": "Read", "op": "equals", "value": value }),
        )
        .await
        .unwrap();
        assert_eq!(
            only_condition(&notes.view(&db, name)).value,
            Some(FilterValue::Checkbox(want))
        );
        assert_eq!(q.contains("| SPQR |"), want, "{q}");
        assert_eq!(q.contains("| Odes |"), !want, "{q}");
    }
    // A bare number is no option's name, and says so as the text would.
    let e = filtered(
        &notes,
        &a,
        &db,
        "Odd",
        json!({ "property": "Kind", "op": "equals", "value": 3 }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("has no option “3”"), "{e}");
}

#[tokio::test]
async fn a_number_is_read_as_written_and_an_ids_with_its_prefix() {
    use drusite_model::database::FilterValue;
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    run(
        &notes,
        &a,
        "add_property",
        json!({ "database": db, "name": "No", "type": "unique_id", "prefix": "BK" }),
    )
    .await
    .unwrap();
    // With every comma taken out, "1,5" was fifteen.
    for bad in [
        "1,5",
        "1,00",
        "12,34,567",
        ",100",
        "1.000,5",
        "1,000,",
        "1,0000",
    ] {
        let e = filtered(
            &notes,
            &a,
            &db,
            "Bad",
            json!({ "property": "Pages", "op": "equals", "value": bad }),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(e.contains("isn't a number"), "{bad}: {e}");
    }
    for (i, (said, want)) in [
        ("1,000", 1000.0),
        ("-1,234,567.5", -1_234_567.5),
        ("600", 600.0),
        ("1.5", 1.5),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("N{i}");
        filtered(
            &notes,
            &a,
            &db,
            &name,
            json!({ "property": "Pages", "op": "equals", "value": said }),
        )
        .await
        .unwrap();
        assert_eq!(
            only_condition(&notes.view(&db, &name)).value,
            Some(FilterValue::Number(want)),
            "{said}"
        );
    }
    // An ID as its cell shows it, or its number alone.
    for (i, said) in ["BK-1", "bk-1", "1"].into_iter().enumerate() {
        let name = format!("I{i}");
        let q = filtered(
            &notes,
            &a,
            &db,
            &name,
            json!({ "property": "No", "op": "equals", "value": said }),
        )
        .await
        .unwrap();
        assert_eq!(
            only_condition(&notes.view(&db, &name)).value,
            Some(FilterValue::Number(1.0)),
            "{said}"
        );
        assert!(
            q.contains("| SPQR |") && !q.contains("| Odes |"),
            "{said}: {q}"
        );
    }
    // Another property's prefix is no part of a number.
    let e = filtered(
        &notes,
        &a,
        &db,
        "Bad",
        json!({ "property": "Pages", "op": "equals", "value": "BK-1" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("“BK-1” isn't a number"), "{e}");
}

#[tokio::test]
async fn a_range_of_days_counted_from_today_runs_forwards_too() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    let e = filtered(
        &notes,
        &a,
        &db,
        "Never",
        json!({ "property": "Due", "op": "between", "value": "tomorrow", "to": "yesterday" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("tomorrow is after yesterday"), "{e}");
    for (i, (from, to)) in [
        ("one_month_ago", "one_week_ago"),
        ("yesterday", "today"),
        ("today", "today"),
        ("one_week_from_now", "one_month_from_now"),
        // A fixed day and a counted one can't be told apart until the day it's read.
        ("2026-01-01", "today"),
    ]
    .into_iter()
    .enumerate()
    {
        filtered(
            &notes,
            &a,
            &db,
            &format!("R{i}"),
            json!({ "property": "Due", "op": "between", "value": from, "to": to }),
        )
        .await
        .unwrap_or_else(|e| panic!("{from}..{to}: {e}"));
    }
}

#[tokio::test]
async fn update_view_stops_grouping_only_where_a_view_can_go_ungrouped() {
    let notes = Memory::new();
    let a = agent(true, false);
    let db = library(&notes, &a).await;
    let kind = notes.prop(&db, "Kind");
    view_with(
        &notes,
        &a,
        &db,
        "Cards",
        json!({ "layout": "board", "group_by": "Kind" }),
    )
    .await
    .unwrap();
    // It used to say "Changed the view" and regroup the board by its status.
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Cards", "group_by": null }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("a board always groups its rows"), "{e}");
    assert_eq!(notes.view(&db, "Cards").group.unwrap().property, kind);
    // With another layout in the same call, it stops.
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Cards", "layout": "list", "group_by": null }),
    )
    .await
    .unwrap();
    assert!(notes.view(&db, "Cards").group.is_none());

    view_with(&notes, &a, &db, "Days", json!({ "group_by": "Due" }))
        .await
        .unwrap();
    // The unit was dropped without a word when the same call took the grouping away.
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Days", "group_by": null, "date_unit": "week" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        e.contains("date_unit is for a view grouped by a date"),
        "{e}"
    );
    assert!(notes.view(&db, "Days").group.is_some());
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Days", "date_unit": "week" }),
    )
    .await
    .unwrap();
    assert_eq!(
        notes.view(&db, "Days").group.unwrap().date_unit,
        Some(drusite_model::database::DateUnit::Week)
    );
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Days", "group_by": null }),
    )
    .await
    .unwrap();
    assert!(notes.view(&db, "Days").group.is_none());
}

#[tokio::test]
async fn update_view_checks_only_the_part_of_the_layout_it_was_asked_to_change() {
    use drusite_model::database::Layout;
    let notes = Memory::new();
    let a = agent(true, false);
    let made = run(
        &notes,
        &a,
        "create_database",
        json!({
            "title": "Chores",
            "properties": [{ "name": "Kind", "type": "select", "options": ["Indoors", "Outdoors"] }]
        }),
    )
    .await
    .unwrap();
    let db = id_in(&made).to_string();
    let kind = notes.prop(&db, "Kind");
    let leave_as = |name: &str, layout: Layout| {
        let mut v = notes.view(&db, "Table");
        v.id = drusite_model::database::short_id();
        v.name = name.to_owned();
        v.layout = layout;
        v.position += 1.0;
        notes
            .ws
            .lock()
            .unwrap()
            .put_view(db.parse().unwrap(), &v)
            .unwrap();
    };
    // A calendar the person made where there is no date, which the app puts up with.
    leave_as("Cal", Layout::Calendar);
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Cal", "group_by": "Kind" }),
    )
    .await
    .unwrap();
    let cal = notes.view(&db, "Cal");
    assert_eq!(cal.group.map(|g| g.property), Some(kind.clone()));
    assert_eq!(cal.date_property, None);
    // Asked for the date, it still says there is none.
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Table", "layout": "calendar" }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("a calendar needs a date property"), "{e}");

    // A board that keeps no grouping is grouped by its select all the same, so its empty
    // groups can be left out: the grouping is kept from then on.
    leave_as("Cards", Layout::Board);
    assert!(notes.view(&db, "Cards").group.is_none());
    run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Cards", "hide_empty_groups": true, "hidden_groups": ["Outdoors"] }),
    )
    .await
    .unwrap();
    let g = notes.view(&db, "Cards").group.unwrap();
    assert_eq!(g.property, kind);
    assert!(g.hide_empty);
    assert_eq!(g.hidden.len(), 1);
    // A table has no groups of its own to speak of.
    let e = run(
        &notes,
        &a,
        "update_view",
        json!({ "database": db, "view": "Table", "hide_empty_groups": true }),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.contains("are for a grouped view: say group_by"), "{e}");
}

#[tokio::test]
async fn tags_are_set_read_listed_and_searched() {
    let notes = Memory::new();
    let a = agent(true, false);
    let bread = notes.add(None, "Bread", &["Flour and water"]);
    let soup = notes.add(None, "Soup", &["Water and leeks"]);
    let p = bread.to_string();
    let set = |page: PageId, tags: &[&str]| json!({ "page": page.to_string(), "tags": tags });
    run(
        &notes,
        &a,
        "set_page_tags",
        set(bread, &["Recipes", "#weekend"]),
    )
    .await
    .unwrap();
    run(&notes, &a, "set_page_tags", set(soup, &["recipes"]))
        .await
        .unwrap();
    assert!(
        run(&notes, &a, "set_page_tags", set(soup, &[" "]))
            .await
            .is_err()
    );
    let list = run(&notes, &a, "list_tags", json!({})).await.unwrap();
    assert_eq!(list, "- Recipes (2 pages)\n- weekend (1 page)\n");

    let md = run(&notes, &a, "read_page", json!({ "page": p }))
        .await
        .unwrap();
    assert!(md.contains("tags:\n  - Recipes\n  - weekend\n"), "{md}");
    // Sent back as it is, they stay tags; with one taken out, it comes off.
    run(
        &notes,
        &a,
        "update_page",
        json!({ "page": p, "markdown": md }),
    )
    .await
    .unwrap();
    let n = node(&notes, bread);
    assert_eq!(n.tags.len(), 2);
    assert!(n.properties.is_empty(), "{:?}", n.properties);
    let less = md.replace("  - weekend\n", "");
    run(
        &notes,
        &a,
        "update_page",
        json!({ "page": p, "markdown": less }),
    )
    .await
    .unwrap();
    assert_eq!(node(&notes, bread).tags.len(), 1);
    run(
        &notes,
        &a,
        "set_page_tags",
        set(bread, &["Recipes", "weekend"]),
    )
    .await
    .unwrap();

    let find = |args: serde_json::Value| run(&notes, &a, "search", args);
    let both = find(json!({ "query": "ater" })).await.unwrap();
    assert!(both.contains("Bread") && both.contains("Soup"), "{both}");
    let one = find(json!({ "query": "ater", "tags": ["WEEKEND"] }))
        .await
        .unwrap();
    assert!(one.contains("Bread") && !one.contains("Soup"), "{one}");
    let all = find(json!({ "tags": ["recipes"] })).await.unwrap();
    assert!(all.contains("Bread") && all.contains("Soup"), "{all}");
    let none = find(json!({ "tags": ["recipes", "nothing"] }))
        .await
        .unwrap();
    assert_eq!(none, "Nothing matches.");

    // Made with them, and copied with them.
    let made = run(
        &notes,
        &a,
        "create_page",
        json!({ "title": "Pie", "markdown": "---\ntags: [recipes, sweet]\n---\nApples" }),
    )
    .await
    .unwrap();
    assert!(made.contains("Pie"));
    run(&notes, &a, "duplicate_page", json!({ "page": p }))
        .await
        .unwrap();
    let list = run(&notes, &a, "list_tags", json!({})).await.unwrap();
    assert_eq!(
        list,
        "- Recipes (4 pages)\n- sweet (1 page)\n- weekend (2 pages)\n"
    );
}

#[tokio::test]
async fn page_properties_of_every_type_are_set_listed_and_read() {
    let notes = Memory::new();
    let a = agent(true, false);
    let plan = notes.add(None, "Plan", &["Text"]);
    let other = notes.add(None, "Other", &["Text"]);
    let set = |page: PageId, name: &str, value: &str, kind: Option<&str>| {
        let mut v = json!({ "page": page.to_string(), "name": name, "value": value });
        if let Some(k) = kind {
            v["type"] = json!(k);
        }
        v
    };
    for (name, value, kind) in [
        ("Status", "In progress", "status"),
        ("Areas", "Kitchen, Garden", "multi_select"),
        ("Link", "https://example.com", "url"),
        ("When", "2026-12-24T10:30 → 2026-12-26", "date"),
    ] {
        run(
            &notes,
            &a,
            "set_page_property",
            set(plan, name, value, Some(kind)),
        )
        .await
        .unwrap();
    }
    // Without a type, another page takes it as the first one has it, and its option by name.
    run(
        &notes,
        &a,
        "set_page_property",
        set(other, "Status", "in progress", None),
    )
    .await
    .unwrap();
    let list = run(&notes, &a, "list_page_properties", json!({}))
        .await
        .unwrap();
    assert!(
        list.contains("- Status (status, 2 pages; options: “In progress”)\n"),
        "{list}"
    );
    assert!(
        list.contains("- Areas (multi_select, 1 page; options: “Kitchen”, “Garden”)\n"),
        "{list}"
    );
    let read = json!({ "page": plan.to_string() });
    let md = run(&notes, &a, "read_page", read.clone()).await.unwrap();
    assert!(md.contains("Areas:\n  - Kitchen\n  - Garden\n"), "{md}");
    assert!(md.contains("  Status: status\n"), "{md}");
    // Sent back as it is, nothing changes; with a value changed, it keeps its type.
    let send = |md: String| json!({ "page": plan.to_string(), "markdown": md });
    let same = run(&notes, &a, "update_page", send(md.clone()))
        .await
        .unwrap();
    assert!(same.starts_with("Nothing changed"), "{same}");
    let md = md.replace("Status: In progress", "Status: Done");
    run(&notes, &a, "update_page", send(md)).await.unwrap();
    let md = run(&notes, &a, "read_page", read).await.unwrap();
    assert!(
        md.contains("Status: Done\n") && md.contains("  Status: status\n"),
        "{md}"
    );
    // What can't be read as its type is refused, and so is a type a page can't have.
    let bad = run(
        &notes,
        &a,
        "set_page_property",
        set(plan, "When", "soon", None),
    )
    .await;
    assert!(bad.is_err());
    let bad = run(
        &notes,
        &a,
        "set_page_property",
        set(plan, "Sum", "1", Some("formula")),
    )
    .await;
    assert!(bad.is_err());
}

impl Memory {
    /// Runs `tool`, which must refuse for `why` and change nothing.
    async fn refuses(&self, a: &Agent, tool: &str, args: serde_json::Value, why: &str) {
        let version = self.ws.lock().unwrap().version();
        let done = self.log.lock().unwrap().len();
        let e = run(self, a, tool, args.clone()).await.unwrap_err();
        assert!(
            matches!(&e, ToolError::Forbidden(m) | ToolError::Invalid(m) if m.contains(why)),
            "{tool} {args}: {e}"
        );
        assert!(self.ws.lock().unwrap().version() == version, "{tool}");
        assert_eq!(self.log.lock().unwrap().len(), done, "{tool}");
    }

    /// A database the person made under `parent`, inline when it's shown in that page's text.
    fn add_database(&self, parent: Option<PageId>, title: &str, inline: bool) -> PageId {
        let mut ws = self.ws.lock().unwrap();
        let (page, _) = ws.create_database(parent, title, inline).unwrap();
        let id = page.id();
        self.pages.lock().unwrap().insert(id, page);
        id
    }

    fn columns(&self, db: PageId) -> Vec<String> {
        let schema = self.ws.lock().unwrap().schema(db).unwrap();
        schema.properties.into_iter().map(|p| p.name).collect()
    }
}

/// A journal kept in a database inside the page "Life", with one entry.
async fn journal_in_life() -> (Memory, PageId, PageId, PageId) {
    use drusite_model::database::{PropertyDef, PropertyKind};
    let notes = Memory::new();
    let life = notes.add(None, "Life", &["Mine"]);
    let journal = notes.add_database(Some(life), "Journal", false);
    {
        let mut ws = notes.ws.lock().unwrap();
        for (id, name, kind) in [
            (journal::DATE_COLUMN, "Date", PropertyKind::Date),
            (journal::MOOD_COLUMN, "Mood", PropertyKind::Text),
            ("place", "Place", PropertyKind::Text),
        ] {
            let def = PropertyDef {
                id: id.into(),
                name: name.into(),
                kind,
                options: Vec::new(),
                position: 1.0,
                description: None,
            };
            ws.put_property(journal, &def).unwrap();
        }
        ws.set_setting(
            "journal.parent",
            Some(drusite_crdt::SettingValue::Text(journal.to_string())),
        )
        .unwrap();
    }
    let said = run(
        &notes,
        &agent(true, true),
        "write_journal",
        json!({ "date": "2026-12-01", "markdown": "Rain." }),
    )
    .await
    .unwrap();
    let entry = id_in(&said);
    (notes, life, journal, entry)
}

#[tokio::test]
async fn the_journal_doesnt_go_to_the_trash_with_what_holds_it() {
    const WHY: &str = "journal entries are read-only";
    let (notes, life, journal, entry) = journal_in_life().await;
    let without = agent_with(true, false, true);
    for page in [entry, journal, life] {
        let args = json!({ "page": page.to_string() });
        notes.refuses(&without, "delete_page", args, WHY).await;
    }
    // Nor do they come back with it.
    let with = agent_with(true, true, true);
    let args = json!({ "page": life.to_string() });
    run(&notes, &with, "delete_page", args.clone())
        .await
        .unwrap();
    notes
        .refuses(&without, "restore_page", args.clone(), WHY)
        .await;
    run(&notes, &with, "restore_page", args).await.unwrap();
    assert_eq!(node(&notes, entry).kind, PageKind::Journal);
    // A page with no entry in it goes as before.
    let plans = notes.add(Some(life), "Plans", &["Paint"]);
    let args = json!({ "page": plans.to_string() });
    run(&notes, &without, "delete_page", args.clone())
        .await
        .unwrap();
    run(&notes, &without, "restore_page", args).await.unwrap();
}

#[tokio::test]
async fn journal_entries_are_copied_only_with_leave() {
    let (notes, life, journal, _) = journal_in_life().await;
    let a = agent(true, false);
    for page in [life, journal] {
        let args = json!({ "page": page.to_string(), "include_subpages": true });
        notes
            .refuses(&a, "duplicate_page", args, "journal entries are read-only")
            .await;
        // Without what's in it, there's no entry to copy.
        let args = json!({ "page": page.to_string(), "include_subpages": false });
        run(&notes, &a, "duplicate_page", args).await.unwrap();
    }
    let args = json!({ "page": life.to_string(), "include_subpages": true });
    run(&notes, &agent(true, true), "duplicate_page", args)
        .await
        .unwrap();
}

#[tokio::test]
async fn what_journal_entries_say_isnt_changed_through_the_journals_columns() {
    const WHY: &str = "journal entries are read-only";
    let (notes, _, journal, entry) = journal_in_life().await;
    let db = journal.to_string();
    let a = agent(true, false);
    for (tool, args) in [
        (
            "update_property",
            json!({ "database": db, "property": "Place", "type": "unique_id" }),
        ),
        (
            "add_property",
            json!({ "database": db, "name": "No", "type": "unique_id" }),
        ),
        (
            "delete_property",
            json!({ "database": db, "property": "Place" }),
        ),
    ] {
        notes.refuses(&a, tool, args, WHY).await;
    }
    // Its Date and Mood stay what they are, whoever asks: an entry is found by its day.
    for property in ["Date", "Mood"] {
        for a in [&a, &agent(true, true)] {
            let args = json!({ "database": db, "property": property, "type": "unique_id" });
            notes.refuses(a, "update_property", args, "keeps its").await;
        }
    }
    // A column that only comes beside them, or another name for one, changes no entry.
    for (tool, args) in [
        (
            "add_property",
            json!({ "database": db, "name": "Weather", "type": "text" }),
        ),
        (
            "update_property",
            json!({ "database": db, "property": "Mood", "name": "Feeling" }),
        ),
    ] {
        run(&notes, &a, tool, args).await.unwrap();
    }
    run(
        &notes,
        &agent(true, true),
        "update_property",
        json!({ "database": db, "property": "Place", "type": "number" }),
    )
    .await
    .unwrap();
    assert!(notes.row_data(entry).values.contains_key("date"));
}

#[tokio::test]
async fn a_page_isnt_changed_by_moving_a_database_out_of_it() {
    let (notes, _, _, entry) = journal_in_life().await;
    let plans = notes.add(None, "Plans", &["Buy a kettle"]);
    let shelf = notes.add(None, "Shelf", &["Things"]);
    let a = agent(true, false);
    for (from, why) in [(entry, "journal entries"), (plans, "is locked")] {
        let db = notes.add_database(Some(from), "Inside", true);
        notes
            .pages
            .lock()
            .unwrap()
            .get_mut(&from)
            .unwrap()
            .show_subpage(BlockKind::Database {
                database: db,
                view: None,
            })
            .unwrap();
        notes.ws.lock().unwrap().set_locked(plans, true).unwrap();
        let shown = notes.texts(from).len();
        let args = json!({ "page": db.to_string(), "parent": shelf.to_string() });
        notes.refuses(&a, "move_page", args.clone(), why).await;
        assert_eq!(notes.texts(from).len(), shown);
        notes.ws.lock().unwrap().set_locked(plans, false).unwrap();
        run(&notes, &agent(true, true), "move_page", args)
            .await
            .unwrap();
        assert_eq!(notes.texts(from).len(), shown - 1);
    }
    // An ordinary page has no line there, so it still goes from a locked one.
    let sub = notes.add(Some(plans), "Sub", &["x"]);
    notes.ws.lock().unwrap().set_locked(plans, true).unwrap();
    let args = json!({ "page": sub.to_string(), "parent": shelf.to_string() });
    run(&notes, &a, "move_page", args).await.unwrap();
}

#[tokio::test]
async fn a_locked_database_isnt_changed_through_one_related_to_it() {
    let notes = Memory::new();
    let a = agent(true, false);
    let shut = notes.add_database(None, "Projects", false);
    let related = |title: &str| {
        json!({
            "title": title,
            "properties": [{
                "name": "Project", "type": "relation", "database": shut.to_string(),
                "related_name": title,
            }],
        })
    };
    let said = run(&notes, &a, "create_database", related("Tasks"))
        .await
        .unwrap();
    let open = id_in(&said);
    assert!(notes.columns(shut).contains(&"Tasks".to_owned()));

    notes.ws.lock().unwrap().set_locked(shut, true).unwrap();
    let columns = notes.columns(shut);
    let args = related("Goals");
    notes.refuses(&a, "create_database", args, "locked").await;
    let property = json!({ "database": open.to_string(), "property": "Project" });
    let args = property.clone();
    notes.refuses(&a, "delete_property", args, "locked").await;
    let mut args = property.clone();
    args["type"] = json!("text");
    notes.refuses(&a, "update_property", args, "locked").await;
    assert_eq!(notes.columns(shut), columns);

    notes.ws.lock().unwrap().set_locked(shut, false).unwrap();
    run(&notes, &a, "delete_property", property).await.unwrap();
    assert!(!notes.columns(shut).contains(&"Tasks".to_owned()));
}

#[tokio::test]
async fn a_filter_on_a_long_chain_of_formulas_is_typed_at_once() {
    use drusite_model::database::{PropertyDef, PropertyKind};
    let notes = Memory::new();
    let a = agent(true, false);
    let db = notes.add_database(None, "Sums", false);
    // Each names the one before twice: typed anew at every mention, the last would take 2^600
    // readings; one inside another, more stack than there is.
    for i in 0..600 {
        let expression = match i {
            0 => "1".to_owned(),
            _ => format!("prop(\"f{0}\") + prop(\"f{0}\")", i - 1),
        };
        let def = PropertyDef {
            id: format!("f{i}"),
            name: format!("f{i}"),
            kind: PropertyKind::Formula { expression },
            options: Vec::new(),
            position: f64::from(i),
            description: None,
        };
        notes.ws.lock().unwrap().put_property(db, &def).unwrap();
    }
    let start = std::time::Instant::now();
    run(
        &notes,
        &a,
        "add_view",
        json!({
            "database": db.to_string(), "name": "Big", "layout": "table",
            "filter": { "conditions": [{ "property": "f599", "op": "greater", "value": 3 }] },
        }),
    )
    .await
    .unwrap();
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

#[tokio::test]
async fn a_canvas_takes_many_shapes_but_not_any_number() {
    let notes = Memory::new();
    let a = agent(true, false);
    let args = json!({ "title": "Ideas", "kind": "canvas" });
    let canvas = id_in(&run(&notes, &a, "create_page", args).await.unwrap()).to_string();
    let shapes = |n: usize| json!({ "canvas": canvas, "shapes": vec![json!({}); n] });
    notes
        .refuses(&a, "add_canvas_shapes", shapes(30_000), "at most 5000")
        .await;
    for _ in 0..2 {
        run(&notes, &a, "add_canvas_shapes", shapes(1000))
            .await
            .unwrap();
    }
    let page = canvas.parse::<PageId>().unwrap();
    let mut placed = notes.pages.lock().unwrap()[&page].shapes().unwrap();
    assert_eq!(placed.len(), 2000);
    assert!(placed.iter().all(|s| s.z.len() < 10));
    // Each above the one before it.
    placed.sort_by(|x, y| x.z.cmp(&y.z));
    assert!(placed.windows(2).all(|p| p[0].z < p[1].z));
}
