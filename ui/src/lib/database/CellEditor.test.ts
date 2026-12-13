// SPDX-License-Identifier: AGPL-3.0-or-later

// A cell's editor, against a core that only records what it's asked: options made one after
// another in an open editor are all kept, what can't be read as a number isn't saved as an empty
// cell, a relation offers every row of its database (not what a view's filter lets through), and
// a pasted link that isn't one is refused.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

import type { CoreClient } from "../../core/client";
import type { Cell, PageInfo, PropertyDef, PropertyKind, RowView, Schema, Value } from "../../core/types";
import CellEditor from "./CellEditor.svelte";

beforeAll(() => {
  // The popover watches its own size, which the test's DOM doesn't lay out.
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as never;
  Element.prototype.scrollIntoView ??= () => {};
});

const DB = "db" as never;
const prop = (kind: PropertyKind, options: PropertyDef["options"] = []): PropertyDef => ({ id: "p", name: "Prop", kind, options, position: 1, description: null });
const schemaOf = (p: PropertyDef): Schema => ({ database: DB, title: "Things", properties: [p], views: [], inline: false });
const rowOf = (value: Value | null, text = ""): RowView => ({ id: "row" as never, title: "Row", cells: [{ property: "p", value, text, pages: [], computed: null, error: null } as Cell] });
const page = (id: string, title: string, over: Partial<PageInfo> = {}): PageInfo => ({ id, parent: "db", title, children: [], kind: "page", icon: null, template: false, ...over }) as never as PageInfo;

/** What the editor asked the core for. */
interface Asked {
  cells: (Value | null)[];
  puts: PropertyDef[];
  views: number;
  closed: number;
}

let views: ReturnType<typeof mount>[] = [];
afterEach(() => {
  for (const v of views) unmount(v);
  views = [];
  document.body.innerHTML = "";
});

function open(p: PropertyDef, value: Value | null, pages: PageInfo[] = []) {
  const asked: Asked = { cells: [], puts: [], views: 0, closed: 0 };
  const schema = schemaOf(p);
  const client = {
    setCell: async (_row: string, _prop: string, v: Value | null) => void asked.cells.push(v),
    // As the core: the property is what was sent, an option left out is gone. The schema the
    // editor was given isn't refreshed here, as a table's isn't until it's read again.
    putProperty: async (_db: string, next: PropertyDef) => (asked.puts.push(structuredClone(next)), schemaOf(next)),
    listPages: async () => [page("db", "Things", { kind: "database", parent: null, children: pages.map((x) => x.id) as never }), ...pages],
    queryView: async () => (asked.views++, { schema, view: null, groups: [], shown: 0, total: pages.length }),
    createRow: async (_db: string, title: string) => page("new", title),
  } as never as CoreClient;
  const anchor = document.createElement("button");
  document.body.append(anchor);
  views.push(mount(CellEditor, { target: document.body, props: { client, schema, prop: p, row: rowOf(value), anchor, onclose: () => asked.closed++, onerror: (e: unknown) => { throw e; } } }));
  flushSync();
  // The one just opened (a test may open two).
  const dialog = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].at(-1)!;
  return { asked, dialog };
}

/** Lets what was asked of the core come back, and the editor show it. */
async function settle() {
  for (let i = 0; i < 5; i++) await tick();
  await new Promise((r) => setTimeout(r));
  flushSync();
}

function type(field: HTMLInputElement | HTMLTextAreaElement, text: string) {
  field.value = text;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

const press = (el: Element, key: string) => el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

describe("options", () => {
  const A = { id: "a", name: "Gardening", color: "red" as const, group: null, position: 0 };

  it("a second option made in the open editor keeps the first", async () => {
    const { asked, dialog } = open(prop({ type: "multiSelect" }, [A]), null);
    const search = dialog.querySelector<HTMLInputElement>(".option-search")!;
    type(search, "Cooking");
    press(search, "Enter");
    await settle();
    type(search, "Reading");
    press(search, "Enter");
    await settle();
    // The bug: the second write listed what the editor opened with plus "Reading", and the
    // core, dropping what's left out, deleted "Cooking" from under the row that had it.
    expect(asked.puts).toHaveLength(2);
    expect(asked.puts[1]!.options.map((o) => o.name)).toEqual(["Gardening", "Cooking", "Reading"]);
    expect(new Set(asked.puts[1]!.options.map((o) => o.position)).size).toBe(3);
    // Both are chosen, and both show as chosen.
    const last = asked.cells.at(-1);
    expect(last?.type === "multiSelect" && last.value).toHaveLength(2);
    expect([...dialog.querySelectorAll(".option-picked .chip-name")].map((c) => c.textContent)).toEqual(["Cooking", "Reading"]);
  });

  it("a name that's there already picks that option instead of making it twice", async () => {
    const { asked, dialog } = open(prop({ type: "multiSelect" }, [A]), null);
    const search = dialog.querySelector<HTMLInputElement>(".option-search")!;
    type(search, "Cooking");
    press(search, "Enter");
    await settle();
    type(search, "  cooking ");
    expect(dialog.querySelector(".option-row.create")).toBeNull();
    expect(asked.puts).toHaveLength(1);
  });

  it("a status always has an option: the chosen one can't be taken off", async () => {
    const S = { id: "s", name: "Doing", color: "blue" as const, group: "inProgress" as const, position: 0 };
    const { asked, dialog } = open(prop({ type: "status" }, [S]), { type: "status", value: "s" });
    await settle();
    expect(dialog.querySelector(".option-picked .chip-x")).toBeNull();
    press(dialog.querySelector(".option-search")!, "Backspace");
    dialog.querySelector<HTMLElement>('[role="option"]')!.click();
    await settle();
    expect(asked.cells).toEqual([]);
    expect(asked.closed).toBe(1);
  });
});

describe("a number", () => {
  const number = prop({ type: "number", format: "number" });

  it("that can't be read isn't saved as an empty cell: the editor stays and says why", async () => {
    const { asked, dialog } = open(number, { type: "number", value: 42 });
    const field = dialog.querySelector<HTMLInputElement>(".cell-number-input")!;
    expect(field.value).toBe("42");
    type(field, "42 kg");
    press(field, "Enter");
    await settle();
    // The bug: the cell was cleared, with nothing said.
    expect(asked.cells).toEqual([]);
    expect(asked.closed).toBe(0);
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain("That isn't a number.");
    expect(field.getAttribute("aria-invalid")).toBe("true");
    // Put right, it saves.
    type(field, "43");
    expect(dialog.querySelector('[role="alert"]')).toBeNull();
    press(field, "Enter");
    await settle();
    expect(asked.cells).toEqual([{ type: "number", value: 43 }]);
    expect(asked.closed).toBe(1);
  });

  it("emptied on purpose is cleared, and one left as it was isn't written", async () => {
    const cleared = open(number, { type: "number", value: 42 });
    const field = cleared.dialog.querySelector<HTMLInputElement>(".cell-number-input")!;
    type(field, "");
    press(field, "Enter");
    await settle();
    expect(cleared.asked.cells).toEqual([null]);
    const same = open(number, { type: "number", value: 42 });
    press(same.dialog.querySelector(".cell-number-input")!, "Enter");
    await settle();
    expect(same.asked.cells).toEqual([]);
    expect(same.asked.closed).toBe(1);
  });

  it("a length of time has the whole keyboard, another number the number pad", () => {
    const plain = open(number, null).dialog.querySelector(".cell-number-input")!;
    expect(plain.getAttribute("inputmode")).toBe("decimal");
    const duration = open(prop({ type: "number", format: "duration" }), { type: "number", value: 3900 }).dialog.querySelector<HTMLInputElement>(".cell-number-input")!;
    // It edits as words ("1 h 05 min"), which a number pad can't type.
    expect(duration.value).toBe("1 h 05 min");
    expect(duration.hasAttribute("inputmode")).toBe(false);
  });
});

describe("a relation", () => {
  const relation = (single: boolean) => prop({ type: "relation", database: DB, twin: null, mirror: false, single });
  const rows = [page("r1", "Kitchen garden"), page("r2", "Reading list"), page("r3", "Trip to Lisbon"), page("tpl", "A template", { template: true })];

  it("offers every row of its database, whatever a view filters, the linked ones first", async () => {
    const { asked, dialog } = open(relation(false), { type: "relation", value: ["r3" as never] }, rows);
    expect(dialog.textContent).toContain("Loading…");
    await settle();
    // The bug: the rows came from the database's first view, filter and all.
    expect(asked.views).toBe(0);
    const options = [...dialog.querySelectorAll('[role="option"]')];
    expect(options.map((o) => o.textContent?.trim())).toEqual(["Trip to Lisbon", "Kitchen garden", "Reading list"]);
    expect(options[0]!.getAttribute("aria-selected")).toBe("true");
    // An option holds no button of its own: its Open is beside it.
    for (const o of options) expect(o.querySelector("button")).toBeNull();
  });

  it("is searched and picked with the keyboard", async () => {
    const { asked, dialog } = open(relation(false), null, rows);
    await settle();
    const search = dialog.querySelector<HTMLInputElement>('[role="combobox"]')!;
    type(search, "list");
    expect(dialog.querySelector(".page-row.lit")?.textContent).toContain("Reading list");
    press(search, "Enter");
    await settle();
    expect(asked.cells).toEqual([{ type: "relation", value: ["r2"] }]);
    // Several can be linked: it stays open.
    expect(asked.closed).toBe(0);
    type(search, "");
    press(search, "ArrowDown");
    flushSync();
    expect(search.getAttribute("aria-activedescendant")).toBe(dialog.querySelector(".page-row.lit [role=option]")?.id);
  });

  it("limited to one page, closes once it's picked", async () => {
    const { asked, dialog } = open(relation(true), null, rows);
    await settle();
    dialog.querySelector<HTMLElement>('[role="option"]')!.click();
    await settle();
    expect(asked.cells).toEqual([{ type: "relation", value: ["r1"] }]);
    expect(asked.closed).toBe(1);
  });

  it("says when there's nothing to pick, or nothing matches", async () => {
    const { dialog } = open(relation(false), null, []);
    await settle();
    expect(dialog.textContent).toContain("No pages yet. Type a name to make one.");
    type(dialog.querySelector<HTMLInputElement>('[role="combobox"]')!, "Zed");
    expect(dialog.textContent).toContain("No page matches “Zed”.");
    expect(dialog.querySelector(".option-row.create")?.textContent).toContain("New page “Zed”");
  });
});

describe("files", () => {
  const files = prop({ type: "files" });
  const there = { name: "plan.pdf", url: "https://example.com/plan.pdf", blob: null };

  it("a link with a stray % is added, not lost to an error", async () => {
    const { asked, dialog } = open(files, { type: "files", value: [there] });
    const field = dialog.querySelector<HTMLInputElement>("input.cell-input")!;
    type(field, "https://x.test/100%");
    press(field, "Enter");
    await settle();
    expect(asked.cells).toEqual([{ type: "files", value: [there, { name: "100%", url: "https://x.test/100%", blob: null }] }]);
  });

  it("text that isn't a link is refused, and stays to be put right", async () => {
    const { asked, dialog } = open(files, null);
    const field = dialog.querySelector<HTMLInputElement>("input.cell-input")!;
    type(field, "hello");
    press(field, "Enter");
    await settle();
    expect(asked.cells).toEqual([]);
    expect(field.value).toBe("hello");
    expect(dialog.querySelector('[role="alert"]')).not.toBeNull();
    // A bare host is a link, and gets its scheme.
    type(field, "example.com/a%20b.pdf");
    press(field, "Enter");
    await settle();
    expect(asked.cells).toEqual([{ type: "files", value: [{ name: "a b.pdf", url: "https://example.com/a%20b.pdf", blob: null }] }]);
  });

  it("the keyboard starts in the link's field, not on a file's Remove or on Upload", () => {
    const { dialog } = open(files, { type: "files", value: [there] });
    const first = dialog.querySelector<HTMLElement>("[data-autofocus]");
    expect(first?.getAttribute("aria-label")).toBe("Paste a link…");
    expect(dialog.querySelectorAll("[data-autofocus]")).toHaveLength(1);
  });
});
