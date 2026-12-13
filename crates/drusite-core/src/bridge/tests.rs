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
