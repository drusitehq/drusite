// SPDX-License-Identifier: AGPL-3.0-or-later

//! Restricted trees: pages that aren't for everyone in a workspace, listed in a document of
//! their own, attached to the workspace on the devices of the people who have them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::Workspace;
use drusite_model::{PageKind, PropertyValue};

fn titles(ws: &Workspace) -> Vec<(String, Option<String>)> {
    let pages = ws.pages().unwrap();
    pages
        .iter()
        .map(|p| {
            let parent = p
                .parent
                .and_then(|id| pages.iter().find(|q| q.id == id))
                .map(|q| q.title.clone());
            (p.title.clone(), parent)
        })
        .collect()
}

#[test]
fn a_page_moves_into_a_tree_of_its_own_and_back_keeping_everything() {
    let mut ws = Workspace::create().unwrap();
    let projects = ws.create_page(None, "Projects").unwrap().id();
    let secret = ws
        .create_page(Some(projects), "Salary review")
        .unwrap()
        .id();
    let notes = ws.create_page(Some(secret), "Notes").unwrap().id();
    ws.set_property(secret, "Status", Some(&PropertyValue::Text("draft".into())))
        .unwrap();

    let tree = ws.create_tree().unwrap();
    let moved = ws.move_to_tree(secret, Some(tree)).unwrap();
    assert_eq!(moved, vec![secret, notes]);
    assert_eq!(ws.tree_of(secret), Some(tree));
    assert_eq!(ws.tree_of(notes), Some(tree));
    assert_eq!(ws.tree_of(projects), None);
    // Still shown where it was, for someone who has both.
    assert_eq!(
        titles(&ws),
        vec![
            ("Projects".into(), None),
            ("Salary review".into(), Some("Projects".into())),
            ("Notes".into(), Some("Salary review".into())),
        ]
    );
    assert_eq!(ws.properties(secret).unwrap()[0].name, "Status");

    // The workspace's own document no longer has it at all.
    let only_workspace = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert_eq!(titles(&only_workspace), vec![("Projects".into(), None)]);

    // Someone who has the tree but not "Projects" sees it at the top.
    let mut guest = Workspace::create().unwrap();
    guest
        .attach_tree(&[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(
        titles(&guest),
        vec![
            ("Salary review".into(), None),
            ("Notes".into(), Some("Salary review".into()))
        ]
    );
    // Edits there go to the tree, and come back.
    let before = ws.tree_version(tree).unwrap();
    guest.set_title(notes, "Notes, edited").unwrap();
    let update = guest.tree_export_updates(tree, &before).unwrap();
    ws.tree_import(tree, &update).unwrap();
    assert_eq!(ws.title(notes).unwrap(), "Notes, edited");

    // Back into the workspace, under Projects again.
    ws.move_to_tree(secret, None).unwrap();
    assert_eq!(ws.tree_of(secret), None);
    let back = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    assert_eq!(
        titles(&back),
        vec![
            ("Projects".into(), None),
            ("Salary review".into(), Some("Projects".into())),
            ("Notes, edited".into(), Some("Salary review".into())),
        ]
    );
}

#[test]
fn pages_made_in_a_tree_stay_in_it_and_moves_between_trees_are_refused() {
    let mut ws = Workspace::create().unwrap();
    let open = ws.create_page(None, "Open").unwrap().id();
    let private = ws.create_page(None, "Private").unwrap().id();
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(private, Some(tree)).unwrap();
    let inside = ws
        .create_page_of(Some(private), "Inside", PageKind::Page, &[])
        .unwrap()
        .id();
    assert_eq!(ws.tree_of(inside), Some(tree));
    assert!(ws.move_page(inside, Some(open), 0).is_err());
    // Detaching takes its pages away.
    let gone = ws.detach_tree(tree);
    assert!(gone.contains(&private) && gone.contains(&inside));
    assert_eq!(titles(&ws), vec![("Open".into(), None)]);
}
