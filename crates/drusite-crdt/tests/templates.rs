// SPDX-License-Identifier: AGPL-3.0-or-later

//! Templates: the mark syncs between devices, only pages and rows can carry it, a template in
//! the journal's database isn't an entry, and the journal's template from before marks gets one.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::{SettingValue, Workspace};
use drusite_model::database::{DateTime, DateValue, PropertyDef, PropertyKind, Value};
use drusite_model::journal::{
    DATE_COLUMN, JOURNAL_PARENT_SETTING, JOURNAL_TEMPLATE_SETTING, MOOD_COLUMN,
    TEMPLATE_MARKED_SETTING,
};
use drusite_model::{PageId, PageKind};

fn fork(ws: &Workspace) -> Workspace {
    Workspace::load(&ws.export_snapshot().unwrap()).unwrap()
}

fn sync(a: &mut Workspace, b: &mut Workspace) {
    b.import(&a.export_updates(&b.version()).unwrap()).unwrap();
    a.import(&b.export_updates(&a.version()).unwrap()).unwrap();
}

fn point_to(ws: &mut Workspace, key: &str, page: PageId) {
    ws.set_setting(key, Some(SettingValue::Text(page.to_string())))
        .unwrap();
}

fn listed(ws: &Workspace, page: PageId) -> drusite_crdt::PageNode {
    ws.pages()
        .unwrap()
        .into_iter()
        .find(|n| n.id == page)
        .unwrap()
}

fn date(day: &str) -> Value {
    Value::Date(DateValue {
        start: DateTime {
            day: day.parse().unwrap(),
            minutes: None,
        },
        end: None,
    })
}

/// A journal database (Date, Mood and Sleep columns) set as the journal, with one entry.
fn journal(ws: &mut Workspace) -> (PageId, PageId) {
    let (db, _) = ws.create_database(None, "Journal", false).unwrap();
    let db = db.id();
    for (id, kind) in [
        (DATE_COLUMN, PropertyKind::Date),
        (
            MOOD_COLUMN,
            PropertyKind::Number {
                format: Default::default(),
            },
        ),
        (
            "sleep",
            PropertyKind::Number {
                format: Default::default(),
            },
        ),
    ] {
        ws.put_property(
            db,
            &PropertyDef {
                id: id.into(),
                name: id.into(),
                kind,
                options: Vec::new(),
                position: 1.0,
                description: None,
            },
        )
        .unwrap();
    }
    point_to(ws, JOURNAL_PARENT_SETTING, db);
    let entry = ws
        .create_page_of(Some(db), "Monday", PageKind::Journal, &[])
        .unwrap()
        .id();
    ws.set_value(entry, DATE_COLUMN, Some(&date("2026-11-30")))
        .unwrap();
    (db, entry)
}

#[test]
fn the_mark_syncs_and_reloads() {
    let mut a = Workspace::create().unwrap();
    let page = a.create_page(None, "Daily").unwrap().id();
    let mut b = fork(&a);
    assert!(!listed(&b, page).template);

    a.set_template(page, true).unwrap();
    sync(&mut a, &mut b);
    for ws in [&a, &b] {
        assert!(listed(ws, page).template);
        assert!(ws.is_template(page).unwrap());
    }
    assert!(fork(&b).is_template(page).unwrap());

    // Marking twice changes nothing; unmarking on the other device syncs back.
    let v = a.version();
    a.set_template(page, true).unwrap();
    assert_eq!(a.version(), v);
    b.set_template(page, false).unwrap();
    sync(&mut a, &mut b);
    assert!(!a.is_template(page).unwrap());
    assert!(!listed(&a, page).template);
}

#[test]
fn only_pages_and_rows_can_be_templates() {
    let mut ws = Workspace::create().unwrap();
    let (journal_db, entry) = journal(&mut ws);
    let page = ws.create_page(None, "Daily").unwrap().id();
    let (other_db, _) = ws.create_database(None, "Templates", false).unwrap();
    let other_db = other_db.id();
    let row = ws.create_page(Some(other_db), "Weekly").unwrap().id();
    let canvas = ws
        .create_page_of(None, "Board", PageKind::Canvas, &[])
        .unwrap()
        .id();
    let diary = ws.create_page(None, "Diary").unwrap().id();
    let day = ws
        .create_page_of(Some(diary), "A day", PageKind::Journal, &[])
        .unwrap()
        .id();

    for ok in [page, row, entry] {
        ws.set_template(ok, true).unwrap();
        assert!(ws.is_template(ok).unwrap());
    }
    // A database, a canvas, the journal, and an entry that isn't a row are refused.
    for no in [other_db, journal_db, canvas, day] {
        assert!(ws.set_template(no, true).is_err(), "{no}");
        assert!(!ws.is_template(no).unwrap());
    }
    // A page under a journal made of pages: the journal page itself can't be one either.
    point_to(&mut ws, JOURNAL_PARENT_SETTING, diary);
    assert!(ws.set_template(diary, true).is_err());
}

#[test]
fn a_template_in_the_journal_is_no_entry_and_gives_its_values() {
    let mut ws = Workspace::create().unwrap();
    let (db, entry) = journal(&mut ws);
    let node = listed(&ws, entry);
    assert_eq!(ws.entry_day(&node), Some("2026-11-30".parse().unwrap()));

    // Marked, the row (dated or not) has no day: it's no entry.
    ws.set_value(entry, "sleep", Some(&Value::Number(8.0)))
        .unwrap();
    ws.set_value(entry, MOOD_COLUMN, Some(&Value::Number(3.0)))
        .unwrap();
    ws.set_template(entry, true).unwrap();
    assert_eq!(ws.entry_day(&listed(&ws, entry)), None);

    // An entry made from it gets its values, but not its day.
    assert_eq!(
        ws.template_values(entry, db).unwrap(),
        [
            (MOOD_COLUMN.to_owned(), Value::Number(3.0)),
            ("sleep".to_owned(), Value::Number(8.0)),
        ]
    );
    // A row of another database gives none.
    let (other, _) = ws.create_database(None, "Templates", false).unwrap();
    let row = ws.create_page(Some(other.id()), "Daily").unwrap().id();
    ws.set_template(row, true).unwrap();
    assert!(ws.template_values(row, db).unwrap().is_empty());

    // Unmarked, it's an entry again.
    ws.set_template(entry, false).unwrap();
    assert_eq!(
        ws.entry_day(&listed(&ws, entry)),
        Some("2026-11-30".parse().unwrap())
    );
}

#[test]
fn the_journal_template_is_a_template_or_nothing() {
    let mut ws = Workspace::create().unwrap();
    let page = ws.create_page(None, "Daily").unwrap().id();
    point_to(&mut ws, JOURNAL_TEMPLATE_SETTING, page);
    assert_eq!(ws.journal_template().unwrap(), None);
    ws.set_template(page, true).unwrap();
    assert_eq!(ws.journal_template().unwrap(), Some(page));

    // In the trash, it's none; taking the mark off clears the setting too.
    ws.trash_page(page, 1).unwrap();
    assert_eq!(ws.journal_template().unwrap(), None);
    ws.restore_page(page).unwrap();
    assert_eq!(ws.journal_template().unwrap(), Some(page));
    ws.set_template(page, false).unwrap();
    assert!(
        !ws.settings()
            .unwrap()
            .iter()
            .any(|(k, _)| k == JOURNAL_TEMPLATE_SETTING)
    );
}

#[test]
fn the_template_chosen_before_marks_is_marked_once() {
    // An app from before templates chose a page as the journal's template.
    let mut old = Workspace::create().unwrap();
    let page = old.create_page(None, "Daily").unwrap().id();
    point_to(&mut old, JOURNAL_TEMPLATE_SETTING, page);
    let mut other = fork(&old);

    let mut ws = fork(&old);
    assert!(ws.mark_journal_template().unwrap());
    assert!(ws.is_template(page).unwrap());
    assert_eq!(ws.journal_template().unwrap(), Some(page));
    assert!(!ws.mark_journal_template().unwrap(), "only once");

    // Synced, another device doesn't do it again; once unmarked, nothing marks it again.
    sync(&mut ws, &mut other);
    assert!(!other.mark_journal_template().unwrap());
    other.set_template(page, false).unwrap();
    point_to(&mut other, JOURNAL_TEMPLATE_SETTING, page);
    assert!(!other.mark_journal_template().unwrap());
    assert!(!other.is_template(page).unwrap());
    assert!(
        other
            .settings()
            .unwrap()
            .contains(&(TEMPLATE_MARKED_SETTING.to_owned(), SettingValue::Bool(true)))
    );

    // No template chosen: nothing to do, and nothing noted.
    let mut fresh = Workspace::create().unwrap();
    assert!(!fresh.mark_journal_template().unwrap());
    assert!(fresh.settings().unwrap().is_empty());
}
