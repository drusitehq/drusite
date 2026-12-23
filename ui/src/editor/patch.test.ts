// SPDX-License-Identifier: AGPL-3.0-or-later

// Changes from the core go into the page where they are, and the cursor stays in its place.

import { EditorState, TextSelection } from "prosemirror-state";
import { describe, expect, it } from "vitest";

import type { Block, BlockKind } from "../core/types";
import { docNode } from "./convert";
import { patchDoc } from "./patch";
import { findBlock } from "./tree";

const P: BlockKind = { type: "paragraph" };
const plain = { bold: false, italic: false, underline: false, strikethrough: false, code: false, link: null, math: false };
const block = (id: string, text: string, kind: BlockKind = P, indent = 0, marks = {}): Block =>
  ({ id, kind, indent, spans: text ? [{ text, marks: { ...plain, ...marks } }] : [] }) as unknown as Block;

/** The page shown as `was` with the cursor at `offset` in block `id`, changed to `now`. */
function change(was: Block[], id: string, offset: number, now: Block[]) {
  const doc = docNode(was);
  const state = EditorState.create({ doc, selection: TextSelection.create(doc, findBlock(doc, id)! + 1 + offset) });
  const tr = patchDoc(state.tr, docNode(now));
  expect(tr.doc.toJSON()).toEqual(docNode(now).toJSON());
  tr.doc.check();
  const $head = tr.selection.$head;
  return { block: $head.parent.attrs.id as string | null, offset: $head.parentOffset, tr };
}

const abc = [block("a", "Slept: 7"), block("b", "Energy: 4"), block("c", "Later")];

describe("a change from another device", () => {
  it("leaves the cursor in its line, whatever happens around it", () => {
    const at = (now: Block[]) => {
      const { block, offset } = change(abc, "b", 3, now);
      return [block, offset];
    };
    expect(at(abc)).toEqual(["b", 3]);
    expect(at([block("a", "Slept: 7 hours"), abc[1]!, block("c", "Later on")])).toEqual(["b", 3]);
    expect(at([block("n", "New"), ...abc, block("m", "Last")])).toEqual(["b", 3]);
    expect(at([abc[1]!])).toEqual(["b", 3]);
    expect(at([abc[2]!, abc[1]!, abc[0]!])).toEqual(["b", 3]);
    expect(at([abc[0]!, { ...abc[1]!, kind: { type: "todo", checked: true } } as Block, abc[2]!])).toEqual(["b", 3]);
  });

  it("keeps the cursor by the letters it was between, when its own line changes", () => {
    const line = (text: string) => [abc[0]!, block("b", text), abc[2]!];
    expect(change(abc, "b", 8, line("Energy (1-5): 4"))).toMatchObject({ block: "b", offset: 14 });
    expect(change(abc, "b", 3, line("Energy: 45"))).toMatchObject({ block: "b", offset: 3 });
    expect(change(line("aab"), "b", 3, line("ab"))).toMatchObject({ block: "b", offset: 2 });
  });

  it("goes to a line beside it when its own is deleted", () => {
    const { block } = change(abc, "b", 3, [abc[0]!, abc[2]!]);
    expect(["a", "c"]).toContain(block);
  });

  it("changes nothing when nothing did", () => {
    expect(change(abc, "b", 3, abc.map((b) => ({ ...b }))).tr.steps).toHaveLength(0);
  });

  it("finds its place inside columns and beside tables", () => {
    const col = { type: "column", width: null } as unknown as BlockKind;
    const table = { type: "table", headerRow: false, headerColumn: false } as unknown as BlockKind;
    const page = (left: string, right: string, cell: string) => [
      block("t", `x\u001f${cell}\u001ey\u001fz`, table),
      block("c1", "", col),
      block("l", left, P, 1),
      block("c2", "", col),
      block("r", right, P, 1),
      block("e", "end"),
    ];
    expect(change(page("left", "right", "1"), "r", 2, page("left side", "right", "one"))).toMatchObject({ block: "r", offset: 2 });
    expect(change(page("left", "right", "1"), "l", 2, [...page("left", "right too", "2").slice(1), block("n", "new")])).toMatchObject({ block: "l", offset: 2 });
  });

  it("shows exactly the new page, and keeps the cursor, for 3,000 random changes", () => {
    let seed = 7;
    const rnd = (n: number) => {
      seed = (seed + 0x6d2b79f5) | 0;
      let x = Math.imul(seed ^ (seed >>> 15), seed | 1);
      x ^= x + Math.imul(x ^ (x >>> 7), x | 61);
      return ((x ^ (x >>> 14)) >>> 0) % n;
    };
    const kinds = [P, { type: "todo", checked: false }, { type: "heading", level: "h2" }, { type: "bulleted" }, { type: "code", language: "" }] as BlockKind[];
    const word = () => "aabbc d".slice(rnd(4), 3 + rnd(5));
    let id = 0;
    const make = () => block(`b${id++}`, word() + word(), kinds[rnd(kinds.length)], 0, rnd(4) === 0 ? { bold: true } : {});
    for (let round = 0; round < 3000; round++) {
      const was = Array.from({ length: 1 + rnd(7) }, make);
      const mine = was[rnd(was.length)]!;
      const text = mine.spans.map((s) => s.text).join("");
      const offset = rnd(text.length + 1);
      const now = was.flatMap((b) => {
        if (b === mine) return [b];
        const what = rnd(6);
        if (what === 0) return [];
        if (what === 1) return [{ ...make(), id: b.id }];
        if (what === 2) return [b, make()];
        return [b];
      });
      if (rnd(3) === 0) now.splice(rnd(now.length + 1), 0, make());
      if (rnd(3) === 0) {
        // One of the others is moved.
        const from = rnd(now.length);
        if (now[from] !== mine) now.splice(rnd(now.length), 0, ...now.splice(from, 1));
      }
      const got = change(was, mine.id, offset, now);
      expect([round, got.block, got.offset]).toEqual([round, mine.id, offset]);
    }
  });
});
