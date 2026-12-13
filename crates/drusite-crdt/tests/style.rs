// SPDX-License-Identifier: AGPL-3.0-or-later

//! A block's colours and direction, and the kinds made for blocks as blocks (formulas, columns,
//! kinds of callout): kept, merged key by key, and read back as written.

#![allow(clippy::unwrap_used)]

mod common;

use common::{fork, sync};
use drusite_crdt::Page;
use drusite_model::{BlockKind, BlockStyle, CalloutVariant, Hue, Mark, TextDir};

#[test]
fn two_devices_colouring_one_block_both_win() {
    let mut a = Page::create().unwrap();
    let id = a.order()[0];
    a.insert_text(id, 0, "Hello").unwrap();
    let mut b = fork(&a);
    a.set_color(id, Some(Hue::Red)).unwrap();
    b.set_background(id, Some(Hue::Yellow)).unwrap();
    b.set_direction(id, Some(TextDir::Rtl)).unwrap();
    sync(&mut a, &mut b);
    let want = BlockStyle {
        color: Some(Hue::Red),
        background: Some(Hue::Yellow),
        dir: Some(TextDir::Rtl),
    };
    assert_eq!(a.block(id).unwrap().style, want);
    assert_eq!(b.block(id).unwrap().style, want);
    a.set_background(id, None).unwrap();
    assert_eq!(a.block(id).unwrap().style.background, None);
    // A change of kind leaves the style alone.
    a.set_kind(id, &BlockKind::Quote).unwrap();
    assert_eq!(a.block(id).unwrap().style.color, Some(Hue::Red));
}

#[test]
fn formulas_columns_and_callout_kinds_read_back() {
    let mut page = Page::create().unwrap();
    let id = page.order()[0];
    for kind in [
        BlockKind::Equation,
        BlockKind::Column { width: 40 },
        BlockKind::Column { width: 0 },
        BlockKind::Callout {
            icon: String::new(),
            image: None,
            variant: Some(CalloutVariant::Warning),
        },
    ] {
        page.set_kind(id, &kind).unwrap();
        assert_eq!(page.block(id).unwrap().kind, kind);
    }
    page.set_kind(id, &BlockKind::Paragraph).unwrap();
    page.insert_text(id, 0, "x^2 y").unwrap();
    page.format(id, 0, 3, &Mark::Math, true).unwrap();
    // Typing after a formula isn't part of it.
    page.insert_text(id, 3, "z").unwrap();
    let spans = page.block(id).unwrap().spans;
    assert_eq!(spans[0].text, "x^2");
    assert!(spans[0].marks.math);
    assert!(!spans[1].marks.math);
}
