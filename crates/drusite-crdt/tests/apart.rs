// SPDX-License-Identifier: AGPL-3.0-or-later

//! Two devices that make or change the same thing without having heard of each other.

#![allow(clippy::unwrap_used)]

use drusite_crdt::{Page, Pair, Workspace};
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
        ("6dc3446044224870", "a124d303ca3ce51c")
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

thread_local! {
    /// What each device, by the writers it was, waits to do something about.
    static WAITING: std::cell::RefCell<std::collections::HashMap<u64, Vec<Pair>>> =
        std::cell::RefCell::default();
}

/// `to` hears what `from` has, and parts what's its to part, as the apps do.
fn hear(to: &mut Page, from: &Page, own: &[u64]) {
    let before = to.version();
    let patch = to.import(&from.export_updates(&before).unwrap()).unwrap();
    let parted = to
        .part_clashes(&before, &patch.updated, &patch.removed, |p| {
            own.contains(&p)
        })
        .unwrap();
    WAITING.with_borrow_mut(|w| w.entry(own[0]).or_default().extend(parted.waiting));
}

/// A few seconds have gone by.
fn wait(page: &mut Page, own: &[u64]) {
    let waiting = WAITING.with_borrow_mut(|w| w.remove(&own[0]).unwrap_or_default());
    page.part_waiting(&waiting, |p| own.contains(&p)).unwrap();
}

/// Imports each other's changes, waits, and does so again.
fn meet_as(a: &mut Page, b: &mut Page, own: [&[u64]; 2]) {
    for _ in 0..3 {
        for _ in 0..3 {
            hear(b, a, own[1]);
            hear(a, b, own[0]);
        }
        wait(a, own[0]);
        wait(b, own[1]);
    }
    assert_eq!(a.blocks().unwrap(), b.blocks().unwrap());
    assert!(a.layout_is_consistent() && b.layout_is_consistent());
}

fn meet(a: &mut Page, b: &mut Page) {
    let (pa, pb) = (a.peer(), b.peer());
    meet_as(a, b, [&[pa], &[pb]]);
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

/// The lines of a page that starts as `lines`, after `a` and `b` each wrote on it without having
/// heard of the other.
///
/// Which of the two comes first is Loro's to say, so there can be two ways it comes out.
fn either(
    lines: &[(BlockKind, &str)],
    a: impl Fn(&mut Page),
    b: impl Fn(&mut Page),
) -> Vec<Vec<(BlockKind, String)>> {
    let mut start = Page::create().unwrap();
    let mut last = start.order()[0];
    for (i, (kind, text)) in lines.iter().enumerate() {
        if i == 0 {
            start.set_kind(last, kind).unwrap();
        } else {
            last = start
                .insert_block_after(Some(last), kind.clone())
                .unwrap()
                .0;
        }
        start.insert_text(last, 0, text).unwrap();
    }
    let mut found: Vec<Vec<(BlockKind, String)>> = Vec::new();
    for _ in 0..16 {
        let bytes = start.export_snapshot().unwrap();
        let (mut x, mut y) = (Page::load(&bytes).unwrap(), Page::load(&bytes).unwrap());
        a(&mut x);
        b(&mut y);
        meet(&mut x, &mut y);
        meet(&mut x, &mut y);
        let mut now: Vec<_> = x
            .blocks()
            .unwrap()
            .iter()
            .map(|b| (b.kind.clone(), b.text()))
            .collect();
        now.sort_by(|a, b| a.1.cmp(&b.1));
        if !found.contains(&now) {
            found.push(now);
        }
    }
    found
}

/// The same, where it comes out one way but for the order.
fn both(
    lines: &[(BlockKind, &str)],
    a: impl Fn(&mut Page),
    b: impl Fn(&mut Page),
) -> Vec<(BlockKind, String)> {
    let mut found = either(lines, a, b);
    assert_eq!(found.len(), 1, "{found:?}");
    found.remove(0)
}

/// Types at the end of the line that starts with `at`.
fn end(p: &mut Page, at: &str, text: &str) {
    let block = p
        .blocks()
        .unwrap()
        .into_iter()
        .find(|b| b.text().starts_with(at))
        .unwrap();
    p.insert_text(block.id, block.text().encode_utf16().count(), text)
        .unwrap();
}

const P: BlockKind = BlockKind::Paragraph;

fn lines(of: &[(BlockKind, String)]) -> Vec<&str> {
    of.iter().map(|(_, t)| t.as_str()).collect()
}

#[test]
fn two_answers_are_two_lines() {
    let got = both(
        &[(P, "Energy: ")],
        |p| end(p, "Energy", "4"),
        |p| end(p, "Energy", "3"),
    );
    assert_eq!(lines(&got), ["Energy: 3", "Energy: 4"]);

    // In the middle, and typed over the same word.
    let got = both(
        &[(P, "Slept  hours")],
        |p| {
            p.insert_text(p.order()[0], 6, "7").unwrap();
        },
        |p| {
            p.insert_text(p.order()[0], 6, "6,5").unwrap();
        },
    );
    assert_eq!(lines(&got), ["Slept 6,5 hours", "Slept 7 hours"]);
    let over = |text: &'static str| {
        move |p: &mut Page| {
            let id = p.order()[0];
            p.delete_text(id, 11, 1).unwrap();
            p.insert_text(id, 11, text).unwrap();
        }
    };
    let got = both(&[(P, "Meeting at 3 with Sam")], over("4"), over("5"));
    assert_eq!(
        lines(&got),
        ["Meeting at 4 with Sam", "Meeting at 5 with Sam"]
    );

    // Two places in a line at once, still each as it was.
    let twice = |hours: &'static str, how: &'static str| {
        move |p: &mut Page| {
            end(p, "Slept", how);
            p.insert_text(p.order()[0], 6, hours).unwrap();
        }
    };
    let got = both(
        &[(P, "Slept  hours, ")],
        twice("7", "well"),
        twice("6", "badly"),
    );
    assert_eq!(lines(&got), ["Slept 6 hours, badly", "Slept 7 hours, well"]);
}

#[test]
fn a_second_line_keeps_its_kind_and_look() {
    let todo = BlockKind::Todo { checked: true };
    let mut start = Page::create().unwrap();
    let id = start.order()[0];
    start.set_kind(id, &todo).unwrap();
    start.insert_text(id, 0, "Call: ").unwrap();
    start
        .format(id, 0, 4, &drusite_model::Mark::Bold, true)
        .unwrap();
    start.set_color(id, Some(drusite_model::Hue::Red)).unwrap();
    let bytes = start.export_snapshot().unwrap();
    let (mut a, mut b) = (Page::load(&bytes).unwrap(), Page::load(&bytes).unwrap());
    end(&mut a, "Call", "Sam");
    end(&mut b, "Call", "Priya");
    meet(&mut a, &mut b);
    let blocks = a.blocks().unwrap();
    assert_eq!(blocks.len(), 2);
    for b in blocks {
        assert_eq!(b.kind, todo);
        assert_eq!(b.style.color, Some(drusite_model::Hue::Red));
        assert_eq!(b.spans.len(), 2, "{b:?}");
        assert_eq!(b.spans[0].text, "Call");
        assert!(b.spans[0].marks.bold && !b.spans[1].marks.bold);
    }
}

#[test]
fn what_isnt_a_clash_stays_in_the_line() {
    // Different places.
    let got = both(
        &[(P, "Hello there")],
        |p| end(p, "Hello", " Sam"),
        |p| {
            p.insert_text(p.order()[0], 0, "Oh. ").unwrap();
        },
    );
    assert_eq!(lines(&got), ["Oh. Hello there Sam"]);
    // The same answer.
    let same = |p: &mut Page| end(p, "Energy", "4");
    assert_eq!(lines(&both(&[(P, "Energy: ")], same, same)), ["Energy: 4"]);
    // Sentences, after one and between two.
    let found = either(
        &[(P, "Rain all day.")],
        |p| end(p, "Rain", " Then tea."),
        |p| end(p, "Rain", " Then Sam came."),
    );
    for got in found {
        let got = lines(&got).join("|");
        assert!(
            [
                "Rain all day. Then tea.|Then Sam came.",
                "Rain all day. Then Sam came.|Then tea."
            ]
            .contains(&got.as_str()),
            "{got}"
        );
    }
    let between = |text: &'static str| {
        move |p: &mut Page| {
            p.insert_text(p.order()[0], 5, text).unwrap();
        }
    };
    for got in either(&[(P, "Rain. Bed.")], between(" Tea."), between(" Soup.")) {
        let got = lines(&got).join("|");
        assert!(
            ["Rain. Tea. Soup. Bed.", "Rain. Soup. Tea. Bed."].contains(&got.as_str()),
            "{got}"
        );
    }
}

#[test]
fn a_long_line_isnt_repeated() {
    let long = "and so on ".repeat(20);
    let found = either(
        &[(P, &long)],
        |p| end(p, "and", "to Rome"),
        |p| end(p, "and", "to Oslo"),
    );
    for got in found {
        let got = lines(&got);
        assert_eq!(got.len(), 2);
        assert_eq!(got.iter().map(|l| l.len()).min(), Some(7), "{got:?}");
    }
    let at = |text: &'static str| {
        move |p: &mut Page| {
            p.insert_text(p.order()[0], 7, text).unwrap();
        }
    };
    for got in either(&[(P, &long)], at("4"), at("5")) {
        let got = lines(&got);
        assert_eq!(got.len(), 1);
        assert!(
            got[0].starts_with("and so 4 5on ") || got[0].starts_with("and so 5 4on "),
            "{got:?}"
        );
    }
}

#[test]
fn a_line_in_code_or_a_table_stays_in_its_block() {
    let code = BlockKind::Code {
        language: "sh".into(),
        wrap: false,
        caption: String::new(),
    };
    let set = |text: &'static str| {
        move |p: &mut Page| {
            p.insert_text(p.order()[0], 8, text).unwrap();
        }
    };
    for got in either(&[(code, "a=1\n  b=\nc=3")], set("4"), set("5")) {
        assert_eq!(got.len(), 1);
        assert!(
            ["a=1\n  b=4\n  b=5\nc=3", "a=1\n  b=5\n  b=4\nc=3"].contains(&got[0].1.as_str()),
            "{got:?}"
        );
    }
    let table = BlockKind::Table {
        header_row: false,
        header_column: false,
        fit_width: false,
        widths: vec![],
        caption: String::new(),
    };
    let cells = "Slept\u{1F}\u{1E}Mood\u{1F}ok";
    let cell = |text: &'static str| {
        move |p: &mut Page| {
            p.insert_text(p.order()[0], 6, text).unwrap();
        }
    };
    for got in either(&[(table, cells)], cell("7"), cell("6")) {
        assert_eq!(got.len(), 1);
        assert!(
            [
                "Slept\u{1F}7\n6\u{1E}Mood\u{1F}ok",
                "Slept\u{1F}6\n7\u{1E}Mood\u{1F}ok"
            ]
            .contains(&got[0].1.as_str()),
            "{got:?}"
        );
    }
}

#[test]
fn what_was_typed_in_a_deleted_block_keeps_its_line() {
    let todo = || BlockKind::Todo { checked: false };
    let h = || BlockKind::Heading {
        level: drusite_model::HeadingLevel::H2,
    };
    for text in ["", "Old"] {
        let start = [(h(), "List"), (todo(), text), (todo(), "Read")];
        let got = both(
            &start,
            |p| {
                let id = p.order()[1];
                p.insert_text(id, text.len(), "Fix the tap").unwrap();
            },
            |p| {
                p.delete_block(p.order()[1]).unwrap();
            },
        );
        assert_eq!(
            got,
            [(todo(), "Fix the tap"), (h(), "List"), (todo(), "Read")]
                .map(|(k, t)| (k, t.to_owned()))
        );
    }
    // Two in a row, both written in.
    let start = [(h(), "List"), (todo(), ""), (todo(), "")];
    let got = both(
        &start,
        |p| {
            let ids = p.order();
            p.insert_text(ids[1], 0, "Fix the tap").unwrap();
            p.insert_text(ids[2], 0, "Buy leeks").unwrap();
        },
        |p| {
            for id in &p.order()[1..] {
                p.delete_block(*id).unwrap();
            }
        },
    );
    assert_eq!(lines(&got), ["Buy leeks", "Fix the tap", "List"]);
    // Joined to the line before on purpose, it stays joined.
    let got = both(
        &[(P, "One"), (P, " two")],
        |p| end(p, " two", " three"),
        |p| {
            p.join(p.order()[1]).unwrap();
        },
    );
    assert_eq!(lines(&got), ["One two three"]);
}

/// The app was closed and opened while away, so one device wrote as two writers.
#[test]
fn a_line_written_in_two_sittings_is_one_answer() {
    for _ in 0..20 {
        let mut start = Page::create().unwrap();
        let first = start.order()[0];
        start.insert_text(first, 0, "Slept: ").unwrap();
        let bytes = start.export_snapshot().unwrap();
        let mut a = Page::load(&bytes).unwrap();
        end(&mut a, "Slept", "7");
        let mut own = vec![a.peer()];
        a = Page::load(&a.export_snapshot().unwrap()).unwrap();
        end(&mut a, "Slept", " hours");
        own.push(a.peer());
        let mut b = Page::load(&bytes).unwrap();
        end(&mut b, "Slept", "6.5");
        let me = b.peer();
        meet_as(&mut a, &mut b, [&own, &[me]]);
        let mut got = texts(&a);
        got.sort();
        assert_eq!(got, ["Slept: 6.5", "Slept: 7 hours"]);
        assert_eq!(texts(&a), texts(&b));
    }
}

/// Three devices, meeting in any order, one pair at a time.
fn three(line: &str, answers: [&str; 3], round: usize) -> Vec<String> {
    let mut start = Page::create().unwrap();
    let first = start.order()[0];
    start.insert_text(first, 0, line).unwrap();
    let bytes = start.export_snapshot().unwrap();
    let mut p: Vec<Page> = (0..3).map(|_| Page::load(&bytes).unwrap()).collect();
    for (p, text) in p.iter_mut().zip(answers) {
        p.insert_text(first, line.len(), text).unwrap();
    }
    for step in 0..8 {
        let (i, j) = [(0, 1), (1, 2), (0, 2)][(step + round) % 3];
        let (left, right) = p.split_at_mut(j);
        meet(&mut left[i], &mut right[0]);
    }
    let mut got = texts(&p[0]);
    assert_eq!(got, texts(&p[2]));
    got.sort();
    got
}

#[test]
fn three_answers_are_three_lines() {
    for round in 0..24 {
        let got = three("Slept: ", ["7", "6", "8"], round);
        assert_eq!(got, ["Slept: 6", "Slept: 7", "Slept: 8"]);
    }
}

/// Two of three gave the same answer. It's there once where the first is above, and twice at worst;
/// it's never gone.
#[test]
fn the_same_answer_from_two_of_three_is_never_lost() {
    let mut once = 0;
    for round in 0..200 {
        let got = three("Energy: ", ["4", "3", "4"], round);
        let fours = got.iter().filter(|l| *l == "Energy: 4").count();
        let threes = got.iter().filter(|l| *l == "Energy: 3").count();
        assert!((1..=2).contains(&fours) && threes == 1, "{got:?}");
        assert_eq!(fours + threes, got.len(), "{got:?}");
        once += usize::from(fours == 1);
    }
    assert!(once > 100, "{once} of 200");
    println!("once in {once} of 200");
}

/// One goes on writing in the line without having heard it was parted: its writing stays together.
#[test]
fn writing_on_before_hearing_stays_in_its_line() {
    for _ in 0..20 {
        let (mut a, mut b) = pair(&[]);
        let first = a.order()[0];
        a.insert_text(first, 0, "Slept: ").unwrap();
        meet(&mut a, &mut b);
        end(&mut a, "Slept", "7 h");
        end(&mut b, "Slept", "6 h");
        let (was_a, was_b) = (a.export_snapshot().unwrap(), b.export_snapshot().unwrap());
        // Both keep typing while the other's is on its way.
        end(&mut a, "Slept", "ours");
        end(&mut b, "Slept", "ours");
        let (pa, pb) = (a.peer(), b.peer());
        hear(&mut a, &Page::load(&was_b).unwrap(), &[pa]);
        hear(&mut b, &Page::load(&was_a).unwrap(), &[pb]);
        meet(&mut a, &mut b);
        let mut got = texts(&a);
        got.sort();
        assert_eq!(got, ["Slept: 6 hours", "Slept: 7 hours"]);
    }
}

/// A complex template, filled in on two devices.
#[test]
fn a_template_filled_in_on_two_devices() {
    let h = || BlockKind::Heading {
        level: drusite_model::HeadingLevel::H2,
    };
    let todo = || BlockKind::Todo { checked: false };
    let start = [
        (h(), "Morning"),
        (P, "Slept: "),
        (P, "Energy (1-5): "),
        (h(), "Top three"),
        (todo(), ""),
        (todo(), ""),
        (h(), "Habits"),
        (todo(), "Exercise"),
        (h(), "Reflection"),
        (BlockKind::Quote, ""),
    ];
    let fill = |a: [&'static str; 5]| {
        move |p: &mut Page| {
            end(p, "Slept", a[0]);
            end(p, "Energy", a[1]);
            let ids = p.order();
            p.insert_text(ids[4], 0, a[2]).unwrap();
            p.insert_text(ids[5], 0, a[3]).unwrap();
            p.insert_text(ids[9], 0, a[4]).unwrap();
        }
    };
    let got = both(
        &start,
        fill(["7 hours", "4", "Ship it", "Call mum", "A calm day."]),
        fill(["6.5 hours", "4", "Fix the tap", "Buy leeks", "Too long."]),
    );
    assert_eq!(
        got,
        [
            (BlockKind::Quote, "A calm day."),
            (todo(), "Buy leeks"),
            (todo(), "Call mum"),
            (P, "Energy (1-5): 4"),
            (todo(), "Exercise"),
            (todo(), "Fix the tap"),
            (h(), "Habits"),
            (h(), "Morning"),
            (h(), "Reflection"),
            (todo(), "Ship it"),
            (P, "Slept: 6.5 hours"),
            (P, "Slept: 7 hours"),
            (BlockKind::Quote, "Too long."),
            (h(), "Top three"),
        ]
        .map(|(k, t)| (k, t.to_owned()))
    );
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
