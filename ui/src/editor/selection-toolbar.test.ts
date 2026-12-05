// SPDX-License-Identifier: AGPL-3.0-or-later

// What the toolbar over a selection reads and does (`selection-toolbar.ts`); browser tests
// (e2e/format-toolbar.spec.ts) show it with a mouse, the keyboard and touch.

import { EditorState, NodeSelection, TextSelection } from "prosemirror-state";
import { describe, expect, it } from "vitest";

import type { BlockKind } from "../core/types";
import { attrsOf } from "./convert";
import { FORMATS, formattable, markActive, selectedKind, turnInto } from "./selection-toolbar";
import { blockType, schema } from "./schema";

function doc(...blocks: [BlockKind, string, string[]?][]) {
  return schema.nodes.doc!.create(
    null,
    blocks.map(([kind, text, marks]) =>
      blockType.create({ id: null, kind, indent: 0 }, text ? schema.text(text, (marks ?? []).map((m) => schema.marks[m]!.create())) : []),
    ),
  );
}

const P: BlockKind = { type: "paragraph" };

function state(d: ReturnType<typeof doc>, from: number, to: number) {
  return EditorState.create({ doc: d, selection: TextSelection.create(d, from, to) });
}

describe("the selection toolbar", () => {
  it("shows for selected text, not for an empty selection, a code block or a whole block", () => {
    const d = doc([P, "hello"], [{ type: "code", language: "" }, "let a"], [{ type: "divider" }, ""]);
    expect(formattable(state(d, 1, 4))).toBe(true);
    expect(formattable(state(d, 2, 2))).toBe(false);
    expect(formattable(state(d, 9, 12))).toBe(false);
    expect(formattable(EditorState.create({ doc: d, selection: NodeSelection.create(d, 0) }))).toBe(false);
  });

  it("shows a format as on only when all the selected text has it", () => {
    const d = schema.nodes.doc!.create(null, [
      blockType.create({ id: null, kind: P, indent: 0 }, [schema.text("bold", [schema.marks.bold!.create()]), schema.text(" plain")]),
    ]);
    const bold = FORMATS.find((f) => f.name === "Bold")!.mark!;
    expect(markActive(state(d, 1, 5), bold)).toBe(true);
    expect(markActive(state(d, 1, 8), bold)).toBe(false);
    // And toggling a part-bold selection makes it all bold.
    const s = state(d, 1, 8);
    let next = s;
    FORMATS.find((f) => f.name === "Bold")!.run(s, (tr) => (next = s.apply(tr)));
    expect(markActive(next, bold)).toBe(true);
  });

  it("names what the selected blocks are, and turns them into another kind keeping their text", () => {
    const d = doc([{ type: "heading", level: "h2" }, "Title"], [P, "body"]);
    expect(selectedKind(state(d, 1, 3))?.label).toBe("Heading 2");
    expect(selectedKind(state(d, 1, 10))).toBeNull();
    const s = state(d, 1, 10);
    let next = s;
    turnInto({ type: "todo", checked: true })(s, (tr) => (next = s.apply(tr)));
    const kinds: BlockKind[] = [];
    next.doc.forEach((n) => kinds.push(attrsOf(n).kind));
    expect(kinds).toEqual([
      { type: "todo", checked: false },
      { type: "todo", checked: false },
    ]);
    expect(next.doc.textContent).toBe("Titlebody");
  });
});
