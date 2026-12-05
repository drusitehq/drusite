// SPDX-License-Identifier: AGPL-3.0-or-later

// Code blocks (`codeblock.ts`, `languages.ts`, `highlight.ts`): what language a snippet is,
// its highlighting, and the toolbar, through a real ProseMirror view against the in-memory core.

import { TextSelection } from "prosemirror-state";
import { beforeAll, describe, expect, it } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import type { BlockKind } from "../core/types";
import { createEditor } from "./editor";
import { detect, tokens } from "./highlight";
import { languageOf, quickGuess } from "./languages";

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Element.prototype.scrollIntoView ??= () => {};
});

const tick = () => new Promise((r) => setTimeout(r, 0));

describe("what language a snippet is", () => {
  it.each([
    ["sudo lvextend -l +100%FREE /dev/ubuntu-vg/ubuntu-lv", "bash"],
    ["kubectl get pods -n drusite", "bash"],
    ["$ npm run build", "bash"],
    ["#!/usr/bin/env bash\nset -e\necho hi", "bash"],
    ["git commit -sS -m 'x'\ngit push", "bash"],
    ['{ "a": 1, "b": [true, null] }', "json"],
    ["def greet(name):\n    print(f'hello {name}')\n\nclass A:\n    pass\n", "python"],
    ["fn main() {\n    let mut v: Vec<u32> = Vec::new();\n    println!(\"{}\", v.len());\n}\n", "rust"],
    ["apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: drusite\nspec:\n  replicas: 1\n", "yaml"],
    ["SELECT id, title FROM pages WHERE parent IS NULL ORDER BY title;", "sql"],
  ])("%s is %s", (code, language) => {
    expect(detect(code)).toBe(language);
  });

  it("leaves a short or unclear snippet as plain text", () => {
    expect(detect("hello")).toBeNull();
    expect(detect("Just some notes, not code at all.")).toBeNull();
  });

  it("guesses shell and JSON without the highlighter, and not for code that starts with a command's name", () => {
    expect(quickGuess("ls -la ~")).toBe("bash");
    expect(quickGuess("export default function a() {")).toBeNull();
    expect(quickGuess("open('x')")).toBeNull();
    expect(quickGuess("[1, 2")).toBeNull();
  });

  it("reads a fence's name, its label or another name for it", () => {
    expect(languageOf("sh")?.id).toBe("bash");
    expect(languageOf("Shell")?.id).toBe("bash");
    expect(languageOf("yml")?.label).toBe("YAML");
    expect(languageOf("ts")?.id).toBe("typescript");
    expect(languageOf("brainfuck")).toBeNull();
    expect(languageOf("")).toBeNull();
  });

  it("highlights in the language asked for", () => {
    const t = tokens("let a = 1;", "javascript");
    expect(t.find((x) => x.className === "hljs-keyword")).toEqual({ from: 0, to: 3, className: "hljs-keyword" });
    expect(t.find((x) => x.className === "hljs-number")).toEqual({ from: 8, to: 9, className: "hljs-number" });
    expect(tokens("let a", "nope")).toEqual([]);
  });
});

async function setup(kind: BlockKind, text: string) {
  const memory = new MemoryCore("none");
  const client = new CoreClient(memory.transport);
  const home = await client.createPage(null, "Home");
  const opened = await client.openPage(home.id);
  const block = opened.blocks[0]!.id;
  await client.edit(home.id, [
    { type: "setKind", block, kind },
    { type: "insertText", block, pos: 0, text },
  ]);
  const view = await client.openPage(home.id);
  const mount = document.createElement("div");
  document.body.append(mount);
  const editor = createEditor(mount, client, view, (e) => {
    throw e;
  });
  // The highlighter loads on its own; give it the moment it takes.
  for (let i = 0; i < 20 && !mount.querySelector(".hljs-keyword, [data-detected]"); i++) await tick();
  await new Promise((r) => setTimeout(r, 50));
  const kindNow = async () => {
    await editor.sync.flush();
    return memory.blocks(home.id)[0]!.kind;
  };
  return { memory, editor, mount, kindNow, home: home.id };
}

describe("a code block", () => {
  it("has no 'Press / for blocks' hint", async () => {
    const t = await setup({ type: "code", language: "" }, "");
    expect(t.mount.querySelector(".is-empty-current")).toBeNull();
  });

  it("highlights what it detects, and says so on the language button", async () => {
    const t = await setup({ type: "code", language: "" }, "sudo lvextend -l +100%FREE /dev/ubuntu-vg/ubuntu-lv");
    expect(t.mount.querySelector(".code-lang")!.textContent).toBe("Auto · Shell");
    // Highlighting is decorations: the core holds the code as it is.
    expect(t.memory.blocks(t.home)[0]!.spans.every((s) => !s.marks.bold && !s.marks.code)).toBe(true);
  });

  it("picks a language from the list, highlighted in it from then on", async () => {
    const t = await setup({ type: "code", language: "" }, "let a = 1;");
    t.mount.querySelector<HTMLButtonElement>(".code-lang")!.click();
    const search = document.querySelector<HTMLInputElement>(".code-lang-menu input")!;
    search.value = "typesc";
    search.dispatchEvent(new Event("input"));
    const rows = [...document.querySelectorAll<HTMLButtonElement>(".code-lang-menu .menu-item")];
    expect(rows.map((r) => r.textContent)).toEqual(["TypeScript"]);
    rows[0]!.click();
    expect(await t.kindNow()).toEqual({ type: "code", language: "typescript" });
    await tick();
    expect(t.mount.querySelector(".code-lang")!.textContent).toBe("TypeScript");
    expect(t.mount.querySelector(".hljs-keyword")!.textContent).toBe("let");
  });

  it("wraps long lines when Wrap is on, and keeps it with the block", async () => {
    const t = await setup({ type: "code", language: "bash" }, "echo hi");
    const wrap = t.mount.querySelector<HTMLButtonElement>('[aria-label="Wrap lines"]')!;
    wrap.click();
    expect(await t.kindNow()).toEqual({ type: "code", language: "bash", wrap: true });
    expect(t.mount.querySelector("pre")!.classList.contains("code-wrap")).toBe(true);
    expect(wrap.getAttribute("aria-pressed")).toBe("true");
    wrap.click();
    expect(await t.kindNow()).toEqual({ type: "code", language: "bash" });
  });

  it("duplicates, deletes and turns into another kind from ⋯", async () => {
    const t = await setup({ type: "code", language: "python" }, "print(1)");
    const more = () => t.mount.querySelector<HTMLButtonElement>('[aria-label="More actions"]')!;
    const item = (label: string) => [...document.querySelectorAll<HTMLButtonElement>(".code-more-menu .menu-item, .turn-into-menu .menu-item")].find((r) => r.textContent === label)!;
    more().click();
    item("Duplicate").click();
    await t.editor.sync.flush();
    expect(t.memory.blocks(t.home).map((b) => [b.kind.type, b.spans.map((s) => s.text).join("")])).toEqual([
      ["code", "print(1)"],
      ["code", "print(1)"],
    ]);
    more().click();
    item("Delete").click();
    await t.editor.sync.flush();
    expect(t.memory.blocks(t.home)).toHaveLength(1);
    more().click();
    item("Turn into").click();
    item("Quote").click();
    expect((await t.kindNow()).type).toBe("quote");
    expect(t.memory.blocks(t.home)[0]!.spans.map((s) => s.text).join("")).toBe("print(1)");
  });
});

describe("Tab in a code block", () => {
  const press = (t: Awaited<ReturnType<typeof setup>>, name: string, shift = false) =>
    t.editor.view.someProp("handleKeyDown", (f) => f(t.editor.view, new KeyboardEvent("keydown", { key: name, shiftKey: shift })));
  const select = (t: Awaited<ReturnType<typeof setup>>, from: number, to = from) => {
    const { view } = t.editor;
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 1 + from, 1 + to)));
  };
  const text = (t: Awaited<ReturnType<typeof setup>>) => t.editor.view.state.doc.child(0).textContent;
  const indent = (t: Awaited<ReturnType<typeof setup>>) => t.editor.view.state.doc.child(0).attrs.indent as number;

  it("indents the code at the cursor, and Shift-Tab takes it back", async () => {
    const t = await setup({ type: "code", language: "python" }, "if a:\nb()");
    select(t, 6);
    press(t, "Tab");
    expect(text(t)).toBe("if a:\n  b()");
    expect(indent(t)).toBe(0);
    press(t, "Tab", true);
    expect(text(t)).toBe("if a:\nb()");
  });

  it("indents and dedents every selected line, and the selection stays on them", async () => {
    const t = await setup({ type: "code", language: "python" }, "a\nb\nc");
    select(t, 0, 3);
    press(t, "Tab");
    expect(text(t)).toBe("  a\n  b\nc");
    const { from, to } = t.editor.view.state.selection;
    expect(t.editor.view.state.doc.textBetween(from, to)).toBe("  a\n  b");
    press(t, "Tab", true);
    expect(text(t)).toBe("a\nb\nc");
  });

  it("nests an empty block, and outdents it when there's nothing to dedent", async () => {
    const t = await setup({ type: "code", language: "" }, "");
    // Under a block to nest in, as a code block under a list item.
    const { view } = t.editor;
    view.dispatch(view.state.tr.insert(0, view.state.schema.nodes.block!.create({ id: null, kind: { type: "bulleted" }, indent: 0 }, view.state.schema.text("Item"))));
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, view.state.doc.child(0).nodeSize + 1)));
    press(t, "Tab");
    expect(view.state.doc.child(1).attrs.indent).toBe(1);
    view.dispatch(view.state.tr.insertText("x"));
    press(t, "Tab", true);
    expect(view.state.doc.child(1).attrs.indent).toBe(0);
    expect(view.state.doc.child(1).textContent).toBe("x");
  });
});
