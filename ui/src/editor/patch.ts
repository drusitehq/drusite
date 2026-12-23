// SPDX-License-Identifier: AGPL-3.0-or-later

// Showing what the core holds in place of what the editor shows, by changing only what differs.
//
// Replacing the whole document would do too, but every position in it would be gone: the cursor
// fell to the end of the page each time another device's change came in, in the middle of a word.
// So blocks are matched by their ID, and inside one that changed only the part that did is replaced.

import type { Node, ResolvedPos } from "prosemirror-model";
import { TextSelection, type Transaction } from "prosemirror-state";

import { attrsOf } from "./convert";
import { blockType, columnType, columnsType } from "./schema";
import { findBlock } from "./tree";

/** What a node is recognised by: its block's ID, or for a row of columns its first column's. */
function keyOf(node: Node): string | null {
  if (node.type === columnsType) return node.firstChild ? `row ${attrsOf(node.firstChild).id}` : null;
  return attrsOf(node).id;
}

const sameJson = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

/** Of `at` (old places, in the new order; -1 for none), the indexes of a longest rising run: what needn't move. */
function rising(at: number[]): number[] {
  const ends: number[] = [];
  const before = new Array<number>(at.length).fill(-1);
  at.forEach((place, i) => {
    if (place < 0) return;
    let lo = 0;
    let hi = ends.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (at[ends[mid]!]! < place) lo = mid + 1;
      else hi = mid;
    }
    if (lo > 0) before[i] = ends[lo - 1]!;
    ends[lo] = i;
  });
  const out: number[] = [];
  for (let i = ends.at(-1) ?? -1; i >= 0; i = before[i]!) out.push(i);
  return out.reverse();
}

/** Changes `was`, whose content starts at `start`, into `now`. From the end, so positions before stay. */
function patchChildren(tr: Transaction, was: Node, now: Node, start: number): void {
  const places: number[] = [];
  const old = new Map<string, number>();
  was.forEach((child, offset, i) => {
    places.push(start + offset);
    const key = keyOf(child);
    if (key !== null) old.set(key, i);
  });
  places.push(start + was.content.size);
  const at: number[] = [];
  now.forEach((child) => {
    const i = old.get(keyOf(child) ?? "") ?? -1;
    at.push(i >= 0 && was.child(i).type === child.type ? i : -1);
  });
  const kept = rising(at);
  let oldEnd = was.childCount;
  let newEnd = now.childCount;
  for (let k = kept.length; k >= 0; k--) {
    const j = k > 0 ? kept[k - 1]! : -1;
    const i = k > 0 ? at[j]! : -1;
    // What's between this one and the one kept after it.
    if (i + 1 < oldEnd || j + 1 < newEnd) {
      const nodes: Node[] = [];
      for (let n = j + 1; n < newEnd; n++) nodes.push(now.child(n));
      tr.replaceWith(places[i + 1]!, places[oldEnd]!, nodes);
    }
    if (k > 0) patchNode(tr, was.child(i), now.child(j), places[i]!);
    oldEnd = i;
    newEnd = j;
  }
}

function patchNode(tr: Transaction, was: Node, now: Node, pos: number): void {
  if (was.eq(now)) return;
  if (was.type === columnsType || was.type === columnType) patchChildren(tr, was, now, pos + 1);
  else {
    const from = was.content.findDiffStart(now.content);
    const to = was.content.findDiffEnd(now.content);
    if (from !== null && to) {
      // The same letter twice can be counted from both ends ("aa" to "a").
      const over = Math.max(0, from - Math.min(to.a, to.b));
      tr.replace(pos + 1 + from, pos + 1 + to.a + over, now.slice(from, to.b + over));
    }
  }
  for (const [name, value] of Object.entries(now.attrs)) if (!sameJson(was.attrs[name], value)) tr.setNodeAttribute(pos, name, value);
}

const lineOf = ($pos: ResolvedPos) => ($pos.parent.type === blockType ? attrsOf($pos.parent).id : null);

/** Changes the transaction's document into `doc`, only where they differ. The cursor stays in its line. */
export function patchDoc(tr: Transaction, doc: Node): Transaction {
  const { selection } = tr;
  patch(tr, doc);
  if (!tr.docChanged || !(selection instanceof TextSelection)) return tr;
  // A line that was moved is taken out and put back, and the cursor with it.
  const there = ($was: ResolvedPos, now: ResolvedPos): number => {
    const id = lineOf($was);
    const line = id === null || lineOf(now) === id ? null : findBlock(tr.doc, id);
    if (line === null) return now.pos;
    return line + 1 + Math.min($was.parentOffset, tr.doc.nodeAt(line)!.content.size);
  };
  const { $anchor, $head } = tr.selection;
  const [anchor, head] = [there(selection.$anchor, $anchor), there(selection.$head, $head)];
  if (anchor === $anchor.pos && head === $head.pos) return tr;
  return tr.setSelection(TextSelection.between(tr.doc.resolve(anchor), tr.doc.resolve(head)));
}

function patch(tr: Transaction, doc: Node): Transaction {
  const first = tr.steps.length;
  const was = tr.doc;
  try {
    patchChildren(tr, was, doc, 0);
    if (tr.doc.eq(doc)) return tr;
  } catch {
    // A shape ProseMirror won't take piece by piece: all of it, below.
  }
  if (tr.steps.length === first && was.eq(doc)) return tr;
  return tr.replaceWith(0, tr.doc.content.size, doc.content);
}
