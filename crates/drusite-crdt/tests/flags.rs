// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's lock and its "Expand in sidebar" choice: both sync between devices and stay out of
//! version history; a choice holds for the pages inside, those made later included, until one of
//! them chooses differently.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::{Entry, Workspace};
use drusite_model::PageId;

fn fork(ws: &Workspace) -> Workspace {
    Workspace::load(&ws.export_snapshot().unwrap()).unwrap()
}

fn sync(a: &mut Workspace, b: &mut Workspace) {
    b.import(&a.export_updates(&b.version()).unwrap()).unwrap();
    a.import(&b.export_updates(&a.version()).unwrap()).unwrap();
}

fn page(ws: &mut Workspace, parent: Option<PageId>, title: &str) -> PageId {
    ws.create_page(parent, title).unwrap().id()
}

fn listed(ws: &Workspace, page: PageId) -> drusite_crdt::PageNode {
    ws.pages()
        .unwrap()
        .into_iter()
        .find(|n| n.id == page)
        .unwrap()
}

#[test]
fn a_lock_syncs_and_comes_off() {
    let mut a = Workspace::create().unwrap();
    let p = page(&mut a, None, "Plans");
    let mut b = fork(&a);
    assert!(!a.locked(p).unwrap());

    a.set_locked(p, true).unwrap();
    assert!(a.locked(p).unwrap());
    assert!(listed(&a, p).locked);
    sync(&mut a, &mut b);
    assert!(b.locked(p).unwrap());

    b.set_locked(p, false).unwrap();
    sync(&mut a, &mut b);
    assert!(!a.locked(p).unwrap());
    assert!(!listed(&a, p).locked);
}

#[test]
fn locking_and_the_sidebar_switch_are_not_part_of_a_version() {
    assert!(!Entry::covers("locked"));
    assert!(!Entry::covers("expand"));
}

#[test]
fn expanding_is_on_unless_a_page_or_one_above_it_says_otherwise() {
    let mut ws = Workspace::create().unwrap();
    let lab = page(&mut ws, None, "Sigma Lab");
    let apps = page(&mut ws, Some(lab), "Apps");
    let drusite = page(&mut ws, Some(apps), "Drusite");
    assert!(ws.expands(drusite).unwrap());
    assert_eq!(listed(&ws, drusite).expand, None);

    // Off at the top: everything inside follows, and so does a page made later.
    ws.set_expands(lab, false).unwrap();
    assert_eq!(listed(&ws, lab).expand, Some(false));
    for p in [lab, apps, drusite] {
        assert!(!ws.expands(p).unwrap());
    }
    let later = page(&mut ws, Some(apps), "Immich");
    assert!(!ws.expands(later).unwrap());

    // A page inside can choose differently, for itself and what's inside it.
    ws.set_expands(apps, true).unwrap();
    assert!(!ws.expands(lab).unwrap());
    assert!(ws.expands(apps).unwrap());
    assert!(ws.expands(drusite).unwrap());

    // Choosing again at the top takes the choices inside away: it holds for all of them.
    ws.set_expands(lab, false).unwrap();
    assert_eq!(listed(&ws, apps).expand, None);
    for p in [lab, apps, drusite, later] {
        assert!(!ws.expands(p).unwrap());
    }
    ws.set_expands(lab, true).unwrap();
    for p in [lab, apps, drusite, later] {
        assert!(ws.expands(p).unwrap());
    }
}

#[test]
fn an_expand_choice_syncs_and_moves_with_its_page() {
    let mut a = Workspace::create().unwrap();
    let journal = page(&mut a, None, "Journal");
    let day = page(&mut a, Some(journal), "Monday");
    let other = page(&mut a, None, "Other");
    let mut b = fork(&a);
    a.set_expands(journal, false).unwrap();
    sync(&mut a, &mut b);
    assert!(!b.expands(day).unwrap());
    // Moved out, the page takes its new parent's choice.
    b.move_page(day, Some(other), 0).unwrap();
    sync(&mut a, &mut b);
    assert!(a.expands(day).unwrap());
}
