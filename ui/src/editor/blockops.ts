// SPDX-License-Identifier: AGPL-3.0-or-later

// What can be done to whole blocks, from the block menu, the keyboard (blocks selected) and
// dragging a handle: move, duplicate, delete, copy, indent, colour, turn into. A block goes with
// the blocks nested under it (those after it, indented deeper, in the same page or column), as in
// Notion.

import { Fragment, type Node, Slice } from "prosemirror-model";
import { type EditorState, TextSelection, type Transaction } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { BlockKind, BlockStyle, Hue, TextDir } from "../core/types";
import { attrsOf, styleOf } from "./convert";
import { MAX_INDENT, blockType, columnType, columnsType, tableType } from "./schema";

/** A block and the blocks nested under it: `[pos, end)` of the page or of a column. */
export interface Unit {
  pos: number;
  end: number;
  node: Node;
  /** The page, or the column, it's in, and where that starts (-1 for the page). */
  holder: Node;
  holderPos: number;
  /** Its place among the holder's children. */
  index: number;
}

/** The holder (`-1`: the page) and index of the node starting at `pos`. */
function placeOf(doc: Node, pos: number): { holder: Node; holderPos: number; index: number } {
  const $pos = doc.resolve(pos);
  const holderPos = $pos.depth === 0 ? -1 : $pos.before();
  return { holder: $pos.parent, holderPos, index: $pos.index() };
}

/** The block starting at `pos`, with the blocks nested under it. */
export function unitAt(doc: Node, pos: number): Unit | null {
  const node = doc.nodeAt(pos);
  if (!node || !(node.type === blockType || node.type === tableType || node.type === columnsType)) return null;
  const { holder, holderPos, index } = placeOf(doc, pos);
  const indent = attrsOf(node).indent;
  let end = pos + node.nodeSize;
  for (let i = index + 1; i < holder.childCount; i++) {
    const next = holder.child(i);
    if (attrsOf(next).indent <= indent) break;
    end += next.nodeSize;
  }
  return { pos, end, node, holder, holderPos, index };
}

/** The units starting at `starts` (each a block's position), in order, none inside another. */
export function unitsAt(doc: Node, starts: readonly number[]): Unit[] {
  const out: Unit[] = [];
  for (const pos of [...starts].sort((a, b) => a - b)) {
    if (out.some((u) => pos >= u.pos && pos < u.end)) continue;
    const u = unitAt(doc, pos);
    if (u) out.push(u);
  }
  return out;
}

/** The blocks of a unit, as nodes. */
export function nodesOf(doc: Node, u: Unit): Node[] {
  const out: Node[] = [];
  doc.slice(u.pos, u.end).content.forEach((n) => out.push(n));
  return out;
}

/** A node with no IDs in it (a copy is new blocks), its children too. */
export function withoutIds(node: Node): Node {
  if (node.isText || node.isInline) return node;
  const content: Node[] = [];
  node.forEach((c) => content.push(withoutIds(c)));
  const attrs = "id" in node.attrs ? { ...node.attrs, id: null } : node.attrs;
  return node.type.create(attrs, Fragment.from(content), node.marks);
}

function reindented(nodes: readonly Node[], first: number): Node[] {
  if (nodes.length === 0) return [];
  const by = first - attrsOf(nodes[0]!).indent;
  if (by === 0) return [...nodes];
  return nodes.map((n) => n.type.create({ ...n.attrs, indent: Math.max(0, Math.min(MAX_INDENT, attrsOf(n).indent + by)) }, n.content, n.marks));
}

/**
 * Marks a change that takes blocks away from where they were (a move, a delete, a cut): a column
 * it leaves with nothing in it goes, as in Notion, rather than keeping a blank line beside the
 * others (editor/columns.ts, `tidy`). A column made empty on purpose ("Add a column") keeps one.
 */
export const TAKES_BLOCKS = "takesBlocks";

/** Deletes units, keeping a line to type on when the page would be empty. */
export function deleteUnits(tr: Transaction, units: readonly Unit[]): void {
  tr.setMeta(TAKES_BLOCKS, true);
  // From the last, so the positions of the ones before still hold.
  for (const u of [...units].sort((a, b) => b.pos - a.pos)) tr.delete(u.pos, u.end);
  if (tr.doc.childCount === 0 || tr.doc.content.size === 0) tr.insert(0, blockType.create());
}

/** Copies of units right after the last of them. Returns where the copies start. */
export function duplicateUnits(tr: Transaction, units: readonly Unit[]): number[] {
  if (units.length === 0) return [];
  const doc = tr.doc;
  const copies = units.flatMap((u) => nodesOf(doc, u).map(withoutIds));
  const at = units[units.length - 1]!.end;
  tr.insert(at, copies);
  const starts: number[] = [];
  let p = at;
  for (const u of units) {
    starts.push(p);
    p += u.end - u.pos;
  }
  return starts;
}

/**
 * Moves units to `target` (a position between blocks, in the page or a column), the first of
 * them at `indent` (counted as the holder there counts), their nested blocks keeping their depth
 * under it. Rows of columns stay in the page. Returns where they start now, or null if they
 * can't go there.
 */
export function moveUnits(tr: Transaction, units: readonly Unit[], target: number, indent: number): number[] | null {
  if (units.length === 0) return null;
  const doc = tr.doc;
  if (units.some((u) => target > u.pos && target < u.end)) return null;
  const $target = doc.resolve(target);
  const intoColumn = $target.parent.type === columnType;
  if (intoColumn && units.some((u) => u.node.type === columnsType)) return null;
  if ($target.parent.type !== doc.type && !intoColumn) return null;
  const groups = units.map((u) => nodesOf(doc, u));
  const base = attrsOf(units[0]!.node).indent;
  const moved = groups.map((g) => reindented(g, Math.max(0, indent + attrsOf(g[0]!).indent - base)));
  const from = tr.steps.length;
  tr.setMeta(TAKES_BLOCKS, true);
  for (const u of [...units].reverse()) tr.delete(u.pos, u.end);
  const at = tr.mapping.slice(from).map(target, -1);
  tr.insert(at, moved.flat());
  const starts: number[] = [];
  let p = at;
  for (const g of moved) {
    starts.push(p);
    for (const n of g) p += n.nodeSize;
  }
  return starts;
}

/** The unit before or after `u` in its holder (skipping the blocks nested under the one before). */
export function siblingUnit(doc: Node, u: Unit, dir: -1 | 1): Unit | null {
  if (dir > 0) return u.end < (u.holderPos < 0 ? doc.content.size : u.holderPos + u.holder.nodeSize - 1) ? unitAt(doc, u.end) : null;
  if (u.index === 0) return null;
  const indent = attrsOf(u.node).indent;
  // Back to the nearest block before at this depth or shallower.
  let pos = u.pos;
  for (let i = u.index - 1; i >= 0; i--) {
    const n = u.holder.child(i);
    pos -= n.nodeSize;
    if (attrsOf(n).indent <= indent) return unitAt(doc, pos);
  }
  return null;
}

/** Moves units one place up or down among their holder's blocks. Returns where they start now. */
export function stepUnits(tr: Transaction, units: readonly Unit[], dir: -1 | 1): number[] | null {
  if (units.length === 0) return null;
  const doc = tr.doc;
  const edge = dir < 0 ? units[0]! : units[units.length - 1]!;
  const other = siblingUnit(doc, edge, dir);
  if (!other || units.some((u) => u.holderPos !== edge.holderPos)) return null;
  const target = dir < 0 ? other.pos : other.end;
  return moveUnits(tr, units, target, attrsOf(units[0]!.node).indent);
}

/** Moves units to the top or the end of their holder. */
export function unitsToEdge(tr: Transaction, units: readonly Unit[], dir: -1 | 1): number[] | null {
  if (units.length === 0) return null;
  const u = units[0]!;
  const start = u.holderPos < 0 ? 0 : u.holderPos + 1;
  const end = u.holderPos < 0 ? tr.doc.content.size : u.holderPos + u.holder.nodeSize - 1;
  return moveUnits(tr, units, dir < 0 ? start : end, 0);
}

/** Indents or outdents units by `delta`, never past one deeper than the block before. */
export function indentUnits(tr: Transaction, units: readonly Unit[], delta: number): boolean {
  let changed = false;
  for (const u of units) {
    const first = attrsOf(u.node).indent;
    const prevIndent = u.index > 0 ? attrsOf(u.holder.child(u.index - 1)).indent : -1;
    const next = Math.max(0, Math.min(first + delta, prevIndent + 1, MAX_INDENT));
    const by = next - first;
    if (by === 0) continue;
    tr.doc.nodesBetween(u.pos, u.end, (n, pos) => {
      if (pos >= u.pos && pos < u.end && n.type !== columnType) {
        tr.setNodeAttribute(pos, "indent", Math.max(0, Math.min(MAX_INDENT, attrsOf(n).indent + by)));
      }
      return false;
    });
    changed = true;
  }
  return changed;
}

/** Whether units can be indented (`delta` 1) or outdented (-1). */
export function canIndent(units: readonly Unit[], delta: number): boolean {
  return units.some((u) => {
    const first = attrsOf(u.node).indent;
    if (u.node.type === columnsType) return false;
    if (delta < 0) return first > 0;
    const prevIndent = u.index > 0 ? attrsOf(u.holder.child(u.index - 1)).indent : -1;
    return first + 1 <= prevIndent + 1 && first < MAX_INDENT;
  });
}

/** Sets a style key on the units' first blocks (not what's nested under them). */
export function styleUnits(tr: Transaction, units: readonly Unit[], key: "color" | "background" | "dir", value: Hue | TextDir | null): void {
  for (const u of units) {
    if (u.node.type === columnsType) {
      // A row's colour is its columns'.
      u.node.forEach((c, offset) => setStyle(tr, u.pos + 1 + offset, key, value));
      continue;
    }
    setStyle(tr, u.pos, key, value);
  }
}

function setStyle(tr: Transaction, pos: number, key: "color" | "background" | "dir", value: Hue | TextDir | null): void {
  const node = tr.doc.nodeAt(pos);
  if (!node) return;
  const style: BlockStyle = { ...(attrsOf(node).style ?? {}) };
  if (value === null) delete style[key];
  else (style as Record<string, string>)[key] = value;
  tr.setNodeAttribute(pos, "style", styleOf(style));
}

/** Turns the units' first blocks into `kind` (only blocks of text: a table or a row stays). */
export function turnUnitsInto(tr: Transaction, units: readonly Unit[], kind: BlockKind): void {
  for (const u of units) if (u.node.type === blockType) tr.setNodeAttribute(u.pos, "kind", kind.type === "todo" ? { type: "todo", checked: false } : kind);
}

/** The run of to-dos `pos` is in: those around it at its holder, at any depth. */
export function taskRun(doc: Node, pos: number): number[] {
  const { holder, holderPos, index } = placeOf(doc, pos);
  const start = holderPos < 0 ? 0 : holderPos + 1;
  const positions: number[] = [];
  let p = start;
  const all: { pos: number; todo: boolean }[] = [];
  holder.forEach((n) => {
    all.push({ pos: p, todo: n.type === blockType && attrsOf(n).kind.type === "todo" });
    p += n.nodeSize;
  });
  let a = index;
  while (a > 0 && all[a - 1]!.todo) a--;
  let b = index;
  while (b + 1 < all.length && all[b + 1]!.todo) b++;
  for (let i = a; i <= b; i++) if (all[i]!.todo) positions.push(all[i]!.pos);
  return positions;
}

/** Ticks (or unticks) every to-do of a run. */
export function setTasks(tr: Transaction, positions: readonly number[], checked: boolean): void {
  for (const pos of positions) tr.setNodeAttribute(pos, "kind", { type: "todo", checked });
}

/** Deletes a run's ticked to-dos, with what's nested under them. */
export function deleteTicked(tr: Transaction, positions: readonly number[]): void {
  const units = unitsAt(
    tr.doc,
    positions.filter((p) => {
      const k = attrsOf(tr.doc.nodeAt(p)!).kind;
      return k.type === "todo" && k.checked;
    }),
  );
  deleteUnits(tr, units);
}

/** A slice of units, for the clipboard: whole blocks. */
export function unitsSlice(doc: Node, units: readonly Unit[]): Slice {
  return new Slice(Fragment.from(units.flatMap((u) => nodesOf(doc, u))), 0, 0);
}

/** Puts units on the clipboard as blocks (and as their text), as copying them in the page does. */
export function copyUnits(view: EditorView, units: readonly Unit[], event?: ClipboardEvent): void {
  const slice = unitsSlice(view.state.doc, units);
  const { dom, text } = view.serializeForClipboard(slice);
  if (event?.clipboardData) {
    event.preventDefault();
    event.clipboardData.clearData();
    event.clipboardData.setData("text/html", dom.innerHTML);
    event.clipboardData.setData("text/plain", text);
    return;
  }
  const html = new Blob([dom.innerHTML], { type: "text/html" });
  const plain = new Blob([text], { type: "text/plain" });
  if (typeof ClipboardItem !== "undefined" && navigator.clipboard?.write) {
    void navigator.clipboard.write([new ClipboardItem({ "text/html": html, "text/plain": plain })]).catch(() => navigator.clipboard?.writeText(text));
  } else void navigator.clipboard?.writeText(text);
}

/** Where the cursor goes after blocks are taken away: the start of what's there now (`pos` in the
 *  document as it was before step `since`). */
export function cursorNear(tr: Transaction, pos: number, since = 0): void {
  const at = Math.max(0, Math.min(tr.mapping.slice(since).map(pos), tr.doc.content.size));
  tr.setSelection(TextSelection.near(tr.doc.resolve(at)));
}

/** The headings of the page (not in columns), for "Move › Below a heading". */
export function headings(state: EditorState): { pos: number; text: string; level: number }[] {
  const out: { pos: number; text: string; level: number }[] = [];
  state.doc.forEach((n, pos) => {
    const k = attrsOf(n).kind;
    if (k.type === "heading" && n.textContent.trim()) out.push({ pos, text: n.textContent.trim(), level: Number(k.level.slice(1)) });
  });
  return out;
}
