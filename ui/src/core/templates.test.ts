// SPDX-License-Identifier: AGPL-3.0-or-later

// Templates in the in-memory core, held to the core's rules (`drusite_crdt`'s templates): only
// marked pages can be the journal's template, a row of the journal's database gives its values
// and one of any other gives its text, and a template in the journal's database is no entry.

import { describe, expect, it } from "vitest";

import { runQuery } from "../journal/query";
import { dateOfEntry } from "../journal/mood";
import { CoreClient } from "./client";
import { MemoryCore } from "./memory";
import type { PageId, PageInfo } from "./types";

function setup() {
  const memory = new MemoryCore("blank");
  return { memory, client: new CoreClient(memory.transport) };
}

async function listed(client: CoreClient, id: PageId): Promise<PageInfo> {
  return (await client.listPages()).find((p) => p.id === id)!;
}

async function write(client: CoreClient, page: PageId, text: string) {
  const view = await client.openPage(page);
  await client.edit(page, [{ type: "insertText", block: view.blocks[0]!.id, pos: 0, text }]);
  await client.closePage(page);
}

async function texts(client: CoreClient, page: PageId): Promise<string[]> {
  const view = await client.openPage(page);
  return view.blocks.map((b) => b.spans.map((s) => s.text).join(""));
}

const useTemplate = (client: CoreClient, id: PageId | null) => client.setSetting({ type: "journalTemplate", value: id });

describe("templates", () => {
  it("only a marked page or row can be the journal's template", async () => {
    const { client } = setup();
    const daily = await client.createPage(null, "Daily");
    await expect(useTemplate(client, daily.id)).rejects.toThrow(/template/);
    await client.setPageTemplate(daily.id, true);
    expect((await listed(client, daily.id)).template).toBe(true);
    await useTemplate(client, daily.id);
    expect((await client.settings()).journalTemplate).toBe(daily.id);

    // A database or a canvas can't be one; unmarking leaves the journal without a template.
    const { page: db } = await client.createDatabase(null, "Templates", false, "empty");
    await expect(client.setPageTemplate(db.id, true)).rejects.toThrow();
    await client.setPageTemplate(daily.id, false);
    expect((await client.settings()).journalTemplate).toBeNull();
  });

  it("a row of another database gives its text, icon and cover, and none of its values", async () => {
    const { client } = setup();
    const { page: db } = await client.createDatabase(null, "Templates", false, "tasks");
    const row = await client.createRow(db.id, "Daily", [], null);
    await write(client, row.id, "Grateful on {{weekday}}");
    await client.setPageIcon(row.id, { type: "emoji", emoji: "🌅" });
    await client.setPageTemplate(row.id, true);
    await useTemplate(client, row.id);

    const { page: entry } = await client.openJournalDay("2026-11-26");
    expect(await texts(client, entry.id)).toEqual(["Grateful on Thursday"]);
    expect(entry.icon).toEqual({ type: "emoji", emoji: "🌅" });
    // The tasks database's Status isn't the journal's: nothing came along but the day.
    expect(entry.properties.map((p) => p.name)).toEqual(["Date"]);
  });

  it("a template in the journal's database gives its values and is no entry", async () => {
    const { client } = setup();
    await client.openJournalDay("2026-11-25");
    const journal = (await client.settings()).journalParent!;
    const template = await client.createRow(journal, "Daily", [{ property: "date", value: { type: "date", value: { start: "2026-11-26", end: null } } }], null);
    await client.setCell(template.id, "mood", { type: "number", value: 4 });
    await write(client, template.id, "Slept on {{date}}");
    expect((await listed(client, template.id)).day).toBe("2026-11-26");

    await client.setPageTemplate(template.id, true);
    const info = await listed(client, template.id);
    expect(info.day).toBeNull();
    expect(dateOfEntry(info)).toBeUndefined();
    const pages = await client.listPages();
    expect(runQuery(pages, { kind: "journal", conditions: [], sort: null, limit: null }).map((p) => p.id)).not.toContain(template.id);
    const peek = await client.peekJournalDay("2026-11-26");
    expect(peek.page).toBeNull();
    // The journal database's own views leave it out too.
    const view = await client.queryView(journal, null);
    expect(view.groups.flatMap((g) => g.rows.map((r) => r.id))).not.toContain(template.id);

    await useTemplate(client, template.id);
    const { page: entry, created } = await client.openJournalDay("2026-11-26");
    expect(created).toBe(true);
    expect(entry.id).not.toBe(template.id);
    expect(await texts(client, entry.id)).toEqual(["Slept on 2026-11-26"]);
    expect(entry.properties).toEqual([
      { name: "Date", value: { type: "date", value: "2026-11-26" } },
      { name: "Mood", value: { type: "number", value: 4 } },
    ]);
  });
});
