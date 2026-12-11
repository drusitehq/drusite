// SPDX-License-Identifier: AGPL-3.0-or-later

// How a cell shows each kind of value (DRU-12): people and Created by / Last edited by as people,
// by their names as members, an agent as an agent; numbers, files, options and links.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, describe, expect, it } from "vitest";

import type { Cell, Person, PropertyDef, PropertyKind } from "../../core/types";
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
