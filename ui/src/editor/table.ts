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
// - On hover (or, on a touch screen, around the cell the cursor is in): a handle on the row and
//   one on the column, each with a menu (insert, move, duplicate, clear, delete, header), and a
//   bar to add a row below and a column to the right. Alt+F10 moves the focus to the row's handle.
// - Pasting a table (Markdown, or HTML from a web page or a sheet) makes one; pasted into a cell,
//   its cells fill the table from there, as in a spreadsheet, growing it as needed.
// - A narrow screen scrolls the table sideways: columns keep their width.

import { Fragment, type Node, type ResolvedPos, Slice } from "prosemirror-model";
import { type EditorState, Plugin, PluginKey, Selection, TextSelection, type Transaction } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView, type NodeView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { hideHint, hint } from "../lib/ui/hint";
import { menuRows } from "../lib/ui/menu-rows";
import { menuItem, popover } from "./codeblock";
import { parseMarkdown, tableFromMarkdown } from "./markdown";
import { type BlockAttrs, blockType, cellType, rowType, schema, tableType } from "./schema";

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

/** Where cell (`row`, `col`) of the table at `pos` starts. */
export function cellPos(table: Node, pos: number, row: number, col: number): number {
  let at = pos + 1;
  for (let r = 0; r < row; r++) at += table.child(r).nodeSize;
  const tr = table.child(row);
  at += 1;
  for (let c = 0; c < col; c++) at += tr.child(c).nodeSize;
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
  return Math.max(1, ...grid.map((r) => r.length));
}

function rowsOf(grid: Grid): Node[] {
  const w = width(grid);
  return grid.map((r) => rowType.create(null, Array.from({ length: w }, (_, c) => cellType.create(null, r[c] ?? Fragment.empty))));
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

/** What the row and column menus do. */
export const ops = {
  insertRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at, 0, blank(width(g)));
      return { grid: g, row: at, col: 0 };
    }),
  insertColumn: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) r.splice(at, 0, Fragment.empty);
      return { grid: g, row: 0, col: at };
    }),
  deleteRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at, 1);
      return { grid: g, row: Math.min(at, g.length - 1), col: 0 };
    }),
  deleteColumn: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) r.splice(at, 1);
      return { grid: width(g) === 0 || g[0]!.length === 0 ? [] : g, row: 0, col: Math.max(0, at - 1) };
    }),
  moveRow: (state: EditorState, pos: number, from: number, to: number) =>
    rebuild(state, pos, (g) => {
      const [r] = g.splice(from, 1);
      g.splice(to, 0, r!);
      return { grid: g, row: to, col: 0 };
    }),
  moveColumn: (state: EditorState, pos: number, from: number, to: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) {
        const [c] = r.splice(from, 1);
        r.splice(to, 0, c!);
      }
      return { grid: g, row: 0, col: to };
    }),
  duplicateRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g.splice(at + 1, 0, [...g[at]!]);
      return { grid: g, row: at + 1, col: 0 };
    }),
  duplicateColumn: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) r.splice(at + 1, 0, r[at]!);
      return { grid: g, row: 0, col: at + 1 };
    }),
  clearRow: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      g[at] = blank(width(g));
      return { grid: g, row: at, col: 0 };
    }),
  clearColumn: (state: EditorState, pos: number, at: number) =>
    rebuild(state, pos, (g) => {
      for (const r of g) r[at] = Fragment.empty;
      return { grid: g, row: 0, col: at };
    }),
  /** Turns the header row or column on or off. */
  header: (state: EditorState, pos: number, which: "headerRow" | "headerColumn") => {
    const table = state.doc.nodeAt(pos);
    if (!table || table.type !== tableType) return null;
    const kind = (table.attrs as BlockAttrs).kind as TableKind;
    return state.tr.setNodeAttribute(pos, "kind", { ...kind, [which]: !kind[which] });
  },
  deleteTable: (state: EditorState, pos: number) => rebuild(state, pos, () => ({ grid: [], row: 0, col: 0 })),
};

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
  const cols = at.table.child(0).childCount;
  const i = at.row * cols + at.col + dir;
  if (i < 0 || i >= at.table.childCount * cols) return null;
  return { row: Math.floor(i / cols), col: i % cols };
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
    const cols = width(g);
    pasted.forEach((row, i) => {
      const r = at.row + i;
      while (g.length <= r) g.push(blank(cols));
      row.forEach((content, j) => {
        const c = at.col + j;
        for (const each of g) while (each.length <= c) each.push(Fragment.empty);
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
  // Over a selection across cells, their text goes first (one step to undo with the paste).
  const base = clearSpanned(state);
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

// ---- The plugin: keys, pasting, keeping tables whole, and the current cell ----

interface TableState {
  /** The row or column whose menu is open, shown selected. */
  picked: { pos: number; axis: "row" | "col"; index: number } | null;
}

const key = new PluginKey<TableState>("tables");

/**
 * Every row as long as the longest: what a paste, or a selection deleted across cells, may
 * break. Only tables are looked at, so a page without one costs a walk over its blocks.
 */
function keepWhole(trs: readonly Transaction[], state: EditorState): Transaction | null {
  if (!trs.some((t) => t.docChanged)) return null;
  let tr: Transaction | null = null;
  state.doc.forEach((table, pos) => {
    if (table.type !== tableType) return;
    let w = 0;
    table.forEach((r) => (w = Math.max(w, r.childCount)));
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
  const at = cellAt(state.selection.$head);
  if (at) {
    const cell = state.doc.nodeAt(at.cell)!;
    decos.push(Decoration.node(at.cell, at.cell + cell.nodeSize, { class: "cell-current" }));
    decos.push(Decoration.node(at.pos, at.pos + at.table.nodeSize, { class: "tbl-current" }, { current: { row: at.row, col: at.col } }));
  }
  const picked = key.getState(state)?.picked;
  const table = picked ? state.doc.nodeAt(picked.pos) : null;
  if (picked && table?.type === tableType) {
    table.forEach((row, _, r) =>
      row.forEach((cell, _o, c) => {
        if ((picked.axis === "row" ? r : c) !== picked.index) return;
        const p = cellPos(table, picked.pos, r, c);
        decos.push(Decoration.node(p, p + cell.nodeSize, { class: "cell-picked" }));
      }),
    );
  }
  return DecorationSet.create(state.doc, decos);
}

export function tablePlugin(): Plugin<TableState> {
  return new Plugin<TableState>({
    key,
    state: {
      init: () => ({ picked: null }),
      apply(tr, value) {
        const meta = tr.getMeta(key) as TableState | undefined;
        if (meta) return meta;
        if (!value.picked || !tr.docChanged) return value;
        return { picked: { ...value.picked, pos: tr.mapping.map(value.picked.pos) } };
      },
    },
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
      },
      handlePaste,
      // Typing over a selection across cells replaces the text in them, not the cells.
      handleTextInput(view, _from, _to, text) {
        const cleared = clearSpanned(view.state);
        if (!cleared) return false;
        view.dispatch(cleared.insertText(text).scrollIntoView());
        return true;
      },
      decorations,
    },
  });
}

/** Shows a row or a column as picked (its menu is open), or none. */
function pick(view: EditorView, picked: TableState["picked"]): void {
  if (view.isDestroyed) return;
  view.dispatch(view.state.tr.setMeta(key, { picked }).setMeta("addToHistory", false));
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

export function tableView(node: Node, view: EditorView, getPos: () => number | undefined, decorations: readonly Decoration[] = []): NodeView {
  const dom = document.createElement("div");
  const scroll = document.createElement("div");
  scroll.className = "tbl-scroll";
  const table = document.createElement("table");
  table.className = "tbl-grid";
  const contentDOM = document.createElement("tbody");
  table.append(contentDOM);
  const rowHandle = control("button", "tbl-handle tbl-row-handle", "grip-vertical", "Row options");
  const colHandle = control("button", "tbl-handle tbl-col-handle", "grip-horizontal", "Column options");
  const addRow = control("button", "tbl-add tbl-add-row", "plus", "Add a row");
  const addCol = control("button", "tbl-add tbl-add-col", "plus", "Add a column");
  for (const h of [rowHandle, colHandle]) h.setAttribute("aria-haspopup", "menu");
  scroll.append(table, colHandle, addCol, addRow);
  dom.append(scroll, rowHandle);
  const controls = [rowHandle, colHandle, addRow, addCol];

  const DECORATED = ["folded-away", "meeting-body", "meeting-tab-hidden", "tbl-current", "tbl-hover"];
  const setAttrs = (n: Node) => {
    const { id, kind, indent } = n.attrs as BlockAttrs;
    const k = kind as TableKind;
    const kept = DECORATED.filter((c) => dom.classList.contains(c));
    dom.className = `block block-table${k.headerRow ? " header-row" : ""}${k.headerColumn ? " header-column" : ""}`;
    if (kept.length) dom.classList.add(...kept);
    dom.setAttribute("data-kind", JSON.stringify(kind));
    dom.setAttribute("data-indent", String(indent));
    if (id) dom.setAttribute("data-block-id", id);
    else dom.removeAttribute("data-block-id");
  };
  setAttrs(node);

  /** The cell the handles are for: under the pointer, else the one with the cursor. */
  let hovered: { row: number; col: number } | null = null;
  let current: { row: number; col: number } | null = null;
  const currentIn = (decos: readonly Decoration[]) =>
    (decos.map((d) => (d as unknown as { spec: { current?: { row: number; col: number } } }).spec).find((s) => s?.current)?.current ?? null) as {
      row: number;
      col: number;
    } | null;
  current = currentIn(decorations);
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
    rowHandle.setAttribute("aria-label", `Row ${target.row + 1} options`);
    colHandle.setAttribute("aria-label", `Column ${target.col + 1} options`);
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
  addCol.addEventListener("click", () => run((s, at) => ops.insertColumn(s, at, s.doc.nodeAt(at)?.child(0).childCount ?? 1)));

  const openMenu = (axis: "row" | "col", opener: HTMLElement, fromKeyboard: boolean) => {
    const target = shown;
    const at = pos();
    if (!target || at === undefined) return;
    const index = axis === "row" ? target.row : target.col;
    const count = axis === "row" ? node.childCount : node.child(0).childCount;
    const kind = (node.attrs as BlockAttrs).kind as TableKind;
    menuOpen = true;
    pick(view, { pos: at, axis, index });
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
                toggle("Header row", "headerRow"),
                sep(),
                item("Insert above", "arrow-up", (s, p) => ops.insertRow(s, p, index)),
                item("Insert below", "arrow-down", (s, p) => ops.insertRow(s, p, index + 1)),
                ...(index > 0 ? [item("Move up", "chevron-up", (s, p) => ops.moveRow(s, p, index, index - 1))] : []),
                ...(index < count - 1 ? [item("Move down", "chevron-down", (s, p) => ops.moveRow(s, p, index, index + 1))] : []),
                item("Duplicate", "copy", (s, p) => ops.duplicateRow(s, p, index)),
                item("Clear contents", "eraser", (s, p) => ops.clearRow(s, p, index)),
                item(count > 1 ? "Delete row" : "Delete table", "trash-2", (s, p) => (count > 1 ? ops.deleteRow(s, p, index) : ops.deleteTable(s, p)), "danger"),
              ]
            : [
                toggle("Header column", "headerColumn"),
                sep(),
                item("Insert left", "arrow-left", (s, p) => ops.insertColumn(s, p, index)),
                item("Insert right", "arrow-right", (s, p) => ops.insertColumn(s, p, index + 1)),
                ...(index > 0 ? [item("Move left", "chevron-left", (s, p) => ops.moveColumn(s, p, index, index - 1))] : []),
                ...(index < count - 1 ? [item("Move right", "chevron-right", (s, p) => ops.moveColumn(s, p, index, index + 1))] : []),
                item("Duplicate", "copy", (s, p) => ops.duplicateColumn(s, p, index)),
                item("Clear contents", "eraser", (s, p) => ops.clearColumn(s, p, index)),
                item(count > 1 ? "Delete column" : "Delete table", "trash-2", (s, p) => (count > 1 ? ops.deleteColumn(s, p, index) : ops.deleteTable(s, p)), "danger"),
              ];
        return [...items, sep(), item("Delete table", "trash-2", (s, p) => ops.deleteTable(s, p), "danger")].filter(
          // One "Delete table" is enough.
          (el, i, all) => !(el.textContent === "Delete table" && all.findIndex((x) => x.textContent === "Delete table") !== i),
        );
      },
      () => {
        menuOpen = false;
        pick(view, null);
        hovered = null;
        place();
        if (fromKeyboard) view.focus();
      },
      !touch,
      // The row's menu opens over the page, beside its handle, not over the sidebar.
      axis === "row" ? "start" : "end",
    );
    box.setAttribute("role", "menu");
    box.setAttribute("aria-label", axis === "row" ? `Row ${index + 1}` : `Column ${index + 1}`);
    const rows = menuRows(box, () => [...box.querySelectorAll<HTMLElement>(".menu-item")], { focusRows: !touch });
    rows.set(fromKeyboard ? 0 : -1);
  };
  rowHandle.addEventListener("click", (e) => openMenu("row", rowHandle, e.detail === 0));
  colHandle.addEventListener("click", (e) => openMenu("col", colHandle, e.detail === 0));
  // From the row's handle (Alt+F10), → goes to the column's, and Escape back to the text.
  for (const h of [rowHandle, colHandle])
    h.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        view.focus();
      } else if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
        e.preventDefault();
        (h === rowHandle ? colHandle : rowHandle).focus();
      }
    });

  views.set(dom, {
    focusRow() {
      place();
      if (rowHandle.hidden) return false;
      rowHandle.tabIndex = 0;
      colHandle.tabIndex = 0;
      rowHandle.focus();
      return true;
    },
  });
  for (const h of [rowHandle, colHandle]) h.addEventListener("blur", () => (h.tabIndex = -1));

  later();
  return {
    dom,
    contentDOM,
    update(next, decos) {
      if (next.type !== tableType) return false;
      node = next;
      setAttrs(next);
      current = currentIn(decos);
      later();
      return true;
    },
    stopEvent: (e) => controls.some((c) => c.contains(e.target as globalThis.Node)),
    ignoreMutation: (m) =>
      (m.type === "attributes" && (m.target === dom || m.target === scroll)) ||
      controls.some((c) => c === m.target || c.contains(m.target as globalThis.Node)) ||
      m.target === scroll ||
      m.target === table,
    destroy() {
      resized.disconnect();
      cancelAnimationFrame(frame);
      hideHint(dom);
    },
  };
}
