// SPDX-License-Identifier: AGPL-3.0-or-later

// A property's form: nothing changes until Save (a column's Wrap content with the rest), option
// names can't be blank or the same, Enter in an option goes on to the next, options are moved by
// their handles (a status's within its groups), a status made from
// another type starts with options, a relation made from another type can still be pointed
// somewhere, and a rollup with no relation can't be saved.

import { flushSync, mount, tick, unmount } from "svelte";
import { afterEach, beforeAll, describe, expect, it } from "vitest";

import type { CoreClient } from "../../core/client";
import type { PageInfo, PropertyDef, PropertyKind, Schema } from "../../core/types";
import PropertyForm from "./PropertyForm.svelte";

beforeAll(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as never;
  Element.prototype.scrollIntoView ??= () => {};
});

const DB = "db" as never;
const prop = (id: string, name: string, kind: PropertyKind, options: PropertyDef["options"] = []): PropertyDef => ({ id, name, kind, options, position: 1, description: null });
const option = (id: string, name: string, position: number) => ({ id, name, color: "red" as const, group: null, position });
const title = prop("title", "Name", { type: "title" });

let views: ReturnType<typeof mount>[] = [];
afterEach(() => {
  for (const v of views) unmount(v);
  views = [];
  document.body.innerHTML = "";
});

function open(editing: PropertyDef | null, others: PropertyDef[] = [], more: Record<string, unknown> = {}) {
  const saved: { property: PropertyDef; twin: string | null }[] = [];
  const schema: Schema = { database: DB, title: "Things", properties: [title, ...others, ...(editing ? [editing] : [])], views: [], inline: false };
  const client = {
    putProperty: async (_db: string, property: PropertyDef, twin: string | null) => (saved.push({ property: structuredClone(property), twin }), schema),
    database: async () => schema,
    checkFormula: async () => ({ error: null, result: null }),
  } as never as CoreClient;
  const anchor = document.createElement("button");
  document.body.append(anchor);
  const databases = [{ id: "db", title: "Things" }, { id: "other", title: "Projects" }] as never as PageInfo[];
  views.push(mount(PropertyForm, { target: document.body, props: { client, schema, prop: editing, anchor, databases, onclose: () => {}, onerror: (e: unknown) => { throw e; }, ...more } }));
  flushSync();
  const form = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].at(-1)!;
  const submit = () => form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
  return { saved, form, submit };
}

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

/** Picks `name` in the type list, opened from the Type row. */
async function pickType(form: HTMLElement, name: string) {
  form.querySelector<HTMLElement>(".prop-type")!.click();
  flushSync();
  await settle();
  const found = [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((o) => o.textContent?.trim() === name);
  if (!found) throw new Error(`no type ${name}`);
  found.click();
  await settle();
}

const names = (form: HTMLElement) => [...form.querySelectorAll<HTMLInputElement>(".option-edit .input")];

describe("options", () => {
  const tags = () => prop("tags", "Tags", { type: "multiSelect" }, [option("a", "Gardening", 0), option("b", "Cooking", 5)]);

  it("a blank name, or the same name twice, is said and isn't saved", async () => {
    const { saved, form, submit } = open(tags());
    type(names(form)[1]!, "  ");
    expect(submit().disabled).toBe(true);
    expect(form.querySelector('[role="alert"]')?.textContent).toContain("Give every option a name.");
    expect(names(form)[1]!.getAttribute("aria-invalid")).toBe("true");
    type(names(form)[1]!, "gardening");
    expect(form.querySelector('[role="alert"]')?.textContent).toContain("Two options have the same name.");
    form.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await settle();
    expect(saved).toEqual([]);
    type(names(form)[1]!, "Baking");
    expect(submit().disabled).toBe(false);
    submit().click();
    await settle();
    expect(saved[0]!.property.options.map((o) => [o.name, o.position])).toEqual([["Gardening", 0], ["Baking", 1]]);
  });

  it("Enter in an option's name goes on to a new option, and doesn't save the form", async () => {
    const { saved, form } = open(tags());
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    names(form)[1]!.dispatchEvent(enter);
    await settle();
    expect(enter.defaultPrevented).toBe(true);
    expect(names(form).map((f) => f.value)).toEqual(["Gardening", "Cooking", "Option 3"]);
    expect(document.activeElement).toBe(names(form)[2]);
    expect(saved).toEqual([]);
  });

  it("a new option comes after the last, even once one has been taken off", async () => {
    const { saved, form, submit } = open(tags());
    form.querySelector<HTMLElement>('button[aria-label="Remove Gardening"]')!.click();
    flushSync();
    // Rows that had it lose it: said before it's saved.
    expect(form.textContent).toContain("Rows that have an option taken off here lose it when this is saved.");
    form.querySelector<HTMLElement>(".prop-add-row")!.click();
    await settle();
    submit().click();
    await settle();
    const positions = saved[0]!.property.options.map((o) => o.position);
    expect(new Set(positions).size).toBe(positions.length);
    expect(saved[0]!.property.options.map((o) => o.name)).toEqual(["Cooking", "Option 2"]);
  });

  it("the arrow keys on an option's handle move it, the keyboard stays on it, and Save keeps the order", async () => {
    const { saved, form, submit } = open(prop("tags", "Tags", { type: "multiSelect" }, [option("a", "Gardening", 0), option("b", "Cooking", 1), option("c", "Reading", 2)]));
    const handle = (name: string) => form.querySelector<HTMLElement>(`button[aria-label="Move ${name}"]`)!;
    const press = (el: HTMLElement, key: string) => el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    // The bug: options couldn't be put in another order at all.
    handle("Reading").focus();
    press(handle("Reading"), "ArrowUp");
    await settle();
    expect(names(form).map((f) => f.value)).toEqual(["Gardening", "Reading", "Cooking"]);
    expect(document.activeElement).toBe(handle("Reading"));
    press(handle("Gardening"), "ArrowDown");
    press(handle("Gardening"), "ArrowDown");
    // Past the last place it stays last.
    press(handle("Gardening"), "ArrowDown");
    await settle();
    expect(names(form).map((f) => f.value)).toEqual(["Reading", "Cooking", "Gardening"]);
    submit().click();
    await settle();
    expect(saved[0]!.property.options.map((o) => [o.name, o.position])).toEqual([["Reading", 0], ["Cooking", 1], ["Gardening", 2]]);
  });

  it("a status's options stay by group: as a board shows them, moved within one, and to the end of a new one", async () => {
    const status = (id: string, name: string, group: "toDo" | "inProgress" | "complete", position: number) => ({ ...option(id, name, position), group });
    // Saved before options were kept by group: an in-progress one after the done one.
    const { saved, form, submit } = open(prop("stage", "Status", { type: "status" }, [status("a", "Not started", "toDo", 0), status("b", "In progress", "inProgress", 1), status("c", "Done", "complete", 2), status("d", "PR Ready", "inProgress", 3)]));
    expect(names(form).map((f) => f.value)).toEqual(["Not started", "In progress", "PR Ready", "Done"]);
    const press = (name: string, key: string) => form.querySelector<HTMLElement>(`button[aria-label="Move ${name}"]`)!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
    // Within its group, and no further.
    press("PR Ready", "ArrowUp");
    press("PR Ready", "ArrowUp");
    press("Done", "ArrowUp");
    await settle();
    expect(names(form).map((f) => f.value)).toEqual(["Not started", "PR Ready", "In progress", "Done"]);
    // A new option is a to-do: last of those.
    form.querySelector<HTMLElement>(".prop-add-row")!.click();
    await settle();
    expect(names(form).map((f) => f.value)).toEqual(["Not started", "Option 5", "PR Ready", "In progress", "Done"]);
    expect(document.activeElement).toBe(names(form)[1]);
    // Put in another group: to the end of it.
    form.querySelector<HTMLElement>('button[aria-label="Group of Option 5"]')!.click();
    await settle();
    [...document.querySelectorAll<HTMLElement>('[role="listbox"] [role="option"]')].find((o) => o.textContent?.trim() === "Complete")!.click();
    await settle();
    expect(names(form).map((f) => f.value)).toEqual(["Not started", "PR Ready", "In progress", "Done", "Option 5"]);
    submit().click();
    await settle();
    expect(saved[0]!.property.options.map((o) => [o.name, o.group, o.position])).toEqual([
      ["Not started", "toDo", 0],
      ["PR Ready", "inProgress", 1],
      ["In progress", "inProgress", 2],
      ["Done", "complete", 3],
      ["Option 5", "complete", 4],
    ]);
  });
});

describe("a change of type", () => {
  it("to Status starts with an option in each group, there to be changed before it's saved", async () => {
    const { saved, form, submit } = open(prop("stage", "Stage", { type: "text" }));
    await pickType(form, "Status");
    // The bug: a status made from a text property had no options at all.
    expect(names(form).map((f) => f.value)).toEqual(["Not started", "In progress", "Done"]);
    expect(form.textContent).toContain("aren't converted");
    submit().click();
    await settle();
    expect(saved[0]!.property.kind.type).toBe("status");
    expect(saved[0]!.property.options.map((o) => o.group)).toEqual(["toDo", "inProgress", "complete"]);
  });

  it("to Relation can still choose its database, and whether it shows on the other side", async () => {
    const { saved, form, submit } = open(prop("link", "Link", { type: "text" }));
    await pickType(form, "Relation");
    // The bug: "Related to" was fixed on this same database for any property that wasn't new.
    expect(form.querySelector<HTMLButtonElement>('button[aria-label="Related database"]')!.disabled).toBe(false);
    expect(form.querySelector('[role="switch"]')).not.toBeNull();
    submit().click();
    await settle();
    expect(saved[0]!.twin).toBe("Things");
  });

  it("back to the type it had keeps what that type was set to", async () => {
    const relation = prop("link", "Link", { type: "relation", database: "other" as never, twin: null, mirror: false, single: true });
    const { saved, form, submit } = open(relation);
    await pickType(form, "Text");
    await pickType(form, "Relation");
    // Saved once, its database is fixed.
    expect(form.querySelector<HTMLButtonElement>('button[aria-label="Related database"]')!.disabled).toBe(true);
    submit().click();
    await settle();
    expect(saved[0]!.property.kind).toEqual(relation.kind);
    expect(saved[0]!.twin).toBeNull();
  });
});

describe("what waits for Save", () => {
  it("a column's Wrap content is saved with the rest, and given up with it", async () => {
    const wraps: boolean[] = [];
    const { form, submit } = open(prop("does", "Does", { type: "text" }), [], { wrap: false, onwrap: (on: boolean) => wraps.push(on) });
    form.querySelector<HTMLElement>('[role="switch"]')!.click();
    flushSync();
    // The bug: it was written the moment it was switched, in a form whose Cancel undoes the rest.
    expect(wraps).toEqual([]);
    submit().click();
    await settle();
    expect(wraps).toEqual([true]);
  });

  it("a name another property has is refused; no name is given one that's free", async () => {
    const points = prop("points", "Points", { type: "number", format: "number" });
    const renamed = open(prop("score", "Score", { type: "text" }), [points]);
    type(renamed.form.querySelector<HTMLInputElement>('input[aria-label="Property name"]')!, "points");
    expect(renamed.submit().disabled).toBe(true);
    expect(renamed.form.querySelector('[role="alert"]')?.textContent).toContain("Another property has this name.");

    const added = open(null, [prop("text", "Text", { type: "text" })]);
    added.submit().click();
    await settle();
    expect(added.saved[0]!.property.name).toBe("Text 2");
  });

  it("a rollup with no relation to sum up can't be added", async () => {
    const { form, submit } = open(null);
    await pickType(form, "Rollup");
    expect(form.textContent).toContain("Add a relation first.");
    expect(submit().disabled).toBe(true);
  });
});
