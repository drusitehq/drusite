// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two devices that make or change the same thing without having heard of each other.

#![allow(clippy::unwrap_used)]

use drusite_crdt::{Page, Workspace};
use drusite_model::{Block, BlockKind, PageId, PageKind};

const DAY: u64 = 1_797_811_200_000;

fn day() -> PageId {
    PageId::derived(DAY, &[b"journal", b"2026-12-21"])
}

fn texts(page: &Page) -> Vec<String> {
    page.blocks().unwrap().iter().map(Block::text).collect()
}

/// A template: a heading and an empty to-do.
fn template(title: &str) -> Vec<Block> {
    let mut page = Page::create().unwrap();
    let first = page.order()[0];
    page.set_kind(
        first,
        &BlockKind::Heading {
            level: drusite_model::HeadingLevel::H2,
        },
    )
    .unwrap();
    page.insert_text(first, 0, title).unwrap();
    page.insert_block_after(Some(first), BlockKind::Todo { checked: false })
        .unwrap();
    page.blocks().unwrap()
}

fn merge(a: &mut Page, b: &mut Page) {
    let (va, vb) = (a.version(), b.version());
    let (ua, ub) = (
        a.export_updates(&vb).unwrap(),
        b.export_updates(&va).unwrap(),
    );
    a.import(&ub).unwrap();
    b.import(&ua).unwrap();
    assert_eq!(a.blocks().unwrap(), b.blocks().unwrap());
    // And from nothing, as a new device gets it.
    let new = Page::load(&a.export_snapshot().unwrap()).unwrap();
    assert_eq!(new.blocks().unwrap(), a.blocks().unwrap());
    assert!(a.layout_is_consistent() && b.layout_is_consistent());
}

#[test]
fn a_page_made_twice_is_one_page() {
    let blocks = template("Morning");
    // The template as another device has it: the same, except its blocks' own IDs.
    let mut a = Page::create_same(day(), &blocks).unwrap();
    let mut b = Page::create_same(day(), &template("Morning")).unwrap();
    assert_eq!(a.id(), day());
    assert_eq!(
        a.blocks().unwrap(),
        b.blocks().unwrap(),
        "the blocks' IDs too"
    );
    assert_eq!(a.version(), b.version());
    assert_ne!(a.peer(), b.peer(), "each writes as itself from here on");

    let (heading, todo) = (a.order()[0], a.order()[1]);
    a.insert_text(todo, 0, "from the Mac").unwrap();
    b.insert_text(heading, 7, " and evening").unwrap();
    merge(&mut a, &mut b);
    assert_eq!(texts(&a), ["Morning and evening", "from the Mac"]);
}

#[test]
fn a_page_made_from_two_templates_has_both() {
    let mut a = Page::create_same(day(), &template("Old template")).unwrap();
    let mut b = Page::create_same(day(), &template("New template")).unwrap();
    let last = a.order()[1];
    a.insert_text(last, 0, "from the Mac").unwrap();
    merge(&mut a, &mut b);
    let all = texts(&a).join("|");
    for t in ["Old template", "New template", "from the Mac"] {
        assert!(all.contains(t), "{t}: {all}");
    }
    let mut c = Page::create_same(day(), &[]).unwrap();
    let first = c.order()[0];
    c.insert_text(first, 0, "no template").unwrap();
    merge(&mut a, &mut c);
    assert!(texts(&a).join("|").contains("no template"));
}

/// What the shared writers write must never change under the same name (`SAME` in `page.rs`): a
/// device with this version and one with the next would each have its own idea of the same change,
/// and their pages would never agree again. If this fails, name the new way (`same page 2`).
#[test]
fn what_makes_a_page_the_same_is_pinned() {
    let blocks = template("Morning");
    let page = Page::create_same(day(), &blocks).unwrap();
    let empty = Page::create_same(day(), &[]).unwrap();
    let hash = |p: &Page| {
        let doc = loro::LoroDoc::new();
        doc.import(&p.export_snapshot().unwrap()).unwrap();
        let mut json = serde_json::to_value(
            doc.export_json_updates(&loro::VersionVector::default(), &doc.oplog_vv())
                .unwrap(),
        )
        .unwrap();
        for c in json["changes"].as_array_mut().unwrap() {
            c["timestamp"] = 0.into();
        }
        // Which order `serde_json` keeps keys in depends on what else is in the build.
        json.sort_all_objects();
        drusite_model::derive(&[json.to_string().as_bytes()])[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert_eq!(
        (hash(&empty).as_str(), hash(&page).as_str()),
        ("6dc3446044224870", "cad44b8130312195")
    );
}

fn sync(a: &mut Workspace, b: &mut Workspace) {
    for _ in 0..2 {
        let ua = a.export_updates(&b.version()).unwrap();
        let ub = b.export_updates(&a.version()).unwrap();
        a.import(&ub).unwrap();
        b.import(&ua).unwrap();
        for w in [&mut *a, &mut *b] {
            let _ = w.merge_twins().unwrap();
            w.take_old_renames().unwrap();
        }
    }
    let (pa, pb) = (a.pages().unwrap(), b.pages().unwrap());
    assert_eq!(pa, pb);
}

fn two() -> (Workspace, Workspace, PageId) {
    let mut a = Workspace::create().unwrap();
    let notes = a.create_page(None, "Notes").unwrap().id();
    let b = Workspace::load(&a.export_snapshot().unwrap()).unwrap();
    (a, b, notes)
}

/// Both renames' names, for the pairs of edits of one name.
#[test]
fn edits_of_one_name_merge_or_one_counts() {
    // What it was, the two names, and what they make: one of them, or both edits.
    let cases = [
        ("Notes", "Garden", "Kitchen", None),
        ("Notes", "Nodes", "Nudes", None),
        ("Notes", "Notes!", "Notes?", None),
        ("", "Garden", "Kitchen", None),
        ("Notes", "Garden", "Garden", None),
        ("Plan 2025", "Plan 2026", "Budget 2025", Some("Budget 2026")),
        (
            "Meeting notes",
            "Weekly meeting notes",
            "Meeting notes, Tuesday",
            Some("Weekly meeting notes, Tuesday"),
        ),
        (
            "Trip to Rome",
            "Trip to Oslo",
            "Our trip to Rome",
            Some("Our trip to Oslo"),
        ),
        (
            "Trip to Rome",
            "Rome",
            "Trip to Rome 2027",
            Some("Rome 2027"),
        ),
    ];
    for (was, one, two_, both) in cases {
        for flip in [false, true] {
            let (mut a, mut b, page) = two();
            a.set_title(page, was).unwrap();
            sync(&mut a, &mut b);
            let (x, y) = if flip { (two_, one) } else { (one, two_) };
            a.set_title(page, x).unwrap();
            b.set_title(page, y).unwrap();
            sync(&mut a, &mut b);
            let title = a.title(page).unwrap();
            match both {
                Some(both) => assert_eq!(title, both),
                None => assert!(
                    title == one || title == two_,
                    "{was}, {one}, {two_}: {title}"
                ),
            }
            assert_eq!(b.title(page).unwrap(), title);
        }
    }
}

#[test]
fn renamed_twice_at_once_a_page_has_one_of_the_names() {
    let (mut a, mut b, notes) = two();
    a.set_title(notes, "Garden").unwrap();
    b.set_title(notes, "Kitchen").unwrap();
    sync(&mut a, &mut b);
    let name = a.title(notes).unwrap();
    assert!(name == "Garden" || name == "Kitchen", "{name}");
    // And the next rename is just that.
    b.set_title(notes, "Cellar").unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.title(notes).unwrap(), "Cellar");
    let new = Workspace::load(&a.export_snapshot().unwrap()).unwrap();
    assert_eq!(new.title(notes).unwrap(), "Cellar");
}

/// An app from before names writes only the text: its rename counts.
#[test]
fn an_older_apps_rename_counts() {
    let (mut a, mut b, notes) = two();
    a.set_title(notes, "Garden").unwrap();
    sync(&mut a, &mut b);
    let old = loro::LoroDoc::new();
    old.import(&a.export_snapshot().unwrap()).unwrap();
    let tree = old.get_tree("pages");
    let meta = tree.get_meta(tree.nodes()[0]).unwrap();
    let title = meta
        .get("title")
        .unwrap()
        .into_container()
        .unwrap()
        .into_text()
        .unwrap();
    title.delete(0, 6).unwrap();
    title.insert(0, "Shed").unwrap();
    old.commit();
    b.import(&old.export(loro::ExportMode::updates(&b.version())).unwrap())
        .unwrap();
    assert!(b.take_old_renames().unwrap());
    assert_eq!(b.title(notes).unwrap(), "Shed");
    sync(&mut a, &mut b);
    assert_eq!(a.title(notes).unwrap(), "Shed");
}

#[test]
fn a_page_listed_twice_becomes_one_entry() {
    let (mut a, mut b, _) = two();
    let mut made = Vec::new();
    for (w, child) in [(&mut a, "on the Mac"), (&mut b, "on the phone")] {
        assert!(!w.knew_page(day()));
        let page = Page::create_same(day(), &[]).unwrap();
        w.place_page(&page, None, "Monday", PageKind::Page, &[])
            .unwrap();
        assert!(w.knew_page(day()));
        made.push(w.create_page(Some(day()), child).unwrap().id());
    }
    b.trash_page(day(), 5).unwrap();
    sync(&mut a, &mut b);
    for w in [&mut a, &mut b] {
        let pages = w.pages().unwrap();
        assert_eq!(pages.iter().filter(|p| p.id == day()).count(), 1);
        let entry = pages.iter().find(|p| p.id == day()).unwrap();
        assert_eq!(entry.children.len(), 2, "both subpages");
        assert!(
            !w.is_trashed(day()).unwrap(),
            "kept on one device, it stays"
        );
    }
    // Deleted, it's gone: there's no other entry for it to come back from.
    a.delete_page(day()).unwrap();
    sync(&mut a, &mut b);
    assert!(b.pages().unwrap().iter().all(|p| p.id != day()));
    assert!(b.knew_page(day()));
}

/// Imports each other's changes, and splits what's this device's to split, as the apps do.
fn meet(a: &mut Page, b: &mut Page) {
    for _ in 0..3 {
        for flip in [false, true] {
            let (to, from) = if flip {
                (&mut *b, &mut *a)
            } else {
                (&mut *a, &mut *b)
            };
            let before = to.version();
            let patch = to.import(&from.export_updates(&before).unwrap()).unwrap();
            let me = to.peer();
            to.part_beginnings(&before, &patch.updated, |p| p == me)
                .unwrap();
        }
    }
    assert_eq!(a.blocks().unwrap(), b.blocks().unwrap());
    assert!(a.layout_is_consistent() && b.layout_is_consistent());
}

fn pair(blocks: &[Block]) -> (Page, Page) {
    (
        Page::create_same(day(), blocks).unwrap(),
        Page::create_same(day(), blocks).unwrap(),
    )
}

#[test]
fn two_beginnings_are_two_blocks() {
    for _ in 0..20 {
        let (mut a, mut b) = pair(&[]);
        let first = a.order()[0];
        a.insert_text(first, 0, "Rain all morning. 🌧").unwrap();
        b.insert_text(first, 0, "Dinner with Sam.").unwrap();
        meet(&mut a, &mut b);
        let mut all = texts(&a);
        all.sort();
        assert_eq!(all, ["Dinner with Sam.", "Rain all morning. 🌧"]);
    }
}

#[test]
fn two_beginnings_with_more_below_keep_their_lines() {
    for _ in 0..20 {
        let (mut a, mut b) = pair(&[]);
        for (p, lines) in [(&mut a, ["Rain.", "Tea."]), (&mut b, ["Dinner.", "Sam."])] {
            let first = p.order()[0];
            p.insert_text(first, 0, lines[0]).unwrap();
            let (next, _) = p
                .split(first, lines[0].len(), BlockKind::Paragraph)
                .unwrap();
            p.insert_text(next, 0, lines[1]).unwrap();
        }
        meet(&mut a, &mut b);
        let all = texts(&a);
        assert!(
            all == ["Rain.", "Tea.", "Dinner.", "Sam."]
                || all == ["Dinner.", "Sam.", "Rain.", "Tea."],
            "{all:?}"
        );
    }
}

#[test]
fn writing_on_in_a_line_stays_one_line() {
    let (mut a, mut b) = pair(&[]);
    let first = a.order()[0];
    a.insert_text(first, 0, "Hello").unwrap();
    meet(&mut a, &mut b);
    // At its end, at its start, and one after the other.
    a.insert_text(first, 5, " from the Mac").unwrap();
    b.insert_text(first, 5, " from the phone").unwrap();
    meet(&mut a, &mut b);
    a.insert_text(first, 0, "Oh. ").unwrap();
    b.insert_text(first, 0, "So: ").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a).len(), 1, "{:?}", texts(&a));
    b.insert_text(first, 0, "1").unwrap();
    meet(&mut a, &mut b);
    a.insert_text(first, 1, "2").unwrap();
    meet(&mut a, &mut b);
    assert_eq!(texts(&a).len(), 1);
}

/// A device that goes away again before it hears its entry was put aside goes on writing under it:
/// that's all still there, the values it set too.
#[test]
fn what_turns_up_in_a_stand_in_goes_to_the_page() {
    // Whichever of the two devices' entries stays.
    for _ in 0..20 {
        let (mut a, mut b, _) = two();
        for w in [&mut a, &mut b] {
            let page = Page::create_same(day(), &[]).unwrap();
            w.place_page(&page, None, "Journal", PageKind::Page, &[])
                .unwrap();
        }
        // `a` hears of `b`'s, and puts one aside; `b` hears nothing, and goes on.
        a.import(&b.export_updates(&a.version()).unwrap()).unwrap();
        assert!(a.merge_twins().unwrap());
        assert!(!a.merge_twins().unwrap(), "once");
        let later = b.create_page(Some(day()), "a later day").unwrap().id();
        b.set_title(day(), "My journal").unwrap();
        let under = b.create_page(Some(later), "under it").unwrap().id();
        sync(&mut a, &mut b);
        for w in [&a, &b] {
            let pages = w.pages().unwrap();
            let journal = pages.iter().find(|p| p.id == day()).unwrap();
            assert_eq!(journal.children, [later]);
            assert_eq!(journal.title, "My journal");
            assert!(
                pages
                    .iter()
                    .any(|p| p.id == under && p.parent == Some(later))
            );
        }
        // Deleted for good, it's gone with what it stood for.
        b.delete_page(day()).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.pages().unwrap().len(), 1);
    }
}
