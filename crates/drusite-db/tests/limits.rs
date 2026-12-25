// SPDX-License-Identifier: AGPL-3.0-or-later

//! A database made to cost as much as it can to show: whatever it holds, computing it ends and
//! fits in memory, and what can't be computed is an error in its cell.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use drusite_crdt::Workspace;
use drusite_db::compute::{Db, utc_now};
use drusite_model::PageId;
use drusite_model::database::{
    Grouping, Layout, PropertyDef, PropertyKind, RollupFunction, Value, View,
};

fn prop(id: &str, kind: PropertyKind) -> PropertyDef {
    PropertyDef {
        id: id.into(),
        name: id.into(),
        kind,
        options: Vec::new(),
        position: 1.0,
        description: None,
    }
}

fn formula(id: &str, expression: &str) -> PropertyDef {
    prop(
        id,
        PropertyKind::Formula {
            expression: expression.into(),
        },
    )
}

fn relation(id: &str, database: PageId) -> PropertyDef {
    prop(
        id,
        PropertyKind::Relation {
            database,
            twin: None,
            mirror: false,
            single: false,
        },
    )
}

/// A database of `rows` rows with `props`.
fn database(rows: usize, props: &[PropertyDef]) -> (Workspace, PageId, Vec<PageId>) {
    let mut ws = Workspace::create().unwrap();
    let db = ws.create_database(None, "Rows", false).unwrap().0.id();
    for p in props {
        ws.put_property(db, p).unwrap();
    }
    let rows = (0..rows)
        .map(|i| ws.create_page(Some(db), &format!("Row {i}")).unwrap().id())
        .collect();
    (ws, db, rows)
}

fn on_server(ws: &Workspace) -> Db<'_> {
    Db::new(ws, utc_now(), 0).on_server()
}

#[test]
fn a_formula_that_asks_for_too_much_is_an_error_in_its_cell() {
    let (ws, db, _) = database(
        3,
        &[
            formula(
                "bad",
                "replaceAll(repeat(\"x\", 10000), \"x\", repeat(\"x\", 10000))",
            ),
            formula(
                "deep",
                &format!("{}1{}", "(".repeat(5000), ")".repeat(5000)),
            ),
            formula("long", &format!("1{}", " + 1".repeat(64_000))),
            formula("good", "1 + 2"),
        ],
    );
    let rows: Vec<_> = on_server(&ws).all_rows(db).collect();
    assert_eq!(rows.len(), 3);
    for r in rows {
        let cell = |id: &str| r.cells.iter().find(|c| c.property == id).unwrap();
        for bad in ["bad", "deep", "long"] {
            assert!(
                cell(bad).error.is_some() && cell(bad).text.is_empty(),
                "{bad}"
            );
        }
        assert_eq!(cell("good").text, "3");
    }
}

#[test]
fn formulas_that_lead_to_each_other_fit_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let next = |i: usize| format!("prop(\"p{}\")", i + 1);
            let around = |i: usize| {
                let mut e = next(i);
                for _ in 0..10 {
                    e = format!("if(true, {e}, 0)");
                }
                e
            };
            for expression in [&next as &dyn Fn(usize) -> String, &around] {
                let props: Vec<PropertyDef> = (0..500)
                    .map(|i| formula(&format!("p{i}"), &expression(i)))
                    .collect();
                let (ws, db, _) = database(1, &props);
                let row = on_server(&ws).all_rows(db).next().unwrap();
                let first = row.cells.iter().find(|c| c.property == "p0").unwrap();
                assert!(first.error.is_some());
            }
            // A dozen formulas each reading the next is what someone might really have.
            let mut props: Vec<PropertyDef> = (0..12)
                .map(|i| formula(&format!("p{i}"), &format!("round({} * 2 + 1, 2)", next(i))))
                .collect();
            props.push(formula("p12", "1"));
            let (ws, db, _) = database(1, &props);
            let row = on_server(&ws).all_rows(db).next().unwrap();
            let first = row.cells.iter().find(|c| c.property == "p0").unwrap();
            assert_eq!(first.text, "8191");
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn rollups_of_rollups_stop_multiplying() {
    let (mut ws, db, ids) = database(20, &[]);
    ws.put_property(db, &relation("all", db)).unwrap();
    ws.put_property(db, &formula("r0", "repeat(\"x\", 1000)"))
        .unwrap();
    // Each level holds twenty times the one before.
    for i in 1..=12 {
        let kind = PropertyKind::Rollup {
            relation: "all".into(),
            target: format!("r{}", i - 1),
            function: RollupFunction::ShowOriginal,
        };
        ws.put_property(db, &prop(&format!("r{i}"), kind)).unwrap();
    }
    for r in &ids {
        ws.set_value(*r, "all", Some(&Value::Relation(ids.clone())))
            .unwrap();
    }
    let start = Instant::now();
    let rows: Vec<_> = on_server(&ws).all_rows(db).collect();
    assert_eq!(rows.len(), 20);
    let cell = |id: &str| rows[0].cells.iter().find(|c| c.property == id).unwrap();
    assert_eq!(cell("r1").text.len(), 20 * 1002 - 2);
    // A rollup shows an item it couldn't reach as nothing.
    assert!(cell("r12").text.is_empty());
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn a_long_title_named_by_every_row_isnt_copied_without_end() {
    let (mut ws, db, ids) = database(400, &[]);
    ws.put_property(db, &relation("to", db)).unwrap();
    ws.set_title(ids[0], &"long ".repeat(200_000)).unwrap();
    for r in &ids {
        ws.set_value(*r, "to", Some(&Value::Relation(vec![ids[0]])))
            .unwrap();
    }
    // 400 rows of a megabyte, several times over, is more than a server gives one request.
    let whole = on_server(&ws);
    let view = View::new("v".into(), "View", Layout::Table);
    assert!(whole.query(db, &view, utc_now().day).is_none());
    assert!(whole.is_full());
    let rows = on_server(&ws);
    assert!(rows.all_rows(db).count() < 400);
    assert!(rows.is_full());
}

#[test]
fn rows_read_one_at_a_time_need_no_room_for_all() {
    let props: Vec<PropertyDef> = (0..200)
        .map(|i| prop(&format!("p{i}"), PropertyKind::Text))
        .collect();
    let (ws, db, _) = database(500, &props);
    let computed = on_server(&ws);
    // Over a million cells in all.
    for _ in 0..12 {
        assert_eq!(computed.all_rows(db).count(), 500);
    }
    assert!(!computed.is_full());
}

#[test]
fn grouping_by_a_long_list_ends() {
    let (ws, db, _) = database(
        3,
        &[formula(
            "many",
            "split(repeat(\"ab \", 10000), \" \").map(current + index)",
        )],
    );
    let mut view = View::new("v".into(), "View", Layout::Table);
    view.group = Some(Grouping {
        property: "many".into(),
        hidden: vec!["ab7".into()],
        hide_empty: false,
        date_unit: None,
        collapsed: Vec::new(),
    });
    let start = Instant::now();
    let _ = on_server(&ws).query(db, &view, utc_now().day);
    assert!(start.elapsed() < Duration::from_secs(60));
}
