// SPDX-License-Identifier: AGPL-3.0-or-later

//! Exporting a workspace from the device, in Notion's Markdown & CSV layout: what one device
//! exports, another imports back as the same pages, database and rows.

#![allow(clippy::unwrap_used)]

use drusite_core::api::{CellValue, Command, Edit, Response};
use drusite_core::database::Template;
use drusite_core::{Core, StoreKey};
use drusite_model::PageId;

fn core(dir: &std::path::Path) -> Core {
    Core::open(dir, &StoreKey::from_bytes([7; 32]), Box::new(|_| {})).unwrap()
}

fn page(core: &mut Core, parent: Option<PageId>, title: &str, text: &str) -> PageId {
    let Response::PageCreated { page } = core
        .handle(Command::CreatePage {
            parent,
            title: title.into(),
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    let Response::Opened { view } = core.handle(Command::OpenPage { page: page.id }).unwrap()
    else {
        panic!()
    };
    core.handle(Command::Edit {
        page: page.id,
        edits: vec![Edit::InsertText {
            block: view.blocks[0].id,
            pos: 0,
            text: text.into(),
        }],
    })
    .unwrap();
    core.handle(Command::ClosePage { page: page.id }).unwrap();
    page.id
}

fn texts(core: &mut Core, page: PageId) -> Vec<String> {
    let Response::Opened { view } = core.handle(Command::OpenPage { page }).unwrap() else {
        panic!()
    };
    core.handle(Command::ClosePage { page }).unwrap();
    view.blocks
        .iter()
        .map(drusite_model::Block::text)
        .filter(|t| !t.is_empty())
        .collect()
}

#[test]
fn an_export_imports_back_as_the_same_pages_and_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut here = core(dir.path());
    let plans = page(&mut here, None, "Plans", "Ship the export");
    page(&mut here, Some(plans), "Details", "Notion's layout, zipped");
    let Response::DatabaseCreated { page: db, .. } = here
        .handle(Command::CreateDatabase {
            parent: None,
            title: "Chores".into(),
            inline: false,
            template: Template::Empty,
            placed: false,
        })
        .unwrap()
    else {
        panic!()
    };
    for title in ["Water the plants", "Fix the gate"] {
        here.handle(Command::CreateRow {
            database: db.id,
            title: title.into(),
            values: Vec::<CellValue>::new(),
            after: None,
        })
        .unwrap();
    }

    let Response::Exported { name, data, report } = here.handle(Command::ExportWorkspace).unwrap()
    else {
        panic!()
    };
    assert!(name.ends_with(" export.zip"), "{name}");
    assert_eq!(report.databases, 1, "{report:?}");
    assert_eq!(report.pages, 4, "{report:?}");
    assert!(report.missing.is_empty());

    let other = tempfile::tempdir().unwrap();
    let mut there = core(other.path());
    let Response::NotionImported { report } = there
        .handle(Command::ImportNotionData { name, data })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(report.databases, 1, "{report:?}");
    assert_eq!(report.rows, 2, "{report:?}");
    let Response::Pages { pages } = there.handle(Command::ListPages).unwrap() else {
        panic!()
    };
    let find = |t: &str| pages.iter().find(|p| p.title == t).map(|p| p.id);
    for t in [
        "Plans",
        "Details",
        "Chores",
        "Water the plants",
        "Fix the gate",
    ] {
        assert!(
            find(t).is_some(),
            "{t} in {:?}",
            pages.iter().map(|p| &p.title).collect::<Vec<_>>()
        );
    }
    // Plain Markdown: the text, with no block IDs or comments.
    assert_eq!(
        texts(&mut there, find("Plans").unwrap()),
        ["Ship the export"]
    );
    assert_eq!(
        texts(&mut there, find("Details").unwrap()),
        ["Notion's layout, zipped"]
    );
}
