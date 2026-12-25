// SPDX-License-Identifier: AGPL-3.0-or-later

#![allow(clippy::unwrap_used)]

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use drusite_model::{BlockKind, PageId, PropertyValue};

use crate::api::{Command, Edit, Response};
use crate::{Core, StoreKey};

struct Fixture {
    core: Core,
    folder: tempfile::TempDir,
    _data: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let data = tempfile::tempdir().unwrap();
    let core = Core::open(
        data.path(),
        &StoreKey::generate().unwrap(),
        Box::new(|_| {}),
    )
    .unwrap();
    Fixture {
        core,
        folder: tempfile::tempdir().unwrap(),
        _data: data,
    }
}

impl Fixture {
    fn root(&self) -> &Path {
        self.folder.path()
    }

    fn page(&mut self, parent: Option<PageId>, title: &str, text: &str) -> PageId {
        let Response::PageCreated { page } = self
            .core
            .handle(Command::CreatePage {
                parent,
                title: title.into(),
                placed: false,
            })
            .unwrap()
        else {
            panic!()
        };
        self.type_into(page.id, text);
        page.id
    }

    fn type_into(&mut self, page: PageId, text: &str) {
        let Response::Opened { view } = self.core.handle(Command::OpenPage { page }).unwrap()
        else {
            panic!()
        };
        let last = view.blocks.last().unwrap();
        self.core
            .handle(Command::Edit {
                page,
                edits: vec![Edit::InsertText {
                    block: last.id,
                    pos: u32::try_from(last.text().encode_utf16().count()).unwrap(),
                    text: text.into(),
                }],
            })
            .unwrap();
        self.core.handle(Command::ClosePage { page }).unwrap();
    }

    fn texts(&mut self, page: PageId) -> Vec<String> {
        let Response::Opened { view } = self.core.handle(Command::OpenPage { page }).unwrap()
        else {
            panic!()
        };
        self.core.handle(Command::ClosePage { page }).unwrap();
        view.blocks.iter().map(|b| b.text()).collect()
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root().join(path)).unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn sync(&mut self) -> super::Report {
        let report = self.core.bridge_sync().unwrap();
        assert!(report.problems.is_empty(), "{:?}", report.problems);
        report
    }

    fn titles(&mut self) -> Vec<(String, Option<String>)> {
        let Response::Pages { pages } = self.core.handle(Command::ListPages).unwrap() else {
            panic!()
        };
        let names: std::collections::HashMap<_, _> =
            pages.iter().map(|p| (p.id, p.title.clone())).collect();
        pages
            .iter()
            .map(|p| (p.title.clone(), p.parent.map(|q| names[&q].clone())))
            .collect()
    }
}

#[test]
fn pages_become_files_in_their_tree() {
    let mut f = fixture();
    let projects = f.page(None, "Projects", "All my projects");
    f.page(Some(projects), "Drusite: notes", "A notes app");
    let root = f.root().to_path_buf();
    let report = f.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!(report.written, 2);
    let top = f.read("Projects.md");
    assert!(top.contains(&format!("drusite-id: {projects}")), "{top}");
    assert!(top.contains("All my projects ^"));
    let sub = f.read("Projects/Drusite- notes.md");
    // The title can't be the file's name, so the frontmatter keeps it.
    assert!(sub.contains("drusite-title: \"Drusite: notes\""), "{sub}");
    // Nothing changed, nothing written.
    assert_eq!(f.sync().written, 0);
}

#[test]
fn edits_in_the_file_and_the_app_both_land() {
    let mut f = fixture();
    let page = f.page(None, "Journal", "Walked to the lake");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();

    // An editor changes the file: a word in the paragraph, a new to-do, a property.
    let file = f.read("Journal.md");
    let edited = file
        .replace("Walked to the lake", "Walked slowly to the lake")
        .replace("drusite-id:", "mood: 4\ndrusite-id:")
        + "\n- [ ] Buy bread\n";
    // Meanwhile, in the app, more is typed at the end of the same paragraph.
    f.type_into(page, " at dawn");
    f.write("Journal.md", &edited);
    let report = f.sync();
    assert_eq!(report.merged, 1);
    assert_eq!(
        f.texts(page),
        ["Walked slowly to the lake at dawn", "Buy bread"]
    );
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    assert_eq!(pages[0].properties[0].value, PropertyValue::Number(4.0));
    // The file now has both, and an ID for the new block.
    let back = f.read("Journal.md");
    assert!(
        back.contains("Walked slowly to the lake at dawn ^"),
        "{back}"
    );
    assert!(back.contains("- [ ] Buy bread ^"), "{back}");
    assert!(back.contains("mood: 4"));
    assert_eq!(f.sync(), super::Report::default());
}

#[test]
fn new_files_become_pages_where_their_folder_says() {
    let mut f = fixture();
    let projects = f.page(None, "Projects", "");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.write("Projects/Garden.md", "# Beds\n\nTomatoes by the wall.\n");
    f.write("Recipes/Bread.md", "Flour, water, salt.\n");
    let report = f.sync();
    assert_eq!(
        report.created, 2,
        "Garden and Bread (and a page for Recipes, their folder)"
    );
    let titles = f.titles();
    assert!(titles.contains(&("Garden".into(), Some("Projects".into()))));
    assert!(titles.contains(&("Recipes".into(), None)));
    assert!(titles.contains(&("Bread".into(), Some("Recipes".into()))));
    // Written back with IDs, and nothing more to do.
    assert!(f.read("Projects/Garden.md").contains("drusite-id:"));
    assert!(f.read("Recipes.md").contains("drusite-id:"));
    assert_eq!(f.sync(), super::Report::default());
    let _ = projects;
}

#[test]
fn deleting_a_file_moves_its_page_to_the_trash_and_restoring_brings_it_back() {
    let mut f = fixture();
    let page = f.page(None, "Scratch", "Throwaway");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    std::fs::remove_file(root.join("Scratch.md")).unwrap();
    assert_eq!(f.sync().trashed, 1);
    let Response::Trash { pages } = f.core.handle(Command::Trash).unwrap() else {
        panic!()
    };
    assert_eq!(pages[0].id, page);
    f.core.handle(Command::RestorePage { page }).unwrap();
    f.sync();
    assert!(f.read("Scratch.md").contains("Throwaway"));

    // Trashed in the app: the file goes.
    f.core.handle(Command::DeletePage { page }).unwrap();
    f.sync();
    assert!(!root.join("Scratch.md").exists());
}

#[test]
fn renames_and_moves_go_both_ways() {
    let mut f = fixture();
    let a = f.page(None, "Alpha", "a");
    f.page(None, "Beta", "b");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();

    // Renamed and moved under Beta in the folder.
    std::fs::create_dir_all(root.join("Beta")).unwrap();
    std::fs::rename(root.join("Alpha.md"), root.join("Beta/Gamma.md")).unwrap();
    f.sync();
    assert!(f.titles().contains(&("Gamma".into(), Some("Beta".into()))));
    assert_eq!(f.texts(a), ["a"]);

    // Renamed in the app: the file follows.
    f.core
        .handle(Command::RenamePage {
            page: a,
            title: "Delta".into(),
        })
        .unwrap();
    f.sync();
    assert!(root.join("Beta/Delta.md").exists());
    assert!(!root.join("Beta/Gamma.md").exists());
    assert_eq!(f.sync(), super::Report::default());
}

#[test]
fn links_between_pages_are_paths_in_files() {
    let mut f = fixture();
    let target = f.page(None, "Target page", "here");
    let from = f.page(None, "From", "");
    let Response::Opened { view } = f.core.handle(Command::OpenPage { page: from }).unwrap() else {
        panic!()
    };
    let block = view.blocks[0].id;
    f.core
        .handle(Command::Edit {
            page: from,
            edits: vec![
                Edit::InsertText {
                    block,
                    pos: 0,
                    text: "see it".into(),
                },
                Edit::Format {
                    block,
                    start: 4,
                    end: 6,
                    mark: drusite_model::Mark::Link {
                        href: format!("{}{target}", super::PAGE_LINK),
                    },
                    on: true,
                },
            ],
        })
        .unwrap();
    f.core.handle(Command::ClosePage { page: from }).unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    assert!(
        f.read("From.md").contains("see [it](<Target page.md>)"),
        "{}",
        f.read("From.md")
    );

    // A wikilink typed into a new file finds the page by title.
    f.write("Notes.md", "Read [[target page]] first.\n");
    f.sync();
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let notes = pages.iter().find(|p| p.title == "Notes").unwrap().id;
    let Response::Opened { view } = f.core.handle(Command::OpenPage { page: notes }).unwrap()
    else {
        panic!()
    };
    let link = view.blocks[0]
        .spans
        .iter()
        .find_map(|s| s.marks.link.clone())
        .unwrap();
    assert_eq!(link, format!("{}{target}", super::PAGE_LINK));
}

#[test]
fn attachments_are_files_beside_the_notes() {
    let mut f = fixture();
    let page = f.page(None, "Trip", "");
    let Response::Attachment { kind } = f
        .core
        .handle(Command::AddAttachment {
            name: "beach.png".into(),
            mime: "image/png".into(),
            data: STANDARD.encode(b"png bytes"),
        })
        .unwrap()
    else {
        panic!()
    };
    f.core.handle(Command::OpenPage { page }).unwrap();
    f.core
        .handle(Command::Edit {
            page,
            edits: vec![Edit::InsertBlock { after: None, kind }],
        })
        .unwrap();
    f.core.handle(Command::ClosePage { page }).unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let md = f.read("Trip.md");
    let blob = blake3::hash(b"png bytes").to_hex().to_string();
    let path = format!("_attachments/{}/beach.png", &blob[..16]);
    assert!(md.contains(&format!("![](<{path}>)")), "{md}");
    assert_eq!(std::fs::read(root.join(&path)).unwrap(), b"png bytes");

    // A picture dropped next to the notes and embedded becomes an attachment.
    f.write("cat.jpg", "jpeg bytes");
    f.write("Pets.md", "![[cat.jpg]]\n");
    f.sync();
    let cat = blake3::hash(b"jpeg bytes").to_hex().to_string();
    assert!(f.core.attachment(&cat).unwrap().is_some());
    assert!(
        f.read("Pets.md")
            .contains(&format!("_attachments/{}/cat.jpg", &cat[..16]))
    );
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let pets = pages.iter().find(|p| p.title == "Pets").unwrap().id;
    let Response::Opened { view } = f.core.handle(Command::OpenPage { page: pets }).unwrap() else {
        panic!()
    };
    assert!(
        matches!(&view.blocks[0].kind, BlockKind::Attachment { blob, mime, .. } if *blob == cat && mime == "image/jpeg")
    );
}

#[test]
fn a_folder_that_isnt_the_bridges_deletes_nothing() {
    let mut f = fixture();
    f.page(None, "Keep", "me");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    // Replaced by an empty folder (or a drive that didn't mount).
    std::fs::remove_dir_all(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    assert!(f.core.bridge_sync().is_err());
    assert_eq!(f.titles().len(), 1);
}

#[test]
fn a_copied_file_is_a_new_page() {
    let mut f = fixture();
    let page = f.page(None, "Original", "text");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    std::fs::copy(root.join("Original.md"), root.join("Copy.md")).unwrap();
    f.sync();
    let titles = f.titles();
    assert!(titles.contains(&("Original".into(), None)));
    assert!(titles.contains(&("Copy".into(), None)));
    assert_eq!(f.texts(page), ["text"]);
    assert_eq!(f.sync(), super::Report::default());
}

/// The watcher runs a round when a file changes and when a page does.
#[cfg(feature = "watch")]
#[test]
fn the_watcher_keeps_both_sides_in_step() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    let mut f = fixture();
    let page = f.page(None, "Live", "first");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let Fixture {
        core,
        folder,
        _data,
    } = f;
    let core = Arc::new(Mutex::new(core));
    let watch = super::watch::watch(Arc::clone(&core), |_: &_| {}).unwrap();
    let wait = |what: &str, check: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let file = folder.path().join("Live.md");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("first", "first, edited on disk");
    std::fs::write(&file, text).unwrap();
    let page_text = || {
        let mut c = core.lock().unwrap();
        let Response::Opened { view } = c.handle(Command::OpenPage { page }).unwrap() else {
            panic!()
        };
        c.handle(Command::ClosePage { page }).unwrap();
        view.blocks[0].text()
    };
    wait("the file's edit reaches the page", &|| {
        page_text() == "first, edited on disk"
    });

    {
        let mut c = core.lock().unwrap();
        let Response::Opened { view } = c.handle(Command::OpenPage { page }).unwrap() else {
            panic!()
        };
        c.handle(Command::Edit {
            page,
            edits: vec![Edit::InsertText {
                block: view.blocks[0].id,
                pos: 0,
                text: "App: ".into(),
            }],
        })
        .unwrap();
    }
    wait("the app's edit reaches the file", &|| {
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("App: first, edited on disk")
    });
    drop(watch);
}

/// Sets a file's modification time to two minutes ago: long since settled.
fn settled(file: &Path) {
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(then)
        .unwrap();
}

/// A program saving a file in place empties it, then writes it. A round in between must neither
/// read the empty file nor write the page over it: the program's text would go into a file no
/// longer in the folder. The file waits for a later round, and then both edits land.
#[test]
fn a_file_being_saved_in_place_waits_for_the_next_round() {
    use std::io::Write as _;
    // Anything the test changes counts as just changed.
    let settle = std::time::Duration::from_secs(60);
    let mut f = fixture();
    let page = f.page(None, "Live", "first");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = root.join("Live.md");
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("first", "Disk: first");
    // Edited in the app too, so the round has the page to write.
    f.type_into(page, " and the app");

    let mut saving = std::fs::File::options()
        .write(true)
        .truncate(true)
        .open(&file)
        .unwrap();
    let report = f.core.bridge_sync_settled(settle).unwrap();
    assert_eq!((report.waiting, report.merged, report.written), (1, 0, 0));
    saving.write_all(text.as_bytes()).unwrap();
    drop(saving);
    assert_eq!(f.core.bridge_sync_settled(settle).unwrap().waiting, 1);

    settled(&file);
    let report = f.core.bridge_sync_settled(settle).unwrap();
    assert_eq!((report.waiting, report.merged, report.written), (0, 1, 1));
    assert_eq!(f.texts(page), ["Disk: first and the app"]);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("Disk: first and the app")
    );
}

/// While a file waits, a page whose file is missing isn't taken for deleted: the waiting file
/// may be it, moved.
#[test]
fn nothing_is_trashed_while_a_file_waits() {
    let settle = std::time::Duration::from_secs(60);
    let mut f = fixture();
    let page = f.page(None, "Live", "first");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    // Saved under a new name, the old one removed.
    let text = std::fs::read_to_string(root.join("Live.md")).unwrap();
    std::fs::write(root.join("Moved.md"), text).unwrap();
    std::fs::remove_file(root.join("Live.md")).unwrap();

    let report = f.core.bridge_sync_settled(settle).unwrap();
    assert_eq!((report.waiting, report.trashed), (1, 0));
    assert_eq!(f.titles(), [("Live".into(), None)]);

    settled(&root.join("Moved.md"));
    let report = f.core.bridge_sync_settled(settle).unwrap();
    assert_eq!((report.waiting, report.trashed), (0, 0));
    assert_eq!(f.titles(), [("Moved".into(), None)]);
    assert_eq!(f.texts(page), ["first"]);
}

#[test]
fn a_database_is_a_folder_of_rows_whose_values_are_their_frontmatter() {
    use drusite_model::database::Value;
    let mut f = fixture();
    let Response::DatabaseCreated { page, schema } = f
        .core
        .handle(Command::CreateDatabase {
            parent: None,
            title: "Tasks".into(),
            inline: false,
            template: crate::database::Template::Tasks,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let db = page.id;
    let status = schema.property_named("Status").unwrap().clone();
    let done = status
        .options
        .iter()
        .find(|o| o.name == "Done")
        .unwrap()
        .id
        .clone();
    let due = schema.property_named("Due").unwrap().id.clone();
    let Response::PageCreated { page: row } = f
        .core
        .handle(Command::CreateRow {
            database: db,
            title: "Water the seedlings".into(),
            values: vec![crate::api::CellValue {
                property: due.clone(),
                value: Value::Date(drusite_model::database::DateValue {
                    start: drusite_model::database::DateTime::parse("2026-11-28").unwrap(),
                    end: None,
                }),
            }],
            after: None,
        })
        .unwrap()
    else {
        panic!()
    };
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = f.read("Tasks/Water the seedlings.md");
    assert!(file.contains("Status: Not started"), "{file}");
    assert!(file.contains("Due: 2026-11-28"), "{file}");
    let schema_file = f.read("Tasks.md");
    assert!(
        schema_file.contains("drusite-kind: database"),
        "{schema_file}"
    );
    assert!(schema_file.contains("drusite-schema:"), "{schema_file}");
    assert!(
        schema_file.contains("name: \"Status\"\n      type: status"),
        "{schema_file}"
    );

    // An edit in the file is a new value in the database.
    f.write(
        "Tasks/Water the seedlings.md",
        &file.replace("Status: Not started", "Status: Done"),
    );
    f.sync();
    let Response::RowCells {
        row: Some(cells), ..
    } = f
        .core
        .handle(Command::RowCells {
            row: row.id,
            clock: crate::database::Clock::utc(),
        })
        .unwrap()
    else {
        panic!()
    };
    let cell = cells
        .cells
        .iter()
        .find(|c| c.property == status.id)
        .unwrap();
    assert_eq!(cell.value, Some(Value::Status(done)));
    // ...and the schema didn't become a page property.
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    assert!(pages.iter().all(|p| p.properties.is_empty()), "{pages:?}");

    // A new file in the folder is a new row.
    f.write(
        "Tasks/Buy compost.md",
        "---\nStatus: In progress\n---\nTen bags.\n",
    );
    f.sync();
    let Response::View { result } = f
        .core
        .handle(Command::QueryView {
            database: db,
            view: None,
            clock: crate::database::Clock::utc(),
            adjust: None,
        })
        .unwrap()
    else {
        panic!()
    };
    let in_progress = result
        .groups
        .iter()
        .find(|g| g.label == "In progress")
        .unwrap();
    assert_eq!(
        in_progress
            .rows
            .iter()
            .map(|r| r.title.as_str())
            .collect::<Vec<_>>(),
        ["Buy compost"]
    );
}

#[test]
fn a_canvas_is_written_as_its_text_and_never_read_back() {
    use drusite_model::canvas::{Shape, ShapeEdit, ShapeKind};
    let mut f = fixture();
    let Response::PageCreated { page } = f
        .core
        .handle(Command::CreateCanvas {
            parent: None,
            title: "Board".into(),
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let frame = {
        let mut s = Shape::new(ShapeKind::Frame, [0.0, 0.0], [600.0, 400.0]);
        s.name = Some("Ideas".into());
        s
    };
    let mut inside = Shape::new(ShapeKind::Note, [20.0, 20.0], [200.0, 200.0]);
    inside.frame = Some(frame.id);
    inside.text = Some("In the frame".into());
    let mut outside = Shape::new(ShapeKind::Note, [-400.0, 0.0], [200.0, 200.0]);
    outside.text = Some("Loose note".into());
    f.core.handle(Command::OpenPage { page: page.id }).unwrap();
    f.core
        .handle(Command::EditCanvas {
            page: page.id,
            edits: [frame, inside, outside]
                .into_iter()
                .map(|s| ShapeEdit::Put { shape: Box::new(s) })
                .collect(),
        })
        .unwrap();
    f.core.handle(Command::ClosePage { page: page.id }).unwrap();
    let root = f.root().to_owned();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = root.join("Board.md");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("drusite-kind: canvas"), "{text}");
    let ideas = text.find("## Ideas").unwrap();
    let inner = text.find("In the frame").unwrap();
    let loose = text.find("Loose note").unwrap();
    assert!(ideas < inner && inner < loose, "{text}");

    // Edits to the file don't reach the canvas.
    std::fs::write(&file, text.replace("In the frame", "Changed on disk")).unwrap();
    f.core.bridge_sync().unwrap();
    let Response::Opened { view } = f.core.handle(Command::OpenPage { page: page.id }).unwrap()
    else {
        panic!()
    };
    assert!(
        view.shapes
            .iter()
            .any(|s| s.text.as_deref() == Some("In the frame"))
    );
}

#[test]
fn a_template_says_so_in_its_frontmatter_both_ways() {
    let mut f = fixture();
    let daily = f.page(None, "Daily", "What happened");
    let weekly = f.page(None, "Weekly", "This week");
    f.core
        .handle(Command::SetPageTemplate {
            page: daily,
            template: true,
        })
        .unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    assert!(f.read("Daily.md").contains("drusite-template: true"));
    assert!(!f.read("Weekly.md").contains("drusite-template"));

    // Marked and unmarked in the files, it changes in the app.
    let marked = f
        .read("Weekly.md")
        .replacen("---\n", "---\ndrusite-template: true\n", 1);
    f.write("Weekly.md", &marked);
    let unmarked = f.read("Daily.md").replace("drusite-template: true\n", "");
    f.write("Daily.md", &unmarked);
    f.sync();
    assert!(f.core.workspace.is_template(weekly).unwrap());
    assert!(!f.core.workspace.is_template(daily).unwrap());

    // A new file can be one too.
    f.write(
        "Monthly.md",
        "---\ndrusite-template: true\n---\n# Monthly\n\nGoals\n",
    );
    f.sync();
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let monthly = pages.iter().find(|p| p.title == "Monthly").unwrap();
    assert!(monthly.template);
}

impl Fixture {
    fn lock(&mut self, page: PageId, locked: bool) {
        self.core
            .handle(Command::SetPageLocked { page, locked })
            .unwrap();
    }

    /// A round whose problems are expected.
    fn sync_with_problems(&mut self) -> super::Report {
        self.core.bridge_sync().unwrap()
    }
}

/// A locked page can't be edited, from its file either, as in the app and for agents. The
/// file's edit isn't lost: the file stays as it is, each round says why it didn't come in, and
/// it comes in once the page is unlocked.
#[test]
fn a_locked_pages_file_waits_until_its_unlocked() {
    let mut f = fixture();
    let page = f.page(None, "Recipe", "Two cups of flour");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.lock(page, true);
    f.sync();

    let edited = f
        .read("Recipe.md")
        .replace("Two cups of flour", "Three cups of flour");
    f.write("Recipe.md", &edited);
    for _ in 0..2 {
        let report = f.sync_with_problems();
        assert_eq!(report.merged, 0);
        assert_eq!(report.trashed, 0);
        assert_eq!(report.written, 0);
        assert_eq!(
            report.problems,
            [
                "Recipe.md: \"Recipe\" is locked; unlock it in Drusite to bring this file's changes in"
            ]
        );
        assert_eq!(f.texts(page), ["Two cups of flour"]);
        assert_eq!(f.read("Recipe.md"), edited, "the file keeps its edit");
    }

    // Renamed or moved in the folder: the same.
    std::fs::create_dir_all(root.join("Kitchen")).unwrap();
    std::fs::rename(root.join("Recipe.md"), root.join("Kitchen/Bread.md")).unwrap();
    let report = f.sync_with_problems();
    assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
    assert!(f.titles().contains(&("Recipe".into(), None)));
    std::fs::rename(root.join("Kitchen/Bread.md"), root.join("Recipe.md")).unwrap();
    std::fs::remove_dir(root.join("Kitchen")).unwrap();

    f.lock(page, false);
    assert_eq!(f.sync().merged, 1);
    assert_eq!(f.texts(page), ["Three cups of flour"]);
    assert_eq!(f.sync(), super::Report::default());
}

/// Deleting a locked page's file doesn't move the page to the trash: the file is put back.
#[test]
fn deleting_a_locked_pages_file_puts_it_back() {
    let mut f = fixture();
    let page = f.page(None, "Keep", "Don't lose this");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.lock(page, true);
    f.sync();

    std::fs::remove_file(root.join("Keep.md")).unwrap();
    let report = f.sync_with_problems();
    assert_eq!(report.trashed, 0);
    assert_eq!(report.written, 1);
    assert_eq!(
        report.problems,
        ["Keep.md: \"Keep\" is locked, so its file is put back"]
    );
    assert!(f.read("Keep.md").contains("Don't lose this"));
    let Response::Trash { pages } = f.core.handle(Command::Trash).unwrap() else {
        panic!()
    };
    assert!(pages.is_empty());
    assert_eq!(f.sync(), super::Report::default());
}

/// No page can be added inside a locked page from the folder, but a locked database still takes
/// new rows: its lock keeps its properties and views, not its data.
#[test]
fn a_new_file_inside_a_locked_page_waits_but_a_locked_database_takes_rows() {
    let mut f = fixture();
    let projects = f.page(None, "Projects", "");
    let Response::DatabaseCreated { page: db, .. } = f
        .core
        .handle(Command::CreateDatabase {
            parent: None,
            title: "Tasks".into(),
            inline: false,
            template: crate::database::Template::Tasks,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.lock(projects, true);
    f.lock(db.id, true);
    f.sync();

    f.write("Projects/Garden.md", "Tomatoes by the wall.\n");
    f.write("Projects/Sheds/Tools.md", "A spade.\n");
    f.write("Tasks/Water the seedlings.md", "Every morning.\n");
    let report = f.sync_with_problems();
    assert_eq!(report.created, 1, "the row");
    let mut problems = report.problems.clone();
    problems.sort();
    assert_eq!(
        problems,
        [
            "Projects/Garden.md: \"Projects\" is locked; unlock it in Drusite to bring this file in",
            "Projects/Sheds/Tools.md: \"Projects\" is locked; unlock it in Drusite to bring this file in",
        ]
    );
    let titles = f.titles();
    assert!(titles.contains(&("Water the seedlings".into(), Some("Tasks".into()))));
    assert!(
        !titles
            .iter()
            .any(|(t, _)| t == "Garden" || t == "Sheds" || t == "Tools")
    );
    assert!(root.join("Projects/Garden.md").exists());

    f.lock(projects, false);
    assert_eq!(
        f.sync().created,
        2,
        "Garden and Tools (and a page for Sheds, their folder)"
    );
    assert!(
        f.titles()
            .contains(&("Garden".into(), Some("Projects".into())))
    );
    assert!(f.titles().contains(&("Tools".into(), Some("Sheds".into()))));
}

/// Turned off and on, the folder is compared with the pages, not put over them: pages changed or
/// deleted meanwhile stay so, a file changed meanwhile comes in beside its page's own changes, and
/// one that went missing brings nothing down with it.
#[test]
fn a_folder_turned_off_and_on_again_puts_nothing_old_over_anything_new() {
    let mut f = fixture();
    let page = f.page(None, "Page changed", "old");
    let file = f.page(None, "File changed", "old");
    let both = f.page(None, "Both changed", "old");
    let gone = f.page(None, "Deleted", "x");
    let lost = f.page(None, "File lost", "kept");
    let moved = f.page(None, "File moved", "old");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.core.set_bridge_folder(None).unwrap();

    f.type_into(page, " and new");
    f.type_into(both, " page");
    f.type_into(moved, " and new");
    f.core.handle(Command::DeletePage { page: gone }).unwrap();
    let text = f.read("File changed.md");
    f.write("File changed.md", &text.replace("old", "old and edited"));
    let text = f.read("Both changed.md");
    f.write("Both changed.md", &text.replace("old", "file old"));
    std::fs::remove_file(root.join("File lost.md")).unwrap();
    std::fs::rename(root.join("File moved.md"), root.join("Renamed.md")).unwrap();

    let report = f.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!((report.created, report.trashed), (0, 0), "{report:?}");
    f.sync();
    assert_eq!(f.texts(page), ["old and new"]);
    assert_eq!(f.texts(file), ["old and edited"]);
    assert_eq!(f.texts(both), ["file old page"]);
    assert_eq!(f.texts(moved), ["old and new"]);
    assert_eq!(f.texts(lost), ["kept"]);
    let titles: Vec<String> = f.titles().into_iter().map(|(t, _)| t).collect();
    assert!(!titles.contains(&"Deleted".to_owned()), "{titles:?}");
    assert!(titles.contains(&"Renamed".to_owned()), "{titles:?}");
    assert!(!root.join("Deleted.md").exists());
    assert!(f.read("File lost.md").contains("kept"));
    assert!(f.read("Page changed.md").contains("old and new"));
    assert_eq!(f.sync(), super::Report::default());
    // Git leaves the record out.
    assert_eq!(f.read(".drusite-record/.gitignore"), "*\n");
}

/// A folder of another workspace isn't taken without being told to, and once it is, the workspace
/// it was of leaves it alone.
#[test]
fn another_workspaces_folder_is_refused() {
    let mut a = fixture();
    a.page(None, "From A", "a");
    let root = a.root().to_path_buf();
    a.core.set_bridge_folder(Some(&root)).unwrap();
    let before = a.read(".drusite");

    let mut b = fixture();
    b.page(None, "From B", "b");
    let e = b.core.set_bridge_folder(Some(&root)).unwrap_err();
    assert_eq!(e.code, crate::api::ErrorCode::OtherWorkspace);
    assert_eq!(b.core.bridge_folder().unwrap(), None);
    assert_eq!(a.read(".drusite"), before);
    assert_eq!(b.titles().len(), 1);

    b.core.choose_bridge_folder(Some(&root), true).unwrap();
    let titles: Vec<String> = b.titles().into_iter().map(|(t, _)| t).collect();
    assert!(titles.contains(&"From A".to_owned()), "{titles:?}");
    let e = a.core.bridge_sync().unwrap_err();
    assert_eq!(e.code, crate::api::ErrorCode::OtherWorkspace);
    assert_eq!(a.titles(), [("From A".to_owned(), None)]);

    // A workspace with nothing in it yet takes one without asking: the folder is what's left.
    let mut new = fixture();
    new.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!(new.titles().len(), 2);
}

/// A merge Git couldn't finish waits for the person: its markers never become the page's text,
/// and its file isn't written over.
#[test]
fn a_file_with_conflict_markers_waits() {
    let mut f = fixture();
    let page = f.page(None, "Alpha", "one");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let clean = f.read("Alpha.md");
    let conflict = format!("{clean}\n<<<<<<< HEAD\nmine\n=======\ntheirs\n>>>>>>> other\n");
    f.write("Alpha.md", &conflict);
    let report = f.core.bridge_sync().unwrap();
    assert_eq!(report.problems.len(), 1, "{report:?}");
    assert!(report.problems[0].contains("Git"), "{report:?}");
    f.type_into(page, " two");
    f.core.bridge_sync().unwrap();
    assert_eq!(f.read("Alpha.md"), conflict);
    assert_eq!(f.texts(page), ["one two"]);

    // Finished: both sides are in.
    f.write("Alpha.md", &clean.replace("one", "merged one"));
    f.sync();
    assert_eq!(f.texts(page), ["merged one two"]);

    // The same marks in a code block are text.
    let code = "```\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> other\n```\n";
    f.write("How to merge.md", code);
    f.sync();
    assert!(f.titles().iter().any(|(t, _)| t == "How to merge"));
}

/// The folder is all that's left: a new, empty app that chooses it gets the databases with their
/// properties, options, views, relations and values, the journal as its journal, and links to
/// their pages.
#[test]
fn everything_a_folder_holds_comes_back_from_it_alone() {
    use drusite_model::database::{Layout, PropertyKind, StatusGroup, Value};
    let mut f = fixture();
    let root = f.root().to_path_buf();
    let files = [
        (
            "Alpha.md",
            "---\ndrusite-id: 01a2473b-d7c6-71b9-9d69-1be0a16cd901\n---\nSee [Zeta](Zeta.md) first.\n\nThen rest.\n",
        ),
        ("Zeta.md", "The end.\n"),
        (
            "Areas.md",
            "---\ndrusite-id: 01a2473b-d7c6-71b9-9d69-1be0a16cd902\ndrusite-kind: database\n---\n",
        ),
        ("Areas/Garden.md", "Green.\n"),
        (
            "Tasks.md",
            "---\ndrusite-id: 01a2473b-d7c6-71b9-9d69-1be0a16cd903\ndrusite-kind: database\n\
             drusite-schema:\n  properties:\n    - name: \"Task\"\n      type: title\n      id: \"title\"\n\
             \x20   - name: \"Status\"\n      type: status\n      id: \"st\"\n\
             \x20     options: [\"Someday\", \"Not started\", \"Done\"]\n      groups: [toDo, toDo, complete]\n\
             \x20   - name: \"Cost\"\n      type: number\n      id: \"co\"\n      format: euro\n\
             \x20   - name: \"Area\"\n      type: relation\n      id: \"ar\"\n\
             \x20     database: 01a2473b-d7c6-71b9-9d69-1be0a16cd902\n\
             \x20 views:\n    - name: \"All\"\n      layout: table\n    - name: \"Board\"\n      layout: board\n      group: \"Status\"\n---\n",
        ),
        (
            "Tasks/Water.md",
            "---\nStatus: Not started\nCost: 4\nArea: \"[[Garden]]\"\n---\nTwice.\n",
        ),
        (
            "Journal.md",
            "---\ndrusite-kind: database\ndrusite-schema:\n  properties:\n    - name: \"Date\"\n      type: date\n      id: \"date\"\n---\n",
        ),
        (
            "Journal/Sunday.md",
            "---\ndrusite-kind: journal\nDate: 2026-12-20\n---\nRain.\n",
        ),
    ];
    for (path, text) in files {
        f.write(path, text);
    }
    let report = f.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!(report.created, 8, "{report:?}");
    f.sync();
    let Response::Pages { pages } = f.core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let id = |title: &str| pages.iter().find(|p| p.title == title).unwrap().id;

    let schema = f.core.workspace.schema(id("Tasks")).unwrap();
    let status = schema.property_named("Status").unwrap();
    let options: Vec<_> = status
        .options
        .iter()
        .map(|o| (o.name.as_str(), o.group))
        .collect();
    assert_eq!(
        options,
        [
            ("Someday", Some(StatusGroup::ToDo)),
            ("Not started", Some(StatusGroup::ToDo)),
            ("Done", Some(StatusGroup::Complete)),
        ]
    );
    assert!(matches!(
        schema.property_named("Cost").unwrap().kind,
        PropertyKind::Number {
            format: drusite_model::database::NumberFormat::Euro
        }
    ));
    assert!(matches!(
        schema.property_named("Area").unwrap().kind,
        PropertyKind::Relation { database, .. } if database == id("Areas")
    ));
    assert_eq!(schema.property("title").unwrap().name, "Task");
    let views: Vec<_> = schema
        .views
        .iter()
        .map(|v| (v.name.as_str(), v.layout))
        .collect();
    assert_eq!(views, [("All", Layout::Table), ("Board", Layout::Board)]);
    assert_eq!(schema.views[1].group.as_ref().unwrap().property, status.id);
    let row = f.core.workspace.row(id("Water"), &schema).unwrap();
    assert_eq!(
        row.values.get("st"),
        Some(&Value::Status(status.options[1].id.clone()))
    );
    assert_eq!(row.values.get("co"), Some(&Value::Number(4.0)));
    assert_eq!(
        row.values.get("ar"),
        Some(&Value::Relation(vec![id("Garden")]))
    );
    assert!(
        pages
            .iter()
            .all(|p| p.title != "Water" || p.properties.is_empty())
    );
    // A database with no schema in its file still works.
    assert_eq!(f.core.workspace.schema(id("Areas")).unwrap().views.len(), 1);
    assert_eq!(
        f.core.settings().unwrap().journal_parent,
        Some(id("Journal"))
    );

    let (blocks, _) = f.core.bridge_page(id("Alpha")).unwrap();
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert!(
        format!("{blocks:?}").contains(&id("Zeta").to_string()),
        "{blocks:?}"
    );
    let file = f.read("Alpha.md");
    assert!(file.contains("[Zeta](<Zeta.md>)"), "{file}");
}

/// A database's file says enough of it to make it again: what's written reads back.
#[test]
fn a_databases_file_reads_back() {
    let mut f = fixture();
    f.core
        .handle(Command::CreateDatabase {
            parent: None,
            title: "Tasks".into(),
            inline: false,
            template: crate::database::Template::Tasks,
            placed: false,
        })
        .unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let shape = |core: &Core| {
        let db = core.workspace.pages().unwrap()[0].id;
        let s = core.workspace.schema(db).unwrap();
        let props: Vec<_> = s
            .properties
            .iter()
            .map(|p| {
                let options: Vec<_> = p
                    .options
                    .iter()
                    .map(|o| (o.name.clone(), o.group))
                    .collect();
                (p.id.clone(), p.name.clone(), p.kind.clone(), options)
            })
            .collect();
        let views: Vec<_> = s
            .views
            .iter()
            .map(|v| {
                let group = v.group.as_ref().map(|g| g.property.clone());
                (v.name.clone(), v.layout, group, v.date_property.clone())
            })
            .collect();
        (props, views)
    };
    let before = shape(&f.core);
    let mut new = fixture();
    new.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!(shape(&new.core), before);
}

/// Two workspaces with a folder each: a round of one leaves what's known of the other's files, so
/// changes that came while it was closed aren't undone by its files, even files of one name.
#[test]
fn each_workspace_keeps_its_own_folders_files() {
    let mut f = fixture();
    let a = f.page(None, "Same name", "a");
    let first = f.core.workspace.id();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    f.core
        .handle(Command::CreateWorkspace {
            name: "Other".into(),
            icon: String::new(),
            encrypted: false,
        })
        .unwrap();
    assert_ne!(f.core.workspace.id(), first);
    f.page(None, "Same name", "b");
    let other = tempfile::tempdir().unwrap();
    f.core.set_bridge_folder(Some(other.path())).unwrap();
    f.core.bridge_sync().unwrap();
    f.core
        .handle(Command::SwitchWorkspace { workspace: first })
        .unwrap();
    f.type_into(a, " newer");
    f.sync();
    assert_eq!(f.texts(a), ["a newer"]);
    assert!(f.read("Same name.md").contains("a newer"));
}

fn tag(f: &mut Fixture, page: PageId, tag: &str) {
    f.core
        .handle(Command::SetPageTag {
            page,
            tag: tag.into(),
            on: true,
        })
        .unwrap();
}

#[test]
fn tags_are_obsidians_in_the_file_both_ways() {
    let mut f = fixture();
    let bread = f.page(None, "Bread", "Flour");
    tag(&mut f, bread, "Recipes");
    tag(&mut f, bread, "weekend");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = f.read("Bread.md");
    assert!(file.contains("tags:\n  - Recipes\n  - weekend\n"), "{file}");

    // Changed in the file, while another goes on in the app.
    f.write("Bread.md", &file.replace("  - weekend\n", "  - slow\n"));
    tag(&mut f, bread, "winter");
    f.sync();
    assert_eq!(
        f.core.workspace.tags(bread).unwrap(),
        ["Recipes", "slow", "winter"]
    );
    f.sync();
    assert!(f.read("Bread.md").contains("  - winter\n"));

    // A new file, as Obsidian writes them in a line; and all of them taken out.
    f.write("Soup.md", "---\ntags: [recipes, '#hot']\n---\nLeeks\n");
    let none = f
        .read("Bread.md")
        .replace("tags:\n  - Recipes\n  - slow\n  - winter\n", "");
    f.write("Bread.md", &none);
    f.sync();
    assert!(f.core.workspace.tags(bread).unwrap().is_empty());
    let pages = f.core.workspace.pages().unwrap();
    let soup = pages.iter().find(|p| p.title == "Soup").unwrap();
    assert_eq!(f.core.workspace.tags(soup.id).unwrap(), ["hot", "recipes"]);
    assert!(soup.properties.is_empty());
}

/// A page's own properties of a database's types go to the file with their type and come back.
#[test]
fn typed_properties_go_both_ways() {
    use drusite_model::PropertyValue;
    use drusite_model::database::{FileRef, Value};
    let mut f = fixture();
    let bread = f.page(None, "Bread", "Flour");
    let set = |f: &mut Fixture, name: &str, value: PropertyValue| {
        f.core
            .handle(Command::SetProperty {
                page: bread,
                name: name.into(),
                value: Some(value),
            })
            .unwrap();
    };
    let typed = |kind: &str, value| {
        let kind = drusite_model::own::kind_named(kind).unwrap();
        PropertyValue::of(kind, value, vec![]).unwrap()
    };
    set(&mut f, "Status", typed("status", None));
    set(
        &mut f,
        "Scan",
        typed(
            "files",
            Some(Value::Files(vec![FileRef {
                name: "scan.pdf".into(),
                blob: Some("abc".into()),
                url: None,
            }])),
        ),
    );
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = f.read("Bread.md");
    assert!(
        file.contains("drusite-types:\n  Scan: files\n  Status: status\n"),
        "{file}"
    );
    // A status typed in the file is made; a link beside the uploaded file leaves that be.
    f.write(
        "Bread.md",
        &file.replace("Status: \"\"\n", "Status: Rising\n").replace(
            "  - scan.pdf\n",
            "  - scan.pdf\n  - https://a.example/b.pdf\n",
        ),
    );
    f.sync();
    let text = |f: &Fixture, name: &str| {
        let props = f.core.workspace.properties(bread).unwrap();
        props.into_iter().find(|p| p.name == name).unwrap().value
    };
    assert_eq!(text(&f, "Status").text(), "Rising");
    assert_eq!(text(&f, "Status").kind().name(), "status");
    let PropertyValue::Typed(scan) = text(&f, "Scan") else {
        panic!("still files")
    };
    let Some(Value::Files(files)) = scan.value else {
        panic!("still files")
    };
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].blob.as_deref(), Some("abc"));
    // Another page's file that says Status picks from the same options, whatever its case.
    f.write(
        "Soup.md",
        "---\nStatus: rising\ndrusite-types:\n  Status: status\n---\nLeeks\n",
    );
    f.sync();
    assert_eq!(
        f.core.workspace.own_options(bread, "Status").unwrap().len(),
        1
    );
    // Nothing changes by itself: the file says what the page does.
    let before = f.core.workspace.version();
    f.sync();
    assert_eq!(f.core.workspace.version(), before);
}

/// Many databases have a column called Tags: in a row's file that's what `tags` is.
#[test]
fn a_column_called_tags_keeps_its_name_in_the_file() {
    use drusite_model::database::{PropertyKind, Value};
    let mut f = fixture();
    let (db, _) = f
        .core
        .create_database(None, "Books", false, crate::database::Template::Empty)
        .unwrap();
    let mut column = f.core.workspace.schema(db.id).unwrap().properties[0].clone();
    column.id = "tags".into();
    column.name = "tags".into();
    column.kind = PropertyKind::Text;
    f.core.put_property(db.id, column, None).unwrap();
    let row = f.core.create_row(db.id, "Dune", vec![], None).unwrap();
    f.core
        .set_cell(row.id, "tags", Some(Value::Text("sand".into())))
        .unwrap();
    tag(&mut f, row.id, "favourite");
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let file = f.read("Books/Dune.md");
    assert!(
        file.contains("tags: sand\n") && file.contains("drusite-tags:\n  - favourite\n"),
        "{file}"
    );
    f.write(
        "Books/Dune.md",
        &file
            .replace("tags: sand\n", "tags: spice\n")
            .replace("- favourite\n", "- classic\n"),
    );
    f.write("Books/Emma.md", "---\ntags: england\n---\n");
    f.sync();
    assert_eq!(f.core.workspace.tags(row.id).unwrap(), ["classic"]);
    let pages = f.core.workspace.pages().unwrap();
    let emma = pages.iter().find(|p| p.title == "Emma").unwrap().id;
    assert!(f.core.workspace.tags(emma).unwrap().is_empty());
    let schema = f.core.workspace.schema(db.id).unwrap();
    for (row, want) in [(row.id, "spice"), (emma, "england")] {
        let values = f.core.workspace.row(row, &schema).unwrap().values;
        assert_eq!(values.get("tags"), Some(&Value::Text(want.into())));
    }
}

/// Brought in before pages had tags, or by an app from before: they become tags the next time
/// the workspace opens.
#[test]
fn an_obsidian_property_of_old_becomes_tags_on_opening() {
    let data = tempfile::tempdir().unwrap();
    let key = StoreKey::generate().unwrap();
    let open = || Core::open(data.path(), &key, Box::new(|_| {})).unwrap();
    let mut core = open();
    let Response::PageCreated { page } = core
        .handle(Command::CreatePage {
            parent: None,
            title: "Home".into(),
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    core.handle(Command::SetProperty {
        page: page.id,
        name: "tags".into(),
        value: Some(PropertyValue::Text("index, start".into())),
    })
    .unwrap();
    drop(core);
    let core = open();
    assert_eq!(core.workspace.tags(page.id).unwrap(), ["index", "start"]);
    assert!(core.workspace.properties(page.id).unwrap().is_empty());
}

/// Someone who can put files in the folder (it's in Git, or shared) puts links there: nothing
/// outside is read into a page or written over, and the other pages go on.
#[cfg(unix)]
#[test]
fn links_in_the_folder_are_not_followed() {
    use std::os::unix::fs::symlink;
    let mut f = fixture();
    let outside = tempfile::tempdir().unwrap();
    let key = outside.path().join("id_rsa");
    std::fs::write(&key, "secret key").unwrap();
    let plans = f.page(None, "Plans", "mine");
    f.page(Some(plans), "Inner", "inner text");
    let root = f.root().to_path_buf();
    symlink(outside.path(), root.join("Plans")).unwrap();
    // Where a write used to go first.
    symlink(&key, root.join(".Plans.md.drusite-tmp")).unwrap();
    let report = f.core.set_bridge_folder(Some(&root)).unwrap();
    assert!(
        report
            .problems
            .iter()
            .any(|p| p.starts_with("Plans/Inner.md")),
        "{:?}",
        report.problems
    );
    assert!(f.read("Plans.md").contains("mine"));

    symlink(&key, root.join("pic.png")).unwrap();
    f.write("Note.md", "![](pic.png)\n\n![](Plans/id_rsa)\n");
    f.core.bridge_sync().unwrap();
    let secret = blake3::hash(b"secret key").to_hex().to_string();
    assert!(f.core.attachment(&secret).unwrap().is_none());
    assert!(!root.join("_attachments").exists());
    assert_eq!(std::fs::read(&key).unwrap(), b"secret key");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 1);

    // The marker too: choosing the folder doesn't write through it.
    std::fs::remove_file(root.join(".drusite")).unwrap();
    symlink(&key, root.join(".drusite")).unwrap();
    assert!(f.core.bridge_sync().is_err());
    f.core.set_bridge_folder(Some(&root)).unwrap();
    assert_eq!(std::fs::read(&key).unwrap(), b"secret key");
}

/// An embed can't name a file this device keeps by a few of its ID's digits, nor one of another
/// workspace by any.
#[test]
fn an_embed_finds_only_this_workspaces_files_by_their_folder() {
    let mut f = fixture();
    let home = f.core.workspace_id();
    let kept = blake3::hash(b"kept elsewhere").to_hex().to_string();
    f.core
        .store
        .put_blob(&kept, b"kept elsewhere", true)
        .unwrap();
    f.core.create_workspace("Other", "").unwrap();
    let here = blake3::hash(b"kept here").to_hex().to_string();
    f.core.store.put_blob(&here, b"kept here", true).unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    let mut note = String::new();
    for (i, dir) in [&kept[..16], &kept, &kept[..2], &here[..2]]
        .iter()
        .enumerate()
    {
        let path = format!("_attachments/{dir}/{i}.txt");
        f.write(&path, "dummy");
        note.push_str(&format!("![]({path})\n\n"));
    }
    f.write("Note.md", &note);
    f.sync();
    f.sync();
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else {
                let bytes = std::fs::read(e.path()).unwrap();
                assert!(!bytes.starts_with(b"kept"), "{}", e.path().display());
            }
        }
    }
    // The one it wrote itself is still found, by the sixteen digits it writes.
    assert_eq!(
        f.core.store.blob_by_prefix(&here[..16]).unwrap(),
        Some(here)
    );
    assert_eq!(f.core.store.blob_by_prefix(&kept[..16]).unwrap(), None);
    f.core.switch_workspace(home).unwrap();
    assert_eq!(
        f.core.store.blob_by_prefix(&kept[..16]).unwrap(),
        Some(kept)
    );
}

/// An attachment block with an ID that isn't one, from another member's app: said, and the page
/// and the rest are written.
#[test]
fn a_block_with_a_broken_file_id_stops_nothing() {
    let mut f = fixture();
    let page = f.page(None, "Broken", "text");
    f.core
        .change_page(page, |p| {
            let kind = BlockKind::Attachment {
                blob: format!("{}é{}", "a".repeat(15), "b".repeat(47)),
                name: "x.png".into(),
                mime: "image/png".into(),
                size: 1,
                sealed: None,
            };
            p.insert_block_after(None, kind)?;
            Ok(())
        })
        .unwrap();
    f.page(None, "Fine", "also here");
    let root = f.root().to_path_buf();
    let report = f.core.set_bridge_folder(Some(&root)).unwrap();
    assert!(report.problems.iter().any(|p| p.contains("x.png")));
    assert!(f.read("Broken.md").contains("text"));
    assert!(f.read("Fine.md").contains("also here"));
}

/// A page the tree lists that belongs to another workspace on this device isn't written here, and
/// doesn't keep the others from being.
#[test]
fn another_workspaces_page_is_not_written_into_the_folder() {
    let mut f = fixture();
    let page = f.page(None, "Diary", "someone's words");
    f.core.create_workspace("Other", "").unwrap();
    f.page(None, "Fine", "also here");
    let entry = drusite_crdt::Page::create_same(page, &[]).unwrap();
    f.core
        .workspace
        .place_page(&entry, None, "Diary", drusite_model::PageKind::Page, &[])
        .unwrap();
    f.core.save_workspace().unwrap();
    let root = f.root().to_path_buf();
    f.core.set_bridge_folder(Some(&root)).unwrap();
    assert!(!root.join("Diary.md").exists());
    assert!(f.read("Fine.md").contains("also here"));
}
