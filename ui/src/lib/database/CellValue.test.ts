// SPDX-License-Identifier: AGPL-3.0-or-later

// How a cell shows each kind of value (DRU-12): people and Created by / Last edited by as people,
// by their names as members, an agent as an agent; numbers, files, options and links. A link
// that isn't one is plain text (so its click edits it), a phone number dials, and a worked-out
// date reads as a Date cell beside it does, in the app's language.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { Cell, Person, PropertyDef, PropertyKind } from "../../core/types";
import { useLanguage } from "../i18n/i18n";
import CellValue from "./CellValue.svelte";

const prop = (kind: PropertyKind, options: PropertyDef["options"] = []): PropertyDef => ({ id: "p", name: "Prop", kind, options, position: 1, description: null });
const cell = (over: Partial<Cell>): Cell => ({ property: "p", value: null, text: "", pages: [], computed: null, error: null, ...over }) as Cell;

let views: ReturnType<typeof mount>[] = [];
afterEach(() => {
  for (const v of views) unmount(v);
  views = [];
  document.body.innerHTML = "";
});

function show(props: Record<string, unknown>): HTMLElement {
  const target = document.createElement("div");
  document.body.append(target);
  views.push(mount(CellValue, { target, props: props as never }));
  flushSync();
  return target;
}

const ada: Person = { id: "ada@example.com", name: "ada", email: "ada@example.com" };
const hermes: Person = { id: "agent:1", name: "Hermes", email: null, agent: true };

describe("people in a cell", () => {
  it("Last edited by is a person, by their name as a member", () => {
    const el = show({
      prop: prop({ type: "editedBy" }),
      cell: cell({ computed: { type: "person", value: ada }, text: "ada" }),
      who: (p: Person) => (p.id === "ada@example.com" ? { ...p, name: "Ada Lovelace" } : p),
    });
    expect(el.querySelector(".person-name")?.textContent).toBe("Ada Lovelace");
    expect(el.querySelector(".person-avatar")?.textContent).toBe("A");
    expect(el.querySelector(".person.agent")).toBeNull();
  });

  it("an agent shows as an agent, with its own name and the agent's icon", () => {
    const el = show({ prop: prop({ type: "createdBy" }), cell: cell({ computed: { type: "person", value: hermes }, text: "Hermes" }) });
    const p = el.querySelector(".person.agent");
    expect(p?.textContent).toContain("Hermes");
    expect(p?.getAttribute("title")).toBe("Hermes (agent)");
    expect(p?.querySelector(".agent-avatar svg")).not.toBeNull();
  });

  it("more people than fit say how many more", () => {
    const people = ["a", "b", "c", "d"].map((n) => ({ id: `${n}@x.org`, name: n, email: `${n}@x.org` }));
    const el = show({ prop: prop({ type: "people" }), cell: cell({ value: { type: "people", value: people }, text: "a, b, c, d" }), max: 2 });
    expect(el.querySelectorAll(".person")).toHaveLength(2);
    expect(el.querySelector(".person-more")?.textContent).toBe("+2");
  });

  it("wrapping, \"+N\" stays with the last name shown", () => {
    const people = ["a", "b", "c", "d", "e"].map((n) => ({ id: `${n}@x.org`, name: n, email: `${n}@x.org` }));
    const el = show({ prop: prop({ type: "people" }), cell: cell({ value: { type: "people", value: people }, text: "a, b, c, d, e" }), max: 3, wrap: true });
    expect(el.querySelectorAll(".person")).toHaveLength(3);
    const tail = el.querySelector(".person-tail");
    expect(tail?.querySelector(".person")?.textContent).toContain("c");
    expect(tail?.querySelector(".person-more")?.textContent).toBe("+2");
    expect(el.querySelectorAll(".person-more")).toHaveLength(1);
  });
});

describe("other values", () => {
  it("files are links to each file, by name", () => {
    const el = show({
      prop: prop({ type: "files" }),
      cell: cell({ value: { type: "files", value: [{ name: "plan.pdf", url: "https://example.com/plan.pdf", blob: null }, { name: "photo.jpg", url: null, blob: "b".repeat(64) }] }, text: "plan.pdf, photo.jpg" }),
    });
    const links = [...el.querySelectorAll("a.file-chip")];
    expect(links.map((a) => a.textContent)).toEqual(["plan.pdf", "photo.jpg"]);
    expect(links[0]?.getAttribute("href")).toBe("https://example.com/plan.pdf");
  });

  it("a link opens through the app, and only opens", () => {
    const opened: string[] = [];
    const el = show({ prop: prop({ type: "url" }), cell: cell({ value: { type: "url", value: "https://example.com" }, text: "https://example.com" }), onweb: (h: string) => opened.push(h) });
    const a = el.querySelector("a.cell-link") as HTMLAnchorElement;
    // (That it doesn't start the cell's edit too is the e2e test's: cells.spec.ts.)
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    a.dispatchEvent(click);
    expect(opened).toEqual(["https://example.com"]);
    expect(click.defaultPrevented).toBe(true);
  });

  it("a number is marked as one, and a status has its dot", () => {
    const n = show({ prop: prop({ type: "number", format: "number" }), cell: cell({ value: { type: "number", value: 5 }, text: "5" }) });
    expect(n.querySelector(".cell-text.number")?.textContent).toBe("5");
    const s = show({
      prop: prop({ type: "status" }, [{ id: "s", name: "In progress", color: "blue", group: "inProgress", position: 0 }]),
      cell: cell({ value: { type: "status", value: "s" }, text: "In progress" }),
    });
    expect(s.querySelector(".chip.status-chip .status-dot")).not.toBeNull();
    expect(s.querySelector(".chip")?.textContent).toBe("In progress");
  });
});

describe("links", () => {
  const url = (value: string, onweb?: (h: string) => void) => show({ prop: prop({ type: "url" }), cell: cell({ value: { type: "url", value }, text: value }), onweb });

  it("an address kept without its scheme opens at https://", () => {
    const opened: string[] = [];
    const a = url("example.com/garden", (h) => opened.push(h)).querySelector("a.cell-link") as HTMLAnchorElement;
    // The bug: the link showed underlined, and its click did nothing at all.
    expect(a.getAttribute("href")).toBe("https://example.com/garden");
    expect(a.textContent).toBe("example.com/garden");
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(opened).toEqual(["https://example.com/garden"]);
  });

  it("what isn't an address is plain text, not a link that goes nowhere", () => {
    const el = url("ask Sam");
    expect(el.querySelector("a")).toBeNull();
    expect(el.querySelector(".cell-text")?.textContent).toBe("ask Sam");
    const mail = show({ prop: prop({ type: "email" }), cell: cell({ value: { type: "email", value: "ada at example" }, text: "ada at example" }) });
    expect(mail.querySelector("a")).toBeNull();
    // An address of a kind Drusite doesn't open is kept, and shown as it is.
    const other = url("obsidian://open?vault=Notes");
    expect(other.querySelector("a")).toBeNull();
    expect(other.querySelector(".cell-text")?.textContent).toBe("obsidian://open?vault=Notes");
  });

  it("an email writes to it, and a phone number dials it", () => {
    const mail = show({ prop: prop({ type: "email" }), cell: cell({ value: { type: "email", value: "ada@example.com" }, text: "ada@example.com" }) });
    expect(mail.querySelector("a.cell-link")?.getAttribute("href")).toBe("mailto:ada@example.com");
    const phone = show({ prop: prop({ type: "phone" }), cell: cell({ value: { type: "phone", value: "+1 (555) 010-2000" }, text: "+1 (555) 010-2000" }) });
    const a = phone.querySelector("a.cell-link") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe("tel:+15550102000");
    expect(a.textContent).toBe("+1 (555) 010-2000");
    // (Its click is left to the system, which dials: `tel:` isn't the app's to open.)
  });
});

describe("dates in another language", () => {
  afterEach(() => useLanguage("en"));

  it("a worked-out date (Created time, a date formula) reads as a Date cell does", () => {
    useLanguage("de");
    const stored = show({ prop: prop({ type: "date" }), cell: cell({ value: { type: "date", value: { start: "2026-12-09", end: null } }, text: "December 9, 2026" }) });
    const created = show({ prop: prop({ type: "createdTime" }), cell: cell({ computed: { type: "date", value: { start: "2026-12-09", end: null } }, text: "December 9, 2026" }) });
    // The bug: the core's English text, beside a Date cell in German.
    expect(stored.textContent?.trim()).toBe("9. Dezember 2026");
    expect(created.textContent?.trim()).toBe(stored.textContent?.trim());
  });

  it("in English both are the core's text", () => {
    const created = show({ prop: prop({ type: "editedTime" }), cell: cell({ computed: { type: "date", value: { start: "2026-12-09T10:30", end: null } }, text: "December 9, 2026 10:30 AM" }) });
    expect(created.textContent?.trim()).toBe("December 9, 2026 10:30 AM");
  });
});

describe("a link on a touch screen", () => {
  afterEach(() => vi.unstubAllGlobals());

  /** A link's cell, as the table and a row's page draw one that edits (`inCell`) or a card does. */
  function tapped(inCell: boolean) {
    // Nothing hovers: the cell's Edit button, which a pointer brings up, never shows.
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(hover: none)" }));
    const opened: string[] = [];
    const target = document.createElement("div");
    if (inCell) {
      target.className = "cell-btn";
      target.setAttribute("role", "button");
    }
    document.body.append(target);
    views.push(mount(CellValue, { target, props: { prop: prop({ type: "url" }), cell: cell({ value: { type: "url", value: "https://example.com" }, text: "https://example.com" }), onweb: (h: string) => opened.push(h) } as never }));
    flushSync();
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    target.querySelector("a.cell-link")!.dispatchEvent(click);
    return { opened, click };
  }

  it("in a cell that edits, the tap is the cell's: its editor opens, with the link's Open in it", () => {
    // The bug: the tap opened the link and nothing could edit it, a long address filling the cell.
    const { opened, click } = tapped(true);
    expect(opened).toEqual([]);
    expect(click.defaultPrevented).toBe(true);
  });

  it("on a card, which doesn't edit, the tap opens the link", () => {
    expect(tapped(false).opened).toEqual(["https://example.com"]);
  });
});
