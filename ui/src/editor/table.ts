// SPDX-License-Identifier: AGPL-3.0-or-later

// Tables, as Notion's simple table: rows of cells, each holding text with its formatting, links
// and mentions. Not a database: no properties, no views.
//
// - One block to the core, whose text is the cells with separators between them (`convert.ts`),
//   so a table moves, nests and undoes like any block, and what's typed in one cell merges with
//   what another device types in another.
// - Keys: Tab and Shift-Tab go from cell to cell (Tab in the last one adds a row), Enter goes down
//   a row, Shift-Enter breaks the line in the cell, the arrows cross cells' edges, ⌘Enter leaves
//   the table, ⌘A selects the cell's text (again, the page's). Backspace never joins two cells.
// - Cells are selected as cells: drag across them, Shift-click, Shift and an arrow at a cell's
//   edge, or a row's or column's handle. The selection is a rectangle, outlined and tinted; typing
//   or Backspace clears it, copying copies it as a table (`CellSelection`).
// - On hover (or, on a touch screen, around the cell the cursor is in): a handle on the row and
//   one on the column, each with a menu (insert, move, duplicate, clear, delete, header), and a
//   bar to add a row below and a column to the right. Alt+F10 moves the focus to the row's handle.
// - Pasting a table (Markdown, or HTML from a web page or a sheet) makes one; pasted into a cell,
//   its cells fill the table from there, as in a spreadsheet, growing it as needed.
// - A narrow screen scrolls the table sideways: columns keep their width, unless the table is set
//   to fit the page's width. The table's own ⋯ handle has the header switches and that one.
// - A column's right edge drags to resize it (or, focused, Left and Right): the widths are the
//   table's (`widths`), and the columns' menus keep them with their columns.

import { Fragment, type Node, type ResolvedPos, Slice } from "prosemirror-model";
import { type EditorState, Plugin, PluginKey, Selection, SelectionRange, TextSelection, type Transaction } from "prosemirror-state";
import type { Mappable } from "prosemirror-transform";
import { Decoration, DecorationSet, type EditorView, type NodeView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { hideHint, hint } from "../lib/ui/hint";
import { menuRows } from "../lib/ui/menu-rows";
import { captionField } from "./caption";
import { menuItem, popover } from "./codeblock";
import { paddedWidth } from "./convert";
import { parseMarkdown, tableFromMarkdown } from "./markdown";
import { type BlockAttrs, blockType, cellType, rowType, schema, tableType } from "./schema";
import { forEachBlock } from "./tree";

type TableKind = Extract<BlockKind, { type: "table" }>;

/** A new table's size, as Notion's. */
export const NEW_ROWS = 3;
export const NEW_COLUMNS = 3;

/** Where a position is in a table: the table, and the cell's row and column. */
export interface CellAt {
  /** Where the table starts. */
  pos: number;
  table: Node;
  row: number;
  col: number;
  /** Where the cell starts. */
  cell: number;
}

/** The cell `$pos` is in, if it's in one. */
export function cellAt($pos: ResolvedPos): CellAt | null {
  for (let d = $pos.depth; d >= 3; d--) {
    if ($pos.node(d).type !== cellType) continue;
    return { pos: $pos.before(d - 2), table: $pos.node(d - 2), row: $pos.index(d - 2), col: $pos.index(d - 1), cell: $pos.before(d) };
  }
  return null;
}

/** Whether the selection is inside a table. */
export function inTable(state: EditorState): boolean {
  return cellAt(state.selection.$from) !== null;
}

/** A table's columns: as many as its longest row. (Rows differ only in a table too big to pad.) */
function columnsOf(table: Node): number {
  let n = 0;
  table.forEach((r) => (n = Math.max(n, r.childCount)));
  return n;
}

/** Where cell (`row`, `col`) of the table at `pos` starts; the row's last cell when it's shorter. */
export function cellPos(table: Node, pos: number, row: number, col: number): number {
  let at = pos + 1;
  for (let r = 0; r < row; r++) at += table.child(r).nodeSize;
  const tr = table.child(row);
  at += 1;
  for (let c = 0; c < Math.min(col, tr.childCount - 1); c++) at += tr.child(c).nodeSize;
  return at;
}

/** A cell's content, by row and column. */
type Grid = Fragment[][];

function gridOf(table: Node): Grid {
  const out: Grid = [];
  table.forEach((row) => {
    const cells: Fragment[] = [];
    row.forEach((cell) => cells.push(cell.content));
    out.push(cells);
  });
  return out;
}

function width(grid: Grid): number {
  return grid.reduce((w, r) => Math.max(w, r.length), 1);
}

function rowsOf(grid: Grid): Node[] {
  const w = paddedWidth(grid);
  return grid.map((r) => rowType.create(null, Array.from({ length: Math.max(w, r.length) }, (_, c) => cellType.create(null, r[c] ?? Fragment.empty))));
}

/** An empty table of `rows` × `cols`. */
export function emptyTable(attrs: Partial<BlockAttrs> = {}, rows = NEW_ROWS, cols = NEW_COLUMNS): Node {
  const grid: Grid = Array.from({ length: rows }, () => Array.from({ length: cols }, () => Fragment.empty));
  return tableType.create({ id: null, kind: { type: "table", headerRow: true, headerColumn: false }, indent: 0, ...attrs }, rowsOf(grid));
}

/** Puts the cursor in cell (`row`, `col`) of the table at `pos`: at its end, its start, or `offset` into it. */
function selectCell(tr: Transaction, pos: number, row: number, col: number, where: "start" | "end" | number = "end"): Transaction {
  const table = tr.doc.nodeAt(pos);
  if (!table || table.type !== tableType) return tr;
  const r = Math.max(0, Math.min(row, table.childCount - 1));
  const c = Math.max(0, Math.min(col, table.child(r).childCount - 1));
  const at = cellPos(table, pos, r, c);
  const size = table.child(r).child(c).content.size;
  const offset = where === "start" ? 0 : where === "end" ? size : Math.min(where, size);
  return tr.setSelection(TextSelection.create(tr.doc, at + 1 + offset));
}

type Change = (grid: Grid) => { grid: Grid; row: number; col: number; where?: "start" | "end" };

/**
 * Rebuilds the table at `pos` from what `change` makes of its cells, as one step, and puts the
 * cursor where `change` says.
 */
function rebuild(state: EditorState, pos: number, change: Change): Transaction | null {
  return rebuildIn(state.tr, pos, change);
}

function rebuildIn(tr: Transaction, pos: number, change: Change): Transaction | null {
  const table = tr.doc.nodeAt(pos);
  if (!table || table.type !== tableType) return null;
  const { grid, row, col, where } = change(gridOf(table));
  if (grid.length === 0 || width(grid) === 0) {
    // Nothing left: the table goes, and a line to type on takes its place.
    const para = blockType.create({ id: null, kind: { type: "paragraph" }, indent: (table.attrs as BlockAttrs).indent });
    tr.replaceWith(pos, pos + table.nodeSize, para);
    return tr.setSelection(TextSelection.create(tr.doc, pos + 1));
  }
  tr.replaceWith(pos + 1, pos + table.nodeSize - 1, rowsOf(grid));
  return selectCell(tr, pos, row, col, where ?? "end");
}

const blank = (n: number) => Array.from({ length: n }, () => Fragment.empty);

/** The narrowest and widest a column is resized to, and an unresized one's width once another is. */
export const MIN_COLUMN = 60;
export const MAX_COLUMN = 2000;
export const DEFAULT_COLUMN = 160;

/** The table's column widths, `columns` long (0 for a column never resized). */
export function widthsOf(kind: TableKind, columns: number): number[] {
  return Array.from({ length: columns }, (_, i) => kind.widths?.[i] ?? 0);
}

/** Sets the column widths of the table at `pos` in `tr`, trailing defaults left out (and the
 *  list itself, when none is left), as the core writes them. */
function setWidths(tr: Transaction, pos: number, widths: number[]): Transaction {
  const table = tr.doc.nodeAt(pos);
  if (!table || table.type !== tableType) return tr;
  const list = widths.map((w) => (w > 0 ? Math.round(Math.max(MIN_COLUMN, Math.min(MAX_COLUMN, w))) : 0));
  while (list.length && list.at(-1) === 0) list.pop();
  const kind = { ...((table.attrs as BlockAttrs).kind as TableKind) };
  if (list.length) kind.widths = list;
  else delete kind.widths;
  return tr.setNodeAttribute(pos, "kind", kind);
}

/** A column change that keeps the resized widths with their columns: `move` changes the list as
 *  the change moves the columns. */
function keepingWidths(state: EditorState, pos: number, change: Change, move: (widths: number[]) => void): Transaction | null {
  const table = state.doc.nodeAt(pos);
  const kind = table && ((table.attrs as BlockAttrs).kind as TableKind);
  const before = kind?.widths?.length ? widthsOf(kind, columnsOf(table!)) : null;
  const tr = rebuild(state, pos, change);
  if (!tr || !before || tr.doc.nodeAt(pos)?.type !== tableType) return tr;
  move(before);
  return setWidths(tr, pos, before);
}

/** What the row and column menus do. */
export const ops = {
  insertRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at, 0, blank(width(g)));
      return { grid: g, row: at, col: 0 };
    }),
  insertColumn: (state: EditorState, pos: number, at: number) =>
    keepingWidths(
      state,
      pos,
      (g) => {
        for (const r of g) if (at <= r.length) r.splice(at, 0, Fragment.empty);
        return { grid: g, row: 0, col: at };
      },
      (w) => w.splice(at, 0, 0),
    ),
  deleteRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at, 1);
      return { grid: g, row: Math.min(at, g.length - 1), col: 0 };
    }),
  deleteColumn: (state: EditorState, pos: number, at: number) =>
    keepingWidths(
      state,
      pos,
      (g) => {
        for (const r of g) r.splice(at, 1);
        return { grid: g.every((r) => r.length === 0) ? [] : g, row: 0, col: Math.max(0, at - 1) };
      },
      (w) => w.splice(at, 1),
    ),
  moveRow: (state: EditorState, pos: number, from: number, to: number) =>
    rebuild(state, pos, (g) => {
      const [r] = g.splice(from, 1);
      g.splice(to, 0, r!);
      return { grid: g, row: to, col: 0 };
    }),
  moveColumn: (state: EditorState, pos: number, from: number, to: number) =>
    keepingWidths(
      state,
      pos,
      (g) => {
        for (const r of g) {
          const [c] = r.splice(from, 1);
          r.splice(to, 0, c ?? Fragment.empty);
        }
        return { grid: g, row: 0, col: to };
      },
      (w) => {
        const [c] = w.splice(from, 1);
        w.splice(to, 0, c!);
      },
    ),
  duplicateRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at + 1, 0, [...g[at]!]);
      return { grid: g, row: at + 1, col: 0 };
    }),
  duplicateColumn: (state: EditorState, pos: number, at: number) =>
    keepingWidths(
      state,
      pos,
      (g) => {
        for (const r of g) if (at < r.length) r.splice(at + 1, 0, r[at]!);
        return { grid: g, row: 0, col: at + 1 };
      },
      (w) => w.splice(at + 1, 0, w[at] ?? 0),
    ),
  /** Sets the table's column widths (a resize: every column's, so none moves when one changes). */
  resizeColumns: (state: EditorState, pos: number, widths: number[]) => setWidths(state.tr, pos, widths),
  clearRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g[at] = blank(width(g));
      return { grid: g, row: at, col: 0 };
    }),
  clearColumn: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) if (at < r.length) r[at] = Fragment.empty;
      return { grid: g, row: 0, col: at };
    }),
  /** Turns the header row or column on or off. */
  header: (state: EditorState, pos: number, which: "headerRow" | "headerColumn") => {
    const table = state.doc.nodeAt(pos);
    if (!table || table.type !== tableType) return null;
    const kind = (table.attrs as BlockAttrs).kind as TableKind;
    return ops.setKind(state, pos, { [which]: !kind[which] });
  },
  /** Changes the table's switches: its header row and column, and whether it fits the page's width. */
  setKind: (state: EditorState, pos: number, change: Partial<Omit<TableKind, "type">>) => {
    const table = state.doc.nodeAt(pos);
    if (!table || table.type !== tableType) return null;
    const kind = { ...((table.attrs as BlockAttrs).kind as TableKind), ...change };
    // Off is left out, as the core writes it.
    if (!kind.fitWidth) delete kind.fitWidth;
    return state.tr.setNodeAttribute(pos, "kind", kind);
  },
  /** A copy of the table, right after it, with the cursor in its first cell. */
  duplicateTable: (state: EditorState, pos: number) => {
    const table = state.doc.nodeAt(pos);
    if (!table || table.type !== tableType) return null;
    const at = pos + table.nodeSize;
    const tr = state.tr.insert(at, tableType.create({ ...table.attrs, id: null }, table.content));
    return selectCell(tr, at, 0, 0, "start");
  },
  deleteTable: (state: EditorState, pos: number) => rebuild(state, pos, () => ({ grid: [], row: 0, col: 0 })),
};

// ---- Selecting cells ----

/** A rectangle of a table's cells, both ends included. */
export interface Rect {
  top: number;
  left: number;
  bottom: number;
  right: number;
}

/** The table two cells (given by where they start) are in, and the rectangle they span. */
function spanOf(doc: Node, anchor: number, head: number): { pos: number; table: Node; rect: Rect; head: CellAt } | null {
  if (anchor < 0 || head < 0 || anchor >= doc.content.size || head >= doc.content.size) return null;
  if (doc.nodeAt(anchor)?.type !== cellType || doc.nodeAt(head)?.type !== cellType) return null;
  const a = cellAt(doc.resolve(anchor + 1));
  const h = cellAt(doc.resolve(head + 1));
  if (!a || !h || a.pos !== h.pos) return null;
  return {
    pos: a.pos,
    table: a.table,
    head: h,
    rect: { top: Math.min(a.row, h.row), bottom: Math.max(a.row, h.row), left: Math.min(a.col, h.col), right: Math.max(a.col, h.col) },
  };
}

/** Where each cell of `rect` starts, row by row. */
function cellsIn(table: Node, pos: number, rect: Rect): number[] {
  const out: number[] = [];
  for (let r = rect.top; r <= rect.bottom; r++)
    for (let c = rect.left; c <= Math.min(rect.right, table.child(r).childCount - 1); c++) out.push(cellPos(table, pos, r, c));
  return out;
}

/**
 * Cells selected as cells, as in Notion: a rectangle from the cell the selection started in (the
 * anchor) to the one it reaches (the head). Each cell's text is one of its ranges, so deleting it
 * empties the cells and keeps them. The browser's own highlight is hidden: the table draws the
 * rectangle (`tableView`).
 */
export class CellSelection extends Selection {
  /** Where the anchor and head cells start. */
  readonly anchorCell: number;
  readonly headCell: number;

  constructor(doc: Node, anchorCell: number, headCell = anchorCell) {
    const span = spanOf(doc, anchorCell, headCell);
    if (!span) throw new RangeError("a cell selection needs two cells of one table");
    const ranges = cellsIn(span.table, span.pos, span.rect).map((p) => {
      const size = doc.nodeAt(p)!.content.size;
      return new SelectionRange(doc.resolve(p + 1), doc.resolve(p + 1 + size));
    });
    super(ranges[0]!.$from, ranges[0]!.$to, ranges);
    this.anchorCell = anchorCell;
    this.headCell = headCell;
  }

  /** A selection of these cells, or null if they aren't two cells of one table. */
  static of(doc: Node, anchorCell: number, headCell = anchorCell): CellSelection | null {
    return spanOf(doc, anchorCell, headCell) ? new CellSelection(doc, anchorCell, headCell) : null;
  }

  /** The table, and the rectangle selected. */
  span(): { pos: number; table: Node; rect: Rect; head: CellAt } {
    return spanOf(this.$anchor.doc, this.anchorCell, this.headCell)!;
  }

  override map(doc: Node, mapping: Mappable): Selection {
    const a = mapping.mapResult(this.anchorCell, 1);
    const h = mapping.mapResult(this.headCell, 1);
    const kept = !a.deleted && !h.deleted ? CellSelection.of(doc, a.pos, h.pos) : null;
    return kept ?? Selection.near(doc.resolve(Math.min(mapping.map(this.headCell), doc.content.size)));
  }

  override eq(other: Selection): boolean {
    return other instanceof CellSelection && other.anchorCell === this.anchorCell && other.headCell === this.headCell;
  }

  /** The cells as a table of their own: pasted in a cell it fills the cells, elsewhere it's a table. */
  override content(): Slice {
    const { table, rect } = this.span();
    const kind = (table.attrs as BlockAttrs).kind as TableKind;
    const rows: Node[] = [];
    for (let r = rect.top; r <= rect.bottom; r++) {
      const cells: Node[] = [];
      for (let c = rect.left; c <= Math.min(rect.right, table.child(r).childCount - 1); c++) cells.push(table.child(r).child(c));
      rows.push(rowType.create(null, cells.length ? cells : [cellType.create()]));
    }
    const copied = tableType.create(
      { ...table.attrs, id: null, kind: { ...kind, headerRow: kind.headerRow && rect.top === 0, headerColumn: kind.headerColumn && rect.left === 0 } },
      rows,
    );
    return new Slice(Fragment.from(copied), 0, 0);
  }

  override toJSON(): { type: string; anchor: number; head: number } {
    return { type: "cell", anchor: this.anchorCell, head: this.headCell };
  }

  static override fromJSON(doc: Node, json: { anchor: number; head: number }): Selection {
    return new CellSelection(doc, json.anchor, json.head);
  }
}
(CellSelection.prototype as { visible: boolean }).visible = false;
Selection.jsonID("cell", CellSelection);

/** The cell a selection started in: a cell selection's anchor, or the cell a text selection's anchor is in. */
function anchorCellOf(state: EditorState): CellAt | null {
  const sel = state.selection;
  if (sel instanceof CellSelection) return cellAt(state.doc.resolve(sel.anchorCell + 1));
  return cellAt(sel.$anchor);
}

/** Selects every cell of row `index` (or column) of the table at `pos`. */
export function selectLine(state: EditorState, pos: number, axis: "row" | "col", index: number): Transaction | null {
  const table = state.doc.nodeAt(pos);
  if (!table || table.type !== tableType) return null;
  const last = axis === "row" ? table.child(index).childCount - 1 : table.childCount - 1;
  const from = axis === "row" ? cellPos(table, pos, index, 0) : cellPos(table, pos, 0, index);
  const to = axis === "row" ? cellPos(table, pos, index, last) : cellPos(table, pos, last, index);
  const sel = CellSelection.of(state.doc, from, to);
  return sel ? state.tr.setSelection(sel) : null;
}

/** Empties the selected cells' text, keeping the cells selected. */
function clearCells(state: EditorState): Transaction {
  const sel = state.selection as CellSelection;
  const tr = state.tr;
  for (const r of [...sel.ranges].reverse()) if (r.$to.pos > r.$from.pos) tr.delete(r.$from.pos, r.$to.pos);
  const kept = CellSelection.of(tr.doc, tr.mapping.map(sel.anchorCell, 1), tr.mapping.map(sel.headCell, 1));
  return kept ? tr.setSelection(kept) : tr;
}

/** Keys while cells are selected. */
function cellKeys(view: EditorView, e: KeyboardEvent, sel: CellSelection): boolean {
  const { state } = view;
  const { pos, table, head } = sel.span();
  const rows = table.childCount;
  const cols = columnsOf(table);
  const mod = e.metaKey || e.ctrlKey;
  const go = (row: number, col: number, extend: boolean) => {
    const r = Math.max(0, Math.min(row, rows - 1));
    const c = Math.max(0, Math.min(col, cols - 1));
    const to = cellPos(table, pos, r, c);
    const next = CellSelection.of(state.doc, extend ? sel.anchorCell : to, to);
    if (next) view.dispatch(state.tr.setSelection(next).scrollIntoView());
    return true;
  };
  switch (e.key) {
    case "Backspace":
    case "Delete":
      view.dispatch(clearCells(state).scrollIntoView());
      return true;
    case "ArrowUp":
      return go(head.row - 1, head.col, e.shiftKey);
    case "ArrowDown":
      return go(head.row + 1, head.col, e.shiftKey);
    case "ArrowLeft":
      return go(head.row, head.col - 1, e.shiftKey);
    case "ArrowRight":
      return go(head.row, head.col + 1, e.shiftKey);
    case "Enter":
    case "Escape":
      // Back to typing, at the end of the cell the selection reached.
      view.dispatch(selectCell(state.tr, pos, head.row, head.col).scrollIntoView());
      return true;
    case "Tab": {
      const next = step(head, e.shiftKey ? -1 : 1) ?? head;
      view.dispatch(selectCell(state.tr, pos, next.row, next.col).scrollIntoView());
      return true;
    }
    case "a":
      if (!mod || e.shiftKey || e.altKey) return false;
      // ⌘A: the whole table, then (again) the page.
      if (sel.span().rect.top === 0 && sel.span().rect.left === 0 && sel.span().rect.bottom === rows - 1 && sel.span().rect.right === cols - 1) return false;
      view.dispatch(state.tr.setSelection(new CellSelection(state.doc, cellPos(table, pos, 0, 0), cellPos(table, pos, rows - 1, cols - 1))));
      return true;
  }
  return false;
}

/** Shift and an arrow at a cell's edge: the selection takes in the next cell, as cells. */
function extendToCells(view: EditorView, e: KeyboardEvent, at: CellAt): boolean {
  const { state } = view;
  const { $head } = state.selection;
  const size = $head.parent.content.size;
  let row = at.row;
  let col = at.col;
  if (e.key === "ArrowLeft" && $head.parentOffset === 0) col--;
  else if (e.key === "ArrowRight" && $head.parentOffset === size) col++;
  else if (e.key === "ArrowUp" && view.endOfTextblock("up")) row--;
  else if (e.key === "ArrowDown" && view.endOfTextblock("down")) row++;
  else return false;
  if (row < 0 || col < 0 || row >= at.table.childCount || col >= columnsOf(at.table)) return false;
  const anchor = anchorCellOf(state);
  if (!anchor || anchor.pos !== at.pos) return false;
  const sel = CellSelection.of(state.doc, anchor.cell, cellPos(at.table, at.pos, row, col));
  if (!sel) return false;
  view.dispatch(state.tr.setSelection(sel).scrollIntoView());
  return true;
}

/** Views a pointer is dragging across cells in: what the browser selects meanwhile is ignored. */
const dragging = new WeakSet<EditorView>();

/** The cell under a pointer event, if it's in a table. */
function cellUnder(view: EditorView, e: MouseEvent): CellAt | null {
  const td = (e.target as HTMLElement | null)?.closest?.("td");
  if (!td || !view.dom.contains(td)) return null;
  const inside = view.posAtDOM(td, 0);
  return cellAt(view.state.doc.resolve(inside));
}

/**
 * Pressing in a cell: Shift-click selects the cells from the selection's cell to this one; a drag
 * out of the cell into another selects the cells between, as cells, until the button comes up.
 */
function cellMouseDown(view: EditorView, e: MouseEvent): boolean {
  if (e.button !== 0 || e.ctrlKey || e.metaKey || e.altKey) return false;
  const start = cellUnder(view, e);
  if (!start) return false;
  if (e.shiftKey) {
    const anchor = anchorCellOf(view.state);
    if (!anchor || anchor.pos !== start.pos || (anchor.cell === start.cell && !(view.state.selection instanceof CellSelection))) return false;
    const sel = CellSelection.of(view.state.doc, anchor.cell, start.cell);
    if (!sel) return false;
    e.preventDefault();
    view.dispatch(view.state.tr.setSelection(sel));
    if (!view.hasFocus()) view.focus();
    return true;
  }
  const move = (m: MouseEvent) => {
    const over = cellUnder(view, m);
    if (!over || over.pos !== start.pos) return;
    if (over.cell === start.cell && !dragging.has(view)) return;
    const sel = CellSelection.of(view.state.doc, start.cell, over.cell);
    if (!sel) return;
    dragging.add(view);
    if (!sel.eq(view.state.selection)) view.dispatch(view.state.tr.setSelection(sel));
  };
  const stop = () => {
    window.removeEventListener("mousemove", move);
    window.removeEventListener("mouseup", stop);
    // After ProseMirror's own mouseup has read the browser's selection.
    setTimeout(() => dragging.delete(view), 0);
  };
  window.addEventListener("mousemove", move);
  window.addEventListener("mouseup", stop);
  return false;
}

// ---- Keys ----

/** Puts the cursor just before or after the table at `pos`, adding a line after it if there's none. */
function leave(state: EditorState, pos: number, dir: -1 | 1): Transaction | null {
  const table = state.doc.nodeAt(pos)!;
  const edge = dir < 0 ? pos : pos + table.nodeSize;
  const near = Selection.findFrom(state.doc.resolve(edge), dir, true);
  const outside = near && (near.from < pos || near.from > pos + table.nodeSize);
  if (outside) return state.tr.setSelection(near).scrollIntoView();
  if (dir < 0) return null;
  const indent = (table.attrs as BlockAttrs).indent;
  const tr = state.tr.insert(edge, blockType.create({ id: null, kind: { type: "paragraph" }, indent }));
  return tr.setSelection(TextSelection.create(tr.doc, edge + 1)).scrollIntoView();
}

/** The cell after (or before) this one, row by row; null past the table's ends. */
function step(at: CellAt, dir: -1 | 1): { row: number; col: number } | null {
  const col = at.col + dir;
  if (col >= 0 && col < at.table.child(at.row).childCount) return { row: at.row, col };
  const row = at.row + dir;
  if (row < 0 || row >= at.table.childCount) return null;
  return { row, col: dir > 0 ? 0 : at.table.child(row).childCount - 1 };
}

/** Moves to cell (`row`, `col`) of the table, keeping the caret's left as near as it can. */
function moveVertically(view: EditorView, at: CellAt, row: number): boolean {
  const { state } = view;
  const target = cellPos(at.table, at.pos, row, at.col);
  const dom = view.nodeDOM(target) as HTMLElement | null;
  const caret = view.coordsAtPos(state.selection.head);
  const tr = state.tr;
  if (dom) {
    const box = dom.getBoundingClientRect();
    const pad = parseFloat(getComputedStyle(dom).paddingTop) || 0;
    const left = Math.max(box.left + pad + 1, Math.min(caret.left, box.right - pad - 1));
    // Inside the first line going down, the last going up: past the cell's padding.
    const line = (caret.bottom - caret.top) / 2 || 8;
    const top = row > at.row ? box.top + pad + line : box.bottom - pad - line;
    const found = view.posAtCoords({ left, top });
    const cell = state.doc.resolve(target + 1);
    if (found && found.pos > target && found.pos < target + cell.parent.nodeSize) {
      view.dispatch(tr.setSelection(TextSelection.create(state.doc, found.pos)).scrollIntoView());
      return true;
    }
  }
  view.dispatch(selectCell(tr, at.pos, row, at.col, row > at.row ? "start" : "end").scrollIntoView());
  return true;
}

/** The cells a selection covers, if it spans more than one cell of one table. */
function cellsSpanned(state: EditorState): { at: CellAt; ranges: { from: number; to: number }[] } | null {
  const { $from, $to, empty } = state.selection;
  if (empty) return null;
  const a = cellAt($from);
  const b = cellAt($to);
  if (!a || !b || a.pos !== b.pos || a.cell === b.cell) return null;
  const ranges: { from: number; to: number }[] = [];
  state.doc.nodesBetween($from.pos, $to.pos, (node, pos) => {
    if (node.type !== cellType) return node.type === tableType || node.type === rowType;
    const from = Math.max(pos + 1, $from.pos);
    const to = Math.min(pos + node.nodeSize - 1, $to.pos);
    if (to > from) ranges.push({ from, to });
    return false;
  });
  return { at: a, ranges };
}

/** Takes the selected text out of every cell it covers, leaving the cells. */
function clearSpanned(state: EditorState): Transaction | null {
  const spanned = cellsSpanned(state);
  if (!spanned) return null;
  const tr = state.tr;
  for (const r of spanned.ranges.reverse()) tr.delete(r.from, r.to);
  return tr.setSelection(TextSelection.create(tr.doc, tr.mapping.map(state.selection.from, -1)));
}

/** Enter in a cell: down a row; ⌘Enter, or Enter on the last row, out of the table to the line after it. */
function enter(view: EditorView, at: CellAt, out: boolean): boolean {
  const { state } = view;
  if (out || at.row === at.table.childCount - 1) {
    const tr = leave(state, at.pos, 1);
    if (tr) view.dispatch(tr);
    return true;
  }
  view.dispatch(selectCell(state.tr, at.pos, at.row + 1, at.col).scrollIntoView());
  return true;
}

function handleKey(view: EditorView, e: KeyboardEvent): boolean {
  if (e.isComposing || view.composing) return false;
  const { state } = view;
  if (state.selection instanceof CellSelection) return cellKeys(view, e, state.selection);
  if (e.key === "Backspace" || e.key === "Delete") {
    const cleared = clearSpanned(state);
    if (cleared) {
      view.dispatch(cleared.scrollIntoView());
      return true;
    }
  }
  const at = cellAt(state.selection.$head);
  if (!at) return false;
  const { $head, empty } = state.selection;
  const mod = e.metaKey || e.ctrlKey;
  const cell = $head.parent;
  if (e.key === "F10" && e.altKey) return focusHandle(view, at);
  // ⌘A selects the cell's text first, then (pressed again) the whole page.
  if (e.key === "a" && mod && !e.shiftKey && !e.altKey) {
    const from = at.cell + 1;
    const to = at.cell + 1 + cell.content.size;
    if (state.selection.from === from && state.selection.to === to) return false;
    view.dispatch(state.tr.setSelection(TextSelection.create(state.doc, from, to)));
    return true;
  }
  if (e.key === "Tab" && !mod && !e.altKey) {
    const next = step(at, e.shiftKey ? -1 : 1);
    if (next) view.dispatch(selectCell(state.tr, at.pos, next.row, next.col).scrollIntoView());
    else if (!e.shiftKey) view.dispatch(ops.insertRow(state, at.pos, at.table.childCount)!.scrollIntoView());
    return true;
  }
  if (e.key === "Enter" && !e.shiftKey && !e.altKey) return enter(view, at, mod);
  if (e.shiftKey && !mod && !e.altKey && e.key.startsWith("Arrow")) return extendToCells(view, e, at);
  if (!empty || e.shiftKey || mod || e.altKey) return false;
  const start = $head.parentOffset === 0;
  const end = $head.parentOffset === cell.content.size;
  switch (e.key) {
    case "Backspace":
      // Never joins two cells.
      return start;
    case "Delete":
      return end;
    case "ArrowLeft":
    case "ArrowRight": {
      const dir = e.key === "ArrowLeft" ? -1 : 1;
      if (!(dir < 0 ? start : end)) return false;
      const next = step(at, dir);
      if (next) {
        view.dispatch(selectCell(state.tr, at.pos, next.row, next.col, dir < 0 ? "end" : "start").scrollIntoView());
        return true;
      }
      const tr = leave(state, at.pos, dir);
      if (tr) view.dispatch(tr);
      return tr !== null;
    }
    case "ArrowUp":
    case "ArrowDown": {
      const dir = e.key === "ArrowUp" ? -1 : 1;
      if (!view.endOfTextblock(dir < 0 ? "up" : "down")) return false;
      const row = at.row + dir;
      if (row >= 0 && row < at.table.childCount) return moveVertically(view, at, row);
      const tr = leave(state, at.pos, dir);
      if (tr) view.dispatch(tr);
      return tr !== null;
    }
  }
  return false;
}

// ---- Pasting ----

/** The cells of the first table in a slice: a whole table, or rows or cells copied from one. */
function pastedGrid(slice: Slice): Grid | null {
  let grid: Grid | null = null;
  const rowCells = (row: Node) => {
    const cells: Fragment[] = [];
    row.forEach((c) => cells.push(c.content));
    return cells;
  };
  slice.content.forEach((node) => {
    if (grid) return;
    if (node.type === tableType) grid = gridOf(node);
  });
  if (grid) return grid;
  const rows: Grid = [];
  const loose: Fragment[] = [];
  slice.content.forEach((node) => {
    if (node.type === rowType) rows.push(rowCells(node));
    else if (node.type === cellType) loose.push(node.content);
  });
  if (loose.length) rows.push(loose);
  return rows.length > 0 ? rows : null;
}

/** Blocks' text as one cell's: a line each. */
function flatten(slice: Slice): Fragment | null {
  let blocks = false;
  slice.content.forEach((n) => {
    if (n.isBlock) blocks = true;
  });
  if (!blocks) return null;
  const out: Node[] = [];
  slice.content.descendants((n) => {
    if (!n.isTextblock) return true;
    if (out.length) out.push(schema.text("\n"));
    n.forEach((c) => out.push(c));
    return false;
  });
  return Fragment.from(out);
}

/** Pastes a grid into the table from cell `at` on, growing the table to hold it. */
function pasteGrid(tr: Transaction, at: CellAt, pasted: Grid): Transaction | null {
  return rebuildIn(tr, at.pos, (g) => {
    pasted.forEach((row, i) => {
      const r = at.row + i;
      while (g.length <= r) g.push([]);
      row.forEach((content, j) => {
        const c = at.col + j;
        while (g[r]!.length < c) g[r]!.push(Fragment.empty);
        g[r]![c] = content;
      });
    });
    const last = pasted[pasted.length - 1]!;
    return { grid: g, row: at.row + pasted.length - 1, col: at.col + Math.max(0, last.length - 1) };
  });
}

function handlePaste(view: EditorView, event: ClipboardEvent, pasted: Slice): boolean {
  const { state } = view;
  let slice = pasted;
  // A pipe table copied as text from an app that also gives HTML without the table (an editor,
  // a code view): the text is the table.
  const text = event.clipboardData?.getData("text/plain") ?? "";
  const html = event.clipboardData?.getData("text/html") ?? "";
  const asTable = html && !/<table[\s>]/i.test(html) && pipeTable(text) && cellAt(state.selection.$from) === null ? parseMarkdown(text) : null;
  if (asTable?.length) {
    view.dispatch(state.tr.replaceSelection(new Slice(Fragment.from(asTable), 0, 0)).scrollIntoView());
    return true;
  }
  if (html && !/<table[\s>]/i.test(html) && pipeTable(text)) slice = new Slice(Fragment.from(parseMarkdown(text)), 0, 0);
  const at = cellAt(state.selection.$from);
  if (!at) return false;
  const grid = pastedGrid(slice);
  // Over cells, or a selection across them, their text goes first (one step to undo with the paste).
  const base = state.selection instanceof CellSelection ? clearCells(state) : clearSpanned(state);
  if (grid && !(grid.length === 1 && grid[0]!.length === 1)) {
    const tr = pasteGrid(base ?? state.tr, at, grid);
    if (!tr) return false;
    view.dispatch(tr.scrollIntoView());
    return true;
  }
  // Text alone pastes as it would anywhere; blocks become the cell's lines.
  const content = grid ? grid[0]![0]! : flatten(slice);
  if (!content && !base) return false;
  void event;
  const tr = base ?? state.tr;
  tr.replaceSelection(new Slice(content ?? slice.content, 0, 0));
  view.dispatch(tr.scrollIntoView());
  return true;
}

// ---- The plugin: keys, pasting, keeping tables whole, the current cell and the selected ones ----

const key = new PluginKey("tables");

/**
 * Every row as long as the longest (or as `paddedWidth` says): what a paste, or a selection
 * deleted across cells, may break. Only tables are looked at, so a page without one costs a walk over its blocks.
 */
function keepWhole(trs: readonly Transaction[], state: EditorState): Transaction | null {
  if (!trs.some((t) => t.docChanged)) return null;
  let tr: Transaction | null = null;
  forEachBlock(state.doc, (table, pos) => {
    if (table.type !== tableType) return;
    const w = paddedWidth(Array.from({ length: table.childCount }, (_, i) => ({ length: table.child(i).childCount })));
    let at = pos + 1;
    table.forEach((row) => {
      if (row.childCount < w) {
        tr ??= state.tr;
        tr.insert(tr.mapping.map(at + row.nodeSize - 1), Array.from({ length: w - row.childCount }, () => cellType.create()));
      }
      at += row.nodeSize;
    });
  });
  return tr;
}

function decorations(state: EditorState): DecorationSet {
  const decos: Decoration[] = [];
  const sel = state.selection;
  if (sel instanceof CellSelection) {
    const { pos, table, rect, head } = sel.span();
    for (const p of cellsIn(table, pos, rect)) decos.push(Decoration.node(p, p + state.doc.nodeAt(p)!.nodeSize, { class: "cell-selected" }));
    decos.push(
      Decoration.node(pos, pos + table.nodeSize, { class: "tbl-current tbl-cells" }, { current: { row: head.row, col: head.col }, rect }),
    );
    return DecorationSet.create(state.doc, decos);
  }
  const at = cellAt(sel.$head);
  if (at) {
    const cell = state.doc.nodeAt(at.cell)!;
    decos.push(Decoration.node(at.cell, at.cell + cell.nodeSize, { class: "cell-current" }));
    decos.push(Decoration.node(at.pos, at.pos + at.table.nodeSize, { class: "tbl-current" }, { current: { row: at.row, col: at.col } }));
  }
  return DecorationSet.create(state.doc, decos);
}

export function tablePlugin(): Plugin {
  return new Plugin({
    key,
    appendTransaction: (trs, _old, state) => keepWhole(trs, state),
    props: {
      handleKeyDown: handleKey,
      handleDOMEvents: {
        // A phone keyboard's Return comes as an input, not a key (Gboard): the same as Enter.
        beforeinput(view, e) {
          if (e.inputType !== "insertParagraph") return false;
          const at = cellAt(view.state.selection.$head);
          if (!at) return false;
          e.preventDefault();
          return enter(view, at, false);
        },
        mousedown: cellMouseDown,
      },
      // What the browser selects from one cell into another is the cells between (on a touch
      // screen too, dragging the selection's handles); during a drag, the cells already chosen.
      createSelectionBetween(view, $anchor, $head) {
        if (dragging.has(view)) return view.state.selection;
        const a = cellAt($anchor);
        const h = cellAt($head);
        if (!a || !h || a.pos !== h.pos || a.cell === h.cell) return null;
        return CellSelection.of(view.state.doc, a.cell, h.cell);
      },
      handlePaste,
      // Typing over cells, or a selection across them, replaces the text in them, not the cells.
      handleTextInput(view, _from, _to, text) {
        const { state } = view;
        if (state.selection instanceof CellSelection) {
          const sel = state.selection;
          const tr = clearCells(state);
          const first = tr.mapping.map(sel.ranges[0]!.$from.pos);
          tr.setSelection(TextSelection.create(tr.doc, first)).insertText(text);
          view.dispatch(tr.scrollIntoView());
          return true;
        }
        const cleared = clearSpanned(state);
        if (!cleared) return false;
        view.dispatch(cleared.insertText(text).scrollIntoView());
        return true;
      },
      decorations,
    },
  });
}

// ---- Turning text into a table ----

/** Turns the code block at `pos` into the table its text is, keeping the block. */
export function turnIntoTable(state: EditorState, pos: number): Transaction | null {
  const code = state.doc.nodeAt(pos);
  if (!code || code.type !== blockType) return null;
  const table = tableFromMarkdown(code.textContent, { id: (code.attrs as BlockAttrs).id, indent: (code.attrs as BlockAttrs).indent });
  if (!table) return null;
  const tr = state.tr.replaceWith(pos, pos + code.nodeSize, table);
  return selectCell(tr, pos, 0, 0);
}

/**
 * A GFM pipe table's rows of cell texts, if `text` is one and nothing else: a header row, the
 * delimiter row (`| --- | :-: |`), then any rows. Pipes escaped as `\|` are text.
 */
export function pipeTable(text: string): string[][] | null {
  const lines = text
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((l) => l.trim())
    .filter((l) => l !== "");
  if (lines.length < 2 || !isDelimiterRow(lines[1]!)) return null;
  const rows = [lines[0]!, ...lines.slice(2)].map(splitRow);
  if (rows.some((r) => r === null)) return null;
  return rows as string[][];
}

/** `| --- | :--: |`, with at least one column. */
export function isDelimiterRow(line: string): boolean {
  return /^\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?$/.test(line.trim()) && line.includes("-");
}

/** A table row's cells: split at its unescaped pipes. Null for a line that isn't a row. */
export function splitRow(line: string): string[] | null {
  let l = line.trim();
  if (!l.includes("|")) return null;
  if (l.startsWith("|")) l = l.slice(1);
  if (l.endsWith("|") && !l.endsWith("\\|")) l = l.slice(0, -1);
  const cells: string[] = [];
  let cur = "";
  for (let i = 0; i < l.length; i++) {
    const ch = l[i]!;
    if (ch === "\\" && l[i + 1] === "|") {
      cur += "|";
      i++;
    } else if (ch === "|") {
      cells.push(cur.trim());
      cur = "";
    } else cur += ch;
  }
  cells.push(cur.trim());
  return cells;
}

// ---- The view: the table, its handles and its add bars ----

function control(tag: "button" | "div", className: string, icon?: IconName, label?: string): HTMLElement {
  const el = document.createElement(tag);
  el.className = className;
  el.contentEditable = "false";
  if (el instanceof HTMLButtonElement) {
    el.type = "button";
    el.tabIndex = -1;
  }
  if (icon) el.innerHTML = iconSvg(icon, 14);
  if (label) hint(el, label);
  // Keep the editor's focus and selection.
  el.addEventListener("mousedown", (e) => e.preventDefault());
  return el;
}

/** The last pointer that pressed, so a menu opened by touch leaves the keyboard up. */
let lastPointer = "mouse";
if (typeof window !== "undefined") window.addEventListener("pointerdown", (e) => (lastPointer = e.pointerType), true);

const views = new WeakMap<HTMLElement, { focusRow(): boolean }>();

/** Alt+F10 in a cell: the focus goes to its row's handle. */
function focusHandle(view: EditorView, at: CellAt): boolean {
  const dom = view.nodeDOM(at.pos) as HTMLElement | null;
  return dom ? (views.get(dom)?.focusRow() ?? false) : false;
}

/** A table's caption, if it has one. */
const captionOf = (n: Node): string | undefined => {
  const kind = (n.attrs as BlockAttrs).kind;
  return kind.type === "table" ? kind.caption : undefined;
};

export function tableView(node: Node, view: EditorView, getPos: () => number | undefined, decorations: readonly Decoration[] = []): NodeView {
  const dom = document.createElement("div");
  const scroll = document.createElement("div");
  scroll.className = "tbl-scroll";
  const table = document.createElement("table");
  table.className = "tbl-grid";
  // The columns' widths, where they were resized: the table's, kept as it changes.
  const colgroup = document.createElement("colgroup");
  const contentDOM = document.createElement("tbody");
  table.append(colgroup, contentDOM);
  /** A handle on each column's right edge, dragged to resize it. */
  const resizers: HTMLElement[] = [];
  const rowHandle = control("button", "tbl-handle tbl-row-handle", "grip-vertical", t("Row options"));
  const colHandle = control("button", "tbl-handle tbl-col-handle", "grip-horizontal", t("Column options"));
  const addRow = control("button", "tbl-add tbl-add-row", "plus", t("Add a row"));
  const addCol = control("button", "tbl-add tbl-add-col", "plus", t("Add a column"));
  // The table's own menu (headers, width), where Notion's block handle is: before its first row.
  const tableHandle = control("button", "tbl-handle tbl-table-handle", "ellipsis", t("Table options"));
  tableHandle.setAttribute("aria-label", t("Table options"));
  for (const h of [rowHandle, colHandle, tableHandle]) h.setAttribute("aria-haspopup", "menu");
  // The selected cells' outline: one rectangle around them, over the cells' own borders.
  const outline = document.createElement("div");
  outline.className = "tbl-selection";
  outline.hidden = true;
  outline.contentEditable = "false";
  scroll.append(table, outline, colHandle, addCol, addRow);
  const caption = captionField(view, getPos);
  dom.append(scroll, rowHandle, tableHandle, caption.dom);
  const controls: HTMLElement[] = [rowHandle, colHandle, addRow, addCol, tableHandle, caption.dom];

  /** While a column is dragged, the widths shown (the table's own once it's let go). */
  let dragging: number[] | null = null;
  const columns = () => node.child(0)?.childCount ?? 0;
  /** The widths the columns show: the table's, the one being dragged, or none (as wide as they need). */
  const applyWidths = () => {
    const k = (node.attrs as BlockAttrs).kind as TableKind;
    const n = columns();
    const list = dragging ?? (k.widths?.length ? widthsOf(k, n).map((w) => w || DEFAULT_COLUMN) : null);
    while (colgroup.children.length > n) colgroup.lastElementChild!.remove();
    while (colgroup.children.length < n) colgroup.append(document.createElement("col"));
    table.classList.toggle("tbl-sized", !!list);
    for (let i = 0; i < n; i++) (colgroup.children[i] as HTMLElement).style.width = list ? `${list[i]}px` : "";
    table.style.width = list && !k.fitWidth ? `${list.reduce((a, b) => a + b, 0)}px` : "";
    // A handle for each column.
    while (resizers.length > n) {
      const r = resizers.pop()!;
      r.remove();
      controls.splice(controls.indexOf(r), 1);
    }
    while (resizers.length < n) {
      const i = resizers.length;
      const r = document.createElement("div");
      r.className = "tbl-resize";
      r.contentEditable = "false";
      r.tabIndex = -1;
      r.setAttribute("role", "separator");
      r.setAttribute("aria-orientation", "vertical");
      r.setAttribute("aria-label", t("Resize column {n}", { n: i + 1 }));
      r.addEventListener("pointerdown", (e) => startResize(e, i));
      r.addEventListener("keydown", (e) => resizeKey(e, i));
      resizers.push(r);
      controls.push(r);
      scroll.append(r);
    }
  };
  /** Every column's width as it shows now: resizing one fixes the others where they are. */
  const measured = () => {
    const first = contentDOM.firstElementChild as HTMLTableRowElement | null;
    return first ? Array.from(first.cells, (c) => Math.round(c.getBoundingClientRect().width)) : [];
  };
  const saveWidths = (widths: number[]) => {
    const at = getPos();
    if (at === undefined) return;
    const tr = ops.resizeColumns(view.state, at, widths);
    if (tr) view.dispatch(tr);
  };
  const startResize = (e: PointerEvent, col: number) => {
    if (e.button !== 0 || !view.editable) return;
    e.preventDefault();
    e.stopPropagation();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    const start = measured();
    const x0 = e.clientX;
    dragging = [...start];
    handle.classList.add("active");
    applyWidths();
    const move = (ev: PointerEvent) => {
      dragging = [...start];
      dragging[col] = Math.round(Math.max(MIN_COLUMN, Math.min(MAX_COLUMN, start[col]! + ev.clientX - x0)));
      applyWidths();
      later();
    };
    const up = () => {
      handle.removeEventListener("pointermove", move);
      handle.removeEventListener("pointerup", up);
      handle.removeEventListener("pointercancel", up);
      handle.classList.remove("active");
      const widths = dragging;
      dragging = null;
      if (widths && widths[col] !== start[col]) saveWidths(widths);
      else applyWidths();
      later();
    };
    handle.addEventListener("pointermove", move);
    handle.addEventListener("pointerup", up);
    handle.addEventListener("pointercancel", up);
  };
  const resizeKey = (e: KeyboardEvent, col: number) => {
    if ((e.key !== "ArrowLeft" && e.key !== "ArrowRight") || !view.editable) return;
    e.preventDefault();
    const widths = measured();
    const step = (e.shiftKey ? 50 : 10) * (e.key === "ArrowRight" ? 1 : -1);
    widths[col] = Math.round(Math.max(MIN_COLUMN, Math.min(MAX_COLUMN, widths[col]! + step)));
    saveWidths(widths);
  };

  const DECORATED = ["folded-away", "meeting-body", "meeting-tab-hidden", "tbl-current", "tbl-cells", "tbl-hover"];
  const setAttrs = (n: Node) => {
    const { id, kind, indent } = n.attrs as BlockAttrs;
    const k = kind as TableKind;
    const kept = DECORATED.filter((c) => dom.classList.contains(c));
    dom.className = `block block-table${k.headerRow ? " header-row" : ""}${k.headerColumn ? " header-column" : ""}${k.fitWidth ? " fit-width" : ""}`;
    if (kept.length) dom.classList.add(...kept);
    dom.setAttribute("data-kind", JSON.stringify(kind));
    dom.setAttribute("data-indent", String(indent));
    if (id) dom.setAttribute("data-block-id", id);
    else dom.removeAttribute("data-block-id");
  };
  setAttrs(node);
  caption.update(captionOf(node));
  applyWidths();

  /** The cell the handles are for: under the pointer, else the one with the cursor. */
  let hovered: { row: number; col: number } | null = null;
  let current: { row: number; col: number } | null = null;
  const currentIn = (decos: readonly Decoration[]) =>
    (decos.map((d) => (d as unknown as { spec: { current?: { row: number; col: number } } }).spec).find((s) => s?.current)?.current ?? null) as {
      row: number;
      col: number;
    } | null;
  current = currentIn(decorations);
  const rectIn = (decos: readonly Decoration[]) =>
    (decos.map((d) => (d as unknown as { spec: { rect?: Rect } }).spec).find((s) => s?.rect)?.rect ?? null) as Rect | null;
  let selected = rectIn(decorations);
  let menuOpen = false;

  const cellEl = (row: number, col: number): HTMLTableCellElement | null =>
    (contentDOM.children[row] as HTMLTableRowElement | undefined)?.cells[col] ?? null;

  /** Puts the handles by the target cell's row and column, and the add bars by the table. */
  const place = () => {
    const target = menuOpen ? shown : (hovered ?? current);
    const box = dom.getBoundingClientRect();
    const sBox = scroll.getBoundingClientRect();
    const tBox = table.getBoundingClientRect();
    // In the scroller's own coordinates, which scroll with the table.
    const left = tBox.left - sBox.left + scroll.scrollLeft;
    const top = tBox.top - sBox.top + scroll.scrollTop;
    addRow.style.left = `${left}px`;
    addRow.style.top = `${top + tBox.height + 4}px`;
    addRow.style.width = `${tBox.width}px`;
    addCol.style.left = `${left + tBox.width + 4}px`;
    addCol.style.top = `${top}px`;
    addCol.style.height = `${tBox.height}px`;
    // The table's handle: left of the first row, level with the column handles (on a touch screen,
    // as narrow as the row's handle, to fit the same narrow margin).
    tableHandle.style.top = `${tBox.top - box.top - tableHandle.offsetHeight - 2}px`;
    const edgeLeft = sBox.left + (parseFloat(getComputedStyle(scroll).paddingLeft) || 0);
    tableHandle.style.left = `${Math.max(tBox.left, edgeLeft) - box.left - tableHandle.offsetWidth - 2}px`;
    // The selected cells' outline, in the scroller's coordinates like the cells.
    const first = selected ? cellEl(selected.top, selected.left) : null;
    const last = selected ? cellEl(selected.bottom, selected.right) : null;
    outline.hidden = !first || !last;
    if (first && last) {
      const a = first.getBoundingClientRect();
      const b = last.getBoundingClientRect();
      outline.style.left = `${a.left - sBox.left + scroll.scrollLeft}px`;
      outline.style.top = `${a.top - sBox.top + scroll.scrollTop}px`;
      outline.style.width = `${b.right - a.left}px`;
      outline.style.height = `${b.bottom - a.top}px`;
    }
    // Each column's resize handle, on its right edge, as tall as the table.
    const head = contentDOM.firstElementChild as HTMLTableRowElement | null;
    resizers.forEach((r, i) => {
      const c = head?.cells[i]?.getBoundingClientRect();
      r.hidden = !c;
      if (!c) return;
      r.style.left = `${c.right - sBox.left + scroll.scrollLeft - r.offsetWidth / 2}px`;
      r.style.top = `${top}px`;
      r.style.height = `${tBox.height}px`;
    });
    const cell = target ? cellEl(target.row, target.col) : null;
    rowHandle.hidden = colHandle.hidden = !cell;
    if (!cell || !target) return;
    shown = target;
    const c = cell.getBoundingClientRect();
    const r = (cell.parentElement as HTMLElement).getBoundingClientRect();
    // The row's handle stays left of the table's visible edge, however far it's scrolled.
    rowHandle.style.top = `${r.top - box.top + r.height / 2 - rowHandle.offsetHeight / 2}px`;
    // Both outside the cells, so a click at a cell's edge lands in its text.
    const edge = sBox.left + (parseFloat(getComputedStyle(scroll).paddingLeft) || 0);
    rowHandle.style.left = `${Math.max(tBox.left, edge) - box.left - rowHandle.offsetWidth - 2}px`;
    colHandle.style.left = `${c.left - sBox.left + scroll.scrollLeft + c.width / 2 - colHandle.offsetWidth / 2}px`;
    colHandle.style.top = `${top - colHandle.offsetHeight - 2}px`;
    rowHandle.setAttribute("aria-label", t("Row {n} options", { n: target.row + 1 }));
    colHandle.setAttribute("aria-label", t("Column {n} options", { n: target.col + 1 }));
  };
  let shown: { row: number; col: number } | null = null;
  let frame = 0;
  const later = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(place);
  };

  scroll.addEventListener("pointermove", (e) => {
    if (e.pointerType === "touch" || menuOpen) return;
    const td = (e.target as HTMLElement).closest?.("td");
    if (!td || !contentDOM.contains(td)) return;
    const row = (td.parentElement as HTMLTableRowElement).sectionRowIndex;
    const col = (td as HTMLTableCellElement).cellIndex;
    if (hovered?.row === row && hovered.col === col) return;
    hovered = { row, col };
    place();
  });
  dom.addEventListener("pointerenter", (e) => {
    if (e.pointerType !== "touch") dom.classList.add("tbl-hover");
  });
  dom.addEventListener("pointerleave", () => {
    dom.classList.remove("tbl-hover");
    if (menuOpen) return;
    hovered = null;
    place();
  });
  scroll.addEventListener("scroll", later, { passive: true });
  const resized = new ResizeObserver(later);
  resized.observe(table);

  const pos = () => getPos();
  const run = (make: (state: EditorState, at: number) => Transaction | null) => {
    const at = pos();
    if (at === undefined) return;
    const tr = make(view.state, at);
    if (tr) view.dispatch(tr.scrollIntoView());
    if (lastPointer !== "touch") view.focus();
  };

  addRow.addEventListener("click", () => run((s, at) => ops.insertRow(s, at, (s.doc.nodeAt(at)?.childCount ?? 1))));
  addCol.addEventListener("click", () => run((s, at) => ops.insertColumn(s, at, columnsOf(s.doc.nodeAt(at)!))));

  const openMenu = (axis: "row" | "col", opener: HTMLElement, fromKeyboard: boolean) => {
    const target = shown;
    const at = pos();
    if (!target || at === undefined) return;
    const index = axis === "row" ? target.row : target.col;
    const count = axis === "row" ? node.childCount : node.child(0).childCount;
    const kind = (node.attrs as BlockAttrs).kind as TableKind;
    menuOpen = true;
    // The row or column is selected, as in Notion, and stays so once the menu closes.
    const picked = selectLine(view.state, at, axis, index);
    if (picked) view.dispatch(picked);
    const touch = lastPointer === "touch" && !fromKeyboard;
    const box = popover(
      opener,
      "tbl-menu",
      (close) => {
        const item = (label: string, icon: IconName, make: (s: EditorState, p: number) => Transaction | null, extra = "") =>
          menuItem(
            label,
            icon,
            () => {
              close();
              run(make);
            },
            extra,
          );
        const toggle = (label: string, which: "headerRow" | "headerColumn") => {
          const row = item(label, "panel-top", (s, p) => ops.header(s, p, which));
          if (which === "headerColumn") row.querySelector("svg")?.classList.add("rotate-left");
          row.setAttribute("role", "menuitemcheckbox");
          row.setAttribute("aria-checked", String(kind[which]));
          if (kind[which]) row.insertAdjacentHTML("beforeend", iconSvg("check", 14));
          return row;
        };
        const sep = () => {
          const s = document.createElement("div");
          s.className = "menu-sep";
          s.setAttribute("role", "separator");
          return s;
        };
        const items =
          axis === "row"
            ? [
                toggle(t("Header row"), "headerRow"),
                sep(),
                item(t("Insert above"), "arrow-up", (s, p) => ops.insertRow(s, p, index)),
                item(t("Insert below"), "arrow-down", (s, p) => ops.insertRow(s, p, index + 1)),
                ...(index > 0 ? [item(t("Move up"), "chevron-up", (s, p) => ops.moveRow(s, p, index, index - 1))] : []),
                ...(index < count - 1 ? [item(t("Move down"), "chevron-down", (s, p) => ops.moveRow(s, p, index, index + 1))] : []),
                item(t("Duplicate"), "copy", (s, p) => ops.duplicateRow(s, p, index)),
                item(t("Clear contents"), "eraser", (s, p) => ops.clearRow(s, p, index)),
                item(count > 1 ? t("Delete row") : t("Delete table"), "trash-2", (s, p) => (count > 1 ? ops.deleteRow(s, p, index) : ops.deleteTable(s, p)), "danger"),
              ]
            : [
                toggle(t("Header column"), "headerColumn"),
                sep(),
                item(t("Insert left"), "arrow-left", (s, p) => ops.insertColumn(s, p, index)),
                item(t("Insert right"), "arrow-right", (s, p) => ops.insertColumn(s, p, index + 1)),
                ...(index > 0 ? [item(t("Move left"), "chevron-left", (s, p) => ops.moveColumn(s, p, index, index - 1))] : []),
                ...(index < count - 1 ? [item(t("Move right"), "chevron-right", (s, p) => ops.moveColumn(s, p, index, index + 1))] : []),
                item(t("Duplicate"), "copy", (s, p) => ops.duplicateColumn(s, p, index)),
                item(t("Clear contents"), "eraser", (s, p) => ops.clearColumn(s, p, index)),
                item(count > 1 ? t("Delete column") : t("Delete table"), "trash-2", (s, p) => (count > 1 ? ops.deleteColumn(s, p, index) : ops.deleteTable(s, p)), "danger"),
              ];
        return [...items, sep(), item(t("Delete table"), "trash-2", (s, p) => ops.deleteTable(s, p), "danger")].filter(
          // One "Delete table" is enough.
          (el, i, all) => !(el.textContent === t("Delete table") && all.findIndex((x) => x.textContent === t("Delete table")) !== i),
        );
      },
      () => {
        menuOpen = false;
        hovered = null;
        place();
        if (fromKeyboard || lastPointer !== "touch") view.focus();
      },
      !touch,
      // The row's menu opens over the page, beside its handle, not over the sidebar.
      axis === "row" ? "start" : "end",
    );
    box.setAttribute("role", "menu");
    box.setAttribute("aria-label", axis === "row" ? t("Row {n}", { n: index + 1 }) : t("Column {n}", { n: index + 1 }));
    const rows = menuRows(box, () => [...box.querySelectorAll<HTMLElement>(".menu-item")], { focusRows: !touch });
    rows.set(fromKeyboard ? 0 : -1);
  };
  /** The table's menu: its headers and width, as switches, and the table as a whole. */
  const openTableMenu = (fromKeyboard: boolean) => {
    const touch = lastPointer === "touch" && !fromKeyboard;
    menuOpen = true;
    const box = popover(
      tableHandle,
      "tbl-menu",
      (close) => {
        const kind = () => (node.attrs as BlockAttrs).kind as TableKind;
        const title = document.createElement("div");
        title.className = "menu-label";
        title.textContent = t("Table");
        const toggle = (label: string, icon: IconName, which: "headerRow" | "headerColumn" | "fitWidth") => {
          const row = menuItem(label, icon, () => {
            const p = pos();
            if (p === undefined) return;
            const tr = ops.setKind(view.state, p, { [which]: !kind()[which] });
            if (tr) view.dispatch(tr);
            row.setAttribute("aria-checked", String(!!kind()[which]));
          });
          row.setAttribute("role", "menuitemcheckbox");
          row.setAttribute("aria-checked", String(!!kind()[which]));
          if (which === "headerColumn") row.querySelector("svg")?.classList.add("rotate-left");
          // Drawn as a switch, as Notion's: the row is the control.
          const sw = document.createElement("span");
          sw.className = "switch menu-switch";
          sw.setAttribute("aria-hidden", "true");
          row.append(sw);
          return row;
        };
        const sep = () => {
          const el = document.createElement("div");
          el.className = "menu-sep";
          el.setAttribute("role", "separator");
          return el;
        };
        const act = (label: string, icon: IconName, make: (s: EditorState, p: number) => Transaction | null, extra = "") =>
          menuItem(
            label,
            icon,
            () => {
              close();
              run(make);
            },
            extra,
          );
        return [
          title,
          toggle(t("Header row"), "panel-top", "headerRow"),
          toggle(t("Header column"), "panel-top", "headerColumn"),
          toggle(t("Fit to width"), "move-horizontal", "fitWidth"),
          sep(),
          act(t("Duplicate"), "copy", (s, p) => ops.duplicateTable(s, p)),
          act(t("Delete table"), "trash-2", (s, p) => ops.deleteTable(s, p), "danger"),
        ];
      },
      () => {
        menuOpen = false;
        hovered = null;
        place();
        if (fromKeyboard) view.focus();
      },
      !touch,
      "start",
    );
    box.setAttribute("role", "menu");
    box.setAttribute("aria-label", t("Table"));
    const rows = menuRows(box, () => [...box.querySelectorAll<HTMLElement>(".menu-item")], { focusRows: !touch });
    rows.set(fromKeyboard ? 0 : -1);
  };
  tableHandle.addEventListener("click", (e) => openTableMenu(e.detail === 0));
  rowHandle.addEventListener("click", (e) => openMenu("row", rowHandle, e.detail === 0));
  colHandle.addEventListener("click", (e) => openMenu("col", colHandle, e.detail === 0));
  // From the row's handle (Alt+F10), → goes to the column's, then the table's; Escape back to the text.
  const handles = [rowHandle, colHandle, tableHandle];
  for (const h of handles)
    h.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        view.focus();
      } else if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
        e.preventDefault();
        const i = handles.indexOf(h) + (e.key === "ArrowRight" ? 1 : -1);
        handles[(i + handles.length) % handles.length]!.focus();
      }
    });

  views.set(dom, {
    focusRow() {
      place();
      if (rowHandle.hidden) return false;
      for (const h of handles) h.tabIndex = 0;
      rowHandle.focus();
      return true;
    },
  });
  for (const h of handles) h.addEventListener("blur", () => (h.tabIndex = -1));

  later();
  return {
    dom,
    contentDOM,
    update(next, decos) {
      if (next.type !== tableType) return false;
      node = next;
      setAttrs(next);
      caption.update(captionOf(next));
      applyWidths();
      current = currentIn(decos);
      selected = rectIn(decos);
      dom.classList.toggle("tbl-cells", selected !== null);
      later();
      return true;
    },
    stopEvent: (e) => controls.some((c) => c.contains(e.target as globalThis.Node)),
    ignoreMutation: (m) =>
      (m.type === "attributes" && (m.target === dom || m.target === scroll)) ||
      controls.some((c) => c === m.target || c.contains(m.target as globalThis.Node)) ||
      m.target === scroll ||
      m.target === table ||
      m.target === colgroup ||
      colgroup.contains(m.target as globalThis.Node) ||
      m.target === outline,
    destroy() {
      resized.disconnect();
      cancelAnimationFrame(frame);
      hideHint(dom);
    },
  };
}
