// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lines two devices answered differently: what the page remembers of them, and choosing.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::collections::HashMap;

use drusite_crdt::{Page, Pair, Question};
use drusite_model::{Block, BlockId, BlockKind, HeadingLevel};

const P: BlockKind = BlockKind::Paragraph;
const TODO: BlockKind = BlockKind::Todo { checked: false };

fn h() -> BlockKind {
    BlockKind::Heading {
        level: HeadingLevel::H2,
    }
}

fn texts(page: &Page) -> Vec<String> {
    page.blocks().unwrap().iter().map(Block::text).collect()
}

fn page(lines: &[(BlockKind, &str)]) -> Page {
    let mut page = Page::create().unwrap();
    let mut last = page.order()[0];
    for (i, (kind, text)) in lines.iter().enumerate() {
        if i == 0 {
            page.set_kind(last, kind).unwrap();
        } else {
            last = page.insert_block_after(Some(last), kind.clone()).unwrap().0;
        }
        page.insert_text(last, 0, text).unwrap();
    }
    page
}

fn copies(page: &Page, n: usize) -> Vec<Page> {
    let bytes = page.export_snapshot().unwrap();
    (0..n).map(|_| Page::load(&bytes).unwrap()).collect()
}

thread_local! {
    /// What each device waits to do something about.
    static WAITING: RefCell<HashMap<u64, Vec<Pair>>> = RefCell::default();
}

/// `to` hears what `from` has, as the apps do it.
fn hear(to: &mut Page, from: &Page) {
    let before = to.version();
    let patch = to.import(&from.export_updates(&before).unwrap()).unwrap();
    let me = to.peer();
    let parted = to
        .part_clashes(&before, &patch.updated, &patch.removed, |p| p == me)
        .unwrap();
    WAITING.with_borrow_mut(|w| w.entry(me).or_default().extend(parted.waiting));
}

/// A few seconds have gone by.
fn wait(page: &mut Page) {
    let me = page.peer();
    let waiting = WAITING.with_borrow_mut(|w| w.remove(&me).unwrap_or_default());
    page.part_waiting(&waiting, |p| p == me).unwrap();
}

/// They're all there, and hear each other until nobody has anything new.
fn meet(pages: &mut [Page]) {
    for _ in 0..3 {
        for _ in 0..4 {
            for i in 0..pages.len() {
                for j in 0..pages.len() {
                    if i != j {
                        let from = Page::load(&pages[j].export_snapshot().unwrap()).unwrap();
                        hear(&mut pages[i], &from);
                    }
                }
            }
        }
        pages.iter_mut().for_each(wait);
    }
    for p in &pages[1..] {
        assert_eq!(p.blocks().unwrap(), pages[0].blocks().unwrap());
        assert_eq!(p.questions().unwrap(), pages[0].questions().unwrap());
    }
}

/// Types at the end of the line that starts with `at`.
fn end(p: &mut Page, at: &str, text: &str) {
    let blocks = p.blocks().unwrap();
    let block = blocks.iter().find(|b| b.text().starts_with(at)).unwrap();
    p.insert_text(block.id, block.text().encode_utf16().count(), text)
        .unwrap();
}

fn answers(q: &Question) -> Vec<&str> {
    let mut all: Vec<&str> = q.answers.iter().map(|a| a.text.as_str()).collect();
    all.sort_unstable();
    all
}

/// The ID of the answer that reads `text`.
fn answer<'a>(q: &'a Question, text: &str) -> &'a str {
    &q.answers.iter().find(|a| a.text == text).unwrap().id
}

/// Two devices that gave "Energy" 4 and 3, and met.
fn four_and_three() -> Vec<Page> {
    let mut p = copies(&page(&[(h(), "Morning"), (P, "Energy: "), (P, "Later")]), 2);
    end(&mut p[0], "Energy", "4");
    end(&mut p[1], "Energy", "3");
    meet(&mut p);
    p
}

#[test]
fn a_clash_is_remembered_with_who_wrote_what() {
    for _ in 0..12 {
        let p = four_and_three();
        let q = p[0].questions().unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(answers(&q[0]), ["Energy: 3", "Energy: 4"]);
        for a in &q[0].answers {
            let who = &p[usize::from(a.text.ends_with('3'))];
            let by = a.by.unwrap();
            assert_eq!(by.peer, who.peer(), "{a:?}");
            assert!(by.at > 1_700_000_000);
        }
        // It's beside the text, not in it.
        assert_eq!(texts(&p[0]).len(), 4);
        // And a new device knows too.
        let new = Page::load(&p[0].export_snapshot().unwrap()).unwrap();
        assert_eq!(new.questions().unwrap(), q);
    }
}

#[test]
fn choosing_leaves_that_one_everywhere() {
    for keep in ["Energy: 3", "Energy: 4"] {
        for by in [0, 1] {
            let mut p = four_and_three();
            let q = p[by].questions().unwrap().remove(0);
            let (patch, before) = p[by].settle(&q.id, Some(answer(&q, keep))).unwrap();
            assert_eq!(patch.removed.len(), 1);
            let after = p[by].version();
            meet(&mut p);
            assert_eq!(texts(&p[0]), ["Morning", keep, "Later"]);
            assert!(p[0].questions().unwrap().is_empty());
            assert!(p[by].settle(&q.id, None).is_err(), "settled already");
            // Undone, it's asked again.
            p[by].unsettle(&before, &after).unwrap();
            meet(&mut p);
            // With who wrote what, though this one put it back.
            assert_eq!(p[1].questions().unwrap()[0].answers, q.answers);
            assert_eq!(texts(&p[0]).len(), 4);
        }
    }
}

#[test]
fn keeping_both_asks_no_more() {
    let mut p = four_and_three();
    let q = p[0].questions().unwrap().remove(0);
    p[0].settle(&q.id, None).unwrap();
    meet(&mut p);
    assert_eq!(texts(&p[1]).len(), 4);
    assert!(p[1].questions().unwrap().is_empty());
}

/// An answer is deleted, to write another, and something arrives just then: the line stays.
#[test]
fn a_line_being_answered_anew_stays() {
    for by in 0..4 {
        for at in 0..4 {
            let mut p = copies(&page(&[(h(), "Morning"), (P, "Energy: "), (P, "Later")]), 4);
            for (p, n) in p.iter_mut().zip(["5", "3", "4", "2"]) {
                end(p, "Energy", n);
            }
            meet(&mut p);
            let line = p[by].order()[1 + at];
            let len = p[by].text_len(line).unwrap();
            p[by].delete_text(line, len - 1, 1).unwrap();
            let other = (by + 1) % 4;
            end(&mut p[other], "Later", " on");
            let from = copies(&p[other], 1).remove(0);
            hear(&mut p[by], &from);
            meet(&mut p);
            assert!(p[0].position(line).is_some(), "{:?}", texts(&p[0]));
            p[by].insert_text(line, len - 1, "1").unwrap();
            meet(&mut p);
            let got = texts(&p[0]);
            assert!(got.contains(&"Energy: 1".to_owned()), "{got:?}");
            assert_eq!(got.len(), 6, "{got:?}");
        }
    }
}

#[test]
fn settling_it_in_the_text_settles_it() {
    // Deleting the line one doesn't want.
    let mut p = four_and_three();
    let second = p[0].order()[2];
    p[0].delete_block(second).unwrap();
    assert!(p[0].questions().unwrap().is_empty());
    // Making them the same.
    let mut p = four_and_three();
    let (one, two) = (p[0].order()[1], p[0].order()[2]);
    for b in [one, two] {
        let len = p[0].text_len(b).unwrap();
        p[0].delete_text(b, len - 1, 1).unwrap();
        p[0].insert_text(b, len - 1, "5").unwrap();
    }
    assert!(p[0].questions().unwrap().is_empty());
}

/// Each deletes what the other keeps. One of the two answers is still there, once, on both.
#[test]
fn choosing_differently_apart_keeps_one() {
    for _ in 0..30 {
        let mut p = four_and_three();
        let q = p[0].questions().unwrap().remove(0);
        p[0].settle(&q.id, Some(answer(&q, "Energy: 4"))).unwrap();
        p[1].settle(&q.id, Some(answer(&q, "Energy: 3"))).unwrap();
        meet(&mut p);
        let got = texts(&p[0]);
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(["Energy: 4", "Energy: 3"].contains(&got[1].as_str()));
        // What it says was chosen is what's there.
        assert_eq!(p[0].chosen(), p[1].chosen());
        assert_eq!(p[0].chosen()[&q.id], answer(&q, &got[1]));
        assert_eq!((got[0].as_str(), got[2].as_str()), ("Morning", "Later"));
        assert!(p[0].questions().unwrap().is_empty());
        // Deleted afterwards, by someone who has it, it stays deleted.
        let line = p[1].order()[1];
        p[1].delete_block(line).unwrap();
        end(&mut p[0], "Later", " on");
        meet(&mut p);
        assert_eq!(texts(&p[0]), ["Morning", "Later on"]);
    }
}

/// The same with four answers, which are several records of one question: they agree on one, and
/// settling another line later doesn't bring the other choice back.
#[test]
fn choosing_differently_of_four_keeps_one() {
    for round in 0..60 {
        let mut p = copies(&page(&[(P, "Slept: "), (P, "Energy: "), (P, "Later")]), 4);
        for (i, p) in p.iter_mut().enumerate() {
            end(p, "Slept", ["7.5", "6.5", "7", "8"][i]);
            end(p, "Energy", ["5", "3", "4", "2"][i]);
        }
        meet(&mut p);
        let q = p[0].questions().unwrap().remove(0);
        assert_eq!(q.answers.len(), 4);
        // One of them may have done more in between, so has a later clock.
        for _ in 0..round % 5 {
            end(&mut p[round % 2], "Later", ".");
        }
        p[0].settle(&q.id, Some(answer(&q, "Slept: 7.5"))).unwrap();
        p[1].settle(&q.id, Some(answer(&q, "Slept: 6.5"))).unwrap();
        meet(&mut p);
        let slept = |p: &Page| {
            let all = texts(p).into_iter();
            all.filter(|t| t.starts_with("Slept")).collect::<Vec<_>>()
        };
        let got = slept(&p[0]);
        assert_eq!(got.len(), 1, "round {round}: {got:?}");
        assert_eq!(p[2].chosen()[&q.id], answer(&q, &got[0]), "round {round}");
        let by = round % 4;
        let energy = p[by].questions().unwrap().remove(0);
        p[by]
            .settle(&energy.id, Some(answer(&energy, "Energy: 4")))
            .unwrap();
        meet(&mut p);
        assert_eq!(slept(&p[0]), got, "round {round}");
        assert_eq!(texts(&p[0]).len(), 3);
    }
}

/// The one whose choice counts sent it and was closed. The other puts that answer back itself.
#[test]
fn a_choice_counts_while_its_device_is_away() {
    let mut other = 0;
    for round in 0..40 {
        let mut p = four_and_three();
        let q = p[0].questions().unwrap().remove(0);
        p[0].settle(&q.id, Some(answer(&q, "Energy: 4"))).unwrap();
        p[1].settle(&q.id, Some(answer(&q, "Energy: 3"))).unwrap();
        let (here, away) = p.split_at_mut(1);
        hear(&mut here[0], &away[0]);
        let got = texts(&here[0]);
        assert_eq!(got.len(), 3, "round {round}: {got:?}");
        assert_eq!((got[0].as_str(), got[2].as_str()), ("Morning", "Later"));
        assert_eq!(here[0].chosen()[&q.id], answer(&q, &got[1]));
        other += usize::from(got[1] == "Energy: 3");
        meet(&mut p);
        assert_eq!(texts(&p[1]), got, "round {round}");
    }
    assert!((1..40).contains(&other), "both ways were tried");
}

/// Four devices choose and write, one of them takes choices back, and they hear of each other in any
/// order. In the end there's one answer, or the question's still asked.
#[test]
fn choosing_in_any_order_keeps_one() {
    let given = |name: &str| std::env::var(name).ok().map(|n| n.parse::<u32>().unwrap());
    let rounds = given("DRUSITE_ROUNDS").unwrap_or(60) as usize;
    let mut turn = given("DRUSITE_SEED").unwrap_or(11);
    let mut next = |n: usize| {
        turn = turn.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (turn >> 16) as usize % n
    };
    let (mut asked, mut settled) = (0, 0);
    for round in 0..rounds {
        let all = ["Slept: 7.5", "Slept: 6.5", "Slept: 7", "Slept: 8"];
        let mut p = copies(
            &page(&[
                (h(), "Morning"),
                (P, "Slept: "),
                (P, "Energy: "),
                (P, "Later"),
            ]),
            4,
        );
        for (i, p) in p.iter_mut().enumerate() {
            end(p, "Slept", &all[i][7..]);
            end(p, "Energy", ["5", "3", "4", "2"][i]);
        }
        meet(&mut p);
        let mut undone = 0;
        for _ in 0..4 + next(8) {
            let i = next(4);
            match next(4) {
                0 | 1 => {
                    let Some(q) = p[i].questions().unwrap().into_iter().next() else {
                        continue;
                    };
                    let keep = q.answers[next(q.answers.len())].id.clone();
                    let (_, before) = p[i].settle(&q.id, Some(&keep)).unwrap();
                    if i == round % 4 && next(2) == 0 {
                        let after = p[i].version();
                        if next(2) == 0 {
                            let j = (i + 1) % 4;
                            let from = copies(&p[j], 1).remove(0);
                            hear(&mut p[i], &from);
                        }
                        p[i].unsettle(&before, &after).unwrap();
                        undone += 1;
                    }
                }
                2 => end(&mut p[0], "Later", "."),
                _ => {
                    let from = copies(&p[(i + 1 + next(3)) % 4], 1).remove(0);
                    hear(&mut p[i], &from);
                }
            }
        }
        meet(&mut p);
        let got = texts(&p[0]);
        assert_eq!(got[0], "Morning");
        assert!(got.last().unwrap().starts_with("Later"), "{got:?}");
        let questions = p[0].questions().unwrap();
        for start in ["Slept", "Energy"] {
            let mut lines: Vec<&String> = got.iter().filter(|t| t.starts_with(start)).collect();
            assert!(!lines.is_empty(), "round {round}: {start} in {got:?}");
            let open = questions
                .iter()
                .any(|q| q.answers[0].text.starts_with(start));
            if open {
                asked += 1;
            } else {
                settled += 1;
                lines.dedup();
                assert_eq!(lines.len(), 1, "round {round}, {undone} undone: {got:?}");
            }
            if undone == 0 && !open {
                let n = got.iter().filter(|t| t.starts_with(start)).count();
                assert_eq!(n, 1, "round {round}: {got:?}");
            }
        }
    }
    assert!(asked > 0 && settled > 0);
}

/// Both keep the end that means writing it again.
#[test]
fn choosing_the_same_end_apart_keeps_it_once() {
    let long = "and so on ".repeat(20);
    for (one, two) in [
        ("to Oslo", "to Oslo"),
        ("to Rome", "to Rome"),
        ("to Rome", "to Oslo"),
    ] {
        for _ in 0..16 {
            let mut p = copies(&page(&[(P, &long)]), 2);
            end(&mut p[0], "and", "to Rome");
            end(&mut p[1], "and", "to Oslo");
            meet(&mut p);
            let q = p[0].questions().unwrap().remove(0);
            let want = [one, two].map(|w| format!("{long}{w}"));
            for (p, w) in p.iter_mut().zip(&want) {
                p.settle(&q.id, Some(answer(&q, w))).unwrap();
            }
            meet(&mut p);
            let got = texts(&p[0]);
            assert_eq!(got.len(), 1, "{got:?}");
            assert!(want.contains(&got[0]), "{got:?}");
            assert_eq!(p[0].chosen()[&q.id], answer(&q, &got[0]));
        }
    }
}

#[test]
fn choosing_the_same_apart_keeps_it_once() {
    let mut p = four_and_three();
    let q = p[0].questions().unwrap().remove(0);
    for p in &mut p {
        p.settle(&q.id, Some(answer(&q, "Energy: 4"))).unwrap();
    }
    meet(&mut p);
    assert_eq!(texts(&p[0]), ["Morning", "Energy: 4", "Later"]);
}

#[test]
fn three_answers_are_one_question() {
    for _ in 0..12 {
        let mut p = copies(&page(&[(P, "Slept: ")]), 3);
        for (p, text) in p.iter_mut().zip(["7", "6", "8"]) {
            end(p, "Slept", text);
        }
        meet(&mut p);
        let q = p[2].questions().unwrap();
        assert_eq!(q.len(), 1, "{q:?}");
        assert_eq!(answers(&q[0]), ["Slept: 6", "Slept: 7", "Slept: 8"]);
        p[1].settle(&q[0].id, Some(answer(&q[0], "Slept: 7")))
            .unwrap();
        meet(&mut p);
        assert_eq!(texts(&p[0]), ["Slept: 7"]);
        assert!(p[0].questions().unwrap().is_empty());
    }
}

/// In a block that stays one: a table's cell, code, and the middle of a long line.
#[test]
fn answers_in_one_block() {
    let table = BlockKind::Table {
        header_row: false,
        header_column: false,
        fit_width: false,
        widths: vec![],
        caption: String::new(),
    };
    let code = BlockKind::Code {
        language: "sh".into(),
        wrap: false,
        caption: String::new(),
    };
    let long = format!("Meet at  with {}", "everyone we know ".repeat(12));
    let cases = [
        (
            table,
            "Slept\u{1F}ab\u{1E}Mood\u{1F}ok".to_owned(),
            8,
            "ab7",
            "ab6",
        ),
        (code, "a=1\nb=\nc=3".to_owned(), 6, "b=7", "b=6"),
        (P, long, 8, "Meet at 7 with", "Meet at 6 with"),
    ];
    for (kind, text, at, seven, six) in cases {
        for (keep, other, apart) in [(seven, six, false), (six, seven, false), (seven, six, true)] {
            for _ in 0..8 {
                let mut p = copies(&page(&[(kind.clone(), &text)]), 2);
                for (p, t) in p.iter_mut().zip(["7", "6"]) {
                    p.insert_text(p.order()[0], at, t).unwrap();
                }
                meet(&mut p);
                let q = p[0].questions().unwrap();
                assert_eq!(q.len(), 1, "{kind:?} {:?}", texts(&p[0]));
                let id = |want: &str| {
                    let a = q[0].answers.iter().find(|a| a.text.starts_with(want));
                    a.unwrap_or_else(|| panic!("{want}: {q:?}")).id.clone()
                };
                p[0].settle(&q[0].id, Some(&id(keep))).unwrap();
                if apart {
                    p[1].settle(&q[0].id, Some(&id(other))).unwrap();
                }
                meet(&mut p);
                let got = texts(&p[0]).remove(0);
                let one = |n: &str| {
                    let mut t = text.clone();
                    t.insert_str(at, n);
                    t
                };
                if apart {
                    assert!([one("7"), one("6")].contains(&got), "{got:?}");
                } else {
                    let n = &keep[keep.find(['7', '6']).unwrap()..][..1];
                    assert_eq!(got, one(n));
                }
                assert!(p[1].questions().unwrap().is_empty());
            }
        }
    }
}

/// What each added at the end of a long line, which isn't repeated.
#[test]
fn answers_at_the_end_of_a_long_line() {
    let long = "and so on ".repeat(20);
    for keep in ["to Rome", "to Oslo"] {
        for _ in 0..8 {
            let mut p = copies(&page(&[(P, &long)]), 2);
            end(&mut p[0], "and", "to Rome");
            end(&mut p[1], "and", "to Oslo");
            meet(&mut p);
            let q = p[1].questions().unwrap();
            let want = format!("{long}{keep}");
            p[1].settle(&q[0].id, Some(answer(&q[0], &want))).unwrap();
            meet(&mut p);
            assert_eq!(texts(&p[0]), [want]);
        }
    }
}

/// Nothing to choose: what stands by itself is no question.
#[test]
fn additions_are_no_questions() {
    for (kind, text, a, b) in [
        (TODO, "", "Ship it", "Fix the tap"),
        (P, "Rain all day.", " Then tea.", " Then Sam."),
        (P, "Energy: ", "4", "4"),
    ] {
        let mut p = copies(&page(&[(h(), "Top"), (kind, text)]), 2);
        let block = p[0].order()[1];
        for (p, t) in p.iter_mut().zip([a, b]) {
            p.insert_text(block, text.len(), t).unwrap();
        }
        meet(&mut p);
        assert!(p[0].questions().unwrap().is_empty(), "{:?}", texts(&p[0]));
    }
}

/// A day's two entries, from two versions of a template.
#[test]
fn two_entries_are_lined_up() {
    let done = BlockKind::Todo { checked: true };
    let mut one = page(&[
        (h(), "Morning"),
        (P, "Slept: 7"),
        (P, "Energy: "),
        (h(), "Habits"),
        (TODO, "Exercise"),
        (TODO, "Read"),
        (h(), "Notes"),
        (P, "Rain all morning."),
    ]);
    let two = page(&[
        (h(), "Morning"),
        (P, "Slept: 6.5"),
        (P, "Energy: 3"),
        (h(), "Habits"),
        (done.clone(), "Exercise"),
        (TODO, "Read"),
        (TODO, "Stretch"),
        (h(), "Notes"),
        (P, "Dinner with Sam."),
        (h(), "Grateful for"),
        (P, "the sun"),
    ]);
    one.join_in(&two.blocks().unwrap(), |b| two.last_writer(b))
        .unwrap();
    let got: Vec<(BlockKind, String)> = one
        .blocks()
        .unwrap()
        .iter()
        .map(|b| (b.kind.clone(), b.text()))
        .collect();
    assert_eq!(
        got,
        [
            (h(), "Morning"),
            (P, "Slept: 7"),
            (P, "Slept: 6.5"),
            (P, "Energy: 3"),
            (h(), "Habits"),
            (done, "Exercise"),
            (TODO, "Read"),
            (TODO, "Stretch"),
            (h(), "Notes"),
            (P, "Rain all morning."),
            (P, "Dinner with Sam."),
            (h(), "Grateful for"),
            (P, "the sun"),
        ]
        .map(|(k, t)| (k, t.to_owned()))
    );
    let q = one.questions().unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(answers(&q[0]), ["Slept: 6.5", "Slept: 7"]);
    assert_eq!(q[0].answers[0].by.unwrap().peer, one.peer());
    // Who wrote the other's is in the other's changes, not in this one's.
    let theirs = &q[0].answers[1];
    assert_eq!(theirs.by, None);
    assert_eq!(two.writers().who(&theirs.said).unwrap().peer, two.peer());
    assert_eq!(page(&[(P, "Slept: 6.5")]).writers().who(&theirs.said), None);
}

/// One device sent its answer and was closed. The other alone sees both, and puts it right, whoever
/// of the two Loro puts first.
#[test]
fn the_other_device_being_away_doesnt_matter() {
    let mut firsts = 0;
    for _ in 0..40 {
        let mut p = copies(&page(&[(h(), "Morning"), (P, "Energy: "), (P, "Later")]), 2);
        end(&mut p[0], "Energy", "4");
        end(&mut p[1], "Energy", "3");
        let (here, away) = p.split_at_mut(1);
        hear(&mut here[0], &away[0]);
        let at_once = texts(&here[0]).len() == 4;
        firsts += usize::from(at_once);
        if !at_once {
            let glued = texts(&here[0]).remove(1);
            assert!(["Energy: 43", "Energy: 34"].contains(&glued.as_str()));
            wait(&mut here[0]);
        }
        let mut got = texts(&here[0]);
        got.sort();
        assert_eq!(got, ["Energy: 3", "Energy: 4", "Later", "Morning"]);
        assert_eq!(here[0].questions().unwrap().len(), 1);
        // The one that was away wrote on meanwhile. It stays with what it wrote.
        end(&mut away[0], "Energy: 3", " or so");
        meet(&mut p);
        let mut got = texts(&p[0]);
        got.sort();
        assert_eq!(got, ["Energy: 3 or so", "Energy: 4", "Later", "Morning"]);
        assert_eq!(p[1].questions().unwrap().len(), 1);
    }
    assert!((1..40).contains(&firsts), "both ways were tried");
}

/// The one waited long enough, and the other came back at that very moment: both do something about
/// it. Each answer is there once, and no line without one.
#[test]
fn both_parting_at_once_leaves_no_empty_line() {
    for _ in 0..40 {
        let mut p = copies(&page(&[(P, "Energy: "), (P, "Later")]), 2);
        end(&mut p[0], "Energy", "4");
        end(&mut p[1], "Energy", "3");
        let was = copies(&p[0], 1).remove(0);
        let (a, b) = p.split_at_mut(1);
        hear(&mut a[0], &b[0]);
        hear(&mut b[0], &was);
        wait(&mut a[0]);
        wait(&mut b[0]);
        meet(&mut p);
        let mut got = texts(&p[0]);
        got.sort();
        assert_eq!(got, ["Energy: 3", "Energy: 4", "Later"]);
        let q = p[0].questions().unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(answers(&q[0]), ["Energy: 3", "Energy: 4"]);
    }
}

/// Three devices, any of them away for a while, hearing of each other in any order.
#[test]
fn three_devices_in_any_order() {
    let rounds = std::env::var("DRUSITE_ROUNDS").map_or(60, |n| n.parse().unwrap());
    let mut turn = 7_u32;
    let mut next = |n: u32| {
        turn = turn.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (turn >> 16) % n
    };
    let mut twice = 0;
    for round in 0..rounds {
        let mut p = copies(&page(&[(P, "Slept: "), (TODO, "")]), 3);
        let todo = p[0].order()[1];
        // Every other time, two or all three wrote the same.
        let (second, third) = [("6", "8"), ("6", "7"), ("6", "8"), ("7", "7")][round % 4];
        for (p, (a, b)) in p
            .iter_mut()
            .zip([("7", "Tea"), (second, "Milk"), (third, "Bread")])
        {
            end(p, "Slept", a);
            p.insert_text(todo, 0, b).unwrap();
        }
        let mut did = Vec::new();
        let wrote: Vec<u64> = p.iter().map(Page::peer).collect();
        for _ in 0..next(12) {
            let (i, j) = (next(3) as usize, next(3) as usize);
            if next(4) == 0 {
                wait(&mut p[i]);
                did.push(format!("wait {i}"));
            } else if i != j {
                let from = copies(&p[j], 1).remove(0);
                hear(&mut p[i], &from);
                did.push(format!("{i} hears {j}"));
            }
            did.push(format!("   {:?}", texts(&p[i])));
        }
        meet(&mut p);
        let mut got = texts(&p[0]);
        got.sort();
        let all = got.len();
        got.dedup();
        twice += usize::from(got.len() < all);
        let mut slept: Vec<String> = ["7", second, third].map(|n| format!("Slept: {n}")).into();
        slept.sort();
        slept.dedup();
        let mut want = slept.clone();
        want.extend(["Bread", "Milk", "Tea"].map(str::to_owned));
        want.sort();
        assert_eq!(got, want, "{did:#?}\n{:?}", texts(&p[0]));
        let q = p[0].questions().unwrap();
        assert_eq!(q.len(), usize::from(slept.len() > 1), "{q:?}");
        if let [q] = q.as_slice() {
            assert_eq!(answers(q), slept);
            // Each by one who wrote just that.
            for a in &q.answers {
                let Some(by) = a.by else {
                    panic!("nobody wrote {a:?}: {did:#?}");
                };
                let by = by.peer;
                let i = wrote.iter().position(|w| *w == by).expect("who wrote it");
                let said = ["7", second, third][i];
                assert_eq!(a.text, format!("Slept: {said}"), "{did:#?}");
            }
        }
    }
    // The same answer from two of the three, there twice: about one time in twenty.
    println!("twice in {twice} of {rounds}");
    assert!(twice * 3 < rounds, "{twice} of {rounds}");
}

/// What only one of two entries has stays under its heading, whichever is brought into which.
#[test]
fn a_line_only_one_has_stays_in_its_section() {
    let old = [(h(), "Top of the list"), (TODO, "Water the plants")];
    let new = [
        (h(), "Top of the list"),
        (TODO, "One thing"),
        (h(), "Grateful for"),
        (P, "the sun"),
    ];
    for (a, b) in [(&old[..], &new[..]), (&new[..], &old[..])] {
        let (mut one, two) = (page(a), page(b));
        one.join_in(&two.blocks().unwrap(), |b| two.last_writer(b))
            .unwrap();
        let mut got = texts(&one);
        got[1..3].sort();
        assert_eq!(
            got,
            [
                "Top of the list",
                "One thing",
                "Water the plants",
                "Grateful for",
                "the sun"
            ]
        );
    }
}

/// A page can hold any number of records, written by something other than the app. Reading them
/// must not hold up whoever opens the page.
#[test]
fn thousands_of_records_are_read_at_once() {
    let page = page(&[(P, "Energy: high"), (P, "Energy: low")]);
    let [a, b] = page.order()[..] else { panic!() };
    let doc = loro::LoroDoc::new();
    doc.import(&page.export_snapshot().unwrap()).unwrap();
    let before = doc.oplog_vv();
    let map = doc.get_map("clashes");
    let blocks = |a: BlockId, b: BlockId| {
        format!(r#"{{"in":"blocks","a":"{a}","b":"{b}","by":[null,null]}}"#)
    };
    for i in 0..30_000 {
        let key = BlockId::new();
        map.insert(&format!("{key}"), blocks(BlockId::new(), key))
            .unwrap();
        let choice = format!(r#"{{"records":["{key}"],"answer":"x","peer":{i},"n":1,"turn":1}}"#);
        map.insert(&format!("choice:{i}:{key}"), choice).unwrap();
    }
    doc.commit();
    let mut page = page;
    page.import(&doc.export(loro::ExportMode::updates(&before)).unwrap())
        .unwrap();
    // The page's own question among them (block IDs are in the order they were made).
    let start = std::time::Instant::now();
    assert!(page.questions().unwrap().is_empty());
    assert!(!page.chosen().is_empty());
    page.remember_blocks_clash(a, b, [None, None]).unwrap();
    assert_eq!(page.questions().unwrap().len(), 1);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
