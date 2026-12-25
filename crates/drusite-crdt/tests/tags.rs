// SPDX-License-Identifier: AGPL-3.0-or-later

//! Tags: what two devices do to them apart comes out right, a rename reaches pages that turn up
//! later under the old name, and what's private stays out of the workspace's document.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::Workspace;
use drusite_model::database::Color;
use drusite_model::tag::auto_color;
use drusite_model::{PageId, PropertyValue, WorkspaceId};

fn fork(ws: &Workspace) -> Workspace {
    Workspace::load(&ws.export_snapshot().unwrap()).unwrap()
}

fn sync(a: &mut Workspace, b: &mut Workspace) {
    b.import(&a.export_updates(&b.version()).unwrap()).unwrap();
    a.import(&b.export_updates(&a.version()).unwrap()).unwrap();
}

fn page(ws: &mut Workspace, title: &str) -> PageId {
    ws.create_page(None, title).unwrap().id()
}

fn all(_: Option<WorkspaceId>) -> bool {
    true
}

fn shown(ws: &Workspace, page: PageId) -> Vec<(String, Color)> {
    ws.pages()
        .unwrap()
        .into_iter()
        .find(|n| n.id == page)
        .unwrap()
        .tags
        .into_iter()
        .map(|t| (t.name, t.color))
        .collect()
}

#[test]
fn tags_go_on_and_off_and_one_name_is_one_tag() {
    let mut ws = Workspace::create().unwrap();
    let (a, b) = (page(&mut ws, "Bread"), page(&mut ws, "Soup"));
    ws.set_tag(a, "#Recipes", true).unwrap();
    ws.set_tag(a, "weekend", true).unwrap();
    assert_eq!(ws.tags(a).unwrap(), ["Recipes", "weekend"]);
    // Another page takes the name as it's in use.
    ws.set_tag(b, "recipes", true).unwrap();
    assert_eq!(ws.tags(b).unwrap(), ["Recipes"]);
    let before = ws.version();
    ws.set_tag(b, "RECIPES", true).unwrap();
    assert_eq!(ws.version(), before, "it had it");
    ws.set_tag(a, "RECIPES", false).unwrap();
    assert_eq!(ws.tags(a).unwrap(), ["weekend"]);
    assert!(ws.set_tag(a, " # ", true).is_err());
    ws.set_tags(a, &["Bread".into(), "Weekend".into(), "".into()])
        .unwrap();
    assert_eq!(ws.tags(a).unwrap(), ["Bread", "weekend"]);
}

#[test]
fn devices_tagging_a_page_apart_keep_both() {
    let mut a = Workspace::create().unwrap();
    let p = page(&mut a, "Bread");
    let mut b = fork(&a);
    a.set_tag(p, "Recipes", true).unwrap();
    a.set_tag(p, "baking", true).unwrap();
    b.set_tag(p, "recipes", true).unwrap();
    b.set_tag(p, "weekend", true).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.tags(p).unwrap().len(), 3, "{:?}", a.tags(p));
    assert_eq!(a.tags(p).unwrap(), b.tags(p).unwrap());
    assert_eq!(shown(&a, p), shown(&b, p));
}

#[test]
fn a_rename_reaches_pages_that_turn_up_later() {
    let mut a = Workspace::create().unwrap();
    let (p, q) = (page(&mut a, "Bread"), page(&mut a, "Soup"));
    a.set_tag(p, "food", true).unwrap();
    let trashed = page(&mut a, "Old");
    a.set_tag(trashed, "food", true).unwrap();
    a.trash_page(trashed, 1).unwrap();
    let mut b = fork(&a);
    let color = shown(&a, p)[0].1;
    a.rename_tag("Food", "Recipes", &all).unwrap();
    assert_eq!(
        shown(&a, p),
        [("Recipes".to_owned(), color)],
        "keeps its colour"
    );
    // Away meanwhile, the other device used the old name.
    b.set_tag(q, "food", true).unwrap();
    sync(&mut a, &mut b);
    for ws in [&a, &b] {
        assert_eq!(ws.tags(q).unwrap(), ["Recipes"]);
        assert_eq!(shown(ws, q), [("Recipes".to_owned(), color)]);
    }
    a.restore_page(trashed).unwrap();
    assert_eq!(a.tags(trashed).unwrap(), ["Recipes"]);
    // It comes off by its new name, however it's stored.
    a.set_tag(q, "recipes", false).unwrap();
    assert!(a.tags(q).unwrap().is_empty());
    // The old name, used again on purpose, is a tag of its own again.
    a.set_tag(q, "food", true).unwrap();
    assert_eq!(a.tags(q).unwrap(), ["food"]);
    assert_eq!(a.tags(p).unwrap(), ["Recipes"]);
}

#[test]
fn renaming_to_a_tag_there_is_merges_them() {
    let mut ws = Workspace::create().unwrap();
    let (p, q) = (page(&mut ws, "Bread"), page(&mut ws, "Soup"));
    ws.set_tag(p, "food", true).unwrap();
    ws.set_tag(p, "Recipes", true).unwrap();
    ws.set_tag(q, "food", true).unwrap();
    ws.set_tag_color("recipes", Color::Gray, &all).unwrap();
    ws.rename_tag("food", "RECIPES", &all).unwrap();
    for id in [p, q] {
        assert_eq!(shown(&ws, id), [("Recipes".to_owned(), Color::Gray)]);
    }
    // Only its case.
    ws.rename_tag("Recipes", "recipes", &all).unwrap();
    assert_eq!(shown(&ws, p), [("recipes".to_owned(), Color::Gray)]);
    assert!(ws.rename_tag("food", "x", &all).is_err(), "it's gone");
}

#[test]
fn renamed_in_a_circle_apart_ends_the_same_everywhere() {
    let mut a = Workspace::create().unwrap();
    let (p, q) = (page(&mut a, "One"), page(&mut a, "Two"));
    a.set_tag(p, "left", true).unwrap();
    a.set_tag(q, "right", true).unwrap();
    let mut b = fork(&a);
    a.rename_tag("left", "right", &all).unwrap();
    b.rename_tag("right", "left", &all).unwrap();
    sync(&mut a, &mut b);
    for id in [p, q] {
        assert_eq!(a.tags(id).unwrap(), b.tags(id).unwrap());
        assert_eq!(a.tags(id).unwrap().len(), 1);
    }
    assert_eq!(a.tags(p).unwrap(), a.tags(q).unwrap());
}

#[test]
fn a_chosen_colour_lasts_as_long_as_the_tag() {
    let mut ws = Workspace::create().unwrap();
    let p = page(&mut ws, "Bread");
    ws.set_tag(p, "Recipes", true).unwrap();
    assert_eq!(shown(&ws, p)[0].1, auto_color("recipes"));
    ws.set_tag_color("Recipes", Color::Gray, &all).unwrap();
    assert_eq!(shown(&ws, p)[0].1, Color::Gray);
    assert!(ws.set_tag_color("nothing", Color::Gray, &all).is_err());
    // Taken off everywhere, its colour goes too: made again, it starts over.
    ws.remove_tag("recipes", &all).unwrap();
    assert!(ws.tags(p).unwrap().is_empty());
    ws.set_tag(p, "Recipes", true).unwrap();
    assert_eq!(shown(&ws, p)[0].1, auto_color("recipes"));
}

/// A guest has only the page shared with them, and a member never sees what's on a private one.
#[test]
fn a_private_pages_tags_stay_in_its_own_tree() {
    let mut ws = Workspace::create().unwrap();
    let (open, private) = (page(&mut ws, "Open"), page(&mut ws, "Private"));
    ws.set_tag(open, "shared", true).unwrap();
    ws.set_tag_color("shared", Color::Gray, &all).unwrap();
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(private, Some(tree)).unwrap();
    ws.set_tag(private, "surprise party", true).unwrap();
    ws.set_tag(private, "shared", true).unwrap();
    ws.set_tag_color("surprise party", Color::Pink, &all)
        .unwrap();
    ws.rename_tag("surprise party", "the party", &all).unwrap();

    let members = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert!(members.pages().unwrap().iter().all(|n| n.id != private));
    let has = |bytes: &[u8], word: &str| bytes.windows(word.len()).any(|w| w == word.as_bytes());
    let bytes = members.export_updates(&Default::default()).unwrap();
    assert!(!has(&bytes, "party"));
    assert!(has(&bytes, "shared"));

    // The guest sees the colours chosen, that of the tag chosen before it was on this page too.
    let mut guest = Workspace::guest(ws.id()).unwrap();
    guest
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(
        shown(&guest, private),
        [
            ("shared".to_owned(), Color::Gray),
            ("the party".to_owned(), Color::Pink)
        ]
    );
}

#[test]
fn a_moved_page_takes_its_tags_and_their_colours() {
    let mut ws = Workspace::create().unwrap();
    let p = page(&mut ws, "Bread");
    let keep = page(&mut ws, "Soup");
    for id in [p, keep] {
        ws.set_tag(id, "Recipes", true).unwrap();
    }
    ws.set_tag_color("Recipes", Color::Gray, &all).unwrap();
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(p, Some(tree)).unwrap();
    let mut guest = Workspace::guest(ws.id()).unwrap();
    guest
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(shown(&guest, p), [("Recipes".to_owned(), Color::Gray)]);
}

#[test]
fn a_document_that_may_not_change_doesnt() {
    let mut ws = Workspace::create().unwrap();
    let (p, theirs) = (page(&mut ws, "Mine"), page(&mut ws, "Theirs"));
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(theirs, Some(tree)).unwrap();
    for id in [p, theirs] {
        ws.set_tag(id, "food", true).unwrap();
    }
    let before = ws.tree_version(tree).unwrap();
    let mine = |t: Option<WorkspaceId>| t.is_none();
    ws.set_tag_color("food", Color::Gray, &mine).unwrap();
    ws.rename_tag("food", "recipes", &mine).unwrap();
    ws.remove_tag("recipes", &mine).unwrap();
    assert_eq!(ws.tree_version(tree).unwrap(), before);
    assert_eq!(ws.tags(theirs).unwrap(), ["food"]);
    assert!(ws.tags(p).unwrap().is_empty());
}

#[test]
fn an_obsidian_tags_property_becomes_tags() {
    let mut ws = Workspace::create().unwrap();
    let (p, q) = (page(&mut ws, "Bread"), page(&mut ws, "Soup"));
    let text = |s: &str| PropertyValue::Text(s.to_owned());
    ws.set_property(p, "tags", Some(&text("recipes, #weekend")))
        .unwrap();
    ws.set_property(p, "source", Some(&text("a, b"))).unwrap();
    ws.set_property(q, "tags", Some(&PropertyValue::Number(3.0)))
        .unwrap();
    assert!(ws.tags_from_properties(&all).unwrap());
    assert_eq!(ws.tags(p).unwrap(), ["recipes", "weekend"]);
    assert_eq!(ws.properties(p).unwrap().len(), 1);
    assert_eq!(
        ws.properties(q).unwrap().len(),
        1,
        "that isn't a list of tags"
    );
    assert!(!ws.tags_from_properties(&all).unwrap());
}

#[test]
fn an_older_version_of_a_page_has_its_tags() {
    let mut ws = Workspace::create().unwrap();
    let p = page(&mut ws, "Bread");
    ws.set_tag(p, "recipes", true).unwrap();
    let then = ws.entry(p).unwrap().unwrap();
    ws.set_tags(p, &["weekend".into()]).unwrap();
    ws.restore_entry(p, &then, &drusite_crdt::history::Kind::Folder)
        .unwrap();
    assert_eq!(ws.tags(p).unwrap(), ["recipes"]);
}
