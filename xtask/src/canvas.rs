// SPDX-License-Identifier: AGPL-3.0-or-later

//! The canvas budgets in the core: moving 100 selected shapes on a 1,000-shape canvas (one
//! change, and exporting the update the store appends), and adding one note.

use std::time::Instant;

use anyhow::Result;
use drusite_crdt::Page;
use drusite_model::canvas::{Shape, ShapeEdit, ShapeKind};

use crate::budgets::{
    CANVAS_ADD_P95_NANOS, CANVAS_MOVE_P95_NANOS, CANVAS_SHAPES, Report, fmt_nanos,
};

const SAMPLES: usize = 200;
const ATTEMPTS: usize = 3;

fn board() -> Result<(Page, Vec<Shape>)> {
    let mut page = Page::create_canvas()?;
    let shapes: Vec<Shape> = (0..CANVAS_SHAPES)
        .map(|i| {
            let i = i32::try_from(i).unwrap_or(i32::MAX);
            let mut s = Shape::new(
                if i % 3 == 0 {
                    ShapeKind::Rect
                } else {
                    ShapeKind::Note
                },
                [f64::from(i % 40) * 220.0, f64::from(i / 40) * 220.0],
                [200.0, 200.0],
            );
            if s.kind == ShapeKind::Note {
                s.text = Some(format!("Note {i}: something to do this week"));
            }
            s
        })
        .collect();
    let edits: Vec<ShapeEdit> = shapes
        .iter()
        .map(|s| ShapeEdit::Put {
            shape: Box::new(s.clone()),
        })
        .collect();
    page.edit_shapes(&edits)?;
    Ok((page, shapes))
}

fn p95(mut v: Vec<u64>) -> u64 {
    v.sort_unstable();
    v[(v.len() * 95 / 100).min(v.len() - 1)]
}

fn measure_move() -> Result<u64> {
    let (mut page, mut shapes) = board()?;
    let mut samples = Vec::with_capacity(SAMPLES);
    for round in 0..SAMPLES {
        let at = (round * 7) % (shapes.len() - 100);
        let dx = if round % 2 == 0 { 3.0 } else { -3.0 };
        let edits: Vec<ShapeEdit> = shapes[at..at + 100]
            .iter_mut()
            .map(|s| {
                s.at[0] += dx;
                ShapeEdit::Put {
                    shape: Box::new(s.clone()),
                }
            })
            .collect();
        let before = page.version();
        let t = Instant::now();
        page.edit_shapes(&edits)?;
        std::hint::black_box(page.export_updates(&before)?);
        samples.push(u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX));
    }
    Ok(p95(samples))
}

fn measure_add() -> Result<u64> {
    let (mut page, _) = board()?;
    let mut samples = Vec::with_capacity(SAMPLES);
    for i in 0..SAMPLES {
        let mut s = Shape::new(
            ShapeKind::Note,
            [-500.0, f64::from(u32::try_from(i).unwrap_or(0)) * 10.0],
            [200.0, 200.0],
        );
        s.text = Some(String::new());
        let before = page.version();
        let t = Instant::now();
        page.edit_shapes(&[ShapeEdit::Put { shape: Box::new(s) }])?;
        std::hint::black_box(page.export_updates(&before)?);
        samples.push(u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX));
    }
    Ok(p95(samples))
}

pub(crate) fn check(report: &mut Report) -> Result<()> {
    for (name, limit, f) in [
        (
            "canvas: move 100 shapes",
            CANVAS_MOVE_P95_NANOS,
            measure_move as fn() -> Result<u64>,
        ),
        ("canvas: add a note", CANVAS_ADD_P95_NANOS, measure_add),
    ] {
        let mut best = u64::MAX;
        for _ in 0..ATTEMPTS {
            best = best.min(f()?);
            if best <= limit {
                break;
            }
        }
        report.record(
            format!("{name}, p95, {CANVAS_SHAPES} shapes"),
            fmt_nanos(best),
            fmt_nanos(limit),
            best <= limit,
        );
    }
    Ok(())
}
