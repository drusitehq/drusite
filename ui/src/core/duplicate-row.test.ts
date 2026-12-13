// SPDX-License-Identifier: AGPL-3.0-or-later

// Duplicating a row in the in-memory core, held to the Rust core's rules
// (`crates/drusite-core/tests/database.rs`): a value its property no longer takes is left out,
// and an inline database or canvas on the row's page is copied under the copy, not shared.

import { describe, expect, it } from "vitest";

import { CoreClient } from "./client";
import { MemoryCore } from "./memory";
import type { PageId, Shape } from "./types";

function setup() {
  return new CoreClient(new MemoryCore("blank").transport);
}

describe("duplicating a row", () => {
  it("leaves out an option deleted since", async () => {
    const client = setup();
    const { page: db, schema } = await client.createDatabase(null, "Tasks", false, "tasks");
    const priority = structuredClone(schema.properties.find((p) => p.name === "Priority")!);
    const high = priority.options[0]!.id;
    const fern = await client.createRow(db.id, "Fern", [{ property: priority.id, value: { type: "select", value: high } }], null);
    priority.options = priority.options.filter((o) => o.id !== high);
    await client.putProperty(db.id, priority, null);
    const copy = await client.duplicateRow(fern.id);
    const rows = (await client.queryView(db.id, null)).groups.flatMap((g) => g.rows);
    const value = (id: PageId) => rows.find((r) => r.id === id)!.cells.find((c) => c.property === priority.id)!.value;
    // The row still holds it, unseen; the copy doesn't.
    expect(value(fern.id)).toEqual({ type: "select", value: high });
    expect(value(copy.id)).toBeNull();
  });

  it("gives the copy its own inline database and canvas", async () => {
    const client = setup();
    const { page: db } = await client.createDatabase(null, "Specs", false, "empty");
    const spec = await client.createRow(db.id, "Spec", [], null);
    const { page: inner } = await client.createDatabase(spec.id, "Parts", true, "empty");
    await client.createRow(inner.id, "Bolt", [], null);
    const canvas = await client.createCanvas(spec.id, "Sketch", true);
    await client.openPage(canvas.id);
    await client.editCanvas(canvas.id, [{ type: "put", shape: { id: "s1", kind: "note", text: "Torque" } as unknown as Shape }]);
    const opened = await client.openPage(spec.id);
    await client.edit(spec.id, [{ type: "insertBlock", after: opened.blocks.at(-1)!.id, kind: { type: "canvas", canvas: canvas.id, frame: null, height: 300 } }]);

    const copy = await client.duplicateRow(spec.id);
    const page = await client.openPage(copy.id);
    const shown = page.blocks.flatMap((b): PageId[] => (b.kind.type === "database" ? [b.kind.database] : b.kind.type === "canvas" ? [b.kind.canvas] : []));
    expect(shown).toHaveLength(2);
    expect(shown).not.toContain(inner.id);
    expect(shown).not.toContain(canvas.id);
    const pages = await client.listPages();
    for (const id of shown) expect(pages.find((p) => p.id === id)?.parent).toBe(copy.id);
    const rows = (await client.queryView(shown[0]!, null)).groups.flatMap((g) => g.rows);
    expect(rows.map((r) => r.title)).toEqual(["Bolt"]);
    await client.createRow(shown[0]!, "Nut", [], null);
    expect((await client.queryView(inner.id, null)).groups.flatMap((g) => g.rows)).toHaveLength(1);
    const sketch = await client.openPage(shown[1]!);
    expect(sketch.shapes.map((s) => s.text)).toEqual(["Torque"]);
  });
});
