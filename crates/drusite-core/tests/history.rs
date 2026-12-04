// SPDX-License-Identifier: AGPL-3.0-or-later

//! Version history through the Core API: the list, a version with its changes, naming one, and
//! putting one back as a new edit.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use drusite_core::api::{Command, Edit, Response};
use drusite_core::history::{BlockStatus, History, VersionKind, VersionView};
use drusite_core::{Core, StoreKey};
use drusite_model::{Block, PageId};

fn core(dir: &Path) -> Core {
    Core::open(dir, &StoreKey::generate().unwrap(), Box::new(|_| {})).unwrap()
}

fn create(core: &mut Core, title: &str) -> PageId {
    match core
        .handle(Command::CreatePage {
            parent: None,
            title: title.into(),
            placed: false,
        })
        .unwrap()
    {
        Response::PageCreated { page } => page.id,
        other => panic!("{other:?}"),
    }
}

fn blocks(core: &mut Core, page: PageId) -> Vec<Block> {
    match core.handle(Command::OpenPage { page }).unwrap() {
        Response::Opened { view } => {
            core.handle(Command::ClosePage { page }).unwrap();
            view.blocks
        }
        other => panic!("{other:?}"),
    }
}

fn type_at_end(core: &mut Core, page: PageId, text: &str) {
    let b = blocks(core, page);
    let first = &b[0];
    let len = first.text().encode_utf16().count() as u32;
    core.handle(Command::OpenPage { page }).unwrap();
    core.handle(Command::Edit {
        page,
        edits: vec![Edit::InsertText {
            block: first.id,
            pos: len,
            text: text.into(),
        }],
    })
    .unwrap();
    core.handle(Command::ClosePage { page }).unwrap();
}

fn history(core: &mut Core, page: PageId, window: u32) -> History {
    match core.handle(Command::PageHistory { page, window }).unwrap() {
        Response::History { history } => history,
        other => panic!("{other:?}"),
    }
}

fn version(core: &mut Core, page: PageId, v: &str, compare: Option<&str>) -> VersionView {
    match core
        .handle(Command::PageVersion {
            page,
            version: v.into(),
            compare: compare.map(str::to_owned),
        })
        .unwrap()
    {
        Response::Version { version } => version,
        other => panic!("{other:?}"),
    }
}

#[test]
fn versions_group_by_window_and_the_first_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    type_at_end(&mut core, page, "hello");
    type_at_end(&mut core, page, " world");

    // Grouped by an hour: one version, the current one, made by this device (signed out).
    let h = history(&mut core, page, 3600);
    assert_eq!(h.versions.len(), 1, "{h:?}");
    assert!(h.versions[0].current);
    assert_eq!(h.versions[0].kind, VersionKind::Created);
    assert!(h.versions[0].author.as_ref().unwrap().you);
    assert!(h.versions[0].at > 1_700_000_000.0);

    // Every change: several, newest first, the oldest "Created".
    let all = history(&mut core, page, 0);
    assert!(all.versions.len() >= 2, "{all:?}");
    assert!(all.versions[0].current);
    assert_eq!(all.versions.last().unwrap().kind, VersionKind::Created);
}

#[test]
fn a_version_shows_what_changed_and_restoring_it_is_a_new_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    type_at_end(&mut core, page, "first draft");
    let draft = history(&mut core, page, 0).versions[0].id.clone();
    core.handle(Command::RenamePage {
        page,
        title: "Plan, final".into(),
    })
    .unwrap();
    type_at_end(&mut core, page, " and more");

    let now = history(&mut core, page, 0).versions[0].id.clone();
    let shown = version(&mut core, page, &now, Some(&draft));
    assert_eq!(shown.title, "Plan, final");
    assert_eq!(shown.old_title.as_deref(), Some("Plan"));
    let changed = &shown.blocks[0];
    assert_eq!(changed.status, BlockStatus::Changed);
    assert!(
        changed
            .spans
            .iter()
            .any(|s| s.op == "ins" && s.text == " and more")
    );
    assert!(shown.changes >= 2);

    let before = history(&mut core, page, 0).versions.len();
    core.handle(Command::RestoreVersion {
        page,
        version: draft.clone(),
    })
    .unwrap();
    assert_eq!(blocks(&mut core, page)[0].text(), "first draft");
    let after = history(&mut core, page, 0);
    assert!(
        after.versions.len() > before,
        "the restore is a new version"
    );
    assert!(matches!(
        after.versions[0].kind,
        VersionKind::Restore { .. }
    ));
    match core.handle(Command::ListPages).unwrap() {
        Response::Pages { pages } => assert_eq!(pages[0].title, "Plan"),
        other => panic!("{other:?}"),
    }
    // And the version from before the restore can still be read, to go back to.
    assert_eq!(version(&mut core, page, &now, None).title, "Plan, final");
}

#[test]
fn named_versions_show_in_the_list_and_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let key = StoreKey::generate().unwrap();
    let page = {
        let mut core = Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
        let page = create(&mut core, "Plan");
        type_at_end(&mut core, page, "text");
        let v = history(&mut core, page, 0).versions[0].id.clone();
        core.handle(Command::NameVersion {
            page,
            version: v,
            name: Some("  Before the rewrite ".into()),
        })
        .unwrap();
        page
    };
    let mut core = Core::open(dir.path(), &key, Box::new(|_| {})).unwrap();
    let h = history(&mut core, page, 0);
    let named: Vec<_> = h.versions.iter().filter_map(|v| v.named.as_ref()).collect();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].name, "Before the rewrite");
    // Naming wasn't an edit: the version it named is still the current one.
    assert!(h.versions[0].named.is_some());
}
