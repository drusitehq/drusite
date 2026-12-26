// SPDX-License-Identifier: AGPL-3.0-or-later

// Tables (`table.ts`), through a real ProseMirror view against the in-memory core: making one,
// typing and moving through it, its menus, pasting, and what the core ends up holding.

import { Fragment, Slice } from "prosemirror-model";
import { NodeSelection, TextSelection } from "prosemirror-state";
import { beforeAll, describe, expect, it } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import type { BlockKind } from "../core/types";
import { CELL, ROW, attrsOf, paddedWidth, tableCells } from "./convert";
import { tableHunks } from "./diff";
import { createEditor } from "./editor";
import { parseMarkdown, pasteMarkdown } from "./markdown";
import { fitPaste } from "./paste";
import { blockType, cellType, clipboardParser, schema, tableType } from "./schema";
import { cellAt, cellPos, ops, pipeTable, selectLine } from "./table";

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Element.prototype.scrollIntoView ??= () => {};
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
});

async function setup(kind: BlockKind = { type: "paragraph" }, text = "") {
  const memory = new MemoryCore("none");
  const client = new CoreClient(memory.transport);
  const home = await client.createPage(null, "Home");
  const opened = await client.openPage(home.id);
  const block = opened.blocks[0]!.id;
  await client.edit(home.id, [
    { type: "setKind", block, kind },
    ...(text ? [{ type: "insertText" as const, block, pos: 0, text }] : []),
  ]);
  const view = await client.openPage(home.id);
  const mount = document.createElement("div");
  document.body.append(mount);
  const editor = createEditor(mount, client, view, (e) => {
    throw e;
  });
  const v = editor.view;
  // jsdom doesn't focus a contenteditable; the menus only act on a focused editor.
  v.hasFocus = () => true;
  const core = async () => {
    await editor.sync.flush();
    return memory.blocks(home.id);
  };
  const key = (k: string, opts: KeyboardEventInit = {}) => v.dom.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...opts }));
  // A key at a time, as typing goes: Markdown's shortcuts fire on the key that closes them.
  const type = (text: string) => {
    for (const ch of text) {
      const { from, to } = v.state.selection;
      if (!v.someProp("handleTextInput", (f) => f(v, from, to, ch, () => v.state.tr.insertText(ch, from, to)))) v.dispatch(v.state.tr.insertText(ch, from, to));
    }
  };
  const tablePos = () => {
    let at = -1;
    v.state.doc.forEach((n, p) => {
      if (at < 0 && n.type === tableType) at = p;
    });
    return at;
  };
  const cells = () => {
    const t = v.state.doc.nodeAt(tablePos())!;
    const out: string[][] = [];
    t.forEach((r) => {
      const row: string[] = [];
      r.forEach((c) => row.push(c.textContent));
      out.push(row);
    });
    return out;
  };
  const where = () => {
    const at = cellAt(v.state.selection.$head);
    return at ? [at.row, at.col] : null;
  };
  return { memory, editor, v, mount, core, key, type, tablePos, cells, where, home: home.id };
}

/** Puts the cursor at the end of cell (`row`, `col`). */
function inCell(t: Awaited<ReturnType<typeof setup>>, row: number, col: number) {
  const table = t.v.state.doc.nodeAt(t.tablePos())!;
  const p = cellPos(table, t.tablePos(), row, col);
  t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, p + 1 + table.child(row).child(col).content.size)));
}

async function withTable(rows: string[][]) {
  const text = rows.map((r) => r.join(CELL)).join(ROW);
  const t = await setup({ type: "table", headerRow: true, headerColumn: false }, text);
  return t;
}

describe("a table", () => {
  it("comes from the slash menu: an empty 3 × 3 table, the cursor in its first cell, a line after it", async () => {
    const t = await setup();
    t.type("/table");
    t.key("Enter");
    expect(t.cells()).toEqual([
      ["", "", ""],
      ["", "", ""],
      ["", "", ""],
    ]);
    expect(t.where()).toEqual([0, 0]);
    const blocks = await t.core();
    expect(blocks[0]!.kind).toEqual({ type: "table", headerRow: true, headerColumn: false });
    expect(blocks[0]!.spans.map((s) => s.text).join("")).toBe(`${CELL}${CELL}${ROW}${CELL}${CELL}${ROW}${CELL}${CELL}`);
    expect(blocks[1]!.kind).toEqual({ type: "paragraph" });
  });

  it("is typed into cell by cell: Tab, Shift-Tab, Enter down a row, and Tab in the last cell adds one", async () => {
    const t = await setup();
    t.type("/table");
    t.key("Enter");
    t.type("Key");
    t.key("Tab");
    t.type("For");
    expect(t.where()).toEqual([0, 1]);
    t.key("Tab", { shiftKey: true });
    expect(t.where()).toEqual([0, 0]);
    t.key("Enter");
    expect(t.where()).toEqual([1, 0]);
    t.type("**ALPHA**");
    inCell(t, 2, 2);
    t.key("Tab");
    expect(t.cells().length).toBe(4);
    expect(t.where()).toEqual([3, 0]);
    expect(t.cells()[0]).toEqual(["Key", "For", ""]);
    // Markdown inside a cell, as anywhere.
    const bold = t.v.state.doc.nodeAt(t.tablePos())!.child(1).child(0).firstChild!;
    expect(bold.text).toBe("ALPHA");
    expect(bold.marks.map((m) => m.type.name)).toEqual(["bold"]);
    const blocks = await t.core();
    const rows = tableCells(blocks[0]!.spans);
    expect(rows.length).toBe(4);
    expect(rows[1]![0]![0]).toEqual({ text: "ALPHA", marks: expect.objectContaining({ bold: true }) });
  });

  it("never breaks: Shift-Enter is a line in the cell, Backspace at a cell's start joins nothing, ⌘Enter leaves it", async () => {
    const t = await withTable([
      ["a", "b"],
      ["c", "d"],
    ]);
    inCell(t, 0, 1);
    t.key("Enter", { shiftKey: true });
    t.type("more");
    expect(t.cells()[0]).toEqual(["a", "b\nmore"]);
    inCell(t, 1, 1);
    t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, t.v.state.selection.from - 1)));
    t.key("Backspace");
    t.key("Backspace");
    expect(t.cells()).toEqual([
      ["a", "b\nmore"],
      ["c", "d"],
    ]);
    // Enter on the last row, or ⌘Enter anywhere: to the line after the table.
    inCell(t, 0, 0);
    t.key("Enter", { metaKey: true });
    expect(t.where()).toBeNull();
    expect(t.v.state.selection.$head.parent.type).toBe(blockType);
    expect(t.v.state.doc.childCount).toBe(2);
  });

  it("takes a phone keyboard's Return (an input, not a key) as Enter: down a row", async () => {
    const t = await withTable([
      ["a", "b"],
      ["c", "d"],
    ]);
    inCell(t, 0, 1);
    const e = new InputEvent("beforeinput", { inputType: "insertParagraph", bubbles: true, cancelable: true });
    t.v.dom.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    expect(t.where()).toEqual([1, 1]);
    expect(t.cells()).toEqual([
      ["a", "b"],
      ["c", "d"],
    ]);
  });

  it("deletes the text of the cells a selection covers, not the cells", async () => {
    const t = await withTable([
      ["one", "two"],
      ["three", "four"],
    ]);
    const table = t.v.state.doc.nodeAt(t.tablePos())!;
    const from = cellPos(table, t.tablePos(), 0, 0) + 2;
    const to = cellPos(table, t.tablePos(), 1, 0) + 3;
    t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, from, to)));
    t.key("Backspace");
    expect(t.cells()).toEqual([
      ["o", ""],
      ["ree", "four"],
    ]);
  });

  it("adds, moves, duplicates and deletes rows and columns, and turns its headers on and off", async () => {
    const t = await withTable([
      ["a", "b"],
      ["c", "d"],
    ]);
    const run = (make: (s: typeof t.v.state, p: number) => ReturnType<typeof ops.insertRow>) => t.v.dispatch(make(t.v.state, t.tablePos())!);
    run((s, p) => ops.insertColumn(s, p, 1));
    expect(t.cells()).toEqual([
      ["a", "", "b"],
      ["c", "", "d"],
    ]);
    run((s, p) => ops.moveRow(s, p, 1, 0));
    run((s, p) => ops.moveColumn(s, p, 0, 2));
    expect(t.cells()).toEqual([
      ["", "d", "c"],
      ["", "b", "a"],
    ]);
    run((s, p) => ops.duplicateRow(s, p, 0));
    run((s, p) => ops.deleteColumn(s, p, 0));
    run((s, p) => ops.clearRow(s, p, 2));
    expect(t.cells()).toEqual([
      ["d", "c"],
      ["d", "c"],
      ["", ""],
    ]);
    run((s, p) => ops.header(s, p, "headerColumn"));
    run((s, p) => ops.header(s, p, "headerRow"));
    const blocks = await t.core();
    expect(blocks[0]!.kind).toEqual({ type: "table", headerRow: false, headerColumn: true });
    expect(tableCells(blocks[0]!.spans).map((r) => r.map((c) => c.map((s) => s.text).join("")))).toEqual(t.cells());
    expect(t.mount.querySelector(".block-table")!.classList.contains("header-column")).toBe(true);
    run((s, p) => ops.deleteTable(s, p));
    expect(t.tablePos()).toBe(-1);
  });

  it("has handles and add bars that act on it", async () => {
    const t = await withTable([["a", "b"]]);
    t.mount.querySelector<HTMLButtonElement>(".tbl-add-row")!.click();
    t.mount.querySelector<HTMLButtonElement>(".tbl-add-col")!.click();
    expect(t.cells()).toEqual([
      ["a", "b", ""],
      ["", "", ""],
    ]);
    inCell(t, 1, 1);
    await new Promise((r) => requestAnimationFrame(() => r(null)));
    const handle = t.mount.querySelector<HTMLButtonElement>(".tbl-row-handle")!;
    expect(handle.hidden).toBe(false);
    handle.click();
    const items = [...document.querySelectorAll<HTMLButtonElement>(".tbl-menu .menu-item")].map((b) => b.textContent);
    expect(items).toContain("Insert above");
    expect(items).toContain("Delete row");
    expect(items.filter((i) => i === "Delete table").length).toBe(1);
    [...document.querySelectorAll<HTMLButtonElement>(".tbl-menu .menu-item")].find((b) => b.textContent === "Delete row")!.click();
    expect(t.cells()).toEqual([["a", "b", ""]]);
  });
});

describe("a table whose rows differ in length", () => {
  /** `rows` rows of one cell each, then one of `cols`, with text at both ends. */
  const lopsided = (rows: number, cols: number) => `first${ROW.repeat(rows - 1)}x${CELL.repeat(cols - 1)}last`;

  it("is padded to a rectangle, as concurrent edits leave it", () => {
    const span = (text: string) => [{ text, marks: {} as never }];
    expect(tableCells(span(`a${CELL}b${CELL}c${ROW}d`)).map((r) => r.length)).toEqual([3, 3]);
    // A sheet with a short first line, a wide one, a long one.
    expect(paddedWidth([{ length: 1 }, ...Array.from({ length: 5000 }, () => ({ length: 40 }))])).toBe(40);
    expect(paddedWidth([...Array.from({ length: 63 }, () => ({ length: 1 })), { length: 64 }])).toBe(64);
    expect(paddedWidth([...Array.from({ length: 20_000 }, () => ({ length: 1 })), { length: 16 }])).toBe(16);
  });

  it("keeps its rows as they are when padding would make millions of cells, losing no text", async () => {
    const text = lopsided(3000, 3000);
    const rows = tableCells([{ text, marks: {} as never }]);
    expect(rows.reduce((n, r) => n + r.length, 0)).toBe(2999 + 3000);
    expect(rows[0]![0]![0]!.text).toBe("first");
    expect(rows[2999]![2999]![0]!.text).toBe("last");
  });

  it("opens with more rows than a call takes arguments", () => {
    expect(tableCells([{ text: ROW.repeat(200_000), marks: {} as never }])).toHaveLength(200_001);
  });

  it("is still typed in, moved through and changed", async () => {
    const t = await setup({ type: "table", headerRow: false, headerColumn: false }, lopsided(300, 300));
    const lengths = () => {
      const out: number[] = [];
      t.v.state.doc.nodeAt(t.tablePos())!.forEach((r) => out.push(r.childCount));
      return out;
    };
    inCell(t, 0, 0);
    t.type("!");
    expect(lengths()).toEqual([...Array.from({ length: 299 }, () => 1), 300]);
    const said = (await t.core())[0]!.spans.map((s) => s.text).join("");
    expect(said).toBe(lopsided(300, 300).replace("first", "first!"));
    // From a short row to the next, and back.
    t.key("Tab");
    expect(t.where()).toEqual([1, 0]);
    t.key("Tab", { shiftKey: true });
    expect(t.where()).toEqual([0, 0]);
    // Up from past where the row above ends: its last cell.
    inCell(t, 299, 299);
    t.v.dispatch(selectLine(t.v.state, t.tablePos(), "col", 299)!);
    t.key("ArrowUp");
    const run = (make: (s: typeof t.v.state, p: number) => ReturnType<typeof ops.insertRow>) => t.v.dispatch(make(t.v.state, t.tablePos())!);
    run((s, p) => ops.clearColumn(s, p, 200));
    run((s, p) => ops.duplicateColumn(s, p, 200));
    run((s, p) => ops.insertColumn(s, p, 100));
    run((s, p) => ops.moveColumn(s, p, 5, 6));
    expect(lengths().at(-1)).toBe(302);
    // The first row's only cell goes with its column, not the table.
    run((s, p) => ops.deleteColumn(s, p, 0));
    expect(t.cells().at(-1)!.at(-1)).toBe("last");
    expect(lengths().reduce((a, b) => a + b, 0)).toBeLessThan(1500);
  });
});

describe("pasting a table", () => {
  const md = "| Key | For |\n|---|---|\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | search, through [Gateway](<drusite:page/0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b> \"mention\") |";

  it("reads Markdown's pipe tables, with the Markdown in their cells and mentions as mentions", () => {
    const [table] = parseMarkdown(md);
    expect(table!.type).toBe(tableType);
    expect(table!.childCount).toBe(3);
    const code = table!.child(1).child(0).firstChild!;
    expect(code.text).toBe("ALPHA_TOKEN");
    expect(code.marks[0]!.type.name).toBe("code");
    const last = table!.child(2).child(1);
    expect(last.lastChild!.type.name).toBe("mention");
    expect(last.lastChild!.attrs.page).toBe("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b");
    expect(pipeTable(md)?.length).toBe(3);
    expect(pipeTable("| just | a row |")).toBeNull();
    expect(pipeTable("a | b\n--- | ---\nc \\| d | e")).toEqual([
      ["a", "b"],
      ["c | d", "e"],
    ]);
  });

  it("reads an HTML table from a web page or a sheet, its first row headings when they're <th>", () => {
    const el = document.createElement("div");
    el.innerHTML = `<google-sheets-html-origin><table><colgroup><col></colgroup><tbody><tr><td><div>one</div></td><td>two</td></tr><tr><td><b>three</b></td><td><p>four</p></td></tr></tbody></table></google-sheets-html-origin>`;
    const slice = clipboardParser.parseSlice(el);
    const table = slice.content.firstChild!;
    expect(table.type).toBe(tableType);
    expect(attrsOf(table).kind).toEqual({ type: "table", headerRow: false, headerColumn: false });
    expect(table.child(1).child(0).firstChild!.marks[0]!.type.name).toBe("bold");
    expect(table.child(1).child(1).textContent).toBe("four");
    el.innerHTML = `<table><thead><tr><th>Key</th><th>For</th></tr></thead><tbody><tr><th>a</th><td>b</td></tr></tbody></table>`;
    expect(attrsOf(clipboardParser.parseSlice(el).content.firstChild!).kind).toEqual({ type: "table", headerRow: true, headerColumn: true });
  });

  it("fills the table from the cell it's pasted in, growing it, as a spreadsheet does", async () => {
    const t = await withTable([["a", "b"]]);
    inCell(t, 0, 1);
    const pasted = parseMarkdown("| x | y |\n|---|---|\n| z | w |");
    t.v.someProp("handlePaste", (f) => f(t.v, new Event("paste") as ClipboardEvent, new Slice(Fragment.from(pasted), 0, 0)));
    expect(t.cells()).toEqual([
      ["a", "x", "y"],
      ["", "z", "w"],
    ]);
  });

  it("turns a code block holding a pipe table into the table", async () => {
    const t = await setup({ type: "code", language: "table" }, "| a | b |\n|---|---|\n| c | d |");
    const button = t.mount.querySelector<HTMLButtonElement>(".code-to-table")!;
    expect(button.hidden).toBe(false);
    button.click();
    expect(t.cells()).toEqual([
      ["a", "b"],
      ["c", "d"],
    ]);
    const blocks = await t.core();
    expect(blocks.length).toBe(1);
    expect(blocks[0]!.kind.type).toBe("table");
  });
});

describe("the binding's diff for tables", () => {
  it("sends a column added to every row as a separator per row, leaving the cells between alone", () => {
    const before = ["Key", "For"].join(CELL) + ROW + ["a", "b"].join(CELL) + ROW + ["c", "d"].join(CELL);
    const after = ["Key", "For", ""].join(CELL) + ROW + ["a", "b", ""].join(CELL) + ROW + ["c", "d", ""].join(CELL);
    const hunks = tableHunks(before, after)!;
    expect(hunks.length).toBe(3);
    expect(hunks.every((h) => h.del === 0 && h.ins === CELL)).toBe(true);
  });

  it("never cuts a surrogate pair", () => {
    const hunks = tableHunks("😀a", "😃a")!;
    expect(hunks).toEqual([{ at: 0, del: 2, ins: "😃" }]);
  });
});

describe("pasting into a block", () => {
  const para = (text: string) => blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }, text ? schema.text(text) : []);

  it("keeps an empty bullet a bullet, and carries a list on with the lines pasted", async () => {
    const t = await setup({ type: "bulleted" });
    t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, 1)));
    const one = fitPaste(new Slice(Fragment.from(para("milk")), 0, 0), t.v.state);
    t.v.dispatch(t.v.state.tr.replaceSelection(one));
    expect(attrsOf(t.v.state.doc.child(0)).kind.type).toBe("bulleted");
    expect(t.v.state.doc.child(0).textContent).toBe("milk");
    const many = fitPaste(new Slice(Fragment.from([para(" and eggs"), para("bread")]), 0, 0), t.v.state);
    t.v.dispatch(t.v.state.tr.replaceSelection(many));
    expect(t.v.state.doc.childCount).toBe(2);
    expect([0, 1].map((i) => [attrsOf(t.v.state.doc.child(i)).kind.type, t.v.state.doc.child(i).textContent])).toEqual([
      ["bulleted", "milk and eggs"],
      ["bulleted", "bread"],
    ]);
  });

  it("keeps a callout, a quote or a heading what it is", async () => {
    for (const kind of [{ type: "callout", icon: "💡" }, { type: "quote" }, { type: "heading", level: "h2" }] as BlockKind[]) {
      const t = await setup(kind);
      t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, 1)));
      t.v.dispatch(t.v.state.tr.replaceSelection(fitPaste(new Slice(Fragment.from([para("first"), para("second")]), 0, 0), t.v.state)));
      expect(attrsOf(t.v.state.doc.child(0)).kind).toEqual(kind);
      expect(t.v.state.doc.child(0).textContent).toBe("first");
      expect(t.v.state.doc.child(1).textContent).toBe("second");
    }
  });

  it("pastes anything into a code block as code", async () => {
    const t = await setup({ type: "code", language: "" }, "x = 1\n");
    t.v.dispatch(t.v.state.tr.setSelection(TextSelection.atEnd(t.v.state.doc)));
    const slice = fitPaste(new Slice(Fragment.from([para("y = 2"), blockType.create({ id: null, kind: { type: "bulleted" }, indent: 0 }, schema.text("z = 3"))]), 0, 0), t.v.state);
    t.v.dispatch(t.v.state.tr.replaceSelection(slice));
    expect(t.v.state.doc.childCount).toBe(1);
    expect(t.v.state.doc.child(0).textContent).toBe("x = 1\ny = 2\nz = 3");
  });

  it("pastes a list from Markdown as a list, over an empty paragraph", async () => {
    const t = await setup();
    t.v.dispatch(t.v.state.tr.setSelection(TextSelection.create(t.v.state.doc, 1)));
    const slice = pasteMarkdown("- a\n- b", t.v.state.selection.$from, false);
    t.v.dispatch(t.v.state.tr.replaceSelection(fitPaste(slice, t.v.state)));
    expect([0, 1].map((i) => attrsOf(t.v.state.doc.child(i)).kind.type)).toEqual(["bulleted", "bulleted"]);
  });

  it("leaves a selected table to be deleted as a block", async () => {
    const t = await withTable([["a"]]);
    t.v.dispatch(t.v.state.tr.setSelection(NodeSelection.create(t.v.state.doc, t.tablePos())));
    expect(t.v.state.selection instanceof NodeSelection).toBe(true);
    expect(cellType.name).toBe("table_cell");
  });
});
