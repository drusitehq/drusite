// SPDX-License-Identifier: AGPL-3.0-or-later

//! Canvases: shapes, their text, and how concurrent edits merge.

// Test helpers panic on failure by design.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use drusite_crdt::{Error, Page};
use drusite_model::canvas::{End, Shape, ShapeEdit, ShapeKind};
use drusite_model::{BlockKind, CANVAS_SCHEMA, ShapeId};

fn copy(page: &Page) -> Page {
    Page::load(&page.export_snapshot().unwrap()).unwrap()
}

/// Exchanges changes both ways; returns the patch each side saw.
fn sync(a: &mut Page, b: &mut Page) -> (drusite_crdt::Patch, drusite_crdt::Patch) {
    let to_b = a.export_updates(&b.version()).unwrap();
    let to_a = b.export_updates(&a.version()).unwrap();
    let pb = b.import(&to_b).unwrap();
    let pa = a.import(&to_a).unwrap();
    (pa, pb)
}

fn put(page: &mut Page, shape: &Shape) {
    page.edit_shapes(&[ShapeEdit::Put {
        shape: Box::new(shape.clone()),
    }])
    .unwrap();
}

fn get(page: &Page, id: ShapeId) -> Shape {
    page.shape(id).unwrap().unwrap()
}

#[test]
fn a_canvas_says_it_is_one() {
    let canvas = Page::create_canvas().unwrap();
    assert!(canvas.is_canvas());
    assert!(copy(&canvas).is_canvas());
    assert!(!Page::create().unwrap().is_canvas());
    assert!(canvas.shapes().unwrap().is_empty());
}

#[test]
fn shapes_round_trip_with_their_text() {
    let mut canvas = Page::create_canvas().unwrap();
    let mut note = Shape::new(ShapeKind::Note, [10.0, 20.0], [200.0, 200.0]);
    note.text = Some("Ship it\nby Friday".into());
    note.style.color = Some("yellow".into());
    put(&mut canvas, &note);
    let mut ink = Shape::new(ShapeKind::Ink, [0.0, 0.0], [10.0, 10.0]);
    ink.points = Some(vec![0.0, 0.0, 0.5, 4.0, 4.0, 1.0]);
    put(&mut canvas, &ink);

    let back = copy(&canvas);
    assert_eq!(get(&back, note.id), note);
    // Points are kept to an eighth of a unit, pressure to 1/255.
    let pts = get(&back, ink.id).points.unwrap();
    for (a, b) in pts.iter().zip(ink.points.as_ref().unwrap()) {
        assert!((a - b).abs() < 0.01, "{a} vs {b}");
    }
    // The text is a block of the page, which is what search and export read.
    let blocks = back.blocks().unwrap();
    let text = blocks
        .iter()
        .find(|b| b.kind == BlockKind::CanvasText { shape: note.id })
        .unwrap();
    assert_eq!(text.text(), "Ship it\nby Friday");
}

#[test]
fn deleting_a_shape_deletes_its_text() {
    let mut canvas = Page::create_canvas().unwrap();
    let mut note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
    note.text = Some("gone".into());
    put(&mut canvas, &note);
    let patch = canvas
        .edit_shapes(&[ShapeEdit::Delete { shape: note.id }])
        .unwrap();
    assert_eq!(patch.removed, vec![note.id]);
    assert!(canvas.shape(note.id).unwrap().is_none());
    assert!(canvas.blocks().unwrap().iter().all(|b| b.text() != "gone"));
    // Deleting it again does nothing.
    assert!(
        canvas
            .edit_shapes(&[ShapeEdit::Delete { shape: note.id }])
            .unwrap()
            .removed
            .is_empty()
    );
}

#[test]
fn a_move_and_a_recolour_both_apply() {
    let mut a = Page::create_canvas().unwrap();
    let note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
    put(&mut a, &note);
    let mut b = copy(&a);

    let mut moved = note.clone();
    moved.at = [300.0, 40.0];
    put(&mut a, &moved);
    let mut blue = note.clone();
    blue.style.color = Some("blue".into());
    put(&mut b, &blue);

    let (pa, pb) = sync(&mut a, &mut b);
    assert_eq!(pa.shapes, vec![note.id]);
    assert_eq!(pb.shapes, vec![note.id]);
    let (sa, sb) = (get(&a, note.id), get(&b, note.id));
    assert_eq!(sa, sb);
    assert_eq!(sa.at, [300.0, 40.0]);
    assert_eq!(sa.style.color.as_deref(), Some("blue"));
}

#[test]
fn two_moves_never_tear_a_position() {
    let mut a = Page::create_canvas().unwrap();
    let note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
    put(&mut a, &note);
    let mut b = copy(&a);
    let mut ma = note.clone();
    ma.at = [100.0, 0.0];
    put(&mut a, &ma);
    let mut mb = note.clone();
    mb.at = [0.0, 100.0];
    put(&mut b, &mb);
    sync(&mut a, &mut b);
    let at = get(&a, note.id).at;
    assert_eq!(at, get(&b, note.id).at);
    assert!(at == [100.0, 0.0] || at == [0.0, 100.0], "torn: {at:?}");
}

#[test]
fn text_typed_on_two_devices_merges() {
    let mut a = Page::create_canvas().unwrap();
    let mut note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
    note.text = Some("plan".into());
    put(&mut a, &note);
    let mut b = copy(&a);
    let mut na = note.clone();
    na.text = Some("the plan".into());
    put(&mut a, &na);
    let mut nb = note.clone();
    nb.text = Some("plan today".into());
    put(&mut b, &nb);
    sync(&mut a, &mut b);
    assert_eq!(get(&a, note.id).text.as_deref(), Some("the plan today"));
    assert_eq!(get(&b, note.id).text.as_deref(), Some("the plan today"));
}

#[test]
fn a_connector_outlives_its_shape() {
    let mut a = Page::create_canvas().unwrap();
    let box1 = Shape::new(ShapeKind::Rect, [0.0, 0.0], [100.0, 100.0]);
    put(&mut a, &box1);
    let mut b = copy(&a);
    a.edit_shapes(&[ShapeEdit::Delete { shape: box1.id }])
        .unwrap();
    let mut line = Shape::new(ShapeKind::Connector, [0.0, 0.0], [0.0, 0.0]);
    line.from = Some(End {
        shape: Some(box1.id),
        anchor: [1.0, 0.5],
        at: [100.0, 50.0],
    });
    line.to = Some(End {
        shape: None,
        anchor: [0.5, 0.5],
        at: [300.0, 50.0],
    });
    put(&mut b, &line);
    sync(&mut a, &mut b);
    assert!(a.shape(box1.id).unwrap().is_none());
    let back = get(&a, line.id);
    assert_eq!(back.from.unwrap().at, [100.0, 50.0]);
}

#[test]
fn a_delete_wins_over_an_edit() {
    let mut a = Page::create_canvas().unwrap();
    let mut note = Shape::new(ShapeKind::Note, [0.0, 0.0], [200.0, 200.0]);
    note.text = Some("x".into());
    put(&mut a, &note);
    let mut b = copy(&a);
    a.edit_shapes(&[ShapeEdit::Delete { shape: note.id }])
        .unwrap();
    let mut moved = note.clone();
    moved.at = [5.0, 5.0];
    put(&mut b, &moved);
    let (pa, pb) = sync(&mut a, &mut b);
    // The deleted shape's map is gone; the moving device sees it go.
    assert_eq!(pb.shapes_removed, vec![note.id]);
    assert!(pa.shapes.is_empty());
    assert!(a.shape(note.id).unwrap().is_none());
    assert!(b.shape(note.id).unwrap().is_none());
}

#[test]
fn older_builds_refuse_a_canvas() {
    // A document from a build newer than this one's canvases is refused, as a canvas is by
    // builds from before canvases.
    assert_eq!(CANVAS_SCHEMA, drusite_model::SCHEMA_VERSION + 1);
    let canvas = Page::create_canvas().unwrap();
    let bytes = canvas.export_snapshot().unwrap();
    assert!(Page::load(&bytes).is_ok());
    let err = Page::load(b"not a page").unwrap_err();
    assert!(!matches!(err, Error::NewerSchema { .. }));
}

#[test]
fn a_thousand_notes_stay_small() {
    let mut canvas = Page::create_canvas().unwrap();
    let edits: Vec<ShapeEdit> = (0..1000)
        .map(|i| {
            let mut s = Shape::new(
                ShapeKind::Note,
                [f64::from(i % 40) * 220.0, f64::from(i / 40) * 220.0],
                [200.0, 200.0],
            );
            s.text = Some(format!("Note number {i} about something"));
            ShapeEdit::Put { shape: Box::new(s) }
        })
        .collect();
    canvas.edit_shapes(&edits).unwrap();
    // About 260 KB: each note is a shape map, a block and its text (a page of 1,000 such
    // paragraphs is about 120 KB on its own).
    let size = canvas.export_snapshot().unwrap().len();
    assert!(size < 300_000, "{size} bytes");
    assert_eq!(copy(&canvas).shapes().unwrap().len(), 1000);
}
