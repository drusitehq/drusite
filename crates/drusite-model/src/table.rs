// SPDX-License-Identifier: AGPL-3.0-or-later

//! A table block's text: its cells, in rows, as one run of text.
//!
//! A table is one block, as in Notion's simple table, so it moves, nests and merges like any
//! other. Its text holds every cell's text in order, each cell after the first in a row starting
//! with [`CELL`], each row after the first starting with [`ROW`]. Cells keep their formatting,
//! mentions and line breaks, since they're ordinary text; adding a row or a column is typing
//! separators, so it merges with what other devices type into the cells meanwhile.
//!
//! Concurrent edits can leave rows of different lengths (a column added on one device while a
//! row was added on another). Every reader pads them: a table has as many columns as its longest
//! row, and the cells a row lacks are empty. Only a table whose padding would dwarf what it holds
//! keeps its rows as they are ([`padded_width`]).

use crate::{Marks, Span};

/// Starts each cell after the first in a row (the ASCII unit separator).
/// The narrowest a resized column gets, in pixels.
pub const MIN_WIDTH: u16 = 48;
/// The widest a resized column gets, in pixels.
pub const MAX_WIDTH: u16 = 2000;

pub const CELL: char = '\u{1F}';
/// Starts each row after the first (the ASCII record separator).
pub const ROW: char = '\u{1E}';

/// A table up to this many cells is always padded.
const PADDED_CELLS: usize = 4096;
/// Past that, one is padded to at most this many times the cells it holds.
const PADDED_RATIO: usize = 16;

/// A cell: its text as spans.
pub type Cell = Vec<Span>;

/// How long rows of these lengths are made with empty cells: as long as the longest, so the
/// table is a rectangle. A few thousand separators can ask for billions of cells that way (many
/// short rows and one very long), so past a size the padding is limited by the cells really
/// there, and a table asking for more keeps its rows as they are (1). The editor has the same
/// rule (`paddedWidth` in ui/src/editor/convert.ts).
fn padded_width(lengths: impl Iterator<Item = usize>) -> usize {
    let (mut count, mut held, mut width) = (0_usize, 0_usize, 1);
    for length in lengths {
        count += 1;
        held = held.saturating_add(length);
        width = width.max(length);
    }
    if count.saturating_mul(width) <= PADDED_CELLS.max(held.saturating_mul(PADDED_RATIO)) {
        width
    } else {
        1
    }
}

/// A table's cells by row, from its spans. Rows are padded with empty cells to the longest, so
/// they are all as long, except in a table far too ragged for that: see [`padded_width`]. An
/// empty table is one empty cell.
pub fn rows(spans: &[Span]) -> Vec<Vec<Cell>> {
    let mut rows: Vec<Vec<Cell>> = vec![vec![Vec::new()]];
    for span in spans {
        let mut run = String::new();
        let flush = |run: &mut String, rows: &mut Vec<Vec<Cell>>| {
            if run.is_empty() {
                return;
            }
            let cell = rows.last_mut().and_then(|r| r.last_mut());
            if let Some(cell) = cell {
                match cell.last_mut() {
                    Some(last) if last.marks == span.marks => last.text.push_str(run),
                    _ => cell.push(Span {
                        text: std::mem::take(run),
                        marks: span.marks.clone(),
                    }),
                }
            }
            run.clear();
        };
        for ch in span.text.chars() {
            match ch {
                CELL => {
                    flush(&mut run, &mut rows);
                    if let Some(r) = rows.last_mut() {
                        r.push(Vec::new());
                    }
                }
                ROW => {
                    flush(&mut run, &mut rows);
                    rows.push(vec![Vec::new()]);
                }
                c => run.push(c),
            }
        }
        flush(&mut run, &mut rows);
    }
    let width = padded_width(rows.iter().map(Vec::len));
    for r in &mut rows {
        if r.len() < width {
            r.resize_with(width, Vec::new);
        }
    }
    rows
}

/// A table's spans from its cells by row: the inverse of [`rows`]. Separators carry no
/// formatting.
pub fn spans(rows: &[Vec<Cell>]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let push = |out: &mut Vec<Span>, text: &str, marks: &Marks| {
        if text.is_empty() {
            return;
        }
        match out.last_mut() {
            Some(last) if &last.marks == marks => last.text.push_str(text),
            _ => out.push(Span {
                text: text.to_owned(),
                marks: marks.clone(),
            }),
        }
    };
    let plain = Marks::default();
    for (r, row) in rows.iter().enumerate() {
        if r > 0 {
            push(&mut out, &ROW.to_string(), &plain);
        }
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                push(&mut out, &CELL.to_string(), &plain);
            }
            for s in cell {
                // A separator typed into a cell would split it: it reads as a space.
                let text = s.text.replace([CELL, ROW], " ");
                push(&mut out, &text, &s.marks);
            }
        }
    }
    out
}

/// A table of plain text, by row.
pub fn plain(rows: &[Vec<String>]) -> Vec<Span> {
    let cells: Vec<Vec<Cell>> = rows
        .iter()
        .map(|r| {
            r.iter()
                .map(|t| {
                    if t.is_empty() {
                        Vec::new()
                    } else {
                        vec![Span::plain(t.clone())]
                    }
                })
                .collect()
        })
        .collect();
    spans(&cells)
}

/// A table's text as a reader sees it, for search and for Ask: cells separated by ` | `, a row
/// a line.
pub fn readable(text: &str) -> String {
    text.replace(CELL, " | ").replace(ROW, "\n")
}

/// Whether `text` holds a table's separators.
pub fn has_separators(text: &str) -> bool {
    text.contains([CELL, ROW])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold(t: &str) -> Span {
        Span {
            text: t.into(),
            marks: Marks {
                bold: true,
                ..Marks::default()
            },
        }
    }

    #[test]
    fn rows_and_spans_are_inverse() {
        let cells = vec![
            vec![vec![Span::plain("Key")], vec![Span::plain("For")]],
            vec![vec![bold("A")], vec![Span::plain("x "), bold("y")]],
        ];
        let s = spans(&cells);
        assert_eq!(rows(&s), cells);
        assert_eq!(
            readable(&s.iter().map(|s| s.text.as_str()).collect::<String>()),
            "Key | For\nA | x y"
        );
    }

    #[test]
    fn ragged_rows_are_padded() {
        let text = format!("a{CELL}b{CELL}c{ROW}d");
        let r = rows(&[Span::plain(text)]);
        assert_eq!(r.len(), 2);
        assert!(r.iter().all(|row| row.len() == 3));
        assert_eq!(r[1][0], vec![Span::plain("d")]);
        assert!(r[1][2].is_empty());
    }

    #[test]
    fn a_table_far_too_ragged_keeps_its_rows() {
        // A row of 100,000 cells and 100,000 rows of one: ten billion cells, if padded.
        let text = format!(
            "{}end{}",
            CELL.to_string().repeat(99_999),
            format!("{ROW}x").repeat(100_000)
        );
        let r = rows(&[Span::plain(text.clone())]);
        assert_eq!(r.len(), 100_001);
        assert_eq!(r[0].len(), 100_000);
        assert_eq!(r[0][99_999], vec![Span::plain("end")]);
        assert!(r[1..].iter().all(|row| *row == [[Span::plain("x")]]));
        // Nothing is lost, and a second pass changes nothing.
        let again = spans(&r);
        assert_eq!(again, vec![Span::plain(text)]);
        assert_eq!(rows(&again), r);
    }

    #[test]
    fn padding_goes_by_the_cells_a_table_holds() {
        let width = |lengths: &[usize]| padded_width(lengths.iter().copied());
        assert_eq!(width(&[]), 1);
        assert_eq!(width(&[3, 1]), 3);
        // Up to 4,096 cells whatever it holds, then up to 16 times what it does.
        let one_long = |rows: usize, long: usize| {
            let mut lengths = vec![1; rows];
            lengths[0] = long;
            padded_width(lengths.into_iter())
        };
        assert_eq!(one_long(64, 64), 64);
        assert_eq!(one_long(65, 64), 1);
        assert_eq!(one_long(1000, 16), 16);
        assert_eq!(one_long(1000, 17), 1);
        assert_eq!(width(&[usize::MAX, 1, 1]), usize::MAX);
        assert_eq!(
            width(&[usize::MAX / 16, usize::MAX / 16, 1]),
            usize::MAX / 16
        );
    }

    #[test]
    fn an_empty_table_is_one_empty_cell() {
        assert_eq!(rows(&[]), vec![vec![Vec::<Span>::new()]]);
        assert_eq!(
            rows(&[Span::plain(CELL.to_string())]),
            vec![vec![Vec::new(), Vec::new()]]
        );
    }

    #[test]
    fn separators_in_a_cell_become_spaces() {
        let s = plain(&[vec![format!("a{CELL}b")]]);
        assert_eq!(s, vec![Span::plain("a b")]);
    }
}
