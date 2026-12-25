// SPDX-License-Identifier: AGPL-3.0-or-later

//! Databases through the Core API: the tasks template, cells, formulas, rollups, two-way
//! relations, views; and importing a Notion export (a synthetic one, in Notion's own format).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use drusite_core::api::{CellValue, Command, Response};
use drusite_core::database::{Clock, Template, ViewResult};
use drusite_core::{Core, StoreKey};
use drusite_model::PageId;
use drusite_model::database::{
    DateTime, Filter, FilterCondition, FilterOp, FilterValue, Layout, PropertyDef, PropertyKind,
    RollupFunction, Schema, Value, ViewSort, short_id,
};

fn core(dir: &Path) -> Core {
    Core::open(dir, &StoreKey::from_bytes([7; 32]), Box::new(|_| {})).unwrap()
}

fn clock() -> Clock {
    Clock {
        now: DateTime::parse("2026-11-27T12:00").unwrap(),
        utc_offset: 0,
    }
}

fn schema(core: &mut Core, db: PageId) -> Schema {
    match core.handle(Command::Database { database: db }).unwrap() {
        Response::Database { schema } => schema,
        other => panic!("{other:?}"),
    }
}

fn view(core: &mut Core, db: PageId, view: Option<String>) -> ViewResult {
    match core
        .handle(Command::QueryView {
            database: db,
            view,
            clock: clock(),
            adjust: None,
        })
        .unwrap()
    {
        Response::View { result } => result,
        other => panic!("{other:?}"),
    }
}

fn put(core: &mut Core, db: PageId, p: PropertyDef, twin: Option<&str>) -> Schema {
    match core
        .handle(Command::PutProperty {
            database: db,
            property: p,
            twin_name: twin.map(str::to_owned),
        })
        .unwrap()
    {
        Response::Database { schema } => schema,
        other => panic!("{other:?}"),
    }
}

fn row(core: &mut Core, db: PageId, title: &str, values: Vec<CellValue>) -> PageId {
    match core
        .handle(Command::CreateRow {
            database: db,
            title: title.into(),
            values,
            after: None,
        })
        .unwrap()
    {
        Response::PageCreated { page } => page.id,
        other => panic!("{other:?}"),
    }
}

fn database(core: &mut Core, title: &str, template: Template) -> PageId {
    match core
        .handle(Command::CreateDatabase {
            parent: None,
            title: title.into(),
            inline: false,
            template,
            placed: false,
        })
        .unwrap()
    {
        Response::DatabaseCreated { page, .. } => page.id,
        other => panic!("{other:?}"),
    }
}

fn prop(name: &str, kind: PropertyKind) -> PropertyDef {
    PropertyDef {
        id: short_id(),
        name: name.into(),
        kind,
        options: Vec::new(),
        position: 10.0,
        description: None,
    }
}

fn cell_text(v: &ViewResult, row: PageId, prop: &str) -> String {
    let p = v.schema.property_named(prop).unwrap().id.clone();
    v.groups
        .iter()
        .flat_map(|g| &g.rows)
        .find(|r| r.id == row)
        .unwrap()
        .cells
        .iter()
        .find(|c| c.property == p)
        .map(|c| c.error.clone().unwrap_or_else(|| c.text.clone()))
        .unwrap()
}

#[test]
fn a_tasks_board_with_formulas_rollups_and_two_way_relations() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let s = schema(&mut core, tasks);
    assert_eq!(
        s.views.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(),
        ["Board", "All tasks", "Calendar"]
    );
    let status = s.property_named("Status").unwrap().clone();
    let priority = s.property_named("Priority").unwrap().clone();
    let done = status
        .options
        .iter()
        .find(|o| o.name == "Done")
        .unwrap()
        .id
        .clone();
    let high = priority.options[0].id.clone();

    let points = prop(
        "Points",
        PropertyKind::Number {
            format: Default::default(),
        },
    );
    put(&mut core, tasks, points.clone(), None);
    put(
        &mut core,
        tasks,
        prop(
            "Estimate",
            PropertyKind::Formula {
                expression: r#"prop("Points") * 2 + " hours""#.into(),
            },
        ),
        None,
    );
    // Notion refuses a formula that doesn't type-check, and so does Drusite.
    let bad = core.handle(Command::PutProperty {
        database: tasks,
        property: prop(
            "Bad",
            PropertyKind::Formula {
                expression: r#"lower(prop("Points"))"#.into(),
            },
        ),
        twin_name: None,
    });
    assert!(bad.is_err());

    let a = row(
        &mut core,
        tasks,
        "Sow seeds",
        vec![
            CellValue {
                property: points.id.clone(),
                value: Value::Number(3.0),
            },
            CellValue {
                property: priority.id.clone(),
                value: Value::Select(high.clone()),
            },
        ],
    );
    let b = row(&mut core, tasks, "Water", vec![]);
    core.handle(Command::SetCell {
        row: b,
        property: points.id.clone(),
        value: Some(Value::Number(5.0)),
    })
    .unwrap();

    // The board: Not started holds both new rows (a new row starts in the first to-do option).
    let board = view(&mut core, tasks, None);
    assert_eq!(board.view.layout, Layout::Board);
    let not_started = board
        .groups
        .iter()
        .find(|g| g.label == "Not started")
        .unwrap();
    assert_eq!(not_started.rows.len(), 2);
    assert_eq!(cell_text(&board, a, "Estimate"), "6 hours");
    // Drag "Water" to Done.
    let done_group = board.groups.iter().find(|g| g.label == "Done").unwrap();
    core.handle(Command::SetCell {
        row: b,
        property: status.id.clone(),
        value: done_group.value.clone(),
    })
    .unwrap();
    let board = view(&mut core, tasks, None);
    let done_rows: Vec<PageId> = board
        .groups
        .iter()
        .find(|g| g.key == done)
        .unwrap()
        .rows
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(done_rows, [b]);

    // A second database, related both ways, with a rollup over the relation.
    let projects = database(&mut core, "Projects", Template::Empty);
    let rel = prop(
        "Project",
        PropertyKind::Relation {
            database: projects,
            twin: None,
            mirror: false,
            single: false,
        },
    );
    let s = put(&mut core, tasks, rel.clone(), Some("Tasks"));
    assert!(matches!(
        s.property(&rel.id).unwrap().kind,
        PropertyKind::Relation { twin: Some(_), .. }
    ));
    let ps = schema(&mut core, projects);
    let far = ps.property_named("Tasks").unwrap().clone();
    let garden = row(&mut core, projects, "Garden", vec![]);
    // Link from the far side: the tasks get the project.
    core.handle(Command::SetCell {
        row: garden,
        property: far.id.clone(),
        value: Some(Value::Relation(vec![a, b])),
    })
    .unwrap();
    let t = view(&mut core, tasks, None);
    assert_eq!(cell_text(&t, a, "Project"), "Garden");
    put(
        &mut core,
        projects,
        prop(
            "Total points",
            PropertyKind::Rollup {
                relation: far.id.clone(),
                target: points.id.clone(),
                function: RollupFunction::Sum,
            },
        ),
        None,
    );
    put(
        &mut core,
        projects,
        prop(
            "Open",
            PropertyKind::Formula {
                expression: r#"prop("Tasks").filter(current.prop("Status") != "Done").length()"#
                    .into(),
            },
        ),
        None,
    );
    let p = view(&mut core, projects, None);
    assert_eq!(cell_text(&p, garden, "Total points"), "8");
    assert_eq!(cell_text(&p, garden, "Open"), "1");
    assert_eq!(cell_text(&p, garden, "Tasks"), "Sow seeds, Water");

    // Unlink from the near side; the far side follows.
    core.handle(Command::SetCell {
        row: b,
        property: rel.id.clone(),
        value: None,
    })
    .unwrap();
    let p = view(&mut core, projects, None);
    assert_eq!(cell_text(&p, garden, "Tasks"), "Sow seeds");
    assert_eq!(cell_text(&p, garden, "Total points"), "3");

    // A filtered, sorted view.
    let mut s = schema(&mut core, tasks);
    let mut v = s.views.remove(1);
    v.filter = Some(Filter::Condition(FilterCondition {
        property: points.id.clone(),
        op: FilterOp::Greater,
        value: Some(FilterValue::Number(1.0)),
    }));
    v.sorts = vec![ViewSort {
        property: points.id.clone(),
        descending: true,
    }];
    core.handle(Command::PutView {
        database: tasks,
        view: v.clone(),
    })
    .unwrap();
    let r = view(&mut core, tasks, Some(v.id));
    let order: Vec<PageId> = r.groups[0].rows.iter().map(|r| r.id).collect();
    assert_eq!(order, [b, a]);

    // Everything survives a restart.
    drop(core);
    let mut core = self::core(dir.path());
    let p = view(&mut core, projects, None);
    assert_eq!(cell_text(&p, garden, "Total points"), "3");
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/notion-export")
}

/// The synthetic export, zipped as Notion zips one (files under the zip's root).
fn fixture_zip() -> Vec<u8> {
    let root = fixture();
    let mut files = Vec::new();
    let mut dirs = vec![root.clone()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                dirs.push(e.path());
            } else {
                let rel = e
                    .path()
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.push((rel, std::fs::read(e.path()).unwrap()));
            }
        }
    }
    files.sort();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    // Notion wraps big exports as zips of part zips; check that path too.
    let inner = drusite_core::database::zip::write_zip(&refs, true);
    drusite_core::database::zip::write_zip(&[("Export-Part-1.zip", &inner)], false)
}

#[test]
fn a_notion_export_imports_with_its_board_relations_and_values() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let zip = dir.path().join("Export.zip");
    std::fs::write(&zip, fixture_zip()).unwrap();
    let report = match core
        .handle(Command::ImportNotion {
            path: zip.to_string_lossy().into_owned(),
        })
        .unwrap()
    {
        Response::NotionImported { report } => report,
        other => panic!("{other:?}"),
    };
    assert_eq!(report.databases, 2, "{report:?}");
    assert_eq!(report.rows, 7, "{report:?}");
    assert_eq!(report.attachments, 1, "{report:?}");
    assert!(report.unmapped.iter().any(|u| u.contains("no views")));

    let pages = match core.handle(Command::ListPages).unwrap() {
        Response::Pages { pages } => pages,
        other => panic!("{other:?}"),
    };
    let find = |t: &str| pages.iter().find(|p| p.title == t).unwrap().id;
    let tasks = find("Tasks");
    let projects = find("Projects");
    let s = schema(&mut core, tasks);
    let kind = |n: &str| s.property_named(n).unwrap().kind.clone();
    assert_eq!(kind("Status"), PropertyKind::Status);
    assert_eq!(kind("Tags"), PropertyKind::MultiSelect);
    assert_eq!(kind("Due"), PropertyKind::Date);
    assert_eq!(kind("Done?"), PropertyKind::Checkbox);
    assert_eq!(kind("Created"), PropertyKind::CreatedTime);
    assert!(matches!(kind("ID"), PropertyKind::UniqueId { .. }));
    assert!(
        matches!(kind("Project"), PropertyKind::Relation { database, .. } if database == projects)
    );

    // The board groups by Status.
    let board_id = s
        .views
        .iter()
        .find(|v| v.layout == Layout::Board)
        .unwrap()
        .id
        .clone();
    let board = view(&mut core, tasks, Some(board_id));
    let count = |label: &str| {
        board
            .groups
            .iter()
            .find(|g| g.label == label)
            .map_or(0, |g| g.rows.len())
    };
    assert_eq!(count("Done"), 1);
    assert_eq!(count("In progress"), 1);
    assert_eq!(count("Not started"), 3);
    let water = find("Water the seedlings");
    assert_eq!(cell_text(&board, water, "Due"), "November 21, 2026");
    assert_eq!(cell_text(&board, water, "Project"), "Garden app");

    // The two relations are one, two-way: Projects › Tasks mirrors Tasks › Project.
    let ps = schema(&mut core, projects);
    assert!(
        matches!(
            ps.property_named("Tasks").unwrap().kind,
            PropertyKind::Relation { mirror: true, .. }
        ) || matches!(
            s.property_named("Project").unwrap().kind,
            PropertyKind::Relation { mirror: true, .. }
        )
    );
    let p = view(&mut core, projects, None);
    let garden = find("Garden app");
    assert_eq!(
        cell_text(&p, garden, "Tasks"),
        "Water the seedlings, Write recipes, part one"
    );
    assert_eq!(cell_text(&p, garden, "Budget"), "$1,250.00");

    // Row pages keep their content, and links become links to pages.
    let view_ = match core.handle(Command::OpenPage { page: water }).unwrap() {
        Response::Opened { view } => view,
        other => panic!("{other:?}"),
    };
    let text: Vec<String> = view_
        .blocks
        .iter()
        .map(drusite_model::Block::text)
        .collect();
    assert_eq!(
        text,
        ["Twice a day while it is warm.", "Morning", "Evening"]
    );
    // The top page shows both databases inline, and the image.
    let top = find("Team space");
    let view_ = match core.handle(Command::OpenPage { page: top }).unwrap() {
        Response::Opened { view } => view,
        other => panic!("{other:?}"),
    };
    let dbs = view_
        .blocks
        .iter()
        .filter(|b| matches!(b.kind, drusite_model::BlockKind::Database { .. }))
        .count();
    assert_eq!(dbs, 2);
    assert!(
        view_
            .blocks
            .iter()
            .any(|b| matches!(b.kind, drusite_model::BlockKind::Attachment { .. }))
    );
    assert!(
        view_
            .blocks
            .iter()
            .any(|b| matches!(b.kind, drusite_model::BlockKind::Callout { .. }))
    );
    assert!(view_.blocks.iter().any(|b| b.spans.iter().any(|s| {
        s.marks
            .link
            .as_deref()
            .is_some_and(|l| l.starts_with("drusite:page/"))
    })));
}

#[test]
fn the_unzipped_folder_imports_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let report = match core
        .handle(Command::ImportNotion {
            path: fixture().to_string_lossy().into_owned(),
        })
        .unwrap()
    {
        Response::NotionImported { report } => report,
        other => panic!("{other:?}"),
    };
    assert_eq!((report.databases, report.rows), (2, 7));
}

/// A real export from Notion, when `DRUSITE_NOTION_EXPORT` names one (never committed: real
/// exports hold someone's notes). Prints what came in.
#[test]
fn a_real_notion_export_imports_when_given() {
    let Ok(path) = std::env::var("DRUSITE_NOTION_EXPORT") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let report = match core.handle(Command::ImportNotion { path }).unwrap() {
        Response::NotionImported { report } => report,
        other => panic!("{other:?}"),
    };
    println!("{report:#?}");
    assert!(report.databases + report.pages > 1);
    let pages = match core.handle(Command::ListPages).unwrap() {
        Response::Pages { pages } => pages,
        other => panic!("{other:?}"),
    };
    for p in pages
        .iter()
        .filter(|p| p.kind == drusite_model::PageKind::Database)
    {
        let s = schema(&mut core, p.id);
        println!(
            "{}: {:?}",
            p.title,
            s.properties
                .iter()
                .map(|p| (p.name.clone(), p.kind.name()))
                .collect::<Vec<_>>()
        );
        for g in view(&mut core, p.id, None).groups {
            for r in g.rows {
                println!(
                    "  {} | {}",
                    r.title,
                    r.cells
                        .iter()
                        .map(|c| c.text.clone())
                        .collect::<Vec<_>>()
                        .join(" | ")
                );
            }
        }
    }
}

#[test]
fn search_finds_rows_by_their_values() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let s = schema(&mut core, tasks);
    let priority = s.property_named("Priority").unwrap().clone();
    let urgent = priority.options[0].id.clone();
    let row = row(
        &mut core,
        tasks,
        "Repot the fern",
        vec![CellValue {
            property: priority.id.clone(),
            value: Value::Select(urgent),
        }],
    );
    let hits = |core: &mut Core, q: &str| match core
        .handle(Command::Search {
            query: q.into(),
            tags: Vec::new(),
            limit: 10,
        })
        .unwrap()
    {
        Response::SearchResults { hits } => hits,
        other => panic!("{other:?}"),
    };
    let found = hits(&mut core, "high");
    assert_eq!(found.iter().map(|h| h.page).collect::<Vec<_>>(), [row]);
    let text: String = found[0].snippet.iter().map(|p| p.text.clone()).collect();
    assert!(text.contains("Priority: High"), "{text}");
    // A changed value is found by its new name.
    let low = priority.options[2].id.clone();
    core.handle(Command::SetCell {
        row,
        property: priority.id,
        value: Some(Value::Select(low)),
    })
    .unwrap();
    assert!(hits(&mut core, "high").is_empty());
    assert_eq!(hits(&mut core, "low").len(), 1);
}

/// Each row's ID as the database's first view shows it, in `rows`' order.
fn shown_ids(core: &mut Core, db: PageId, rows: &[PageId]) -> Vec<String> {
    let v = view(core, db, None);
    rows.iter().map(|r| cell_text(&v, *r, "ID")).collect()
}

#[test]
fn an_id_property_added_later_numbers_the_rows_already_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let rows: Vec<PageId> = ["Sow", "Water", "Weed", "Harvest"]
        .iter()
        .map(|t| row(&mut core, tasks, t, Vec::new()))
        .collect();
    // One in the trash is numbered too, so it keeps its place in the count when it's back.
    core.handle(Command::DeletePage { page: rows[2] }).unwrap();

    let id = prop(
        "ID",
        PropertyKind::UniqueId {
            prefix: Some("DRU".into()),
        },
    );
    put(&mut core, tasks, id, None);
    let live = [rows[0], rows[1], rows[3]];
    assert_eq!(
        shown_ids(&mut core, tasks, &live),
        ["DRU-1", "DRU-2", "DRU-4"]
    );
    // New rows count on from the last; the trash's row comes back with its own number.
    let new = row(&mut core, tasks, "Compost", Vec::new());
    core.handle(Command::RestorePage { page: rows[2] }).unwrap();
    assert_eq!(
        shown_ids(&mut core, tasks, &[rows[2], new]),
        ["DRU-3", "DRU-5"]
    );

    // A property changed to an ID numbers the rows too.
    let points = prop(
        "Points",
        PropertyKind::Number {
            format: Default::default(),
        },
    );
    put(&mut core, tasks, points.clone(), None);
    let mut retyped = points;
    retyped.kind = PropertyKind::UniqueId { prefix: None };
    put(&mut core, tasks, retyped, None);
    let v = view(&mut core, tasks, None);
    let mut all = rows.clone();
    all.push(new);
    let got: Vec<String> = all.iter().map(|r| cell_text(&v, *r, "Points")).collect();
    assert_eq!(got, ["1", "2", "3", "4", "5"]);
}

#[test]
fn a_database_whose_older_rows_have_no_id_fills_them_in_when_shown() {
    // As a board whose ID property came before rows already there were numbered: the newest
    // three have 1 to 3 and the older ones are empty.
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let rows: Vec<PageId> = (0..8)
        .map(|i| row(&mut core, tasks, &format!("Task {i}"), Vec::new()))
        .collect();
    let id = prop(
        "ID",
        PropertyKind::UniqueId {
            prefix: Some("DRU".into()),
        },
    );
    put(&mut core, tasks, id.clone(), None);
    for (r, n) in rows.iter().zip(0u32..) {
        core.handle(Command::SetCell {
            row: *r,
            property: id.id.clone(),
            value: (n >= 5).then(|| Value::UniqueId(n - 4)),
        })
        .unwrap();
    }
    // Shown, every row has one: the numbered rows keep theirs, the others count on from the
    // highest, oldest first.
    assert_eq!(
        shown_ids(&mut core, tasks, &rows),
        [
            "DRU-4", "DRU-5", "DRU-6", "DRU-7", "DRU-8", "DRU-1", "DRU-2", "DRU-3"
        ]
    );
    // They're kept, not made up each time: a new row counts on after them.
    let new = row(&mut core, tasks, "Next", Vec::new());
    assert_eq!(shown_ids(&mut core, tasks, &[new]), ["DRU-9"]);
}

// ---- Views: the cases both cores answer alike ----
//
// `crates/drusite-db/tests/view-cases.json` holds tables of rows and, for each, views with the
// rows or groups they must show. This runs them on the Rust core, through the same commands the
// app sends; `ui/src/core/database.test.ts` runs them on the in-memory core. A filter, sort or
// group that one core answers differently from the other fails one of the two.

use serde_json::{Value as Json, json};

fn send(core: &mut Core, command: Json) -> Json {
    let command: Command =
        serde_json::from_value(command.clone()).unwrap_or_else(|e| panic!("{e}: {command}"));
    serde_json::to_value(core.handle(command).unwrap()).unwrap()
}

/// Whether two JSON values are the same, a number being its value however it's written (the
/// core writes `3.0` where the cases write `3`).
fn same(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        (Json::Array(x), Json::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        (Json::Object(x), Json::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, a)| y.get(k).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

fn titles(group: &Json) -> Vec<String> {
    group["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].as_str().unwrap().to_owned())
        .collect()
}

/// Builds one table of the cases and runs its views, answering what went wrong.
fn run_view_cases(table: &Json) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let name = table["name"].as_str().unwrap();
    let made = send(
        &mut core,
        json!({"type": "createDatabase", "parent": null, "title": name, "inline": false, "template": "empty", "placed": false}),
    );
    let db = made["page"]["id"].clone();
    let mut names: Vec<(String, String)> = vec![("@db".into(), db.as_str().unwrap().into())];
    for row in table["rows"].as_array().unwrap() {
        let made = send(
            &mut core,
            json!({"type": "createRow", "database": db, "title": row["title"], "values": [], "after": null}),
        );
        names.push((
            format!("@row:{}", row["title"].as_str().unwrap()),
            made["page"]["id"].as_str().unwrap().into(),
        ));
        // A row's ID holds when it was made, to the millisecond: no two in the same one.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The cases name the database and its rows; here they get their IDs.
    let named = |v: &Json| -> Json {
        let mut text = v.to_string();
        for (name, id) in &names {
            text = text.replace(&format!("\"{name}\""), &format!("\"{id}\""));
        }
        serde_json::from_str(&text).unwrap()
    };
    for p in table["properties"].as_array().unwrap() {
        send(
            &mut core,
            json!({"type": "putProperty", "database": db, "property": named(p), "twinName": null}),
        );
    }
    for (row, (_, id)) in table["rows"].as_array().unwrap().iter().zip(&names[1..]) {
        for (property, value) in row["values"].as_object().unwrap() {
            send(
                &mut core,
                json!({"type": "setCell", "row": id, "property": property, "value": named(value)}),
            );
        }
    }
    // The properties as they end up, once the rows have their values.
    for p in table
        .get("then")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        send(
            &mut core,
            json!({"type": "putProperty", "database": db, "property": named(p), "twinName": null}),
        );
    }
    // Cells set after that, in the order given.
    for edit in table
        .get("edits")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
    {
        let row = named(&json!(format!("@row:{}", edit["row"].as_str().unwrap())));
        send(
            &mut core,
            json!({"type": "setCell", "row": row, "property": edit["property"], "value": named(&edit["value"])}),
        );
    }
    let schema = send(&mut core, json!({"type": "database", "database": db}));
    let base = schema["schema"]["views"][0].clone();
    let mut wrong = Vec::new();
    for case in table["cases"].as_array().unwrap() {
        let what = format!("{name}: {}", case["name"].as_str().unwrap());
        let mut view = base.clone();
        view["filter"] = named(&case["filter"]);
        view["sorts"] = case.get("sorts").cloned().unwrap_or_else(|| json!([]));
        view["group"] = case["group"].clone();
        view["layout"] = case
            .get("layout")
            .cloned()
            .unwrap_or_else(|| json!("table"));
        send(
            &mut core,
            json!({"type": "putView", "database": db, "view": view}),
        );
        let week_start = case.get("weekStart").cloned().unwrap_or_else(|| json!(1));
        send(
            &mut core,
            json!({"type": "setSetting", "setting": {"type": "weekStart", "value": week_start}}),
        );
        let today = case.get("today").unwrap_or(&table["today"]);
        let now = if today == "now" {
            json!(drusite_core::database::compute::utc_now().to_string())
        } else {
            today.clone()
        };
        let answer = send(
            &mut core,
            json!({"type": "queryView", "database": db, "view": view["id"], "clock": {"now": now, "utcOffset": 0}}),
        );
        let result = &answer["result"];
        let groups = result["groups"].as_array().unwrap();
        if let Some(rows) = case.get("rows") {
            let got: Vec<String> = groups.iter().flat_map(titles).collect();
            if json!(got) != *rows {
                wrong.push(format!("{what}: rows {got:?}, not {rows}"));
            }
        }
        if let Some(want) = case.get("groups").and_then(Json::as_array) {
            let got: Vec<String> = groups
                .iter()
                .map(|g| format!("{} {:?}", g["label"], titles(g)))
                .collect();
            if want.len() != groups.len() {
                wrong.push(format!(
                    "{what}: groups {got:?}, not {} of them",
                    want.len()
                ));
                continue;
            }
            for (w, g) in want.iter().zip(groups) {
                let w = named(w);
                // A group is held to everything the case says of it.
                let mut ok = json!(titles(g)) == w["rows"];
                for field in ["key", "label", "value", "hidden"] {
                    ok &= w.get(field).is_none_or(|x| same(x, &g[field]));
                }
                if !ok {
                    wrong.push(format!("{what}: group {g:#}, not {w}", g = json!({"key": g["key"], "label": g["label"], "value": g["value"], "hidden": g["hidden"], "rows": titles(g)})));
                }
            }
        }
        for count in ["shown", "total"] {
            if case.get(count).is_some_and(|n| *n != result[count]) {
                wrong.push(format!(
                    "{what}: {count} {}, not {}",
                    result[count], case[count]
                ));
            }
        }
    }
    wrong
}

#[test]
fn views_answer_the_shared_cases() {
    let cases: Json =
        serde_json::from_str(include_str!("../../drusite-db/tests/view-cases.json")).unwrap();
    let wrong: Vec<String> = cases["tables"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(run_view_cases)
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_row_is_duplicated_with_its_values_and_content() {
    use drusite_core::api::Edit;
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let s = put(
        &mut core,
        tasks,
        prop("ID", PropertyKind::UniqueId { prefix: None }),
        None,
    );
    let priority = s.property_named("Priority").unwrap().clone();
    let high = priority.options[0].id.clone();
    let first = row(
        &mut core,
        tasks,
        "Repot the fern",
        vec![CellValue {
            property: priority.id.clone(),
            value: Value::Select(high.clone()),
        }],
    );
    let last = row(&mut core, tasks, "Water", Vec::new());
    // Something on its page.
    let Response::Opened { view: opened } = core.handle(Command::OpenPage { page: first }).unwrap()
    else {
        panic!()
    };
    core.handle(Command::Edit {
        page: first,
        edits: vec![Edit::InsertText {
            block: opened.blocks[0].id,
            pos: 0,
            text: "Use the big pot".into(),
        }],
    })
    .unwrap();
    core.handle(Command::ClosePage { page: first }).unwrap();

    let Response::PageCreated { page: copy } =
        core.handle(Command::DuplicateRow { row: first }).unwrap()
    else {
        panic!()
    };
    assert_eq!(copy.title, "Repot the fern (copy)");
    // Right after the row it copies, before the one that came next.
    let all = view(&mut core, tasks, Some(s.views[1].id.clone()));
    let rows: Vec<_> = all.groups.iter().flat_map(|g| &g.rows).collect();
    assert_eq!(
        rows.iter().map(|r| r.id).collect::<Vec<_>>(),
        [first, copy.id, last]
    );
    // Its values, but a number of its own.
    let cell = |row: PageId, property: &str| {
        rows.iter()
            .find(|r| r.id == row)
            .unwrap()
            .cells
            .iter()
            .find(|c| c.property == property)
            .unwrap()
            .clone()
    };
    assert_eq!(cell(copy.id, &priority.id).value, Some(Value::Select(high)));
    let id = s.property_named("ID").unwrap().id.clone();
    assert_eq!(cell(first, &id).value, Some(Value::UniqueId(1)));
    assert_eq!(cell(copy.id, &id).value, Some(Value::UniqueId(3)));
    // And what was on its page.
    let Response::Opened { view: page } = core.handle(Command::OpenPage { page: copy.id }).unwrap()
    else {
        panic!()
    };
    assert_eq!(page.blocks[0].text(), "Use the big pot");
}

fn rows_of(core: &mut Core, db: PageId) -> Vec<(PageId, String)> {
    view(core, db, None)
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .map(|r| (r.id, r.title.clone()))
        .collect()
}

fn duplicate(core: &mut Core, row: PageId) -> Result<PageId, drusite_core::api::ApiError> {
    match core.handle(Command::DuplicateRow { row })? {
        Response::PageCreated { page } => Ok(page.id),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_row_holding_a_deleted_option_is_copied_without_it_and_nothing_is_left_half_made() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let tasks = database(&mut core, "Tasks", Template::Tasks);
    let s = schema(&mut core, tasks);
    let mut priority = s.property_named("Priority").unwrap().clone();
    let high = priority.options[0].id.clone();
    let fern = row(
        &mut core,
        tasks,
        "Fern",
        vec![CellValue {
            property: priority.id.clone(),
            value: Value::Select(high.clone()),
        }],
    );
    // High goes; the row still holds it, unseen.
    priority.options.retain(|o| o.id != high);
    put(&mut core, tasks, priority.clone(), None);

    let copy = duplicate(&mut core, fern).unwrap();
    let rows = rows_of(&mut core, tasks);
    assert_eq!(
        rows.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        ["Fern", "Fern (copy)"]
    );
    let v = view(&mut core, tasks, None);
    assert_eq!(cell_text(&v, copy, "Priority"), "");

    // A row whose value is refused isn't made at all.
    let refused = core.handle(Command::CreateRow {
        database: tasks,
        title: "Nope".into(),
        values: vec![CellValue {
            property: priority.id.clone(),
            value: Value::Select(high),
        }],
        after: None,
    });
    assert!(refused.is_err());
    assert_eq!(rows_of(&mut core, tasks).len(), 2);
    let Response::Pages { pages } = core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    assert!(!pages.iter().any(|p| p.title == "Nope"));
}

#[test]
fn a_copy_lands_right_after_its_row_with_rows_above_it_in_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let db = database(&mut core, "Plants", Template::Empty);
    let ids: Vec<PageId> = ["A", "B", "C", "D"]
        .into_iter()
        .map(|t| row(&mut core, db, t, Vec::new()))
        .collect();
    core.handle(Command::DeletePage { page: ids[0] }).unwrap();
    core.handle(Command::DeletePage { page: ids[1] }).unwrap();
    duplicate(&mut core, ids[2]).unwrap();
    let titles: Vec<String> = rows_of(&mut core, db).into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["C", "C (copy)", "D"]);
}

#[test]
fn a_row_dragged_among_rows_lands_where_dropped_with_rows_above_in_the_trash() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let db = database(&mut core, "Plants", Template::Empty);
    let ids: Vec<PageId> = ["A", "B", "C", "D", "E"]
        .into_iter()
        .map(|t| row(&mut core, db, t, Vec::new()))
        .collect();
    core.handle(Command::DeletePage { page: ids[0] }).unwrap();
    core.handle(Command::DeletePage { page: ids[1] }).unwrap();
    // Shown: C D E. E dropped before D is index 1 among the shown rows other than E.
    core.handle(Command::MovePage {
        page: ids[4],
        parent: Some(db),
        index: 1,
    })
    .unwrap();
    let titles: Vec<String> = rows_of(&mut core, db).into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["C", "E", "D"]);
    // First, and last.
    core.handle(Command::MovePage {
        page: ids[3],
        parent: Some(db),
        index: 0,
    })
    .unwrap();
    core.handle(Command::MovePage {
        page: ids[2],
        parent: Some(db),
        index: 2,
    })
    .unwrap();
    let titles: Vec<String> = rows_of(&mut core, db).into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["D", "E", "C"]);
}

#[test]
fn a_copy_keeps_the_links_a_two_way_relation_holds_on_the_other_side() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let projects = database(&mut core, "Projects", Template::Empty);
    let tasks = database(&mut core, "Tasks", Template::Empty);
    let s = put(
        &mut core,
        projects,
        prop(
            "Tasks",
            PropertyKind::Relation {
                database: tasks,
                twin: None,
                mirror: false,
                single: false,
            },
        ),
        Some("Project"),
    );
    let tasks_prop = s.property_named("Tasks").unwrap().id.clone();
    let task = row(&mut core, tasks, "Task", Vec::new());
    let proj = row(
        &mut core,
        projects,
        "Proj",
        vec![CellValue {
            property: tasks_prop,
            value: Value::Relation(vec![task]),
        }],
    );
    let copy = duplicate(&mut core, task).unwrap();
    let v = view(&mut core, tasks, None);
    assert_eq!(cell_text(&v, task, "Project"), "Proj");
    assert_eq!(cell_text(&v, copy, "Project"), "Proj");
    // The project lists both.
    let v = view(&mut core, projects, None);
    assert_eq!(cell_text(&v, proj, "Tasks"), "Task, Task (copy)");
}

#[test]
fn a_copy_gets_its_own_inline_database_and_canvas() {
    use drusite_core::api::Edit;
    use drusite_model::BlockKind;
    use drusite_model::canvas::{Shape, ShapeEdit, ShapeKind};
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let db = database(&mut core, "Specs", Template::Empty);
    let spec = row(&mut core, db, "Spec", Vec::new());
    let Response::DatabaseCreated { page: inner, .. } = core
        .handle(Command::CreateDatabase {
            parent: Some(spec),
            title: "Parts".into(),
            inline: true,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let bolt = row(&mut core, inner.id, "Bolt", Vec::new());
    let Response::PageCreated { page: canvas } = core
        .handle(Command::CreateCanvas {
            parent: Some(spec),
            title: "Sketch".into(),
            placed: true,
        })
        .unwrap()
    else {
        panic!()
    };
    core.handle(Command::OpenPage { page: canvas.id }).unwrap();
    let mut note = Shape::new(ShapeKind::Note, [0.0, 0.0], [100.0, 100.0]);
    note.text = Some("Torque".into());
    core.handle(Command::EditCanvas {
        page: canvas.id,
        edits: vec![ShapeEdit::Put {
            shape: Box::new(note),
        }],
    })
    .unwrap();
    core.handle(Command::ClosePage { page: canvas.id }).unwrap();
    let Response::Opened { view: opened } = core.handle(Command::OpenPage { page: spec }).unwrap()
    else {
        panic!()
    };
    core.handle(Command::Edit {
        page: spec,
        edits: vec![Edit::InsertBlock {
            after: opened.blocks.last().map(|b| b.id),
            kind: BlockKind::Canvas {
                canvas: canvas.id,
                frame: None,
                height: 300,
            },
        }],
    })
    .unwrap();
    core.handle(Command::ClosePage { page: spec }).unwrap();

    let copy = duplicate(&mut core, spec).unwrap();
    let Response::Opened { view: page } = core.handle(Command::OpenPage { page: copy }).unwrap()
    else {
        panic!()
    };
    let shown: Vec<PageId> = page
        .blocks
        .iter()
        .filter_map(|b| match b.kind {
            BlockKind::Database { database, .. } => Some(database),
            BlockKind::Canvas { canvas, .. } => Some(canvas),
            _ => None,
        })
        .collect();
    assert_eq!(shown.len(), 2, "{:?}", page.blocks);
    let Response::Pages { pages } = core.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    for p in &shown {
        assert!(
            *p != inner.id && *p != canvas.id,
            "the copy shows the original's"
        );
        let info = pages.iter().find(|i| i.id == *p).unwrap();
        assert_eq!(info.parent, Some(copy));
    }
    // The database's rows came too, and editing the copy's leaves the original's alone.
    let copied_rows = rows_of(&mut core, shown[0]);
    assert_eq!(
        copied_rows
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>(),
        ["Bolt"]
    );
    assert_ne!(copied_rows[0].0, bolt);
    row(&mut core, shown[0], "Nut", Vec::new());
    assert_eq!(rows_of(&mut core, inner.id).len(), 1);
    // And the canvas's shapes, with their text.
    let Response::Opened { view: sketch } =
        core.handle(Command::OpenPage { page: shown[1] }).unwrap()
    else {
        panic!()
    };
    assert_eq!(sketch.shapes.len(), 1);
    assert_eq!(sketch.shapes[0].text.as_deref(), Some("Torque"));
}

#[test]
fn an_adjusted_query_filters_and_sorts_without_saving_the_view() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let db = database(&mut core, "Scores", Template::Empty);
    let points = prop(
        "Points",
        PropertyKind::Number {
            format: Default::default(),
        },
    );
    put(&mut core, db, points.clone(), None);
    let at = |n: f64| {
        vec![CellValue {
            property: points.id.clone(),
            value: Value::Number(n),
        }]
    };
    let one = row(&mut core, db, "One", at(1.0));
    let three = row(&mut core, db, "Three", at(3.0));
    let two = row(&mut core, db, "Two", at(2.0));
    let before = schema(&mut core, db);

    let adjust = drusite_core::api::ViewAdjust {
        filter: Some(Filter::Condition(FilterCondition {
            property: points.id.clone(),
            op: FilterOp::Greater,
            value: Some(FilterValue::Number(1.0)),
        })),
        sorts: vec![ViewSort {
            property: points.id.clone(),
            descending: true,
        }],
    };
    let Response::View { result } = core
        .handle(Command::QueryView {
            database: db,
            view: None,
            clock: clock(),
            adjust: Some(adjust.clone()),
        })
        .unwrap()
    else {
        panic!()
    };
    let shown: Vec<PageId> = result
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .map(|r| r.id)
        .collect();
    assert_eq!(shown, [three, two]);
    assert_eq!(result.view.filter, adjust.filter);

    // The view as saved, and as shown without the adjustment, is as it was.
    assert_eq!(schema(&mut core, db).views, before.views);
    let plain = view(&mut core, db, None);
    let all: Vec<PageId> = plain
        .groups
        .iter()
        .flat_map(|g| &g.rows)
        .map(|r| r.id)
        .collect();
    assert_eq!(all, [one, three, two]);
    assert_eq!(plain.view.filter, before.views[0].filter);
}
