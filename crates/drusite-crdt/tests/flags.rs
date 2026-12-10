// SPDX-License-Identifier: AGPL-3.0-or-later

//! A page's lock syncs between devices and stays out of version history.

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
fn locking_is_not_part_of_a_version() {
    assert!(!Entry::covers("locked"));
}
