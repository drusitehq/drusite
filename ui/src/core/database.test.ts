// SPDX-License-Identifier: AGPL-3.0-or-later

// Databases in the in-memory core. Unique IDs, held to the core's rules (`drusite_crdt`'s `database`): an
// ID property added or changed to later numbers the rows already there, oldest first, the
// trash's too; rows with a number keep it; new rows count on from the highest. And views: the
// cases the Rust core answers too (`crates/drusite-db/tests/view-cases.json`), so a filter, sort
// or group can't mean one thing in the app and another in the browser tests.

import { afterEach, describe, expect, it, vi } from "vitest";

import { CoreClient } from "./client";
import { MemoryCore } from "./memory";
import type { Command, Filter, PageId, PropertyDef, Response, RowGroup, Value, View } from "./types";

function setup() {
  const memory = new MemoryCore("blank");
  return new CoreClient(memory.transport);
}

const idProperty = (id: string, prefix: string | null): PropertyDef => ({
  id,
  name: "ID",
  kind: { type: "uniqueId", prefix },
  options: [],
  position: 10,
  description: null,
});

/** Each row's ID as the first view shows it. */
async function shown(client: CoreClient, db: PageId, rows: PageId[]): Promise<string[]> {
  const view = await client.queryView(db, null);
  const all = view.groups.flatMap((g) => g.rows);
  return rows.map((r) => all.find((x) => x.id === r)?.cells.find((c) => c.property === "uid")?.text ?? "missing");
}

describe("unique IDs", () => {
  it("an ID property added later numbers the rows already there, and new rows count on", async () => {
    const client = setup();
    const { page: db } = await client.createDatabase(null, "Tasks", false, "tasks");
    const rows: PageId[] = [];
    for (const t of ["Sow", "Water", "Weed", "Harvest"]) rows.push((await client.createRow(db.id, t, [], null)).id);
    await client.deletePage(rows[2]!);

    await client.putProperty(db.id, idProperty("uid", "DRU"));
    expect(await shown(client, db.id, [rows[0]!, rows[1]!, rows[3]!])).toEqual(["DRU-1", "DRU-2", "DRU-4"]);
    const next = (await client.createRow(db.id, "Compost", [], null)).id;
    await client.restorePage(rows[2]!);
    expect(await shown(client, db.id, [rows[2]!, next])).toEqual(["DRU-3", "DRU-5"]);
  });

  it("a property changed to an ID numbers every row", async () => {
    const client = setup();
    const { page: db } = await client.createDatabase(null, "Tasks", false, "empty");
    const rows: PageId[] = [];
    for (const t of ["a", "b", "c"]) rows.push((await client.createRow(db.id, t, [], null)).id);
    const points: PropertyDef = { ...idProperty("uid", null), name: "Points", kind: { type: "number", format: "number" } };
    await client.putProperty(db.id, points);
    await client.setCell(rows[1]!, "uid", { type: "number", value: 40 });
    await client.putProperty(db.id, { ...points, kind: { type: "uniqueId", prefix: null } });
    expect(await shown(client, db.id, rows)).toEqual(["1", "2", "3"]);
  });

  it("rows with no number get the next ones when shown, and numbered rows keep theirs", async () => {
    const client = setup();
    const { page: db } = await client.createDatabase(null, "Tasks", false, "tasks");
    const rows: PageId[] = [];
    for (let i = 0; i < 8; i++) rows.push((await client.createRow(db.id, `Task ${i}`, [], null)).id);
    await client.putProperty(db.id, idProperty("uid", "DRU"));
    for (const [i, r] of rows.entries()) await client.setCell(r, "uid", i >= 5 ? { type: "uniqueId", value: i - 4 } : null);
    expect(await shown(client, db.id, rows)).toEqual(["DRU-4", "DRU-5", "DRU-6", "DRU-7", "DRU-8", "DRU-1", "DRU-2", "DRU-3"]);
    const next = (await client.createRow(db.id, "Next", [], null)).id;
    expect(await shown(client, db.id, [next])).toEqual(["DRU-9"]);
  });
});

// ---- Views: the cases both cores answer alike ----

interface CaseGroup {
  key?: string;
  label?: string;
  value?: Value | null;
  hidden?: boolean;
  rows: string[];
}

interface ViewCase {
  name: string;
  today?: string;
  weekStart?: number;
  filter?: Filter | null;
  sorts?: View["sorts"];
  group?: View["group"];
  layout?: View["layout"];
  rows?: string[];
  groups?: CaseGroup[];
  shown?: number;
  total?: number;
}

interface CaseTable {
  name: string;
  /** `rust` for a table of formulas or rollups, which the in-memory core doesn't compute. */
  only?: string;
  today: string;
  properties: PropertyDef[];
  rows: { title: string; values: Record<string, Value> }[];
  /** The properties as they're put again once the rows have their values. */
  then?: PropertyDef[];
  /** Cells set after that, in the order given. */
  edits?: { row: string; property: string; value: Value }[];
  cases: ViewCase[];
}

const files = import.meta.glob<{ tables: CaseTable[] }>("../../../crates/drusite-db/tests/view-cases.json", { eager: true, import: "default" });
const tables = Object.values(files).flatMap((f) => f.tables);

/** One table of the cases, built in a core of its own through the commands the app sends. */
async function build(table: CaseTable) {
  const memory = new MemoryCore("blank");
  const call = <T extends Response["type"]>(command: Command, type: T) =>
    memory.transport.call(command).then((r) => {
      if (r.type !== type) throw new Error(`${command.type} answered ${r.type}`);
      return r as Extract<Response, { type: T }>;
    });
  const made = await call({ type: "createDatabase", parent: null, title: table.name, inline: false, template: "empty", placed: false }, "databaseCreated");
  const db = made.page.id;
  const names = new Map<string, string>([["@db", db]]);
  for (const row of table.rows) {
    const page = await call({ type: "createRow", database: db, title: row.title, values: [], after: null }, "pageCreated");
    names.set(`@row:${row.title}`, page.page.id);
  }
  // The cases name the database and its rows; here they get their IDs.
  const named = <T,>(v: T): T => {
    let text = JSON.stringify(v);
    for (const [name, id] of names) text = text.replaceAll(JSON.stringify(name), JSON.stringify(id));
    return JSON.parse(text) as T;
  };
  for (const property of table.properties) await call({ type: "putProperty", database: db, property: named(property), twinName: null }, "database");
  for (const row of table.rows)
    for (const [property, value] of Object.entries(row.values))
      await call({ type: "setCell", row: names.get(`@row:${row.title}`) as PageId, property, value: named(value) }, "done");
  for (const property of table.then ?? []) await call({ type: "putProperty", database: db, property: named(property), twinName: null }, "database");
  for (const edit of table.edits ?? [])
    await call({ type: "setCell", row: names.get(`@row:${edit.row}`) as PageId, property: edit.property, value: named(edit.value) }, "done");
  const base = (await call({ type: "database", database: db }, "database")).schema.views[0]!;

  /** What the view a case describes shows. */
  const run = async (c: ViewCase) => {
    const view: View = { ...base, filter: named(c.filter ?? null), sorts: c.sorts ?? [], group: c.group ?? null, layout: c.layout ?? "table" };
    await call({ type: "putView", database: db, view }, "database");
    await call({ type: "setSetting", setting: { type: "weekStart", value: c.weekStart ?? 1 } }, "settings");
    const today = c.today ?? table.today;
    const now = today === "now" ? new Date().toISOString().slice(0, 16) : today;
    return (await call({ type: "queryView", database: db, view: view.id, clock: { now, utcOffset: 0 } }, "view")).result;
  };
  return { run, named };
}

const titles = (g: RowGroup) => g.rows.map((r) => r.title);

describe.each(tables.filter((t) => t.only !== "rust"))("views of $name", (table) => {
  const built = build(table);

  it.each(table.cases)("$name", async (c) => {
    const { run, named } = await built;
    const result = await run(c);
    if (c.rows) expect(result.groups.flatMap(titles)).toEqual(c.rows);
    if (c.groups) {
      // A group is held to everything the case says of it.
      const got = result.groups.map((g, i) => {
        const want = c.groups?.[i];
        return {
          ...(want && "key" in want ? { key: g.key } : {}),
          ...(want && "label" in want ? { label: g.label } : {}),
          ...(want && "value" in want ? { value: g.value } : {}),
          ...(want && "hidden" in want ? { hidden: g.hidden } : {}),
          rows: titles(g),
        };
      });
      expect(got).toEqual(named(c.groups));
    }
    if (c.shown !== undefined) expect(result.shown).toBe(c.shown);
    if (c.total !== undefined) expect(result.total).toBe(c.total);
  });
});

describe("a row's edited time", () => {
  // As the Rust core's `touch_row`: an edit within a minute of the last one recorded isn't
  // recorded again, and the sort goes by the minute a cell shows.
  async function edited() {
    const client = setup();
    const clock = vi.spyOn(Date, "now");
    const noon = Date.UTC(2026, 10, 27, 12, 0, 0);
    clock.mockReturnValue(noon);
    const { page } = await client.createDatabase(null, "Notes", false, "empty");
    await client.putProperty(page.id, { id: "note", name: "Note", kind: { type: "text" }, options: [], position: 1, description: null });
    const schema = await client.putProperty(page.id, { id: "edited", name: "Edited", kind: { type: "editedTime" }, options: [], position: 2, description: null });
    const a = (await client.createRow(page.id, "A", [], null)).id;
    const b = (await client.createRow(page.id, "B", [], null)).id;
    const view: View = { ...schema.views[0]!, sorts: [{ property: "edited", descending: true }] };
    await client.putView(page.id, view);
    /** Edits `row` at `seconds` past noon. */
    const edit = async (row: PageId, seconds: number) => {
      clock.mockReturnValue(noon + seconds * 1000);
      await client.setCell(row, "note", { type: "text", value: `at ${seconds}` });
    };
    const newestFirst = async () => (await client.queryView(page.id, view.id)).groups.flatMap(titles);
    return { a, b, edit, newestFirst };
  }
  afterEach(() => vi.restoreAllMocks());

  it("rows edited in the same minute keep their order, whichever was edited last", async () => {
    const { a, b, edit, newestFirst } = await edited();
    await edit(a, 1);
    await edit(b, 2);
    await edit(a, 3);
    expect(await newestFirst()).toEqual(["A", "B"]);
  });

  it("an edit a minute after the last one recorded is recorded, a sooner one is not", async () => {
    const { a, b, edit, newestFirst } = await edited();
    await edit(a, 50);
    await edit(b, 55);
    // Within a minute of A's last recorded edit, so A is still as of 12:00:50, and B, edited
    // next at 12:02:00, is the newer though A was edited in between.
    await edit(a, 100);
    expect(await newestFirst()).toEqual(["A", "B"]);
    await edit(b, 120);
    expect(await newestFirst()).toEqual(["B", "A"]);
    await edit(a, 180);
    expect(await newestFirst()).toEqual(["A", "B"]);
  });
});

it("the cases cover the in-memory core and more", () => {
  expect(tables.length).toBeGreaterThan(3);
  expect(tables.some((t) => t.only === "rust")).toBe(true);
});

describe("a person filter's \"Me\"", () => {
  it("is whoever is signed in, and no one when nobody is", async () => {
    const memory = new MemoryCore("blank");
    const client = new CoreClient(memory.transport);
    const { page } = await client.createDatabase(null, "Tasks", false, "empty");
    const schema = await client.putProperty(page.id, { id: "owner", name: "Owner", kind: { type: "people" }, options: [], position: 1, description: null });
    const ada = { id: "ada@example.org", name: "Ada", email: "ada@example.org" };
    const grace = { id: "grace@example.org", name: "Grace", email: "grace@example.org" };
    await client.createRow(page.id, "Hers", [{ property: "owner", value: { type: "people", value: [ada] } }], null);
    await client.createRow(page.id, "Theirs", [{ property: "owner", value: { type: "people", value: [grace] } }], null);
    await client.putView(page.id, { ...schema.views[0]!, filter: { type: "condition", property: "owner", op: "contains", value: { type: "id", value: "me" } } });
    const shown = async () => (await client.queryView(page.id, null)).groups.flatMap((g) => g.rows.map((r) => r.title));
    expect(await shown()).toEqual([]);
    memory.setAccount({ server: "https://example.org", email: "Ada@Example.org", phase: "online", message: null, serverVersion: null });
    expect(await shown()).toEqual(["Hers"]);
  });
});

describe("a row's copy", () => {
  it("comes after it with its values and content, and a number of its own", async () => {
    const client = setup();
    const { page } = await client.createDatabase(null, "Tasks", false, "empty");
    await client.putProperty(page.id, idProperty("uid", null));
    await client.putProperty(page.id, { id: "note", name: "Note", kind: { type: "text" }, options: [], position: 1, description: null });
    const a = await client.createRow(page.id, "A", [{ property: "note", value: { type: "text", value: "kept" } }], null);
    await client.createRow(page.id, "B", [], null);
    const copy = await client.duplicateRow(a.id);
    const rows = (await client.queryView(page.id, null)).groups.flatMap((g) => g.rows);
    expect(rows.map((r) => r.title)).toEqual(["A", "A (copy)", "B"]);
    const cell = (id: string, prop: string) => rows.find((r) => r.id === id)!.cells.find((c) => c.property === prop)!.value;
    expect(cell(copy.id, "note")).toEqual({ type: "text", value: "kept" });
    expect(cell(copy.id, "uid")).toEqual({ type: "uniqueId", value: 3 });
  });
});
