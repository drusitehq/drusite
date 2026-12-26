// SPDX-License-Identifier: AGPL-3.0-or-later

//! History: changes with their times and kinds, versions as prefixes of them, and putting a
//! version back as a new edit.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use drusite_crdt::history::{Kind, includes, version_after};
use drusite_crdt::{NamedVersion, Page, Workspace};
use drusite_model::{BlockKind, PropertyValue};

#[test]
fn changes_are_timed_and_every_prefix_is_a_version() {
    let mut page = Page::create().unwrap();
    let first = page.order()[0];
    page.insert_text(first, 0, "hello").unwrap();
    let changes = page.changes().unwrap();
    assert!(!changes.is_empty());
    assert!(
        changes.iter().all(|c| c.time > 1_700_000_000),
        "{changes:?}"
    );
    // The whole list is the page now.
    assert_eq!(version_after(&changes, changes.len()), page.version());
    // Each prefix is a version the page can be read at, and has the changes before it.
    for n in 1..=changes.len() {
        let v = version_after(&changes, n);
        page.fork_at(&v).unwrap();
        assert!(changes[..n].iter().all(|c| includes(&v, c)));
        assert!(changes[n..].iter().all(|c| !includes(&v, c)));
    }
}

#[test]
fn a_second_writer_is_ordered_after_what_it_saw() {
    let mut a = Page::create().unwrap();
    let first = a.order()[0];
    a.insert_text(first, 0, "one").unwrap();
    let mut b = fork(&a);
    b.insert_text(first, 3, " two").unwrap();
    sync(&mut a, &mut b);
    let changes = a.changes().unwrap();
    let last = changes.last().unwrap();
    let theirs = b.changes().unwrap();
    assert_eq!(changes.len(), theirs.len());
    // B's change depends on A's typing, so it comes last, and the versions agree on both sides.
    for n in 0..=changes.len() {
        assert_eq!(version_after(&changes, n), version_after(&theirs, n));
    }
    assert_ne!(last.peer, changes[0].peer);
}

#[test]
fn restoring_is_a_new_edit_labelled_and_keeps_history() {
    let mut page = Page::create().unwrap();
    let first = page.order()[0];
    page.insert_text(first, 0, "draft").unwrap();
    let draft = page.version();
    let (second, _) = page
        .insert_block_after(
            Some(first),
            BlockKind::Heading {
                level: drusite_model::HeadingLevel::H2,
            },
        )
        .unwrap();
    page.insert_text(second, 0, "later").unwrap();
    page.delete_text(first, 0, 5).unwrap();
    let before = page.changes().unwrap().len();

    page.restore(&draft, &Kind::Restore(1_800_000_000)).unwrap();
    assert_eq!(shape(&page), "p:draft");
    let changes = page.changes().unwrap();
    assert!(
        changes.len() > before,
        "restoring adds a change, removes none"
    );
    assert_eq!(changes.last().unwrap().kind(), Kind::Restore(1_800_000_000));
    assert!(page.layout_is_consistent());

    // Restoring the restore: back to what it was before.
    let pre = version_after(&changes, before);
    page.restore(&pre, &Kind::Restore(0)).unwrap();
    assert_eq!(shape(&page), "p: | h2:later");
}

#[test]
fn a_restore_merges_with_typing_on_another_device() {
    let mut a = Page::create().unwrap();
    let first = a.order()[0];
    a.insert_text(first, 0, "v1").unwrap();
    let v1 = a.version();
    let (keep, _) = a
        .insert_block_after(Some(first), BlockKind::Paragraph)
        .unwrap();
    a.insert_text(keep, 0, "second").unwrap();
    let mut b = fork(&a);
    // A restores to v1 while B types in the block the restore removes, and in the first.
    a.restore(&v1, &Kind::Restore(1)).unwrap();
    b.insert_text(first, 2, " typed on b").unwrap();
    sync(&mut a, &mut b);
    assert_eq!(shape(&a), shape(&b));
    assert!(shape(&a).contains("v1 typed on b"), "{}", shape(&a));
}

#[test]
fn an_entry_restores_its_title_and_properties_and_nothing_else() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "Plan").unwrap().id();
    let other = ws.create_page(None, "Other").unwrap().id();
    ws.set_property(page, "Status", Some(&PropertyValue::Text("draft".into())))
        .unwrap();
    let then = ws.version();
    ws.set_title(page, "Plan v2").unwrap();
    ws.set_property(page, "Status", None).unwrap();
    ws.set_property(page, "Owner", Some(&PropertyValue::Text("Sam".into())))
        .unwrap();
    ws.set_title(other, "Other, renamed").unwrap();

    let old = ws.fork_at(&then).unwrap().entry(page).unwrap().unwrap();
    assert_eq!(old.title, "Plan");
    ws.restore_entry(page, &old, &Kind::Restore(5)).unwrap();
    assert_eq!(ws.title(page).unwrap(), "Plan");
    let props = ws.properties(page).unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0].name, "Status");
    // The other page's rename stays: only this entry went back.
    assert_eq!(ws.title(other).unwrap(), "Other, renamed");
    assert_eq!(
        ws.changes().unwrap().last().unwrap().kind(),
        Kind::Restore(5)
    );
}

#[test]
fn changes_to_an_entry_are_found_among_the_workspaces() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "A").unwrap().id();
    let other = ws.create_page(None, "B").unwrap().id();
    ws.set_title(page, "A2").unwrap();
    ws.set_title(other, "B2").unwrap();
    let mine = ws.entry_containers(page).unwrap();
    let touching: Vec<_> = ws
        .changes()
        .unwrap()
        .into_iter()
        .filter(|c| ws.change_touches(c, &mine))
        .collect();
    assert!(!touching.is_empty());
    // Every change that touched it, replayed, ends with its title.
    let all = ws.changes().unwrap();
    let last = all
        .iter()
        .rposition(|c| ws.change_touches(c, &mine))
        .unwrap();
    let at = ws.fork_at(&version_after(&all, last + 1)).unwrap();
    assert_eq!(at.title(page).unwrap(), "A2");
}

#[test]
fn a_private_pages_named_versions_are_only_in_its_tree() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "Mine").unwrap().id();
    let named = |name: &str| NamedVersion {
        id: String::new(),
        name: name.into(),
        version: "AA.BB".into(),
        by: "me@example.com".into(),
        at: 10,
    };
    let names = |ws: &Workspace| -> Vec<String> {
        let mut names: Vec<String> = ws
            .named_versions(page)
            .unwrap()
            .into_iter()
            .map(|v| v.name)
            .collect();
        names.sort();
        names
    };
    ws.name_version(page, "v1", Some(&named("Before"))).unwrap();
    // Moved to a private tree, its names go with it, and new ones are made there.
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(page, Some(tree)).unwrap();
    let before = ws.version();
    ws.name_version(page, "v2", Some(&named("Secret plan")))
        .unwrap();
    assert_eq!(ws.version(), before, "nothing in what everyone has");
    assert_eq!(names(&ws), ["Before", "Secret plan"]);
    let everyones = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert!(everyones.named_versions(page).unwrap().is_empty());
    // They're saved with the tree, and taken away there.
    let mut again = everyones;
    again
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(names(&again), ["Before", "Secret plan"]);
    again.name_version(page, "v1", None).unwrap();
    assert_eq!(names(&again), ["Secret plan"]);
    // Back to everyone, and so are they.
    ws.move_to_tree(page, None).unwrap();
    let everyones = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert_eq!(names(&everyones), ["Before", "Secret plan"]);
}

#[test]
fn named_versions_are_kept_beside_the_page() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "A").unwrap().id();
    let v = NamedVersion {
        id: String::new(),
        name: "Before the rewrite".into(),
        version: "x".into(),
        by: "sam@example.com".into(),
        at: 10,
    };
    ws.name_version(page, "v1", Some(&v)).unwrap();
    let named = ws.named_versions(page).unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].id, "v1");
    assert_eq!(named[0].name, "Before the rewrite");
    // Naming isn't a change to the page's entry.
    let mine = ws.entry_containers(page).unwrap();
    let last = ws.changes().unwrap().pop().unwrap();
    assert!(!ws.change_touches(&last, &mine));
    ws.name_version(page, "v1", None).unwrap();
    assert!(ws.named_versions(page).unwrap().is_empty());
}

/// History's cost: a page typed and heavily edited keeps every change, and its saved snapshot
/// stays within a budget of its text. (A budget, not a promise: if this fails, history has
/// grown more than it should.)
#[test]
fn history_stays_within_its_size_budget() {
    let mut page = Page::create().unwrap();
    let first = page.order()[0];
    // About 20 KB of synthetic prose, typed a word at a time, then a quarter rewritten.
    let words: Vec<String> = (0..3000).map(|i| format!("word{} ", i % 97)).collect();
    let mut pos = 0;
    for w in &words {
        page.insert_text(first, pos, w).unwrap();
        pos += w.encode_utf16().count();
    }
    for i in 0..750 {
        let at = (i * 37) % (pos - 10);
        page.delete_text(first, at, 5).unwrap();
        page.insert_text(first, at, "edit ").unwrap();
    }
    let text: usize = page.blocks().unwrap().iter().map(|b| b.text().len()).sum();
    let snapshot = page.export_snapshot().unwrap().len();
    assert!(page.changes().unwrap().len() > 1);
    // Every change kept, compressed by Loro: about two-thirds of the text when this was
    // written (13 KB for 21 KB). The budget is three times the text.
    assert!(
        snapshot < text * 3,
        "snapshot {snapshot} bytes for {text} bytes of text"
    );
}
