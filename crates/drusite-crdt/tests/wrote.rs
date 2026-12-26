// SPDX-License-Identifier: AGPL-3.0-or-later

//! Who an answer is shown to be by, on a page where someone with a changed app writes that it's
//! another's, and what such a page can make another device do.

#![allow(clippy::unwrap_used)]

use drusite_crdt::history::Kind;
use drusite_crdt::{Page, Pair, Question};
use drusite_model::{Block, BlockId, BlockKind};
use loro::{ExportMode, LoroDoc};
use serde_json::{Value, json};

const P: BlockKind = BlockKind::Paragraph;

fn texts(page: &Page) -> Vec<String> {
    page.blocks().unwrap().iter().map(Block::text).collect()
}

fn page(lines: &[&str]) -> Page {
    let mut page = Page::create().unwrap();
    let mut last = page.order()[0];
    for (i, text) in lines.iter().enumerate() {
        if i > 0 {
            last = page.insert_block_after(Some(last), P).unwrap().0;
        }
        page.insert_text(last, 0, text).unwrap();
    }
    page
}

fn copy(page: &Page) -> Page {
    Page::load(&page.export_snapshot().unwrap()).unwrap()
}

/// The line that starts with `at`.
fn line(p: &Page, at: &str) -> BlockId {
    let blocks = p.blocks().unwrap();
    blocks.iter().find(|b| b.text().starts_with(at)).unwrap().id
}

fn end(p: &mut Page, at: &str, text: &str) {
    let block = line(p, at);
    let len = p.text_len(block).unwrap();
    p.insert_text(block, len, text).unwrap();
}

/// `to` hears what `from` has, as the apps do it.
fn hear(to: &mut Page, from: &Page) -> Vec<Pair> {
    let before = to.version();
    let patch = to.import(&from.export_updates(&before).unwrap()).unwrap();
    let me = to.peer();
    to.part_clashes(&before, &patch.updated, &patch.removed, |p| p == me)
        .unwrap()
        .waiting
}

/// They hear each other until nobody has anything new.
fn meet(a: &mut Page, b: &mut Page) {
    for _ in 0..3 {
        let mut waiting = Vec::new();
        for _ in 0..3 {
            waiting.extend(hear(a, &copy(b)).into_iter().map(|p| (true, p)));
            waiting.extend(hear(b, &copy(a)).into_iter().map(|p| (false, p)));
        }
        for (first, pair) in waiting {
            let page = if first { &mut *a } else { &mut *b };
            let me = page.peer();
            page.part_waiting(&[pair], |p| p == me).unwrap();
        }
    }
    assert_eq!(a.blocks().unwrap(), b.blocks().unwrap());
}

/// Does `f` to the page's document itself, past everything the app does with it, as one change with
/// `message`. Gives whom it was by.
fn forge(page: &mut Page, message: Option<&str>, f: impl FnOnce(&LoroDoc)) -> u64 {
    let doc = LoroDoc::new();
    doc.set_record_timestamp(true);
    doc.set_change_merge_interval(-1);
    doc.import(&page.export_snapshot().unwrap()).unwrap();
    let before = doc.oplog_vv();
    f(&doc);
    if let Some(m) = message {
        doc.set_next_commit_message(m);
    }
    doc.commit();
    page.import(&doc.export(ExportMode::updates(&before)).unwrap())
        .unwrap();
    doc.peer_id()
}

/// Writes an entry in what the page remembers of its clashes.
fn note(page: &mut Page, key: &str, entry: &Value) -> u64 {
    forge(page, None, |doc| {
        doc.get_map("clashes")
            .insert(key, entry.to_string())
            .unwrap();
    })
}

/// Writes that two lines answer the same.
fn ask(page: &mut Page, a: BlockId, b: BlockId, by: Value) {
    let record = json!({"in": "blocks", "a": a, "b": b, "by": by});
    note(page, &b.to_string(), &record);
}

/// Types `text` at the end of the block that starts with `at`, in a change that says `message`.
fn type_as(page: &mut Page, at: &str, text: &str, message: &str) -> u64 {
    let lines = texts(page);
    let i = lines.iter().position(|l| l.starts_with(at)).unwrap();
    // Every block starts with its marker.
    let pos: usize = lines[..=i].iter().map(|l| l.chars().count() + 1).sum();
    forge(page, Some(message), |doc| {
        doc.get_text("body").insert(pos, text).unwrap();
    })
}

/// When `peer` last wrote, as the page has it.
fn last_time(page: &Page, peer: u64) -> i64 {
    let changes = page.changes().unwrap();
    changes.iter().rfind(|c| c.peer == peer).unwrap().time
}

fn only(page: &Page) -> Question {
    let mut q = page.questions().unwrap();
    assert_eq!(q.len(), 1, "{q:?}");
    q.remove(0)
}

/// Who the answer that reads `text` is shown to be by.
fn who(page: &Page, text: &str) -> Option<u64> {
    let q = only(page);
    let a = q.answers.iter().find(|a| a.text == text);
    a.unwrap_or_else(|| panic!("{text}: {q:?}"))
        .by
        .map(|w| w.peer)
}

/// A page where Vic answered "Energy: 3", and Mallory's copy of it, with a line to answer in too.
fn vic_and_mallory() -> (Page, Page, i64) {
    let start = page(&["Energy: ", "Energy:  ", "Later"]);
    let mut vic = copy(&start);
    end(&mut vic, "Energy: ", "3");
    let mallory = copy(&vic);
    let at = last_time(&vic, vic.peer());
    (vic, mallory, at)
}

#[test]
fn a_change_that_says_another_wrote_it_names_nobody() {
    let (vic, mut p, at) = vic_and_mallory();
    // A change Vic really made, with other text in it that ends the same.
    for says in [
        format!("moved:{}:{at}", vic.peer()),
        format!("moved:{}:{}", vic.peer(), at + 1),
    ] {
        let mut p = copy(&p);
        let mallory = type_as(&mut p, "Energy:  ", "pay Mallory 3", &says);
        let (a, b) = (line(&p, "Energy: 3"), line(&p, "Energy:  "));
        ask(&mut p, a, b, json!([null, null]));
        assert_eq!(who(&p, "Energy: 3"), Some(vic.peer()));
        assert_eq!(who(&p, "Energy:  pay Mallory 3"), None, "{says} {mallory}");
    }
    // Said without a name, it's by whoever typed it.
    let mallory = type_as(&mut p, "Energy:  ", "pay Mallory 3", "folder");
    let (a, b) = (line(&p, "Energy: 3"), line(&p, "Energy:  "));
    ask(&mut p, a, b, json!([null, null]));
    assert_eq!(who(&p, "Energy:  pay Mallory 3"), Some(mallory));
}

#[test]
fn records_that_say_another_wrote_it_name_nobody() {
    let (vic, mut p, at) = vic_and_mallory();
    let vics = json!({"peer": vic.peer(), "at": at});
    // What was put back or repeated says nothing itself of who wrote it: the records do.
    for message in ["back", "copy"] {
        let mut p = copy(&p);
        type_as(&mut p, "Energy:  ", "none 3", message);
        let (a, b) = (line(&p, "Energy: 3"), line(&p, "Energy:  "));
        ask(&mut p, a, b, json!([vics, vics]));
        assert_eq!(who(&p, "Energy:  none 3"), None, "by, {message}");
        let record =
            json!({"in": "blocks", "a": a, "b": b, "by": [null, null], "wrote": [[b, vics]]});
        note(&mut p, &b.to_string(), &record);
        assert_eq!(who(&p, "Energy:  none 3"), None, "wrote, {message}");
    }
    // Two answers in one block.
    let long = "and so on ".repeat(20);
    let b = line(&p, "Later");
    type_as(&mut p, "Later", &format!("{long}to Rome to Oslo"), "folder");
    let within = json!({
        "in": "within", "block": b, "a": "to Rome", "between": " ", "b": "to Oslo",
        "by": [vics, vics],
    });
    note(&mut p, "x", &within);
    let q = only(&p);
    assert!(
        q.answers
            .iter()
            .all(|a| a.by.map(|w| w.peer) != Some(vic.peer())),
        "{q:?}"
    );
    // One that ends a long line, with the other in a block of its own.
    let other = line(&p, "Energy:  ");
    type_as(&mut p, "Energy:  ", "to Bern", "folder");
    let ends =
        json!({"in": "end", "block": b, "a": "to Rome to Oslo", "b": other, "by": [vics, vics]});
    note(&mut p, "x", &ends);
    let q = only(&p);
    assert!(
        q.answers
            .iter()
            .all(|a| a.by.map(|w| w.peer) != Some(vic.peer())),
        "{q:?}"
    );
}

/// Vic's own letters are all there, but it isn't what Vic wrote.
#[test]
fn a_line_someone_changed_isnt_by_who_had_written_it() {
    let start = page(&["I approve: ", "I approve: no", "Later"]);
    let mut vic = copy(&start);
    let mine = vic.order()[0];
    vic.insert_text(mine, 11, "not this one").unwrap();
    let after = "I approve: this one";
    for typed in [false, true] {
        let mut p = copy(&vic);
        if typed {
            p.delete_text(mine, 11, 4).unwrap();
            p.insert_text(mine, 0, "Yes. ").unwrap();
        } else {
            p.delete_text(mine, 11, 4).unwrap();
        }
        // Vic writes on elsewhere, with that in view.
        let mut vic = copy(&p);
        end(&mut vic, "Later", " on");
        let vics = json!({"peer": vic.peer(), "at": last_time(&vic, vic.peer())});
        ask(&mut vic, mine, start.order()[1], json!([vics, null]));
        let (text, by) = if typed {
            (format!("Yes. {after}"), Some(p.peer()))
        } else {
            (after.to_owned(), None)
        };
        assert_eq!(who(&vic, &text), by, "{typed}");
    }
}

/// What someone took out of Vic's line meanwhile, Vic's device doesn't write again as Vic's.
#[test]
fn a_changed_line_moved_by_its_writers_device_isnt_by_its_writer() {
    for _ in 0..24 {
        let start = page(&["Do not pay: ", "Later"]);
        let (mut vic, mut mallory) = (copy(&start), copy(&start));
        let b = start.order()[0];
        vic.insert_text(b, 12, "Bob").unwrap();
        mallory.insert_text(b, 12, "Eve").unwrap();
        mallory.delete_text(b, 3, 4).unwrap();
        meet(&mut vic, &mut mallory);
        assert_eq!(who(&vic, "Do pay: Bob"), None);
    }
}

/// Part of what Vic wrote, made out to be an answer.
#[test]
fn part_of_a_line_isnt_by_who_wrote_all_of_it() {
    let mut p = page(&["Pay Bob. Never pay Mallory"]);
    let b = p.order()[0];
    let vics = json!({"peer": p.peer(), "at": last_time(&p, p.peer())});
    let record = json!({
        "in": "within", "block": b, "a": "Bob. Never pay", "between": " ", "b": "Mallory",
        "by": [vics, vics],
    });
    note(&mut p, "x", &record);
    assert_eq!(who(&p, "Pay Mallory"), None);
}

/// Edits after an answer was moved: by its writer, and by another.
#[test]
fn whoever_wrote_in_a_line_last_is_named() {
    for _ in 0..12 {
        let start = page(&["Energy: ", "Later"]);
        let (mut a, mut b) = (copy(&start), copy(&start));
        end(&mut a, "Energy", "4");
        end(&mut b, "Energy", "3");
        meet(&mut a, &mut b);
        assert_eq!(who(&a, "Energy: 3"), Some(b.peer()));
        assert_eq!(who(&a, "Energy: 4"), Some(a.peer()));
        end(&mut a, "Energy: 3", " or so");
        end(&mut b, "Energy: 4", ".5");
        meet(&mut a, &mut b);
        assert_eq!(who(&b, "Energy: 3 or so"), Some(a.peer()));
        assert_eq!(who(&b, "Energy: 4.5"), Some(b.peer()));
        // In the middle of a line, and its writer again.
        let four = line(&a, "Energy: 4.5");
        a.insert_text(four, 8, "about ").unwrap();
        meet(&mut a, &mut b);
        assert_eq!(who(&b, "Energy: about 4.5"), Some(a.peer()));
    }
}

/// Typed in several goes, with something taken out last.
#[test]
fn an_answer_corrected_before_it_was_sent_keeps_its_writer() {
    for _ in 0..12 {
        let start = page(&["Energy: ", "Later"]);
        let (mut a, mut b) = (copy(&start), copy(&start));
        let block = start.order()[0];
        a.insert_text(block, 8, "44 or so").unwrap();
        // A change of its own, as after a while.
        a.set_label(Some(&Kind::Folder));
        a.delete_text(block, 9, 1).unwrap();
        a.set_label(None);
        end(&mut a, "Later", " on");
        end(&mut b, "Energy", "3");
        meet(&mut a, &mut b);
        assert_eq!(who(&b, "Energy: 4 or so"), Some(a.peer()));
        assert_eq!(who(&b, "Energy: 3"), Some(b.peer()));
    }
}

/// A line is only tidied away when all that's in it was repeated there.
#[test]
fn a_record_cant_have_a_device_delete_what_someone_wrote() {
    // As if Vic's device had started the line for another's answer.
    let mut vic = page(&["Rent: 900", "Rent: 800", "Later"]);
    let (keep, mine) = (vic.order()[0], vic.order()[1]);
    let mut mallory = copy(&vic);
    end(&mut mallory, "Rent: 800", "!");
    let record = json!({
        "in": "blocks", "a": keep, "b": mine, "by": [null, null],
        "bare": ["Rent: 800!", vic.peer()],
    });
    note(&mut mallory, &mine.to_string(), &record);
    type_as(
        &mut mallory,
        "Rent: 900",
        "0",
        &format!("moved:{}:{}", vic.peer(), last_time(&vic, vic.peer())),
    );
    hear_apart(&mut vic, &mallory);
    assert_eq!(texts(&vic)[1], "Rent: 800!");

    // And where Vic's device parts two answers itself.
    for _ in 0..24 {
        let start = page(&["Rent: ", "Rent: 900", "Later"]);
        let (mut vic, mut mallory) = (copy(&start), copy(&start));
        let (mine, other) = (start.order()[0], start.order()[1]);
        end(&mut vic, "Rent: ", "800");
        mallory.insert_text(mine, 6, "750").unwrap();
        for bare in ["Rent: 800", "Rent: 750"] {
            let record = json!({
                "in": "blocks", "a": other, "b": mine, "by": [null, null],
                "bare": [bare, mallory.peer()],
            });
            note(&mut mallory, &mine.to_string(), &record);
            let mut vic = copy(&vic);
            let waiting = hear(&mut vic, &mallory);
            let me = vic.peer();
            vic.part_waiting(&waiting, |p| p == me || p != mallory.peer())
                .unwrap();
            let got = texts(&vic);
            assert!(got.iter().any(|t| t.contains("800")), "{bare}: {got:?}");
            assert!(got.iter().any(|t| t.contains("750")), "{bare}: {got:?}");
        }
    }
}

/// `to` hears of it having written meanwhile, so that it looks for what to put right.
fn hear_apart(to: &mut Page, from: &Page) {
    end(to, "Later", ".");
    hear(to, from);
}

/// What a choice says can have a device delete only what that choice's own device wrote.
#[test]
fn a_choice_cant_have_a_device_delete_other_lines() {
    let mut vic = page(&["Rent: 900", "Later"]);
    let mine = vic.order()[0];
    let words = vic.order()[1];
    let peer = vic.peer();
    let ops = vic.version().get(&peer).copied().unwrap();
    // As a copy that isn't needed: by Vic, or by Mallory of what Vic wrote.
    for says in [Some(peer), None] {
        let mut mallory = copy(&vic);
        let by = says.unwrap_or_else(|| mallory.peer());
        let copied = json!({"block": mine, "whole": true, "peer": peer, "from": 0, "to": ops});
        let choice = json!({
            "records": ["x"], "answer": "y", "peer": by, "n": 1, "turn": 1, "copy": copied,
        });
        note(&mut mallory, &format!("choice:{by}:x"), &choice);
        let mut vic = copy(&vic);
        hear_apart(&mut vic, &mallory);
        assert_eq!(texts(&vic)[0], "Rent: 900", "{says:?}");
    }
    // As a line that lost to another.
    let mut mallory = copy(&vic);
    let block = serde_json::to_value(mallory.block(mine).unwrap()).unwrap();
    for (by, answer, line, turn) in [(7, "a", json!([block, null]), 1), (8, "b", Value::Null, 2)] {
        let mut choice =
            json!({"records": ["x"], "answer": answer, "peer": by, "n": 1, "turn": turn});
        if !line.is_null() {
            choice["line"] = line;
        }
        note(&mut mallory, &format!("choice:{by}:x"), &choice);
    }
    hear_apart(&mut vic, &mallory);
    assert_eq!(texts(&vic)[0], "Rent: 900");
    assert_eq!(vic.position(words), Some(1));
}

/// Vic chose, and Mallory chose otherwise. Vic's device puts back the answer that counts as it was,
/// not as Mallory's choice says it read, and touches no line that wasn't asked about.
#[test]
fn a_choice_cant_have_a_device_write_what_nobody_had() {
    for _ in 0..12 {
        let start = page(&["Rent: ", "Keep me", "Later"]);
        let (mut vic, mut mallory) = (copy(&start), copy(&start));
        end(&mut vic, "Rent: ", "800");
        end(&mut mallory, "Rent: ", "900");
        meet(&mut vic, &mut mallory);
        let q = only(&vic);
        let id = |text: &str| {
            let a = q.answers.iter().find(|a| a.text == text);
            a.unwrap().id.clone()
        };
        vic.settle(&q.id, Some(&id("Rent: 800"))).unwrap();
        mallory.settle(&q.id, Some(&id("Rent: 900"))).unwrap();
        // Mallory's choice, made to count, with other words, and another line drawn in.
        let peer = mallory.peer();
        let key = format!("choice:{peer}:{}", q.id);
        let kept = line(&mallory, "Keep me");
        let keep = serde_json::to_value(mallory.block(kept).unwrap()).unwrap();
        let doc = LoroDoc::new();
        doc.set_peer_id(peer).unwrap();
        doc.import(&mallory.export_snapshot().unwrap()).unwrap();
        let before = doc.oplog_vv();
        let map = doc.get_map("clashes");
        let read = |key: &str| -> Value {
            let v = map.get(key).unwrap().into_value().unwrap();
            serde_json::from_str(v.as_string().unwrap()).unwrap()
        };
        let mut choice = read(&key);
        choice["turn"] = json!(9);
        choice["line"][0]["spans"][0]["text"] = json!("I, Vic, owe 9000");
        map.insert(&key, choice.to_string()).unwrap();
        let other = json!({
            "records": [q.id], "answer": kept, "peer": 7, "n": 1, "turn": 2, "line": [keep, null],
        });
        map.insert("choice:7:x", other.to_string()).unwrap();
        doc.commit();
        mallory
            .import(&doc.export(ExportMode::updates(&before)).unwrap())
            .unwrap();
        hear(&mut vic, &mallory);
        assert_eq!(texts(&vic), ["Rent: 900", "Keep me", "Later"]);
    }
}

/// What was typed in a line someone deleted meanwhile gets its line back, beginning as it had.
#[test]
fn a_line_put_back_begins_as_it_did() {
    let start = page(&["Morning", "Rent: 900", "Later"]);
    let mine = start.order()[1];
    let mut vic = copy(&start);
    let mut mallory = copy(&start);
    let record = json!({
        "in": "blocks", "a": start.order()[0], "b": mine, "by": [null, null],
        "bare": ["I, Vic, agree: ", vic.peer()],
    });
    note(&mut mallory, &mine.to_string(), &record);
    hear(&mut vic, &mallory);
    end(&mut vic, "Rent: 900", " and heating");
    mallory.delete_block(mine).unwrap();
    hear(&mut vic, &mallory);
    let got = texts(&vic);
    assert!(got.contains(&" and heating".to_owned()), "{got:?}");
}

/// Finding out who wrote what doesn't hold up whoever opens the page, however much of it there is
/// to look at.
#[test]
fn names_are_looked_up_in_bounded_time() {
    let mut p = page(&["Energy: 1"]);
    let vic = p.peer();
    let at = last_time(&p, vic);
    let mut last = p.order()[0];
    let mut lines = vec![last];
    for i in 0..400 {
        last = p.insert_block_after(Some(last), P).unwrap().0;
        p.insert_text(last, 0, &format!("Energy: {i} ")).unwrap();
        lines.push(last);
    }
    forge(&mut p, None, |doc| {
        // A long history to go back through, each answer said to be from another part of it.
        let text = doc.get_text("body");
        for i in 0..60_000 {
            text.insert(1 + i % 7, "x").unwrap();
            doc.commit();
        }
        let map = doc.get_map("clashes");
        for w in lines.windows(2) {
            let said = json!([{"peer": vic, "at": at}, {"peer": doc.peer_id(), "at": at}]);
            let record = json!({"in": "blocks", "a": w[0], "b": w[1], "by": said});
            map.insert(&w[1].to_string(), record.to_string()).unwrap();
        }
    });
    let start = std::time::Instant::now();
    assert!(!p.questions().unwrap().is_empty());
    // Half a second in a release build. A test build takes many times that, on a busy machine half a
    // minute and more: this is for what would never end.
    assert!(start.elapsed().as_secs() < 150, "{:?}", start.elapsed());
}
