// SPDX-License-Identifier: AGPL-3.0-or-later

// Unique IDs in the in-memory core, held to the core's rules (`drusite_crdt`'s `database`): an
// ID property added or changed to later numbers the rows already there, oldest first, the
// trash's too; rows with a number keep it; new rows count on from the highest.

import { describe, expect, it } from "vitest";

import { CoreClient } from "./client";
import { MemoryCore } from "./memory";
import type { PageId, PropertyDef } from "./types";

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
