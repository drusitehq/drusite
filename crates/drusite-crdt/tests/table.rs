// SPDX-License-Identifier: AGPL-3.0-or-later

//! Table blocks: one block whose text is its cells. What two devices do to one table at once
//! merges, and a table copies (templates, duplicates) like any block.

#![allow(clippy::unwrap_used)]

mod common;

use common::{fork, sync};
use drusite_crdt::Page;
use drusite_model::table::{self, CELL, ROW};
use drusite_model::{Block, BlockId, BlockKind, Marks, Span};

const TABLE: BlockKind = BlockKind::Table {
    caption: String::new(),
    header_row: true,
    header_column: false,
    fit_width: false,
    widths: Vec::new(),
};

/// A page holding one 2×2 table, and the table's ID.
fn page_with_table() -> (Page, BlockId) {
    let mut page = Page::create().unwrap();
    let id = page.order()[0];
    page.set_kind(id, &TABLE).unwrap();
    page.insert_text(id, 0, &format!("Key{CELL}For{ROW}ALPHA{CELL}db"))
        .unwrap();
    (page, id)
}

fn utf16(s: &str) -> usize {
    s.encode_utf16().count()
}

fn readable(page: &Page, id: BlockId) -> String {
    table::readable(&page.block(id).unwrap().text())
}

#[test]
fn a_table_keeps_its_kind_and_cells() {
    let (page, id) = page_with_table();
    let again = Page::load(&page.export_snapshot().unwrap()).unwrap();
    let b = again.block(id).unwrap();
    assert_eq!(b.kind, TABLE);
    assert_eq!(table::rows(&b.spans).len(), 2);
    assert_eq!(readable(&again, id), "Key | For\nALPHA | db");
}

#[test]
fn a_tables_resized_column_widths_are_kept() {
    let (mut page, id) = page_with_table();
    let sized = BlockKind::Table {
        caption: String::new(),
        header_row: true,
        header_column: false,
        fit_width: false,
        widths: vec![240, 0, 96],
    };
    page.set_kind(id, &sized).unwrap();
    let again = Page::load(&page.export_snapshot().unwrap()).unwrap();
    assert_eq!(again.block(id).unwrap().kind, sized);
    // Back to the defaults: the widths go.
    page.set_kind(id, &TABLE).unwrap();
    let again = Page::load(&page.export_snapshot().unwrap()).unwrap();
    assert_eq!(again.block(id).unwrap().kind, TABLE);
}

#[test]
fn typing_in_a_cell_and_adding_a_column_meanwhile_both_stay() {
    let (mut a, id) = page_with_table();
    let mut b = fork(&a);
    // On one device: " name" after "Key". (Text typed at the very end of the last cell, where
    // the other device's separator goes too, may land on either side of it: Loro orders two
    // inserts at one place by device.)
    a.insert_text(id, 3, " name").unwrap();
    // On the other: a third column, a separator at the end of each row.
    let text = b.block(id).unwrap().text();
    let row_end = utf16(&text[..text.find(ROW).unwrap()]);
    b.insert_text(id, utf16(&text), &CELL.to_string()).unwrap();
    b.insert_text(id, row_end, &format!("{CELL}Note")).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(readable(&a, id), readable(&b, id));
    assert_eq!(readable(&a, id), "Key name | For | Note\nALPHA | db | ");
}

#[test]
fn a_row_added_on_one_device_and_a_column_on_another_make_a_whole_table() {
    let (mut a, id) = page_with_table();
    let mut b = fork(&a);
    let text = a.block(id).unwrap().text();
    a.insert_text(id, utf16(&text), &format!("{ROW}BETA{CELL}search"))
        .unwrap();
    let text = b.block(id).unwrap().text();
    let row_end = utf16(&text[..text.find(ROW).unwrap()]);
    b.insert_text(id, utf16(&text), &CELL.to_string()).unwrap();
    b.insert_text(id, row_end, &format!("{CELL}Note")).unwrap();
    sync(&mut a, &mut b);
    // The new row is one cell short: every reader pads it.
    let rows = table::rows(&a.block(id).unwrap().spans);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.len() == 3));
}

#[test]
fn a_template_copies_a_table_with_its_formatting() {
    let block = Block {
        style: Default::default(),
        id: BlockId::new(),
        kind: TABLE,
        indent: 0,
        spans: table::spans(&[
            vec![vec![Span::plain("Key")], vec![Span::plain("For")]],
            vec![
                vec![Span {
                    text: "ALPHA".into(),
                    marks: Marks {
                        code: true,
                        ..Marks::default()
                    },
                }],
                vec![Span::plain("db")],
            ],
        ]),
    };
    let mut page = Page::create().unwrap();
    page.fill_from(std::slice::from_ref(&block), str::to_owned)
        .unwrap();
    let copied = &page.blocks().unwrap()[0];
    assert_eq!(copied.kind, TABLE);
    assert_eq!(table::rows(&copied.spans), table::rows(&block.spans));
}
