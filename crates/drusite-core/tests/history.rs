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
    part(core, page, window, None, None, false)
}

fn part(
    core: &mut Core,
    page: PageId,
    window: u32,
    before: Option<&str>,
    limit: Option<u32>,
    only_named: bool,
) -> History {
    let command = Command::PageHistory {
        page,
        window,
        before: before.map(str::to_owned),
        limit,
        only_named,
    };
    match core.handle(command).unwrap() {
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
            window: None,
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

/// Every change its own version: a name for the page each time.
fn renamed(core: &mut Core, page: PageId, times: usize) {
    for i in 0..times {
        let title = format!("Plan {i}");
        core.handle(Command::RenamePage { page, title }).unwrap();
    }
}

fn name(core: &mut Core, page: PageId, version: &str, name: Option<&str>) {
    let (version, name) = (version.to_owned(), name.map(str::to_owned));
    core.handle(Command::NameVersion {
        page,
        version,
        name,
    })
    .unwrap();
}

#[test]
fn a_long_history_comes_in_parts_that_make_the_whole() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    renamed(&mut core, page, 130);
    let all = part(&mut core, page, 0, None, Some(1000), false);
    assert!(!all.earlier);
    let n = all.versions.len();
    assert!(n > 130, "{n}");
    // Without a limit it isn't all of it, and says so.
    let first = history(&mut core, page, 0);
    assert_eq!(first.versions[..], all.versions[..50]);
    assert!(first.earlier);

    for (limit, between) in [(7, false), (50, false), (49, true)] {
        let mut got = part(&mut core, page, 0, None, Some(limit), false);
        while got.earlier {
            if between {
                // Something else is done meanwhile, so nothing is kept from the part before.
                core.handle(Command::ListPages).unwrap();
            }
            let last = got.versions.last().unwrap().id.clone();
            let next = part(&mut core, page, 0, Some(&last), Some(limit), false);
            assert!(!next.versions.is_empty() && next.versions.len() <= limit as usize);
            got.versions.extend(next.versions);
            got.earlier = next.earlier;
        }
        assert_eq!(got, all, "{limit}");
    }
    // More changes meanwhile don't disturb what's before.
    let at = all.versions[20].id.clone();
    renamed(&mut core, page, 3);
    let next = part(&mut core, page, 0, Some(&at), Some(30), false);
    assert_eq!(next.versions[..], all.versions[21..51]);
    let wrong = Command::PageHistory {
        page,
        window: 0,
        before: Some("nonsense".into()),
        limit: None,
        only_named: false,
    };
    assert!(core.handle(wrong).is_err());
}

#[test]
fn a_named_version_is_found_however_old() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    let mut named = Vec::new();
    for i in 0..5 {
        let v = history(&mut core, page, 0).versions[0].id.clone();
        name(&mut core, page, &v, Some(&format!("v{i}")));
        named.push(v);
        renamed(&mut core, page, 60);
    }
    named.reverse();
    let ids = |h: &History| -> Vec<String> { h.versions.iter().map(|v| v.id.clone()).collect() };
    assert!(
        history(&mut core, page, 0)
            .versions
            .iter()
            .all(|v| v.named.is_none())
    );
    let all = part(&mut core, page, 0, None, None, true);
    assert_eq!(ids(&all), named);
    assert!(!all.earlier && all.versions.iter().all(|v| v.named.is_some()));
    let two = part(&mut core, page, 0, None, Some(2), true);
    assert_eq!((ids(&two), two.earlier), (named[..2].to_vec(), true));
    let rest = part(&mut core, page, 0, Some(&named[1]), Some(3), true);
    assert_eq!((ids(&rest), rest.earlier), (named[2..].to_vec(), false));
    name(&mut core, page, &named[4], None);
    assert_eq!(ids(&part(&mut core, page, 0, None, None, true)), named[..4]);
}

#[test]
fn a_version_is_compared_with_the_one_before_wherever_it_is_in_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    renamed(&mut core, page, 70);
    let all = part(&mut core, page, 0, None, Some(200), false).versions;
    let since = |core: &mut Core, v: &str, window| {
        let command = Command::PageVersion {
            page,
            version: v.to_owned(),
            compare: None,
            window,
        };
        let Response::Version { version } = core.handle(command).unwrap() else {
            panic!()
        };
        version
    };
    // Also the last of a part, whose next hasn't been listed, and not in the order of the list.
    for n in [49, 3, 60, all.len() - 2] {
        part(&mut core, page, 0, None, None, false);
        let want = version(&mut core, page, &all[n].id, Some(&all[n + 1].id));
        assert_eq!(since(&mut core, &all[n].id, Some(0)), want, "{n}");
        assert!(want.changes > 0 && want.old_title.is_some(), "{n}");
    }
    // The first has none before it, nor has one that's all of the page's history together.
    assert_eq!(
        since(&mut core, &all.last().unwrap().id, Some(0)).changes,
        0
    );
    assert_eq!(since(&mut core, &all[0].id, Some(86_400)).changes, 0);
}

/// Restoring one that the newest part of the list doesn't have still says when it was made.
#[test]
fn an_old_version_is_restored_with_its_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let page = create(&mut core, "Plan");
    renamed(&mut core, page, 80);
    let all = part(&mut core, page, 0, None, Some(200), false).versions;
    let old = &all[75];
    core.handle(Command::RestoreVersion {
        page,
        version: old.id.clone(),
    })
    .unwrap();
    let now = &history(&mut core, page, 0).versions[0];
    assert_eq!(now.kind, VersionKind::Restore { from: old.at });
}
