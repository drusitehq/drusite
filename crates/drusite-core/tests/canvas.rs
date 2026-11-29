// SPDX-License-Identifier: AGPL-3.0-or-later

//! Canvases through the Core API: made, drawn on, saved, and refused where they aren't canvases.

// Test helpers panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use drusite_core::api::{Command, ErrorCode, Response};
use drusite_core::{Core, StoreKey};
use drusite_model::PageKind;
use drusite_model::canvas::{Shape, ShapeEdit, ShapeKind};

fn core(dir: &Path, key: &StoreKey) -> Core {
    Core::open(dir, key, Box::new(|_| {})).unwrap()
}

#[test]
fn a_canvas_keeps_its_shapes_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let key = StoreKey::generate().unwrap();
    let mut note = Shape::new(ShapeKind::Note, [40.0, 40.0], [200.0, 200.0]);
    note.text = Some("Hello, board".into());
    let id = {
        let mut core = core(dir.path(), &key);
        let Response::PageCreated { page } = core
            .handle(Command::CreateCanvas {
                parent: None,
                title: "Board".into(),
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(page.kind, PageKind::Canvas);
        core.handle(Command::OpenPage { page: page.id }).unwrap();
        let Response::Edited { outcome } = core
            .handle(Command::EditCanvas {
                page: page.id,
                edits: vec![ShapeEdit::Put {
                    shape: Box::new(note.clone()),
                }],
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(outcome.patch.shapes, vec![note.clone()]);
        page.id
    };
    let mut core = core(dir.path(), &key);
    let Response::Opened { view } = core.handle(Command::OpenPage { page: id }).unwrap() else {
        panic!()
    };
    assert_eq!(view.shapes, vec![note]);
}

#[test]
fn a_page_isnt_a_canvas() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path(), &StoreKey::generate().unwrap());
    let Response::PageCreated { page } = core
        .handle(Command::CreatePage {
            parent: None,
            title: "Notes".into(),
        })
        .unwrap()
    else {
        panic!()
    };
    core.handle(Command::OpenPage { page: page.id }).unwrap();
    let err = core
        .handle(Command::EditCanvas {
            page: page.id,
            edits: vec![ShapeEdit::Put {
                shape: Box::new(Shape::new(ShapeKind::Rect, [0.0, 0.0], [1.0, 1.0])),
            }],
        })
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
}
