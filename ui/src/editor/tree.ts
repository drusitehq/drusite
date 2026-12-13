// SPDX-License-Identifier: AGPL-3.0-or-later

// Where blocks are in the editor's document. The core keeps a page as a flat list of blocks;
// here a page is that list too, except that a row of columns is one node holding its columns,
// each column holding its blocks (`schema.ts`). These helpers find blocks wherever they are, and
// give the document back as the core's flat list.

import type { Node, ResolvedPos } from "prosemirror-model";
import type { Transaction } from "prosemirror-state";

import type { BlockKind, BlockStyle } from "../core/types";
import { type BlockAttrs, blockType, columnType, columnsType, tableType } from "./schema";

/** Whether a node is one of the core's blocks: a block, a table or a column. */
export function isCoreBlock(node: Node): boolean {
  return node.type === blockType || node.type === tableType || node.type === columnType;
}

/** The depth of the block (or table) `$pos` is in, or 0 when it's in none. */
export function blockDepth($pos: ResolvedPos): number {
  for (let d = $pos.depth; d > 0; d--) {
    const t = $pos.node(d).type;
    if (t === blockType || t === tableType) return d;
  }
  return 0;
}

/** The block (or table) `$pos` is in, and where it starts; null when it's in none. */
export function blockAround($pos: ResolvedPos): { node: Node; pos: number; depth: number } | null {
  const depth = blockDepth($pos);
  if (depth === 0) return null;
  return { node: $pos.node(depth), pos: $pos.before(depth), depth };
}

/**
 * Calls `fn` for every block and table, in order, with the node holding it (the page, or a
 * column). Rows of columns are gone into, not reported.
 */
export function forEachBlock(doc: Node, fn: (node: Node, pos: number, parent: Node) => void): void {
  doc.forEach((node, pos) => {
    if (node.type !== columnsType) return fn(node, pos, doc);
    node.forEach((column, offset) => {
      const at = pos + 1 + offset;
      column.forEach((child, o) => fn(child, at + 1 + o, column));
    });
  });
}

/** One of the core's blocks, as the document shows it. */
export interface Item {
  /** The block, table or column node. */
  node: Node;
  pos: number;
  id: string | null;
  kind: BlockKind;
  /** The core's indent: a block in a column counts from the page, not the column. */
  indent: number;
  /** What the node's own `indent` attribute is counted from. */
  base: number;
  style: BlockStyle | null;
}

/** The core's blocks a top-level node stands for: itself, or a row's columns and their blocks. */
export function itemsOf(node: Node, pos: number): Item[] {
  if (node.type !== columnsType) {
    const a = node.attrs as BlockAttrs;
    return [{ node, pos, id: a.id, kind: a.kind, indent: a.indent, base: 0, style: a.style ?? null }];
  }
  const out: Item[] = [];
  const indent = Number(node.attrs.indent) || 0;
  node.forEach((column, offset) => {
    const at = pos + 1 + offset;
    const a = column.attrs as BlockAttrs;
    out.push({ node: column, pos: at, id: a.id, kind: a.kind, indent, base: 0, style: a.style ?? null });
    column.forEach((child, o) => {
      const c = child.attrs as BlockAttrs;
      out.push({ node: child, pos: at + 1 + o, id: c.id, kind: c.kind, indent: indent + 1 + c.indent, base: indent + 1, style: c.style ?? null });
    });
  });
  return out;
}

/** The core's blocks the top-level nodes `from` to `to` stand for. */
export function itemsIn(doc: Node, from: number, to: number): Item[] {
  let pos = 0;
  for (let i = 0; i < from; i++) pos += doc.child(i).nodeSize;
  const out: Item[] = [];
  for (let i = from; i < to; i++) {
    const node = doc.child(i);
    out.push(...itemsOf(node, pos));
    pos += node.nodeSize;
  }
  return out;
}

/** Every one of the core's blocks in the document, in the core's order. */
export function allItems(doc: Node): Item[] {
  return itemsIn(doc, 0, doc.childCount);
}

/** Finds a block, table or column by ID. Linear, so only for the rare cases that need it. */
export function findBlock(doc: Node, id: string): number | null {
  let found: number | null = null;
  doc.descendants((node, pos) => {
    if (found !== null) return false;
    if (isCoreBlock(node) && (node.attrs as BlockAttrs).id === id) {
      found = pos;
      return false;
    }
    // Only rows of columns and columns hold blocks.
    return node.type === columnsType || node.type === columnType;
  });
  return found;
}

/** What a block's own `indent` attribute counts from, by where it is: the page, or a column. */
export function baseAt(doc: Node, pos: number): number {
  const $pos = doc.resolve(pos);
  if ($pos.parent.type === columnType) return (Number($pos.node($pos.depth - 1).attrs.indent) || 0) + 1;
  return 0;
}

/** Sets the core's indent on the block at `pos`, counted as its attribute is (from its column). */
export function setCoreIndent(tr: Transaction, pos: number, indent: number): void {
  const node = tr.doc.nodeAt(pos);
  if (!node) return;
  if (node.type === columnType) {
    const row = tr.doc.resolve(pos).before();
    if (Number(tr.doc.nodeAt(row)!.attrs.indent) !== indent) tr.setNodeAttribute(row, "indent", indent);
    return;
  }
  const rel = Math.max(0, indent - baseAt(tr.doc, pos));
  if ((node.attrs as BlockAttrs).indent !== rel) tr.setNodeAttribute(pos, "indent", rel);
}
