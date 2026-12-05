// SPDX-License-Identifier: AGPL-3.0-or-later

// Making and changing links in the editor (`linkedit.ts`), through a real ProseMirror view
// against the in-memory core: ⌘K, the link form, pasting an address over text, and an address
// typed before Enter.

import { TextSelection } from "prosemirror-state";
import { beforeAll, describe, expect, it } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import { createEditor } from "./editor";
import { closeLinkEditor, editLink, linkAround, normalizeHref, removeLink, setLink } from "./linkedit";
import { setPages } from "./names";

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Element.prototype.scrollIntoView ??= () => {};
});

async function setup(text = "see the docs here") {
  const memory = new MemoryCore("none");
  const client = new CoreClient(memory.transport);
  const home = await client.createPage(null, "Home");
  const lab = await client.createPage(null, "Home Lab");
  setPages(await client.listPages());
  const opened = await client.openPage(home.id);
  await client.edit(home.id, [{ type: "insertText", block: opened.blocks[0]!.id, pos: 0, text }]);
  const view = await client.openPage(home.id);
  const mount = document.createElement("div");
  document.body.append(mount);
  const editor = createEditor(mount, client, view, (e) => {
    throw e;
  });
  editor.view.hasFocus = () => true;
  const select = (from: number, to = from) => editor.view.dispatch(editor.view.state.tr.setSelection(TextSelection.create(editor.view.state.doc, from + 1, to + 1)));
  const spans = async () => {
    await editor.sync.flush();
    return memory.blocks(home.id)[0]!.spans.map((s) => [s.text, s.marks.link]);
  };
  return { memory, client, editor, view: editor.view, home: home.id, lab: lab.id, select, spans };
}

const form = () => document.querySelector<HTMLFormElement>("form.link-editor:not([hidden])");

describe("addresses", () => {
  it.each([
    ["https://drusite.dev", "https://drusite.dev"],
    ["drusite.dev", "https://drusite.dev"],
    ["drusite.dev/docs?a=1", "https://drusite.dev/docs?a=1"],
    ["me@example.com", "mailto:me@example.com"],
    ["  http://x.org  ", "http://x.org"],
  ])("reads %s as %s", (typed, href) => {
    expect(normalizeHref(typed)).toEqual({ href });
  });

  it.each(["", "javascript:alert(1)", "file:///etc/passwd", "https://bank.example@evil.example/", "not an address"])("refuses %s", (typed) => {
    expect(normalizeHref(typed)).toHaveProperty("error");
  });
});

describe("links in the text", () => {
  it("links selected text, edits it in place, and removes it keeping the text", async () => {
    const t = await setup();
    setLink(t.view, 9, 13, "https://drusite.dev");
    expect(await t.spans()).toEqual([
      ["see the ", null],
      ["docs", "https://drusite.dev"],
      [" here", null],
    ]);
    // The cursor anywhere in it finds the whole link.
    expect(linkAround(t.view.state, 11)).toEqual({ from: 9, to: 13, href: "https://drusite.dev" });
    setLink(t.view, 9, 13, "https://drusite.dev/guide", "the guide");
    expect(await t.spans()).toEqual([
      ["see the ", null],
      ["the guide", "https://drusite.dev/guide"],
      [" here", null],
    ]);
    removeLink(t.view, 9, 18);
    expect(await t.spans()).toEqual([["see the the guide here", null]]);
  });

  it("⌘K on selected text opens the form; saving links it", async () => {
    const t = await setup();
    t.select(8, 12);
    expect(editLink(t.view.state, t.view.dispatch, t.view)).toBe(true);
    const f = form()!;
    const [address, text] = f.querySelectorAll("input");
    expect(text!.value).toBe("docs");
    address!.value = "drusite.dev";
    address!.dispatchEvent(new Event("input"));
    f.requestSubmit();
    expect(form()).toBeNull();
    expect(await t.spans()).toEqual([
      ["see the ", null],
      ["docs", "https://drusite.dev"],
      [" here", null],
    ]);
  });

  it("⌘K in a link edits it; elsewhere with nothing selected it's left to search", async () => {
    const t = await setup();
    setLink(t.view, 9, 13, "https://drusite.dev");
    t.select(1);
    expect(editLink(t.view.state, t.view.dispatch, t.view)).toBe(false);
    t.select(10);
    expect(editLink(t.view.state, t.view.dispatch, t.view)).toBe(true);
    const f = form()!;
    expect(f.querySelector<HTMLInputElement>("input")!.value).toBe("https://drusite.dev");
    // Remove link keeps the text.
    f.querySelector<HTMLButtonElement>(".link-editor-remove")!.click();
    expect(await t.spans()).toEqual([["see the docs here", null]]);
  });

  it("refuses an address Drusite won't open, saying why", async () => {
    const t = await setup();
    t.select(8, 12);
    editLink(t.view.state, t.view.dispatch, t.view);
    const f = form()!;
    const address = f.querySelector<HTMLInputElement>("input")!;
    address.value = "javascript:alert(1)";
    address.dispatchEvent(new Event("input"));
    f.requestSubmit();
    expect(f.querySelector(".link-editor-error")!.textContent).toMatch(/web pages/);
    expect(await t.spans()).toEqual([["see the docs here", null]]);
    closeLinkEditor(t.view);
  });

  it("links to a page found by name", async () => {
    const t = await setup();
    t.select(8, 12);
    editLink(t.view.state, t.view.dispatch, t.view);
    const f = form()!;
    const address = f.querySelector<HTMLInputElement>("input")!;
    address.value = "home l";
    address.dispatchEvent(new Event("input"));
    const rows = f.querySelectorAll<HTMLButtonElement>(".link-editor-results .menu-item");
    expect([...rows].map((r) => r.querySelector(".menu-item-label")!.textContent)).toEqual(["Home Lab"]);
    rows[0]!.click();
    expect(await t.spans()).toEqual([
      ["see the ", null],
      ["docs", `drusite:page/${t.lab}`],
      [" here", null],
    ]);
  });

  it("pasting an address over selected text links it", async () => {
    const t = await setup();
    t.select(8, 12);
    // jsdom has no DataTransfer: what the handler reads of one.
    const clipboardData = { files: [], getData: (type: string) => (type === "text/plain" ? "https://drusite.dev" : "") };
    const event = Object.assign(new Event("paste"), { clipboardData }) as unknown as ClipboardEvent;
    const handled = t.view.someProp("handlePaste", (f) => f(t.view, event, t.view.state.doc.slice(0, 0)));
    expect(handled).toBe(true);
    expect(await t.spans()).toEqual([
      ["see the ", null],
      ["docs", "https://drusite.dev"],
      [" here", null],
    ]);
  });

  it("an address typed before Enter becomes a link", async () => {
    const t = await setup("go to https://drusite.dev");
    t.select(25);
    t.view.someProp("handleKeyDown", (f) => f(t.view, new KeyboardEvent("keydown", { key: "Enter" })));
    expect(await t.spans()).toEqual([
      ["go to ", null],
      ["https://drusite.dev", "https://drusite.dev"],
    ]);
  });
});
