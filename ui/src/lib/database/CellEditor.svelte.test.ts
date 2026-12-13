// SPDX-License-Identifier: AGPL-3.0-or-later

// A cell's editor that stays open to say a number isn't one, and what's clicked meanwhile: the
// editor is of the cell it was opened on, so another cell handed to it (a table that keeps one
// editor) is never written with what was typed for the first, the row's page opens the other
// property's own editor, a save still on its way when the editor is taken down closes nothing,
// and one tap beside a phone's sheet is one leaving, not two.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

import type { CoreClient } from "../../core/client";
import type { Cell, PropertyDef, PropertyKind, RowView, Schema, Value } from "../../core/types";
import CellEditor from "./CellEditor.svelte";
import RowProperties from "./RowProperties.svelte";

beforeAll(() => {
  // The popover watches its own size, which the test's DOM doesn't lay out.
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as never;
  Element.prototype.scrollIntoView ??= () => {};
});

const prop = (id: string, name: string, kind: PropertyKind, position: number): PropertyDef => ({ id, name, kind, options: [], position, description: null });
const NUM = prop("num", "Amount", { type: "number", format: "number" } as PropertyKind, 1);
const SITE = prop("site", "Site", { type: "url" }, 2);
const SCHEMA: Schema = { database: "db" as never, title: "Things", properties: [NUM, SITE], views: [], inline: false };
const cell = (property: string, value: Value | null, text: string) => ({ property, value, text, pages: [], computed: null, error: null }) as Cell;
const rowOf = (id: string, n: number): RowView => ({ id: id as never, title: id, cells: [cell("num", { type: "number", value: n }, String(n)), cell("site", null, "")] });

type Write = [row: string, prop: string, value: Value | null];

let views: ReturnType<typeof mount>[] = [];
const matchMedia = window.matchMedia;
afterEach(() => {
  for (const v of views) unmount(v);
  views = [];
  document.body.innerHTML = "";
  window.matchMedia = matchMedia;
});

/** Lets what was asked of the core come back, and the editor show it. */
async function settle() {
  for (let i = 0; i < 5; i++) await tick();
  await new Promise((r) => setTimeout(r));
  flushSync();
}

function type(field: HTMLInputElement, text: string) {
  field.value = text;
  field.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

const press = (el: Element, key: string) => el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
const down = (el: Element) => el.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
const dialogs = () => [...document.querySelectorAll<HTMLElement>('[role="dialog"]')];
const field = () => document.querySelector<HTMLInputElement>('[role="dialog"] .cell-number-input')!;
const alert = () => document.querySelector('[role="alert"]')?.textContent ?? "";

/** The editor on row A's number, held as a table holds it: one editor, handed what's edited. */
function open(setCell?: CoreClient["setCell"]) {
  const writes: Write[] = [];
  const asked = { writes, closed: 0 };
  const client = { setCell: setCell ?? (async (row: string, p: string, v: Value | null) => void writes.push([row, p, v])) } as never as CoreClient;
  const a = document.createElement("button");
  const b = document.createElement("button");
  document.body.append(a, b);
  const props = $state({ client, schema: SCHEMA, prop: NUM, row: rowOf("rowA", 1), anchor: a, onclose: () => void asked.closed++, onerror: (e: unknown) => { throw e; } });
  const view = mount(CellEditor, { target: document.body, props });
  views.push(view);
  flushSync();
  return { asked, props, a, b, view };
}

describe("an editor handed another cell", () => {
  it("closes, and what was typed for the first cell is never written to the other", async () => {
    const { asked, props, b } = open();
    await settle();
    type(field(), "abc");
    // A click on row B's Site: the press says why the number can't be kept, and the editor stays.
    down(b);
    await settle();
    expect(alert()).toContain("isn't a number");
    expect(asked.closed).toBe(0);
    // Then the click, and the table hands its one editor the cell clicked.
    props.row = rowOf("rowB", 2);
    props.prop = SITE;
    props.anchor = b;
    flushSync();
    await settle();
    expect(asked.closed).toBe(1);
    // A host slow to take it down: what's typed and saved meanwhile is still row A's number.
    type(field(), "12");
    press(field(), "Enter");
    await settle();
    expect(asked.writes).toEqual([["rowA", "num", { type: "number", value: 12 }]]);
  });

  it("isn't closed by the row read again, with the same cell in it", async () => {
    const { asked, props } = open();
    await settle();
    props.row = rowOf("rowA", 1);
    flushSync();
    await settle();
    expect(asked.closed).toBe(0);
    expect(dialogs()).toHaveLength(1);
  });
});

describe("a save still on its way", () => {
  it("closes nothing once the editor is taken down (Tab, then the next cell's editor opened)", async () => {
    let landed = () => {};
    const writes: Write[] = [];
    const { asked, view } = open(async (row, p, v) => {
      writes.push([row, p, v]);
      await new Promise<void>((r) => (landed = r));
    });
    await settle();
    type(field(), "7");
    press(field(), "Tab");
    await settle();
    expect(writes).toEqual([["rowA", "num", { type: "number", value: 7 }]]);
    expect(asked.closed).toBe(0);
    // The host opens the next cell's editor in its place before the core answers.
    views = views.filter((v) => v !== view);
    await unmount(view);
    landed();
    await settle();
    expect(asked.closed).toBe(0);
  });
});

describe("on a phone's sheet", () => {
  const phone = () => {
    window.matchMedia = ((q: string) => ({ matches: q.includes("max-width: 700px"), media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} })) as never;
  };
  /** One tap: the press, then the click it ends in. */
  const tap = (el: Element) => {
    down(el);
    el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  };

  it("one tap beside it says why a number can't be kept and stays; a second gives it up", async () => {
    phone();
    const { asked } = open();
    await settle();
    type(field(), "abc");
    tap(document.querySelector(".sheet-backdrop")!);
    await settle();
    expect(asked.closed).toBe(0);
    expect(alert()).toContain("isn't a number");
    expect(field().value).toBe("abc");

    tap(document.querySelector(".sheet-backdrop")!);
    await settle();
    expect(asked.closed).toBe(1);
    expect(asked.writes).toEqual([]);
  });

  it("one tap beside it saves a number that can be read, once", async () => {
    phone();
    const { asked } = open();
    await settle();
    type(field(), "5");
    tap(document.querySelector(".sheet-backdrop")!);
    await settle();
    expect(asked.writes).toEqual([["rowA", "num", { type: "number", value: 5 }]]);
    expect(asked.closed).toBe(1);
  });
});

describe("Escape", () => {
  it("says why first, and pressed again gives up what can't be read", async () => {
    const { asked } = open();
    await settle();
    type(field(), "abc");
    press(field(), "Escape");
    await settle();
    expect(asked.closed).toBe(0);
    expect(alert()).toContain("isn't a number");
    press(field(), "Escape");
    await settle();
    expect(asked.closed).toBe(1);
    expect(asked.writes).toEqual([]);
  });
});

describe("on a row's page", () => {
  it("another property clicked while a number is refused opens that property's own editor", async () => {
    const writes: Write[] = [];
    const client = {
      rowCells: async () => ({ schema: SCHEMA, row: rowOf("rowA", 1) }),
      subscribe: () => () => {},
      setCell: async (row: string, p: string, v: Value | null) => void writes.push([row, p, v]),
    } as never as CoreClient;
    views.push(mount(RowProperties, { target: document.body, props: { client, page: "rowA" as never, pages: [], onopen: () => {}, onerror: (e: unknown) => { throw e; } } }));
    await settle();
    const values = [...document.querySelectorAll<HTMLElement>(".prop-value")];
    expect(values).toHaveLength(2);

    values[0]!.click();
    await settle();
    type(field(), "abc");
    // A click on Site's value: the press, which the number's editor answers by saying why, then
    // the click, which opens Site's.
    down(values[1]!);
    await settle();
    expect(alert()).toContain("isn't a number");
    values[1]!.click();
    await settle();

    expect(dialogs()).toHaveLength(1);
    expect(dialogs()[0]!.getAttribute("aria-label")).toBe("Edit Site");
    expect(alert()).toBe("");
    const site = dialogs()[0]!.querySelector<HTMLTextAreaElement>("textarea")!;
    expect(site.value).toBe("");
    site.value = "example.com";
    site.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
    press(site, "Enter");
    await settle();
    expect(writes).toEqual([["rowA", "site", { type: "url", value: "https://example.com" }]]);
    expect(dialogs()).toHaveLength(0);
  });
});
