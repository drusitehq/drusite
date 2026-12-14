// SPDX-License-Identifier: AGPL-3.0-or-later

// Blocks as blocks (handle.ts, blockops.ts, columns.ts, formula.ts): every change the block menu,
// a drag or a key makes reaches the core as the same page, and reads back the same.

import { TextSelection } from "prosemirror-state";
import { beforeAll, describe, expect, it } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import type { Block, BlockKind, Edit } from "../core/types";
import { deleteUnits, duplicateUnits, moveUnits, stepUnits, styleUnits, unitAt, unitsAt } from "./blockops";
import { editCaption } from "./caption";
import { deleteColumn, sideBySide, unwrapColumns, wrapInColumns } from "./columns";
import { docNode, marksFromCore, unitsOfNode } from "./convert";
import { type Editor, createEditor } from "./editor";
import { linkedBlock, linkedPage } from "./links";
import { blockType, columnType, columnsType, formulaType } from "./schema";
import { allItems } from "./tree";

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
});

async function setup(texts: string[]) {
  const memory = new MemoryCore();
  const client = new CoreClient(memory.transport);
  const page = await client.createPage(null, "Test");
  let view = await client.openPage(page.id);
  let last = view.blocks[0]!.id;
  await client.edit(page.id, [{ type: "insertText", block: last, pos: 0, text: texts[0]! }]);
  for (const t of texts.slice(1)) {
    const out = await client.edit(page.id, [{ type: "insertBlock", after: last, kind: { type: "paragraph" } }]);
    last = out.created[0]!;
    await client.edit(page.id, [{ type: "insertText", block: last, pos: 0, text: t }]);
  }
  view = await client.openPage(page.id);
  const mount = document.createElement("div");
  document.body.append(mount);
  const sent: Edit[][] = [];
  const recording = new CoreClient({
    call: (command) => {
      if (command.type === "edit") sent.push(command.edits);
      return memory.transport.call(command);
    },
    subscribe: memory.transport.subscribe,
  });
  const editor = createEditor(mount, recording, view, (e) => {
    throw e;
  });
  return { memory, client, editor, page: page.id, sent };
}

type T = Awaited<ReturnType<typeof setup>>;

/** The page as the editor shows it, as the core's flat list: kind, indent, text, marks, style. */
function shown(editor: Editor) {
  return allItems(editor.view.state.doc).map((item) => {
    const u = unitsOfNode(item.node);
    return { id: item.id, kind: item.kind, indent: item.indent, text: u.text, marks: u.marks.map((m) => JSON.stringify([...m].sort())), style: item.style ?? null };
  });
}

function core(t: T) {
  return t.memory.blocks(t.page).map((b: Block) => {
    let text = "";
    const marks: string[] = [];
    for (const s of b.spans) {
      text += s.text;
      for (let i = 0; i < s.text.length; i++) marks.push(JSON.stringify([...marksFromCore(s.marks)].sort()));
    }
    return { id: b.id, kind: b.kind, indent: b.indent, text, marks, style: b.style ?? null };
  });
}

async function agree(t: T) {
  await t.editor.sync.flush();
  expect(shown(t.editor)).toEqual(core(t));
  // Read back from the core, the editor shows the same document.
  const again = docNode(t.memory.blocks(t.page));
  expect(again.toJSON()).toEqual(t.editor.view.state.doc.toJSON());
}

/** Where the `i`th top-level node starts. */
function top(t: T, i: number): number {
  let pos = 0;
  for (let k = 0; k < i; k++) pos += t.editor.view.state.doc.child(k).nodeSize;
  return pos;
}

function run(t: T, fn: (tr: ReturnType<T["editor"]["view"]["state"]["tr"]["setMeta"]>) => void) {
  const tr = t.editor.view.state.tr;
  fn(tr);
  t.editor.view.dispatch(tr);
}

const kinds = (t: T) => core(t).map((b) => `${b.kind.type}:${b.indent}:${b.text}`);

describe("columns", () => {
  it("a block put in two columns reaches the core as column blocks holding it, one deeper", async () => {
    const t = await setup(["a", "b", "c"]);
    const at = top(t, 1);
    run(t, (tr) => wrapInColumns(tr, at, at + t.editor.view.state.doc.child(1).nodeSize, 2));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "column:0:", "paragraph:1:b", "column:0:", "paragraph:1:", "paragraph:0:c"]);
  });

  it("typing, Enter and Tab in a column stay in it", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 1), top(t, 2), 2));
    await t.editor.sync.flush();
    // The cursor at the end of the second column's line.
    const row = top(t, 1);
    const rowNode = t.editor.view.state.doc.nodeAt(row)!;
    const second = row + 1 + rowNode.child(0).nodeSize;
    const v = t.editor.view;
    v.dispatch(v.state.tr.setSelection(TextSelection.create(v.state.doc, second + 2)));
    v.dispatch(v.state.tr.insertText("right"));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "column:0:", "paragraph:1:b", "column:0:", "paragraph:1:right"]);
  });

  it("blocks move into a column and out of it", async () => {
    const t = await setup(["a", "b", "c"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 1), top(t, 2), 2));
    await t.editor.sync.flush();
    // "c" into the second column, before its empty line.
    const doc = t.editor.view.state.doc;
    const row = top(t, 1);
    const secondCol = row + 1 + doc.nodeAt(row)!.child(0).nodeSize;
    run(t, (tr) => moveUnits(tr, unitsAt(tr.doc, [top(t, 2)]), secondCol + 1, 0));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "column:0:", "paragraph:1:b", "column:0:", "paragraph:1:c", "paragraph:1:"]);
    // And "b" back out, to the top of the page.
    run(t, (tr) => moveUnits(tr, unitsAt(tr.doc, [row + 2]), 0, 0));
    await agree(t);
    expect(kinds(t)[0]).toBe("paragraph:0:b");
  });

  it("a block moved out of a column takes the column with it; a row left with one goes back to the page", async () => {
    const t = await setup(["a", "b", "c"]);
    // b and c side by side, each in a column of its own, under a.
    run(t, (tr) => {
      const [b, c] = [tr.doc.child(1), tr.doc.child(2)];
      tr.replaceWith(top(t, 1), tr.doc.content.size, sideBySide([[b], [c]], 0));
    });
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "column:0:", "paragraph:1:b", "column:0:", "paragraph:1:c"]);
    run(t, (tr) => moveUnits(tr, unitsAt(tr.doc, [top(t, 1) + 2]), 0, 0));
    await agree(t);
    // "b" went to the top; its column went, and the row with it: no blank line, no hairline.
    expect(kinds(t)).toEqual(["paragraph:0:b", "paragraph:0:a", "paragraph:0:c"]);
  });

  it("a block deleted from a column of three takes its column; the other two stay", async () => {
    const t = await setup(["a", "b", "c"]);
    run(t, (tr) => {
      const [a, b, c] = [tr.doc.child(0), tr.doc.child(1), tr.doc.child(2)];
      tr.replaceWith(0, tr.doc.content.size, sideBySide([[a], [b], [c]], 0));
    });
    await agree(t);
    const second = 1 + t.editor.view.state.doc.child(0).child(0).nodeSize;
    run(t, (tr) => deleteUnits(tr, unitsAt(tr.doc, [second + 1])));
    await agree(t);
    expect(kinds(t)).toEqual(["column:0:", "paragraph:1:a", "column:0:", "paragraph:1:c"]);
  });

  it("an added column (empty on purpose) gets a line to write in", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 1), top(t, 2), 2));
    await agree(t);
    const row = t.editor.view.state.doc.child(1);
    expect(row.type).toBe(columnsType);
    expect(row.child(1).childCount).toBe(1);
    expect(row.child(1).child(0).type).toBe(blockType);
  });

  it("taking a column away from two leaves the other's blocks in the page", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 1), top(t, 2), 2));
    await t.editor.sync.flush();
    run(t, (tr) => deleteColumn(tr, top(t, 1) + 1));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:"]);
  });

  it("unstacking puts every column's blocks in the page, in order", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 0), top(t, 2), 3));
    await t.editor.sync.flush();
    run(t, (tr) => unwrapColumns(tr, 0));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:b", "paragraph:0:", "paragraph:0:"]);
  });

  it("a block after a row of columns can't go deeper than the row (it would land in its last column)", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => wrapInColumns(tr, top(t, 0), top(t, 1), 2));
    await t.editor.sync.flush();
    run(t, (tr) => tr.setNodeAttribute(top(t, 1), "indent", 1));
    await agree(t);
    expect(kinds(t).at(-1)).toBe("paragraph:0:b");
  });

  it("a column's width reaches the core", async () => {
    const t = await setup(["a"]);
    run(t, (tr) => wrapInColumns(tr, 0, top(t, 1), 2));
    await t.editor.sync.flush();
    run(t, (tr) => tr.setNodeAttribute(1, "kind", { type: "column", width: 70 } satisfies BlockKind));
    await agree(t);
    expect(core(t)[0]!.kind).toEqual({ type: "column", width: 70 });
  });
});

describe("whole blocks", () => {
  it("a block moves with the blocks nested under it, a step at a time", async () => {
    const t = await setup(["a", "b", "child", "c"]);
    run(t, (tr) => tr.setNodeAttribute(top(t, 2), "indent", 1));
    await t.editor.sync.flush();
    run(t, (tr) => stepUnits(tr, [unitAt(tr.doc, top(t, 1))!], 1));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:c", "paragraph:0:b", "paragraph:1:child"]);
    run(t, (tr) => stepUnits(tr, [unitAt(tr.doc, top(t, 2))!], -1));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:b", "paragraph:1:child", "paragraph:0:c"]);
  });

  it("a duplicate is new blocks, below", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => duplicateUnits(tr, [unitAt(tr.doc, 0)!]));
    await agree(t);
    const ids = core(t).map((b) => b.id);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:a", "paragraph:0:b"]);
    expect(new Set(ids).size).toBe(3);
  });

  it("deleting several blocks at once", async () => {
    const t = await setup(["a", "b", "c", "d"]);
    run(t, (tr) => deleteUnits(tr, unitsAt(tr.doc, [top(t, 1), top(t, 3)])));
    await agree(t);
    expect(kinds(t)).toEqual(["paragraph:0:a", "paragraph:0:c"]);
  });

  it("colours and direction reach the core, and go again", async () => {
    const t = await setup(["a", "b"]);
    run(t, (tr) => styleUnits(tr, [unitAt(tr.doc, 0)!], "background", "blue"));
    run(t, (tr) => styleUnits(tr, [unitAt(tr.doc, 0)!], "color", "red"));
    run(t, (tr) => styleUnits(tr, [unitAt(tr.doc, top(t, 1))!], "dir", "rtl"));
    await agree(t);
    expect(core(t)[0]!.style).toEqual({ color: "red", background: "blue" });
    expect(core(t)[1]!.style).toEqual({ dir: "rtl" });
    run(t, (tr) => styleUnits(tr, [unitAt(tr.doc, 0)!], "background", null));
    await agree(t);
    expect(core(t)[0]!.style).toEqual({ color: "red" });
    const styleEdits = t.sent.flat().filter((e) => e.type === "setColor" || e.type === "setBackground" || e.type === "setDirection");
    expect(styleEdits.map((e) => e.type)).toEqual(["setBackground", "setColor", "setDirection", "setBackground"]);
  });
});

describe("formulas", () => {
  it("a formula in a line is its LaTeX to the core, with the math mark, and reads back as one", async () => {
    const t = await setup(["area "]);
    run(t, (tr) => tr.insert(6, formulaType.create({ latex: "\\pi r^2" })));
    await agree(t);
    const span = t.memory.blocks(t.page)[0]!.spans.at(-1)!;
    expect(span.text).toBe("\\pi r^2");
    expect(span.marks.math).toBe(true);
  });

  it("`$x^2$` typed makes a formula; an amount stays text", async () => {
    const t = await setup([""]);
    const v = t.editor.view;
    const typeIn = (s: string) => {
      for (const ch of s) {
        const { from, to } = v.state.selection;
        const done = v.someProp("handleTextInput", (f) => f(v, from, to, ch, () => v.state.tr.insertText(ch, from, to)));
        if (!done) v.dispatch(v.state.tr.insertText(ch, from, to));
      }
    };
    v.dispatch(v.state.tr.setSelection(TextSelection.create(v.state.doc, 1)));
    typeIn("costs $5 and $10, and $x^2$");
    await agree(t);
    const block = v.state.doc.firstChild!;
    expect(block.lastChild?.type).toBe(formulaType);
    expect(block.lastChild?.attrs.latex).toBe("x^2");
    expect(block.textContent.startsWith("costs $5 and $10, and ")).toBe(true);
  });

  it("an equation block is its LaTeX as text", async () => {
    const t = await setup(["E = mc^2"]);
    run(t, (tr) => tr.setNodeAttribute(0, "kind", { type: "equation" } satisfies BlockKind));
    await agree(t);
    expect(kinds(t)).toEqual(["equation:0:E = mc^2"]);
  });
});

describe("links to blocks", () => {
  it("name their page and block", () => {
    expect(linkedPage("drusite:page/abc#def")).toBe("abc");
    expect(linkedBlock("drusite:page/abc#def")).toEqual({ page: "abc", block: "def" });
    expect(linkedBlock("drusite:page/abc")).toBeNull();
    expect(linkedPage("drusite:page/abc")).toBe("abc");
  });
});

describe("the column node", () => {
  it("holds blocks only", () => {
    expect(columnType.contentMatch.matchType(blockType)).toBeTruthy();
    expect(columnsType.contentMatch.matchType(columnType)).toBeTruthy();
  });
});

describe("captions", () => {
  it("a code block's caption, written in its line, reaches the core and reads back", async () => {
    const t = await setup(["let x = 1;"]);
    run(t, (tr) => tr.setNodeAttribute(0, "kind", { type: "code", language: "rust", wrap: false } satisfies BlockKind));
    await agree(t);
    const line = t.editor.view.dom.querySelector<HTMLElement>(".block-caption")!;
    expect(line.classList.contains("has-caption")).toBe(false);
    editCaption(t.editor.view, 0);
    const input = line.querySelector("input")!;
    expect(document.activeElement).toBe(input);
    input.value = "  The   answer ";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await agree(t);
    expect(t.memory.blocks(t.page)[0]!.kind).toEqual({ type: "code", language: "rust", wrap: false, caption: "The answer" });
    expect(line.classList.contains("has-caption")).toBe(true);
    // Emptied, it's gone, and the line hides again.
    input.focus();
    input.value = "";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    await agree(t);
    expect(t.memory.blocks(t.page)[0]!.kind).toEqual({ type: "code", language: "rust", wrap: false });
  });

  it("Escape puts the caption back as it was", async () => {
    const t = await setup(["x"]);
    run(t, (tr) => tr.setNodeAttribute(0, "kind", { type: "code", language: "", caption: "Kept" } satisfies BlockKind));
    await agree(t);
    const input = t.editor.view.dom.querySelector<HTMLInputElement>(".block-caption input")!;
    expect(input.value).toBe("Kept");
    editCaption(t.editor.view, 0);
    input.value = "Changed";
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    input.blur();
    await agree(t);
    expect(input.value).toBe("Kept");
    expect(t.memory.blocks(t.page)[0]!.kind).toMatchObject({ caption: "Kept" });
  });
});
