// SPDX-License-Identifier: AGPL-3.0-or-later

// Columns: blocks side by side. A row of columns is one node holding its columns, each holding
// its blocks (schema.ts); to the core they're consecutive column blocks, each followed by its
// blocks one indent deeper (convert.ts). Here: how they're drawn (a gap between them to drag,
// stacked on a narrow screen), and making, unmaking and tidying them.

import { Fragment, type Node } from "prosemirror-model";
import { type EditorState, Plugin, TextSelection, type Transaction } from "prosemirror-state";
import { ReplaceAroundStep, ReplaceStep, type Step, StepMap } from "prosemirror-transform";
import type { EditorView, NodeView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { TAKES_BLOCKS } from "./blockops";
import { attrsOf } from "./convert";
import { FROM_CORE } from "./sync";
import { type BlockAttrs, blockType, columnType, columnsType } from "./schema";

/** The fewest a column may take of its row, in percent, when its width is dragged. */
export const MIN_WIDTH = 15;
/** The most columns a row holds. */
export const MAX_COLUMNS = 5;

/** Each column's share of its row, in percent: those with a width keep it, the rest share what's left. */
export function shares(row: Node): number[] {
  const widths: number[] = [];
  row.forEach((c) => widths.push(widthOf(c)));
  const set = widths.reduce((n, w) => n + w, 0);
  const unset = widths.filter((w) => w === 0).length;
  if (unset === 0) return set > 0 ? widths.map((w) => (w * 100) / set) : widths;
  const rest = Math.max(unset * MIN_WIDTH, 100 - set);
  return widths.map((w) => (w === 0 ? rest / unset : w));
}

function widthOf(column: Node): number {
  const kind = attrsOf(column).kind;
  return kind.type === "column" ? (kind.width ?? 0) : 0;
}

const columnKind = (width = 0): BlockKind => (width > 0 ? { type: "column", width: Math.round(width) } : { type: "column" });

/** A row of columns: lays its columns out by their shares. */
export function columnsView(node: Node): NodeView {
  const dom = document.createElement("div");
  dom.className = "columns";
  const layout = (n: Node) => {
    dom.dataset.indent = String(n.attrs.indent ?? 0);
    dom.dataset.count = String(n.childCount);
    const s = shares(n);
    // After ProseMirror has drawn the columns (on the first draw they aren't there yet).
    queueMicrotask(() => {
      [...dom.children].forEach((el, i) => {
        if (el instanceof HTMLElement && s[i] !== undefined) el.style.flexGrow = String(s[i]);
      });
    });
  };
  layout(node);
  return {
    dom,
    contentDOM: dom,
    update(next) {
      if (next.type !== columnsType) return false;
      layout(next);
      return true;
    },
  };
}

/** One column: its blocks, the gap before it to drag (not the first's), and a way to write in it when it's empty. */
export function columnView(node: Node, view: EditorView, getPos: () => number | undefined): NodeView {
  const dom = document.createElement("div");
  dom.className = "column";
  const contentDOM = document.createElement("div");
  contentDOM.className = "column-content";
  const gap = document.createElement("div");
  gap.className = "column-resize";
  gap.contentEditable = "false";
  gap.setAttribute("role", "separator");
  gap.setAttribute("aria-orientation", "vertical");
  gap.setAttribute("aria-label", t("Drag to resize the columns; double-click to make them equal"));
  const empty = document.createElement("button");
  empty.type = "button";
  empty.className = "column-empty";
  empty.contentEditable = "false";
  empty.innerHTML = iconSvg("plus", 14);
  empty.append(t("Write in this column"));
  dom.append(gap, contentDOM, empty);
  const sync = (n: Node) => {
    const a = n.attrs as BlockAttrs;
    if (a.id) dom.dataset.blockId = a.id;
    else delete dom.dataset.blockId;
    dom.dataset.kind = JSON.stringify(a.kind);
    empty.hidden = n.childCount > 0;
    const pos = getPos();
    gap.hidden = pos === undefined || view.state.doc.resolve(pos).index() === 0;
  };
  sync(node);
  empty.addEventListener("mousedown", (e) => e.preventDefault());
  empty.addEventListener("click", () => {
    const pos = getPos();
    if (pos === undefined || !view.editable) return;
    const tr = view.state.tr.insert(pos + 1, blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }));
    view.dispatch(tr.setSelection(TextSelection.create(tr.doc, pos + 2)));
    view.focus();
  });
  gap.addEventListener("dblclick", () => {
    const pos = getPos();
    if (pos !== undefined) equalWidths(view, view.state.doc.resolve(pos).before());
  });
  gap.addEventListener("pointerdown", (e) => startResize(view, getPos, dom, e));
  return {
    dom,
    contentDOM,
    update(next) {
      if (next.type !== columnType) return false;
      node = next;
      sync(next);
      return true;
    },
    stopEvent: (e) => gap.contains(e.target as globalThis.Node) || empty.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => m.target === dom || gap.contains(m.target as globalThis.Node) || empty.contains(m.target as globalThis.Node) || (m.type === "attributes" && m.target === dom),
  };
}

/** Dragging the gap before a column: it and the column before it trade width; the rest stay. */
function startResize(view: EditorView, getPos: () => number | undefined, columnDom: HTMLElement, e: PointerEvent): void {
  const pos = getPos();
  if (pos === undefined || !view.editable || e.button !== 0) return;
  e.preventDefault();
  const $pos = view.state.doc.resolve(pos);
  const rowPos = $pos.before();
  const row = view.state.doc.nodeAt(rowPos)!;
  const index = $pos.index();
  const rowDom = columnDom.parentElement!;
  const total = rowDom.getBoundingClientRect().width;
  const start = shares(row);
  const pair = start[index - 1]! + start[index]!;
  const x0 = e.clientX;
  let now = start.slice();
  const target = e.currentTarget as HTMLElement;
  target.setPointerCapture(e.pointerId);
  rowDom.classList.add("resizing");
  const move = (ev: PointerEvent) => {
    const dx = ((ev.clientX - x0) / total) * 100;
    const left = Math.min(pair - MIN_WIDTH, Math.max(MIN_WIDTH, start[index - 1]! + dx));
    now = start.slice();
    now[index - 1] = left;
    now[index] = pair - left;
    [...rowDom.children].forEach((el, i) => {
      if (el instanceof HTMLElement) el.style.flexGrow = String(now[i]);
    });
  };
  const up = () => {
    target.removeEventListener("pointermove", move);
    target.removeEventListener("pointerup", up);
    target.removeEventListener("pointercancel", up);
    rowDom.classList.remove("resizing");
    if (now.every((w, i) => Math.abs(w - start[i]!) < 0.5)) return;
    const tr = view.state.tr;
    let at = rowPos + 1;
    view.state.doc.nodeAt(rowPos)!.forEach((c, _, i) => {
      tr.setNodeAttribute(at, "kind", columnKind(now[i]!));
      at += c.nodeSize;
    });
    view.dispatch(tr);
  };
  target.addEventListener("pointermove", move);
  target.addEventListener("pointerup", up);
  target.addEventListener("pointercancel", up);
}

/** Makes a row's columns equally wide. */
export function equalWidths(view: EditorView, rowPos: number): void {
  const row = view.state.doc.nodeAt(rowPos);
  if (!row || row.type !== columnsType) return;
  const tr = view.state.tr;
  let at = rowPos + 1;
  row.forEach((c) => {
    if (widthOf(c) !== 0) tr.setNodeAttribute(at, "kind", columnKind());
    at += c.nodeSize;
  });
  if (tr.docChanged) view.dispatch(tr);
}

/** A column holding `blocks` (an empty line when there are none). */
export function columnOf(blocks: readonly Node[]): Node {
  const content = blocks.length ? blocks : [blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 })];
  return columnType.create({ id: null, kind: columnKind(), indent: 0 }, content);
}

/** Blocks with their indents counted from `from` instead: what moving them into or out of a column needs. */
export function reindent(blocks: readonly Node[], by: number): Node[] {
  if (by === 0) return [...blocks];
  return blocks.map((b) => b.type.create({ ...b.attrs, indent: Math.max(0, attrsOf(b).indent + by) }, b.content, b.marks));
}

/**
 * Puts the blocks from `from` to `to` (in the page or a column) into a new row of `count`
 * columns, all in the first; the others start with an empty line each. In a column, the row
 * can't go in (columns don't nest): false.
 */
export function wrapInColumns(tr: Transaction, from: number, to: number, count: number): boolean {
  const $from = tr.doc.resolve(from);
  if ($from.parent.type !== tr.doc.type) return false;
  const blocks: Node[] = [];
  tr.doc.nodesBetween(from, to, (n, pos) => {
    if (pos >= from && pos < to && $from.depth === 0) blocks.push(n);
    return false;
  });
  if (blocks.length === 0) return false;
  const base = Math.min(...blocks.map((b) => attrsOf(b).indent));
  const columns = [columnOf(reindent(blocks, -base))];
  for (let i = 1; i < count; i++) columns.push(columnOf([]));
  tr.replaceWith(from, to, columnsType.create({ indent: base }, columns));
  return true;
}

/** Puts each of `groups` (each some blocks of the page) into a column of its own, in a new row at `at`. */
export function sideBySide(groups: readonly (readonly Node[])[], indent: number): Node {
  return columnsType.create(
    { indent },
    groups.map((g) => {
      const base = Math.min(...g.map((b) => attrsOf(b).indent));
      return columnOf(reindent(g, -base));
    }),
  );
}

/** A row's columns' blocks, one after another, as the page's blocks at the row's indent. */
export function unwrapRow(row: Node): Node[] {
  const indent = Number(row.attrs.indent) || 0;
  const out: Node[] = [];
  row.forEach((column) => column.forEach((b) => out.push(b)));
  return reindent(out, indent);
}

/** Takes the row of columns at `rowPos` apart: its blocks go back into the page, one under another. */
export function unwrapColumns(tr: Transaction, rowPos: number): void {
  const row = tr.doc.nodeAt(rowPos);
  if (!row || row.type !== columnsType) return;
  const blocks = unwrapRow(row);
  tr.replaceWith(rowPos, rowPos + row.nodeSize, blocks.length ? Fragment.from(blocks) : blockType.create());
}

/** Takes away the column at `pos`. A row left with one column is taken apart. */
export function deleteColumn(tr: Transaction, pos: number): void {
  const $pos = tr.doc.resolve(pos);
  const rowPos = $pos.before();
  const row = tr.doc.nodeAt(rowPos)!;
  const column = tr.doc.nodeAt(pos)!;
  if (row.childCount <= 2) {
    tr.delete(pos, pos + column.nodeSize);
    unwrapColumns(tr, rowPos);
    return;
  }
  tr.delete(pos, pos + column.nodeSize);
}

/** Adds an empty column to the row at `rowPos`, after its column `index` (at the end by default). */
export function addColumn(tr: Transaction, rowPos: number, index?: number): number | null {
  const row = tr.doc.nodeAt(rowPos);
  if (!row || row.type !== columnsType || row.childCount >= MAX_COLUMNS) return null;
  let at = rowPos + 1;
  const after = index ?? row.childCount - 1;
  row.forEach((c, _, i) => {
    if (i <= after) at += c.nodeSize;
  });
  tr.insert(at, columnOf([]));
  return at;
}

/** Whether a step only changed text inside one line (a block's or a cell's). */
function typingOnly(step: Step, doc: Node): boolean {
  if (!(step instanceof ReplaceStep)) return step.getMap() === StepMap.empty || !(step instanceof ReplaceAroundStep);
  const { from, to, slice } = step as unknown as { from: number; to: number; slice: { content: Fragment } };
  const $from = doc.resolve(from);
  const $to = doc.resolve(to);
  let inline = true;
  slice.content.forEach((n) => {
    if (!n.isInline) inline = false;
  });
  return $from.sameParent($to) && $from.parent.isTextblock && inline;
}

/**
 * Keeps the rows of columns whole. A column a move or a delete left with nothing in it goes (a
 * row left with one column is taken apart, one with none goes); any other empty column (one just
 * added) gets an empty line to write in, and a row left with one column is taken apart.
 */
function tidy(state: EditorState, trs: readonly Transaction[]): Transaction | null {
  const local = trs.filter((t) => t.docChanged && t.getMeta(FROM_CORE) !== true);
  // Typing in a line never changes a row's columns: that costs nothing here.
  if (local.every((t) => t.steps.every((step, i) => typingOnly(step, t.docs[i]!)))) return null;
  const takes = local.some((t) => t.getMeta(TAKES_BLOCKS) === true);
  let tr: Transaction | null = null;
  const fix: { pos: number; row: Node }[] = [];
  state.doc.forEach((row, pos) => {
    if (row.type !== columnsType) return;
    let bad = row.childCount < 2;
    row.forEach((c) => {
      if (c.childCount === 0) bad = true;
    });
    if (bad) fix.push({ pos, row });
  });
  for (const { pos } of fix.reverse()) {
    tr ??= state.tr;
    let row = tr.doc.nodeAt(pos)!;
    if (takes) {
      // The emptied columns go, from the last so the earlier ones' positions hold.
      const ends: number[] = [];
      let p = pos + 1;
      row.forEach((c) => {
        if (c.childCount === 0) ends.push(p);
        p += c.nodeSize;
      });
      for (const at of ends.reverse()) tr.delete(at, at + 2);
      row = tr.doc.nodeAt(pos)!;
      if (row.childCount === 0) {
        tr.delete(pos, pos + row.nodeSize);
        if (tr.doc.childCount === 0) tr.insert(0, blockType.create());
        continue;
      }
    }
    if (row.childCount < 2) {
      unwrapColumns(tr, pos);
      continue;
    }
    let at = pos + 1;
    row.forEach((c) => {
      if (c.childCount === 0) {
        tr!.insert(at + 1, blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }));
        at += 2;
      }
      at += c.nodeSize;
    });
  }
  return tr;
}

/**
 * Columns' keys and upkeep: Backspace at the start of an empty column's only line takes the
 * column away, and rows are kept whole (`tidy`).
 */
export function columnsPlugin(): Plugin {
  return new Plugin({
    appendTransaction: (trs, _old, state) => tidy(state, trs),
    props: {
      handleKeyDown(view, event) {
        if (event.key !== "Backspace" || event.metaKey || event.ctrlKey || event.altKey) return false;
        const { $from, empty } = view.state.selection;
        if (!empty || $from.parent.type !== blockType || $from.parentOffset !== 0) return false;
        const column = $from.node($from.depth - 1);
        if (column.type !== columnType || column.childCount !== 1 || $from.parent.content.size !== 0) return false;
        if (attrsOf($from.parent).kind.type !== "paragraph" || attrsOf($from.parent).indent !== 0) return false;
        const pos = $from.before($from.depth - 1);
        const index = $from.index($from.depth - 2);
        const tr = view.state.tr;
        deleteColumn(tr, pos);
        // The cursor to the end of the column before (or the start of the one after).
        const $row = tr.doc.resolve(Math.min(pos, tr.doc.content.size));
        tr.setSelection(TextSelection.near($row, index > 0 ? -1 : 1));
        view.dispatch(tr.scrollIntoView());
        return true;
      },
    },
  });
}
