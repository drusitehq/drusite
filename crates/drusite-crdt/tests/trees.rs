// SPDX-License-Identifier: AGPL-3.0-or-later

//! Restricted trees: pages that aren't for everyone in a workspace, listed in a document of
//! their own, attached to the workspace on the devices of the people who have them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::{Error, Workspace};
use drusite_model::{PageKind, PropertyValue, WorkspaceId};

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
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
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

/// Someone who can edit the workspace lists another person's private page there. It stays that
/// person's: what they write about it goes in their tree, and nothing of it in the workspace.
#[test]
fn a_private_page_listed_in_the_workspace_too_stays_private() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "Diary").unwrap().id();
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(page, Some(tree)).unwrap();

    let mut theirs = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    let before = theirs.version();
    let stand_in = drusite_crdt::Page::create_same(page, &[]).unwrap();
    theirs
        .place_page(&stand_in, None, "Mine now", PageKind::Page, &[])
        .unwrap();
    ws.import(&theirs.export_updates(&before).unwrap()).unwrap();
    assert_eq!(ws.tree_of(page), Some(tree));
    assert_eq!(titles(&ws), vec![("Diary".into(), None)]);

    let (all, own) = (ws.version(), ws.tree_version(tree).unwrap());
    ws.set_title(page, "Diary of a secret").unwrap();
    ws.create_page(Some(page), "Inside it").unwrap();
    assert_eq!(ws.version(), all, "nothing was written in the workspace");
    assert_ne!(ws.tree_version(tree).unwrap(), own);
    // The same when it's opened again.
    let mut again = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    again
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(again.tree_of(page), Some(tree));
    assert_eq!(again.title(page).unwrap(), "Diary of a secret");
    // Whoever has the tree can still give the page to everyone.
    ws.move_to_tree(page, None).unwrap();
    assert_eq!(ws.tree_of(page), None);
}

/// What someone who can edit a tree can send with a client of their own: a change to what the
/// tree says it is.
fn renamed_to(ws: &Workspace, tree: WorkspaceId, id: &str) -> Vec<u8> {
    let doc = loro::LoroDoc::new();
    doc.import(&ws.tree_export_snapshot(tree).unwrap()).unwrap();
    let before = doc.oplog_vv();
    doc.get_map("meta").insert("workspace", id).unwrap();
    doc.commit();
    doc.export(loro::ExportMode::updates(&before)).unwrap()
}

#[test]
fn a_refused_change_to_a_tree_leaves_nothing_behind() {
    let mut ws = Workspace::create().unwrap();
    let plan = ws.create_page(None, "Plan").unwrap().id();
    let tree = ws.create_tree().unwrap();
    let other = ws.create_tree().unwrap();
    ws.move_to_tree(plan, Some(tree)).unwrap();
    let mut friend = Workspace::create().unwrap();
    friend
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    let (version, peer) = (ws.tree_version(tree).unwrap(), ws.tree_peer(tree).unwrap());
    for id in ["not an ID", &other.to_string()] {
        let bad = renamed_to(&ws, tree, id);
        // Sent again, it's still refused: nothing of it was kept to be saved.
        for _ in 0..3 {
            assert!(matches!(
                ws.tree_import(tree, &bad),
                Err(Error::WrongDocument)
            ));
            assert_eq!(ws.tree_version(tree).unwrap(), version);
            assert!(ws.tree_export_pending(tree).unwrap().is_none());
        }
        // A device that gets the tree with it for the first time has the tree without it.
        let whole = ws.tree_export_snapshot(tree).unwrap();
        let mut new = Workspace::create().unwrap();
        new.attach_tree(tree, &[&whole, &bad]).unwrap();
        assert_eq!(new.tree_version(tree).unwrap(), version);
    }
    // Saved and opened again, the tree is what it was.
    let mut again = Workspace::load(&ws.export_snapshot().unwrap()).unwrap();
    again
        .attach_tree(tree, &[&ws.tree_export_snapshot(tree).unwrap()])
        .unwrap();
    assert_eq!(again.title(plan).unwrap(), "Plan");
    // This device's edits go on, as this device's, and reach the others; so do theirs.
    assert_eq!(ws.tree_peer(tree).unwrap(), peer);
    ws.set_title(plan, "Plan B").unwrap();
    friend
        .tree_import(tree, &ws.tree_export_updates(tree, &version).unwrap())
        .unwrap();
    assert_eq!(friend.title(plan).unwrap(), "Plan B");
    let before = ws.tree_version(tree).unwrap();
    friend.set_title(plan, "Plan C").unwrap();
    ws.tree_import(tree, &friend.tree_export_updates(tree, &before).unwrap())
        .unwrap();
    assert_eq!(ws.title(plan).unwrap(), "Plan C");
}

/// The change that doesn't belong comes before one it follows on, so it waits, looking like any
/// other, and is only seen for what it is when that one comes.
#[test]
fn a_change_that_waited_and_doesnt_belong_goes_when_its_turn_comes() {
    let mut ws = Workspace::create().unwrap();
    let plan = ws.create_page(None, "Plan").unwrap().id();
    let tree = ws.create_tree().unwrap();
    ws.move_to_tree(plan, Some(tree)).unwrap();
    let whole = ws.tree_export_snapshot(tree).unwrap();
    let fresh = || {
        let mut w = Workspace::create().unwrap();
        w.attach_tree(tree, &[&whole]).unwrap();
        w
    };
    let mut editor = fresh();
    let start = editor.tree_version(tree).unwrap();
    editor.set_title(plan, "Plan B").unwrap();
    let good = editor.tree_export_updates(tree, &start).unwrap();
    let bad = renamed_to(&editor, tree, "not an ID");

    let mut live = fresh();
    live.tree_import(tree, &bad).unwrap();
    assert_eq!(live.title(plan).unwrap(), "Plan");
    live.tree_import(tree, &good).unwrap();
    assert_eq!(live.title(plan).unwrap(), "Plan B");
    assert!(live.tree_import(tree, &bad).is_err());
    // Both were stored as they came, and the workspace still opens.
    let mut again = Workspace::create().unwrap();
    again.attach_tree(tree, &[&whole, &bad, &good]).unwrap();
    assert_eq!(again.title(plan).unwrap(), "Plan B");
}

#[test]
fn a_tree_is_attached_only_as_the_one_it_was_sent_as() {
    let mut ws = Workspace::create().unwrap();
    let tree = ws.create_tree().unwrap();
    let whole = ws.tree_export_snapshot(tree).unwrap();
    let mut other = Workspace::create().unwrap();
    assert!(matches!(
        other.attach_tree(WorkspaceId::new(), &[&whole]),
        Err(Error::WrongDocument)
    ));
    assert!(other.tree_ids().is_empty());
    other.attach_tree(tree, &[&whole]).unwrap();
    assert_eq!(other.tree_ids(), [tree]);
}
