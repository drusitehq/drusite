// SPDX-License-Identifier: AGPL-3.0-or-later

// The binding end to end: a real ProseMirror view, edited the ways a person edits, against the
// in-memory core. After every action the core's page must match what the editor shows, and
// Enter and Backspace must reach the core as splits and joins, not as copies.

import { TextSelection } from "prosemirror-state";
import { Slice, Fragment } from "prosemirror-model";
import { undo, redo } from "prosemirror-history";
import { toggleMark } from "prosemirror-commands";
import { beforeAll, describe, expect, it, vi } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import type { Block, Edit } from "../core/types";
import { toggleFold } from "./blocks";
import { attrsOf, docNode, marksFromCore, unitsOfNode } from "./convert";
import { type Editor, createEditor } from "./editor";
import { setAutoPair } from "./pairs";
import { schema } from "./schema";

beforeAll(() => {
  // jsdom has no layout; ProseMirror only needs these not to throw.
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
  // jsdom has no ClipboardEvent; ProseMirror's pasteHTML makes one.
  globalThis.ClipboardEvent ??= class extends Event {
    clipboardData = null;
  } as unknown as typeof ClipboardEvent;
});

async function setup(texts: string[] = ["hello world"]) {
  const memory = new MemoryCore();
  const client = new CoreClient(memory.transport);
  const page = await client.createPage(null, "Test");
  let view = await client.openPage(page.id);
  // Seed the page through the core.
  const first = view.blocks[0]!.id;
  const seed: Edit[] = [{ type: "insertText", block: first, pos: 0, text: texts[0]! }];
  const { created } = await client.edit(page.id, seed);
  let last = first;
  for (const t of texts.slice(1)) {
    const out = await client.edit(page.id, [{ type: "insertBlock", after: last, kind: { type: "paragraph" } }]);
    last = out.created[0]!;
    await client.edit(page.id, [{ type: "insertText", block: last, pos: 0, text: t }]);
  }
  expect(created).toEqual([]);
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
  return { memory, editor, page: page.id, sent };
}

/** What the editor shows, as the core's blocks. */
function shown(editor: Editor): Block[] {
  const out: Block[] = [];
  editor.view.state.doc.forEach((node) => {
    const a = attrsOf(node);
    const units = unitsOfNode(node);
    const spans: Block["spans"] = [];
    for (let i = 0; i < units.text.length; ) {
      let j = i + 1;
      while (j < units.text.length && units.marks[j] === units.marks[i]) j++;
      const m = units.marks[i]!;
      spans.push({
        text: units.text.slice(i, j),
        marks: {
          bold: m.has("bold"),
          italic: m.has("italic"),
          underline: m.has("underline"),
          strikethrough: m.has("strikethrough"),
          code: m.has("code"),
          link: (m.get("link") as string | undefined) ?? null,
        },
      });
      i = j;
    }
    out.push({ id: a.id!, kind: a.kind, indent: a.indent, spans });
  });
  return out;
}

/** Normalised for comparing: adjacent spans with the same marks merged. */
function norm(blocks: Block[]) {
  return blocks.map((b) => {
    const units = { text: "", marks: [] as string[] };
    for (const s of b.spans) {
      for (let i = 0; i < s.text.length; i++) units.marks.push(JSON.stringify([...marksFromCore(s.marks)].sort()));
      units.text += s.text;
    }
    return { id: b.id, kind: b.kind, indent: b.indent, ...units };
  });
}

async function agree(t: Awaited<ReturnType<typeof setup>>) {
  await t.editor.sync.flush();
  expect(norm(shown(t.editor))).toEqual(norm(t.memory.blocks(t.page)));
}

function cursorAt(editor: Editor, block: number, offset: number) {
  const { state } = editor.view;
  let pos = 0;
  for (let i = 0; i < block; i++) pos += state.doc.child(i).nodeSize;
  editor.view.dispatch(state.tr.setSelection(TextSelection.create(state.doc, pos + 1 + offset)));
}

function type(editor: Editor, text: string) {
  const { view } = editor;
  const { from, to } = view.state.selection;
  // Through the input-rule path, as a keystroke would go.
  const handled = view.someProp("handleTextInput", (f) => f(view, from, to, text, () => view.state.tr.insertText(text, from, to)));
  if (!handled) view.dispatch(view.state.tr.insertText(text, from, to));
}

function key(editor: Editor, name: string) {
  const handled = editor.view.someProp("handleKeyDown", (f) => f(editor.view, keyEvent(name)));
  if (!handled) throw new Error(`no handler for ${name}`);
}

function keyEvent(name: string): KeyboardEvent {
  const parts = name.split("-");
  const k = parts.pop()!;
  return new KeyboardEvent("keydown", {
    key: k,
    shiftKey: parts.includes("Shift"),
    // jsdom isn't a Mac, so ProseMirror's "Mod" is Ctrl.
    ctrlKey: parts.includes("Mod"),
    altKey: parts.includes("Alt"),
  });
}

describe("the binding", () => {
  it("sends typing as text inserted into the block", async () => {
    const t = await setup(["hello"]);
    cursorAt(t.editor, 0, 5);
    type(t.editor, " world");
    await agree(t);
    expect(t.sent.at(-1)).toEqual([{ type: "insertText", block: expect.any(String), pos: 5, text: " world" }]);
  });

  it("sends Enter as a split and Backspace at the start as a join", async () => {
    const t = await setup(["abcdef"]);
    cursorAt(t.editor, 0, 3);
    key(t.editor, "Enter");
    await agree(t);
    expect(t.sent.at(-1)!.map((e) => e.type)).toEqual(["split"]);
    expect(shown(t.editor).map((b) => b.spans.map((s) => s.text).join(""))).toEqual(["abc", "def"]);
    // The new block has the core's ID, not a temporary one.
    expect(attrsOf(t.editor.view.state.doc.child(1)).id).not.toMatch(/^tmp-/);
    cursorAt(t.editor, 1, 0);
    key(t.editor, "Backspace");
    await agree(t);
    expect(t.sent.at(-1)!.map((e) => e.type)).toEqual(["join"]);
  });

  it("types into a block created a moment ago before its ID is known", async () => {
    const t = await setup(["one"]);
    cursorAt(t.editor, 0, 3);
    key(t.editor, "Enter");
    type(t.editor, "t");
    type(t.editor, "wo");
    key(t.editor, "Enter");
    type(t.editor, "three");
    await agree(t);
    expect(shown(t.editor).map((b) => b.spans.map((s) => s.text).join(""))).toEqual(["one", "two", "three"]);
  });

  it("turns Markdown shortcuts into block kinds", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    for (const ch of "## ") type(t.editor, ch);
    type(t.editor, "Title");
    key(t.editor, "Enter");
    for (const ch of "- ") type(t.editor, ch);
    type(t.editor, "item");
    key(t.editor, "Enter");
    type(t.editor, "next");
    key(t.editor, "Enter");
    key(t.editor, "Enter"); // an empty list item ends the list
    for (const ch of "[] ") type(t.editor, ch);
    type(t.editor, "task");
    await agree(t);
    expect(shown(t.editor).map((b) => b.kind)).toEqual([
      { type: "heading", level: "h2" },
      { type: "bulleted" },
      { type: "bulleted" },
      { type: "todo", checked: false },
    ]);
  });

  it("sends formatting as format edits, and typing at the end of bold text stays bold", async () => {
    const t = await setup(["make this bold"]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 6, 10)));
    toggleMark(schema.marks.bold!)(view.state, view.dispatch);
    await agree(t);
    expect(t.sent.at(-1)).toEqual([
      { type: "format", block: expect.any(String), start: 5, end: 9, mark: { type: "bold" }, on: true },
    ]);
    cursorAt(t.editor, 0, 9);
    type(t.editor, "!");
    await agree(t);
    expect(t.sent.at(-1)!.map((e) => e.type)).toEqual(["insertText"]);
  });

  it("indents with Tab, never more than one level deeper than the block before", async () => {
    const t = await setup(["a", "b", "c"]);
    cursorAt(t.editor, 1, 0);
    key(t.editor, "Tab");
    key(t.editor, "Tab");
    await agree(t);
    expect(shown(t.editor).map((b) => b.indent)).toEqual([0, 1, 0]);
    cursorAt(t.editor, 0, 0);
    key(t.editor, "Tab"); // the first block can't indent
    await agree(t);
    expect(shown(t.editor).map((b) => b.indent)).toEqual([0, 1, 0]);
  });

  it("handles pasting several blocks, cutting across blocks, undo and redo", async () => {
    const t = await setup(["first", "second", "third"]);
    const { view } = t.editor;
    // Paste two paragraphs in the middle of "second".
    cursorAt(t.editor, 1, 3);
    const pasted = docNode([
      { id: "x", kind: { type: "quote" }, indent: 0, spans: [{ text: "P1", marks: marksOf() }] },
      { id: "y", kind: { type: "paragraph" }, indent: 0, spans: [{ text: "P2", marks: marksOf({ italic: true }) }] },
    ]);
    view.dispatch(view.state.tr.replaceSelection(new Slice(Fragment.from(pasted.content), 1, 1)));
    await agree(t);
    // Select from inside "first" to inside "third" and delete.
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 3, view.state.doc.content.size - 3)));
    key(t.editor, "Backspace");
    await agree(t);
    undo(view.state, view.dispatch);
    await agree(t);
    redo(view.state, view.dispatch);
    await agree(t);
    undo(view.state, view.dispatch);
    undo(view.state, view.dispatch);
    await agree(t);
  });

  it("moves a block when ProseMirror moves its node", async () => {
    const t = await setup(["a", "b", "c", "d"]);
    const { view } = t.editor;
    const doc = view.state.doc;
    const b = doc.child(1);
    const bStart = doc.child(0).nodeSize;
    const tr = view.state.tr.delete(bStart, bStart + b.nodeSize);
    tr.insert(tr.doc.content.size, b);
    view.dispatch(tr);
    await agree(t);
    expect(t.sent.at(-1)).toEqual([{ type: "moveBlock", block: attrsOf(b).id, after: expect.any(String) }]);
  });

  it("ticks and unticks a to-do, by clicking its box and with Mod-Enter", async () => {
    const t = await setup(["buy milk"]);
    cursorAt(t.editor, 0, 0);
    type(t.editor, "[");
    type(t.editor, "]");
    type(t.editor, " ");
    await agree(t);
    const box = () => t.editor.view.dom.querySelector<HTMLInputElement>(".todo-box")!;
    const checked = () => (t.memory.blocks(t.page)[0]!.kind as { checked?: boolean }).checked;
    expect(box().checked).toBe(false);
    // A real click, so the browser's own checkbox handling runs too.
    for (const want of [true, false, true, false]) {
      box().dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      await agree(t);
      expect(checked()).toBe(want);
      expect(box().checked).toBe(want);
    }
    for (const want of [true, false]) {
      key(t.editor, "Mod-Enter");
      await agree(t);
      expect(checked()).toBe(want);
      expect(box().checked).toBe(want);
    }
  });

  it("keeps line breaks when the browser edits a block's DOM itself", async () => {
    const t = await setup(["ab"]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(0, "kind", { type: "code", language: "" }));
    cursorAt(t.editor, 0, 1);
    key(t.editor, "Enter");
    expect(view.state.doc.textContent).toBe("a\nb");
    // Typing after a line break, as a browser does it: straight into the DOM, read back later.
    const code = view.dom.querySelector("code")!;
    const text = [...code.childNodes].find((n) => n.nodeType === Node.TEXT_NODE && n.textContent!.includes("b"))!;
    text.textContent += "c";
    (view as unknown as { domObserver: { flush(): void } }).domObserver.flush();
    expect(view.state.doc.textContent).toBe("a\nbc");
    await agree(t);
  });

  it("leaves a code block with Mod-Enter", async () => {
    const t = await setup(["let x"]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(0, "kind", { type: "code", language: "" }));
    cursorAt(t.editor, 0, 5);
    key(t.editor, "Mod-Enter");
    type(t.editor, "after");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind.type, b.text])).toEqual([
      ["code", "let x"],
      ["paragraph", "after"],
    ]);
  });

  it("makes a divider from --- and carries on below it; Backspace there removes it", async () => {
    const t = await setup(["above", ""]);
    cursorAt(t.editor, 1, 0);
    for (const c of "---") type(t.editor, c);
    type(t.editor, "below");
    await agree(t);
    const kinds = () => norm(shown(t.editor)).map((b) => [b.kind.type, b.text]);
    expect(kinds()).toEqual([
      ["paragraph", "above"],
      ["divider", ""],
      ["paragraph", "below"],
    ]);
    // Typing with the cursor on the divider itself also starts a new line.
    cursorAt(t.editor, 1, 0);
    type(t.editor, "x");
    await agree(t);
    expect(kinds()[2]).toEqual(["paragraph", "x"]);
    cursorAt(t.editor, 2, 0);
    key(t.editor, "Backspace");
    await agree(t);
    expect(kinds()).toEqual([
      ["paragraph", "above"],
      ["paragraph", "x"],
      ["paragraph", "below"],
    ]);
  });

  it("puts a new line after a folded toggle's hidden blocks, and moves the cursor out when folding", async () => {
    const t = await setup(["toggle", "child", "after"]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(0, "kind", { type: "toggle" }));
    cursorAt(t.editor, 1, 0);
    key(t.editor, "Tab");
    await agree(t);
    cursorAt(t.editor, 1, 2);
    toggleFold(view, attrsOf(view.state.doc.child(0)).id!);
    expect(view.state.selection.from).toBe(view.state.doc.child(0).nodeSize - 1);
    key(t.editor, "Enter");
    type(t.editor, "new");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind.type, b.indent, b.text])).toEqual([
      ["toggle", 0, "toggle"],
      ["paragraph", 1, "child"],
      ["paragraph", 0, "new"],
      ["paragraph", 0, "after"],
    ]);
  });

  it("turns inline code off with Mod-e at its end", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    key(t.editor, "Mod-e");
    type(t.editor, "code");
    key(t.editor, "Mod-e");
    type(t.editor, " plain");
    await agree(t);
    const [block] = t.memory.blocks(t.page);
    expect(block!.spans.map((s) => [s.text, s.marks.code])).toEqual([
      ["code", true],
      [" plain", false],
    ]);
  });

  it("pastes HTML from other apps as the right kinds of block", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    t.editor.view.pasteHTML(
      "<h5>Small   heading</h5>\n<p>Some\n   wrapped text</p><ol><li>one<ul><li>nested</li></ul></li></ol>" +
        "<blockquote><p>q1</p><p>q2</p></blockquote><ul><li><input type=checkbox checked> done</li></ul><hr><pre>a\n  b</pre>",
    );
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.indent, b.text])).toEqual([
      [{ type: "heading", level: "h3" }, 0, "Small heading"],
      [{ type: "paragraph" }, 0, "Some wrapped text"],
      [{ type: "numbered" }, 0, "one"],
      [{ type: "bulleted" }, 1, "nested"],
      [{ type: "quote" }, 0, "q1"],
      [{ type: "quote" }, 0, "q2"],
      [{ type: "todo", checked: true }, 0, "done"],
      [{ type: "divider" }, 0, ""],
      [{ type: "code", language: "" }, 0, "a\n  b"],
    ]);
  });

  it("keeps what's typed while the page reloads", async () => {
    // A reload (another tab took the store over, a restore) reads the page from the core. A read
    // that answers late holds the page as it was before what's typed meanwhile; showing it would
    // take that typing off the screen while the core keeps it.
    const t = await setup(["hello"]);
    const call = t.memory.transport.call.bind(t.memory.transport);
    let answer!: () => void;
    const held = new Promise<void>((r) => (answer = r));
    let holding = true;
    t.memory.transport.call = async (command) => {
      const result = await call(command);
      if (command.type === "openPage" && holding) {
        holding = false;
        await held;
      }
      return result;
    };
    cursorAt(t.editor, 0, 5);
    type(t.editor, " there");
    const reloading = t.editor.sync.reload();
    await vi.waitFor(() => expect(holding).toBe(false));
    type(t.editor, " again");
    await t.editor.sync.flush();
    answer();
    await reloading;
    await agree(t);
    expect(t.memory.blocks(t.page).map((b) => b.spans.map((s) => s.text).join(""))).toEqual(["hello there again"]);
  });

  it("stays in step through 1,000 random edits", async () => {
    const t = await setup(["The quick brown fox", "jumps over", "the lazy dog"]);
    const { view } = t.editor;
    // mulberry32: small, with well-mixed low bits.
    let seed = 42;
    const rnd = (n: number) => {
      seed = (seed + 0x6d2b79f5) | 0;
      let x = Math.imul(seed ^ (seed >>> 15), seed | 1);
      x ^= x + Math.imul(x ^ (x >>> 7), x | 61);
      return ((x ^ (x >>> 14)) >>> 0) % n;
    };
    const keys = ["Enter", "Backspace", "Delete", "Tab", "Shift-Tab", "Mod-b", "Mod-i", "Mod-z", "Mod-Shift-z"];
    const words = ["a", "bc", " ", "é", "日本", "🙂", "- ", "1. ", "*", "`"];
    for (let step = 0; step < 1000; step++) {
      const doc = view.state.doc;
      const blockIndex = rnd(doc.childCount);
      let start = 0;
      for (let i = 0; i < blockIndex; i++) start += doc.child(i).nodeSize;
      const node = doc.child(blockIndex);
      const text = unitsOfNode(node).text;
      const offsets = [0];
      for (let i = 0; i < text.length; i++) {
        const c = text.charCodeAt(i);
        if (!(c >= 0xd800 && c <= 0xdbff)) offsets.push(i + 1);
      }
      const a = start + 1 + offsets[rnd(offsets.length)]!;
      const b = rnd(4) === 0 ? start + 1 + offsets[rnd(offsets.length)]! : a;
      view.dispatch(view.state.tr.setSelection(TextSelection.create(doc, Math.min(a, b), Math.max(a, b))));
      if (rnd(2) === 0) type(t.editor, words[rnd(words.length)]!);
      else {
        const k = keys[rnd(keys.length)]!;
        const handled = view.someProp("handleKeyDown", (f) => f(view, keyEvent(k)));
        if (!handled && (k === "Mod-z" || k === "Mod-Shift-z")) (k === "Mod-z" ? undo : redo)(view.state, view.dispatch);
      }
      if (rnd(5) === 0) await agree(t);
    }
    await agree(t);
    const kinds = new Set(t.sent.flat().map((e) => e.type));
    console.log(`random edits: ${t.editor.sync.sent} sent, kinds ${[...kinds].sort().join(" ")}, ${view.state.doc.childCount} blocks`);
    expect(t.editor.sync.sent).toBeGreaterThan(500);
    for (const kind of ["insertText", "deleteText", "split", "join", "format", "setIndent", "setKind"]) expect(kinds).toContain(kind);
  });
});

/** One block's text as spans: [text, the marks on it]. */
function spansOf(t: Awaited<ReturnType<typeof setup>>, index = 0): [string, string[]][] {
  const block = t.memory.blocks(t.page)[index]!;
  return block.spans.map((s) => [
    s.text,
    Object.entries(s.marks)
      .filter(([k, v]) => (k === "link" ? v !== null : v))
      .map(([k, v]) => (k === "link" ? `link:${String(v)}` : k)),
  ]);
}

/** A paste as the browser sends it, with only plain text on the clipboard. */
function pastePlain(editor: Editor, text: string) {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], types: ["text/plain"] },
  });
  editor.view.dom.dispatchEvent(event);
}

function typeEach(editor: Editor, text: string) {
  for (const c of text) type(editor, c);
}

describe("Markdown while typing", () => {
  it.each([
    ["*it*", ["italic"]],
    ["_it_", ["italic"]],
    ["**it**", ["bold"]],
    ["__it__", ["bold"]],
    ["***it***", ["bold", "italic"]],
    ["___it___", ["bold", "italic"]],
    ["`it`", ["code"]],
    ["~~it~~", ["strikethrough"]],
  ])("turns %s into formatted text, and what follows is plain", async (typed, marks) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, `a ${typed}`);
    typeEach(t.editor, " b");
    await agree(t);
    expect(spansOf(t)).toEqual([
      ["a ", []],
      ["it", marks],
      [" b", []],
    ]);
  });

  // The rules on their own, without auto-closing pairs (which would close the last `**`).
  it.each(["snake_case_word", "2*3*4", "a * b * c", "a ** b **", "file__name__x", "x_y_z"])("leaves %s as typed", async (typed) => {
    setAutoPair(false);
    try {
      const t = await setup([""]);
      cursorAt(t.editor, 0, 0);
      typeEach(t.editor, typed);
      await agree(t);
      expect(spansOf(t)).toEqual([[typed, []]]);
    } finally {
      setAutoPair(true);
    }
  });

  it("makes links from [text](url) and from web addresses", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "see [the docs](https://docs.drusite.dev) or https://drusite.dev. ok");
    await agree(t);
    expect(spansOf(t)).toEqual([
      ["see ", []],
      ["the docs", ["link:https://docs.drusite.dev"]],
      [" or ", []],
      ["https://drusite.dev", ["link:https://drusite.dev"]],
      [". ok", []],
    ]);
  });

  it("does nothing inside a code block or inline code", async () => {
    const t = await setup(["", ""]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(0, "kind", { type: "code", language: "" }));
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "# a *b* `c` [d](e) - ");
    cursorAt(t.editor, 1, 0);
    view.dispatch(view.state.tr.insert(view.state.selection.from, schema.text("x **y*", [schema.marks.code!.create()])));
    type(t.editor, "*");
    await agree(t);
    expect(shown(t.editor)[0]!.kind).toEqual({ type: "code", language: "" });
    expect(spansOf(t, 0)).toEqual([["# a *b* `c` [d](e) - ", []]]);
    expect(spansOf(t, 1)).toEqual([
      ["x **y*", ["code"]],
      ["*", []],
    ]);
  });

  it("puts back what was typed on Backspace right after a shortcut", async () => {
    const t = await setup(["", ""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "**b**");
    key(t.editor, "Backspace");
    cursorAt(t.editor, 1, 0);
    typeEach(t.editor, "## ");
    key(t.editor, "Backspace");
    await agree(t);
    expect(spansOf(t, 0)).toEqual([["**b**", []]]);
    // Also once the core has answered in between, as a slower core does (the web app's).
    t.editor.view.dispatch(t.editor.view.state.tr.insert(t.editor.view.state.doc.content.size, schema.nodes.block!.create()));
    cursorAt(t.editor, 2, 0);
    typeEach(t.editor, "---");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => b.kind.type)).toEqual(["paragraph", "paragraph", "divider", "paragraph"]);
    key(t.editor, "Backspace");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind.type, b.text])).toEqual([
      ["paragraph", "**b**"],
      ["paragraph", "## "],
      ["paragraph", "---"],
    ]);
  });

  it("makes blocks from what's typed at the start of a line", async () => {
    const lines: [string, string][] = [
      ["#### ", "four"],
      ["7. ", "seventh"],
      ["+ ", "plus"],
      ["- [ ] ", "open"],
      ["- [x] ", "done"],
      ['" ', "quoted"],
      ["> ", "also quoted"],
      ["```ts ", "let a = 1"],
    ];
    const t = await setup(lines.map(() => ""));
    for (const [i, [prefix, text]] of lines.entries()) {
      cursorAt(t.editor, i, 0);
      typeEach(t.editor, prefix);
      type(t.editor, text);
    }
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.text])).toEqual([
      [{ type: "heading", level: "h3" }, "four"],
      [{ type: "numbered" }, "seventh"],
      [{ type: "bulleted" }, "plus"],
      [{ type: "todo", checked: false }, "open"],
      [{ type: "todo", checked: true }, "done"],
      [{ type: "quote" }, "quoted"],
      [{ type: "quote" }, "also quoted"],
      [{ type: "code", language: "ts" }, "let a = 1"],
    ]);
  });

  it("starts a code block in a language, or a divider, on Enter", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "```python");
    key(t.editor, "Enter");
    type(t.editor, "print()");
    key(t.editor, "Mod-Enter");
    typeEach(t.editor, "***");
    key(t.editor, "Enter");
    type(t.editor, "after");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.text])).toEqual([
      [{ type: "code", language: "python" }, "print()"],
      [{ type: "divider" }, ""],
      [{ type: "paragraph" }, "after"],
    ]);
  });
});

/** The block's text with the cursor (or selection) marked by `|`. */
function withCursor(t: { editor: Editor }, block = 0): string {
  const { state } = t.editor.view;
  let pos = 0;
  for (let i = 0; i < block; i++) pos += state.doc.child(i).nodeSize;
  const node = state.doc.child(block);
  const text = node.textContent;
  const { from, to } = state.selection;
  const a = from - pos - 1;
  const b = to - pos - 1;
  return a === b ? `${text.slice(0, a)}|${text.slice(a)}` : `${text.slice(0, a)}[${text.slice(a, b)}]${text.slice(b)}`;
}

describe("Auto-closing pairs", () => {
  it.each([
    ["a *", "a *|*"],
    ["a **", "a **|**"],
    ["a ***", "a ***|***"],
    ["a _", "a _|_"],
    ["a `", "a `|`"],
    ["a ~~", "a ~~|~~"],
    ["a ==", "a ==|=="],
    ['a "', 'a "|"'],
    ["a (", "a (|)"],
    ["a [", "a [|]"],
    ["a [(", "a [(|)]"],
  ])("typing %s closes it: %s", async (typed, expected) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, typed);
    expect(withCursor(t)).toBe(expected);
  });

  it.each([
    ["a *it*", "a it|", ["italic"]],
    ["a **it**", "a it|", ["bold"]],
    ["a ***it***", "a it|", ["bold", "italic"]],
    ["a `it`", "a it|", ["code"]],
    ["a ~~it~~", "a it|", ["strikethrough"]],
    ['a "it"', 'a "it"|', []],
    ["a (it)", "a (it)|", []],
  ])("typing the closer over the one there steps over it, and the shortcut still fires: %s", async (typed, expected, marks) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, typed);
    await agree(t);
    expect(withCursor(t)).toBe(expected);
    if (marks.length) expect(spansOf(t)).toEqual([["a ", []], ["it", marks]]);
  });

  it.each([
    ["*", ["italic"]],
    ["**", ["bold"]],
    ["***", ["bold", "italic"]],
    ["_", ["italic"]],
    ["__", ["bold"]],
    ["`", ["code"]],
    ["~~", ["strikethrough"]],
  ])("formats as it's typed between %s and its closer", async (delim, marks) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, `a ${delim}`);
    expect(withCursor(t)).toBe(`a ${delim}|${delim}`);
    // The delimiters go with the first letter, which is already formatted.
    type(t.editor, "T");
    expect(withCursor(t)).toBe("a T|");
    await agree(t);
    expect(spansOf(t)).toEqual([["a ", []], ["T", marks]]);
    typeEach(t.editor, "est it");
    await agree(t);
    expect(spansOf(t)).toEqual([["a ", []], ["Test it", marks]]);
  });

  it("formats at the start of a line too, and Enter or moving away ends it", async () => {
    const t = await setup(["", ""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "*Test");
    expect(withCursor(t)).toBe("Test|");
    await agree(t);
    expect(spansOf(t, 0)).toEqual([["Test", ["italic"]]]);
    // Clicking elsewhere and back: typing the delimiter then is just the character.
    cursorAt(t.editor, 1, 0);
    cursorAt(t.editor, 0, 4);
    type(t.editor, "*");
    expect(withCursor(t)).toBe("Test*|");
  });

  it("ends the formatting with its delimiter, taking all of it, and goes on plain", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "a **bold** and *it* or `c` x");
    await agree(t);
    expect(spansOf(t)).toEqual([
      ["a ", []],
      ["bold", ["bold"]],
      [" and ", []],
      ["it", ["italic"]],
      [" or ", []],
      ["c", ["code"]],
      [" x", []],
    ]);
  });

  it("puts the Markdown back on Backspace straight after formatting typed live", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "a **bold**");
    key(t.editor, "Backspace");
    await agree(t);
    expect(withCursor(t)).toBe("a **bold**|");
    expect(spansOf(t)).toEqual([["a **bold**", []]]);
  });

  it("keeps formatting what's typed after a Backspace inside it", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "a `ab");
    const { view } = t.editor;
    view.dispatch(view.state.tr.delete(view.state.selection.from - 1, view.state.selection.from));
    typeEach(t.editor, "cd`");
    await agree(t);
    expect(spansOf(t)).toEqual([["a ", []], ["acd", ["code"]]]);
  });

  it("makes a link from [text](url) typed with its brackets closed for it", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "see [docs](https://drusite.dev) ok");
    await agree(t);
    expect(spansOf(t)).toEqual([
      ["see ", []],
      ["docs", ["link:https://drusite.dev"]],
      [" ok", []],
    ]);
  });

  it.each([
    // After a letter or digit.
    ["2*3", "2*3|"],
    ["snake_case", "snake_case|"],
    ["file__", "file__|"],
    ["f(", "f(|"],
    // Before one.
  ])("doesn't close %s", async (typed, expected) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, typed);
    expect(withCursor(t)).toBe(expected);
  });

  it("doesn't close what's typed just before a word", async () => {
    const t = await setup(["a word"]);
    cursorAt(t.editor, 0, 2);
    type(t.editor, "(");
    expect(withCursor(t)).toBe("a (|word");
  });

  it.each([
    ["*", "*|*"],
    ["**", "**|**"],
    ["`", "`|`"],
    ["```", "```|```"],
    ['"', '"|"'],
    ['""', '""|'],
    ["[", "[|]"],
    ["[]", "[]|"],
    ["(", "(|)"],
  ])("closes at the start of a line too: %s", async (typed, expected) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, typed);
    expect(withCursor(t)).toBe(expected);
  });

  it("makes a code block from ```lang typed with its closers, on space or on Enter", async () => {
    const t = await setup(["", ""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "```ts ");
    cursorAt(t.editor, 1, 0);
    typeEach(t.editor, "```sh");
    expect(withCursor(t, 1)).toBe("```sh|```");
    key(t.editor, "Enter");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.text])).toEqual([
      [{ type: "code", language: "ts" }, ""],
      [{ type: "code", language: "sh" }, ""],
    ]);
  });

  it("makes a divider from *** and Enter, and keeps **bold** at the start of a line", async () => {
    const t = await setup(["", ""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "***");
    key(t.editor, "Enter");
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => b.kind.type)).toContain("divider");
    const u = await setup([""]);
    cursorAt(u.editor, 0, 0);
    typeEach(u.editor, "**two words**");
    await agree(u);
    expect(spansOf(u)).toEqual([["two words", ["bold"]]]);
  });

  it("still makes blocks at the start of a line", async () => {
    const lines = ["* x", '" y', "[ ] z", "[] w", "[x] v", "- [ ] u"];
    const t = await setup(lines.map(() => ""));
    for (const [i, line] of lines.entries()) {
      cursorAt(t.editor, i, 0);
      typeEach(t.editor, line);
    }
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.text])).toEqual([
      [{ type: "bulleted" }, "x"],
      [{ type: "quote" }, "y"],
      [{ type: "todo", checked: false }, "z"],
      [{ type: "todo", checked: false }, "w"],
      [{ type: "todo", checked: true }, "v"],
      [{ type: "todo", checked: false }, "u"],
    ]);
  });

  it.each(["a = b", "2 * 3", "a ** b", "x ~ y"])("a space after a delimiter takes its closer away: %s", async (typed) => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, typed);
    await agree(t);
    expect(withCursor(t)).toBe(`${typed}|`);
  });

  it("wraps the selection", async () => {
    const t = await setup(["a word here"]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 3, 7)));
    type(t.editor, "*");
    expect(withCursor(t)).toBe("a *[word]* here");
    type(t.editor, "[");
    expect(withCursor(t)).toBe("a *[[word]]* here");
  });

  it("deletes both of an empty pair on Backspace, and leaves anything else to the browser", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "a **");
    expect(withCursor(t)).toBe("a **|**");
    key(t.editor, "Backspace");
    expect(withCursor(t)).toBe("a *|*");
    key(t.editor, "Backspace");
    expect(withCursor(t)).toBe("a |");
    type(t.editor, "(");
    key(t.editor, "Backspace");
    expect(withCursor(t)).toBe("a |");
    // Not an empty pair: one character, as ever, which the browser deletes.
    typeEach(t.editor, "(x");
    expect(() => key(t.editor, "Backspace")).toThrow("no handler");
    expect(withCursor(t)).toBe("a (x|)");
  });

  it("does nothing in a code block, and in inline code only steps over the backtick", async () => {
    const t = await setup(["", ""]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(0, "kind", { type: "code", language: "" }));
    cursorAt(t.editor, 0, 0);
    typeEach(t.editor, "f(a, [b]) * \"x\"");
    expect(withCursor(t)).toBe('f(a, [b]) * "x"|');
    cursorAt(t.editor, 1, 0);
    view.dispatch(view.state.tr.insert(view.state.selection.from, schema.text("x (", [schema.marks.code!.create()])));
    view.dispatch(view.state.tr.insert(view.state.selection.from, schema.text("`")));
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, view.state.selection.from - 1)));
    type(t.editor, "`");
    expect(withCursor(t, 1)).toBe("x (`|");
  });

  it("is off when switched off", async () => {
    setAutoPair(false);
    try {
      const t = await setup(["a ()"]);
      cursorAt(t.editor, 0, 2);
      typeEach(t.editor, "*[");
      expect(withCursor(t)).toBe("a *[|()");
      cursorAt(t.editor, 0, 5);
      expect(() => key(t.editor, "Backspace")).toThrow("no handler");
    } finally {
      setAutoPair(true);
    }
  });
});

describe("Pasting Markdown as plain text", () => {
  it("pastes it as formatted blocks", async () => {
    const t = await setup([""]);
    cursorAt(t.editor, 0, 0);
    pastePlain(
      t.editor,
      [
        "# Title",
        "",
        "Some **bold**, *italic*, `code`, ~~gone~~ and [a link](https://example.com).",
        "- one",
        "  - nested",
        "1. first",
        "- [ ] todo",
        "- [x] done",
        "> quoted",
        "---",
        "```js",
        "const a = 1;",
        "",
        "a();",
        "```",
        "snake_case and 2*3*4",
      ].join("\n"),
    );
    await agree(t);
    expect(norm(shown(t.editor)).map((b) => [b.kind, b.indent, b.text])).toEqual([
      [{ type: "heading", level: "h1" }, 0, "Title"],
      [{ type: "paragraph" }, 0, "Some bold, italic, code, gone and a link."],
      [{ type: "bulleted" }, 0, "one"],
      [{ type: "bulleted" }, 1, "nested"],
      [{ type: "numbered" }, 0, "first"],
      [{ type: "todo", checked: false }, 0, "todo"],
      [{ type: "todo", checked: true }, 0, "done"],
      [{ type: "quote" }, 0, "quoted"],
      [{ type: "divider" }, 0, ""],
      [{ type: "code", language: "js" }, 0, "const a = 1;\n\na();"],
      [{ type: "paragraph" }, 0, "snake_case and 2*3*4"],
    ]);
    expect(spansOf(t, 1)).toEqual([
      ["Some ", []],
      ["bold", ["bold"]],
      [", ", []],
      ["italic", ["italic"]],
      [", ", []],
      ["code", ["code"]],
      [", ", []],
      ["gone", ["strikethrough"]],
      [" and ", []],
      ["a link", ["link:https://example.com"]],
      [".", []],
    ]);
  });

  it("pastes one line into text as inline formatting, and into code as it is", async () => {
    const t = await setup(["start end", ""]);
    const { view } = t.editor;
    view.dispatch(view.state.tr.setNodeAttribute(view.state.doc.child(0).nodeSize, "kind", { type: "code", language: "" }));
    cursorAt(t.editor, 0, 6);
    pastePlain(t.editor, "# not a **heading** ");
    cursorAt(t.editor, 1, 0);
    pastePlain(t.editor, "**raw**\n# text");
    await agree(t);
    expect(spansOf(t, 0)).toEqual([
      ["start # not a ", []],
      ["heading", ["bold"]],
      ["end", []],
    ]);
    expect(norm(shown(t.editor))[1]!.text).toBe("**raw**\n# text");
  });
});

function marksOf(on: Partial<Record<"bold" | "italic", boolean>> = {}) {
  return { bold: !!on.bold, italic: !!on.italic, underline: false, strikethrough: false, code: false, link: null };
}
