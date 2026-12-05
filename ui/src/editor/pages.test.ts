// SPDX-License-Identifier: AGPL-3.0-or-later

// Other pages in a page, through a real ProseMirror view against the in-memory core: mentions
// (`@` and `[[`), page lines and what deleting one does, and the in-memory core's own rules
// for lines (the same as the core's, `drusite_core::children`).

import { undo } from "prosemirror-history";
import { NodeSelection, TextSelection } from "prosemirror-state";
import { beforeAll, describe, expect, it } from "vitest";

import { CoreClient } from "../core/client";
import { MemoryCore } from "../core/memory";
import type { BlockKind, PageId } from "../core/types";
import { attrsOf, docNode, unitsOfNode } from "./convert";
import { type Editor, createEditor } from "./editor";
import { items } from "./mention";
import { setPages, setTrashed } from "./names";
import { setQueryHost } from "./query";

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  HTMLElement.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Element.prototype.scrollIntoView ??= () => {};
});

const tick = () => new Promise((r) => setTimeout(r, 0));

async function setup() {
  const memory = new MemoryCore("none");
  const client = new CoreClient(memory.transport);
  const home = await client.createPage(null, "Home");
  const lab = await client.createPage(null, "Home Lab");
  const syncPages = async () => {
    setPages(await client.listPages());
    setTrashed(await client.trash());
  };
  await syncPages();
  client.subscribe((e) => {
    if (e.type === "pagesChanged") setPages(e.pages);
    if (e.type === "trashChanged") setTrashed(e.pages);
  });
  const opened: PageId[] = [];
  setQueryHost({ client, open: (id) => opened.push(id), pages: () => [] });
  const view = await client.openPage(home.id);
  const mount = document.createElement("div");
  document.body.append(mount);
  const editor = createEditor(
    mount,
    client,
    view,
    (e) => {
      throw e;
    },
    (id) => opened.push(id),
  );
  client.subscribe((e) => {
    if (e.type === "pageChanged" && e.page === home.id) void editor.sync.reload();
  });
  // The menus open only while the editor has the focus, as on screen.
  editor.view.hasFocus = () => true;
  return { memory, client, editor, home: home.id, lab: lab.id, opened, syncPages };
}

function type(editor: Editor, text: string) {
  const { view } = editor;
  for (const ch of text) {
    const { from, to } = view.state.selection;
    const handled = view.someProp("handleTextInput", (f) => f(view, from, to, ch, () => view.state.tr.insertText(ch, from, to)));
    if (!handled) view.dispatch(view.state.tr.insertText(ch, from, to));
  }
}

function key(editor: Editor, name: string) {
  const handled = editor.view.someProp("handleKeyDown", (f) => f(editor.view, new KeyboardEvent("keydown", { key: name })));
  if (!handled) throw new Error(`no handler for ${name}`);
}

function endOf(editor: Editor, block: number) {
  const { state } = editor.view;
  let pos = 0;
  for (let i = 0; i <= block; i++) pos += state.doc.child(i).nodeSize;
  editor.view.dispatch(state.tr.setSelection(TextSelection.create(state.doc, pos - 1)));
}

function kinds(editor: Editor): BlockKind["type"][] {
  const out: BlockKind["type"][] = [];
  editor.view.state.doc.forEach((n) => out.push(attrsOf(n).kind.type));
  return out;
}

describe("mentions", () => {
  it("@ and a page's name make a mention the core holds as one linked character", async () => {
    const t = await setup();
    endOf(t.editor, 0);
    type(t.editor, "See @home l");
    key(t.editor, "Enter");
    await t.editor.sync.flush();
    const block = t.memory.blocks(t.home)[0]!;
    expect(block.spans.map((s) => [s.text, s.marks.link])).toEqual([
      ["See ", null],
      ["￼", `drusite:page/${t.lab}`],
      [" ", null],
    ]);
    // Shown as the page's title, and following a rename.
    const chip = t.editor.view.dom.querySelector("a.mention")!;
    expect(chip.textContent).toBe("Home Lab");
    await t.client.renamePage(t.lab, "The Lab");
    expect(chip.textContent).toBe("The Lab");
    // Read back from the core, it's the same mention.
    const again = docNode(t.memory.blocks(t.home));
    expect(again.firstChild!.child(1).type.name).toBe("mention");
    expect(unitsOfNode(again.firstChild!).text).toBe("See ￼ ");
  });

  it("[[ makes the same mention, closers and all", async () => {
    const t = await setup();
    endOf(t.editor, 0);
    // Typed with brackets auto-closing, as they do: `[[lab]]`, the cursor before the closers.
    type(t.editor, "[[lab");
    expect(t.editor.view.state.doc.textContent).toBe("[[lab]]");
    key(t.editor, "Enter");
    await t.editor.sync.flush();
    expect(t.memory.blocks(t.home)[0]!.spans.map((s) => s.text).join("")).toBe("￼ ");
  });

  it("a click on a mention opens the page", async () => {
    const t = await setup();
    endOf(t.editor, 0);
    type(t.editor, "@home l");
    key(t.editor, "Enter");
    const pos = 1;
    expect(t.editor.view.state.doc.nodeAt(pos)!.type.name).toBe("mention");
    t.editor.view.dom.querySelector<HTMLElement>("a.mention")!.dispatchEvent(new MouseEvent("click", { bubbles: true, button: 0 }));
    expect(t.opened).toEqual([t.lab]);
  });

  it("lists pages by how well their titles match, people and dates for @ only", () => {
    setPages([
      { id: "a", parent: null, title: "Garden plans", children: [], kind: "page", properties: [], published: false, section: "workspace", icon: null, cover: null, description: "", day: null },
      { id: "b", parent: null, title: "Plans", children: [], kind: "page", properties: [], published: false, section: "workspace", icon: null, cover: null, description: "", day: null },
      { id: "c", parent: null, title: "Explanations", children: [], kind: "database", properties: [], published: false, section: "workspace", icon: null, cover: null, description: "", day: null },
    ] as never);
    const people = [{ user: "u1", name: "Plato", email: "plato@example.com" }];
    const at = items({ query: "pla", mode: "mention", trigger: "@" }, people, null);
    expect(at.map((i) => i.label)).toEqual(["Plato", "Plans", "Garden plans", "Explanations"]);
    expect(items({ query: "pla", mode: "mention", trigger: "[[" }, people, null).map((i) => i.kind)).toEqual(["page", "page", "page"]);
    expect(items({ query: "pla", mode: "database", trigger: null }, people, null).map((i) => i.label)).toEqual(["Explanations"]);
    expect(items({ query: "tod", mode: "mention", trigger: "@" }, [], null).map((i) => i.kind)).toEqual(["date"]);
  });
});

describe("page lines", () => {
  it("a subpage made anywhere adds no line; a line that's there is a link, and deleting it leaves the page", async () => {
    const t = await setup();
    const child = await t.client.createPage(t.home, "Child");
    await tick();
    await t.editor.sync.flush();
    await tick();
    expect(kinds(t.editor)).toEqual(["paragraph"]);

    // A line from Link to page (or an earlier version).
    t.editor.view.dispatch(t.editor.view.state.tr.setNodeAttribute(0, "kind", { type: "page", page: child.id }).insert(2, t.editor.view.state.schema.nodes.block!.create()).setMeta("addToHistory", false));
    await t.editor.sync.flush();
    expect(kinds(t.editor)).toEqual(["page", "paragraph"]);
    expect(t.editor.view.dom.querySelector(".page-block-link")!.textContent).toBe("Child");

    // Backspace on the line after it marks it, the cursor staying put; a second one deletes it, and only it.
    endOf(t.editor, 1);
    key(t.editor, "Backspace");
    expect(kinds(t.editor)).toEqual(["page", "paragraph"]);
    expect(t.editor.view.dom.querySelector(".page-block-armed")).not.toBeNull();
    key(t.editor, "Backspace");
    await tick();
    await t.editor.sync.flush();
    expect(kinds(t.editor)).toEqual(["paragraph"]);
    expect(await t.client.trash()).toEqual([]);
    expect((await t.client.listPages()).find((p) => p.id === child.id)?.parent).toBe(t.home);
    undo(t.editor.view.state, t.editor.view.dispatch);
    await tick();
    expect(kinds(t.editor)).toContain("page");
    expect(await t.client.trash()).toEqual([]);
  });

  it("/Page and /Full-page database make the page under this one, leave a mention of it and open it", async () => {
    const t = await setup();
    const mentions = () => {
      const found: string[] = [];
      t.editor.view.state.doc.descendants((n) => {
        if (n.type.name === "mention") found.push(n.attrs.page as string);
      });
      return found;
    };
    endOf(t.editor, 0);
    type(t.editor, "Notes /page");
    key(t.editor, "Enter");
    await t.editor.sync.flush();
    await tick();
    await tick();
    // No page line: a mention where "/page" was, then a space.
    expect(kinds(t.editor)).toEqual(["paragraph"]);
    expect(t.editor.view.state.doc.textContent).toBe("Notes \ufffc ");
    const pages = await t.client.listPages();
    const made = pages.find((p) => p.parent === t.home && p.kind === "page")!;
    expect(mentions()).toEqual([made.id]);
    expect(t.opened).toEqual([made.id]);
    // The mention reached the core before the page opened.
    expect(JSON.stringify((await t.client.openPage(t.home)).blocks)).toContain(made.id);

    type(t.editor, "/full");
    key(t.editor, "Enter");
    await t.editor.sync.flush();
    await tick();
    await tick();
    expect(kinds(t.editor)).toEqual(["paragraph"]);
    const db = (await t.client.listPages()).find((p) => p.parent === t.home && p.kind === "database")!;
    expect(mentions()).toEqual([made.id, db.id]);
    expect(t.opened).toEqual([made.id, db.id]);
  });

  it("deleting an inline database's block trashes it, and undo brings it back", async () => {
    const t = await setup();
    const { page: db } = await t.client.createDatabase(t.home, "Inline", true, "empty");
    await tick();
    await t.editor.sync.reload();
    expect(kinds(t.editor)).toEqual(["database", "paragraph"]);
    t.editor.view.dispatch(t.editor.view.state.tr.setSelection(NodeSelection.create(t.editor.view.state.doc, 0)).deleteSelection());
    await tick();
    expect((await t.client.trash()).map((p) => p.id)).toEqual([db.id]);
    undo(t.editor.view.state, t.editor.view.dispatch);
    await tick();
    expect(await t.client.trash()).toEqual([]);
  });

  it("the in-memory core adds lines only for inline databases, and moves those", async () => {
    const memory = new MemoryCore("none");
    const client = new CoreClient(memory.transport);
    const a = await client.createPage(null, "A");
    const b = await client.createPage(null, "B");
    const child = await client.createPage(a.id, "Child");
    await client.createPage(a.id, "Placed", true);
    await client.createDatabase(a.id, "Full", false, "empty");
    const kindsIn = async (id: PageId) => (await client.openPage(id)).blocks.map((x) => x.kind);
    expect(await kindsIn(a.id)).toEqual([{ type: "paragraph" }]);
    const { page: inline } = await client.createDatabase(a.id, "Inline", true, "empty");
    expect(memory.blocks(a.id).map((x) => x.kind)).toEqual([{ type: "database", database: inline.id, view: null }, { type: "paragraph" }]);
    await client.movePage(inline.id, b.id, 0);
    expect(memory.blocks(a.id).map((x) => x.kind)).toEqual([{ type: "paragraph" }]);
    expect(memory.blocks(b.id).map((x) => x.kind)).toEqual([{ type: "database", database: inline.id, view: null }, { type: "paragraph" }]);
    // A link to B in A counts as a backlink; Child being under A doesn't.
    const line = memory.blocks(a.id)[0]!.id;
    await client.edit(a.id, [{ type: "insertText", block: line, pos: 0, text: "￼" }]);
    await client.edit(a.id, [{ type: "format", block: line, start: 0, end: 1, mark: { type: "link", href: `drusite:page/${b.id}` }, on: true }]);
    expect(await client.backlinks(child.id)).toEqual([]);
    expect(await client.backlinks(b.id)).toEqual([{ page: a.id, block: line, text: "B" }]);
    // A block becomes a page, titled with its text, and stays as a mention of it.
    const made = await client.turnIntoPage(a.id, line);
    expect(made.title).toBe("B");
    const left = memory.blocks(a.id)[0]!;
    expect(left.kind).toEqual({ type: "paragraph" });
    expect(left.spans.map((s) => [s.text, s.marks.link])).toEqual([["￼", `drusite:page/${made.id}`]]);
  });
});
