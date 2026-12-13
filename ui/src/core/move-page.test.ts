// SPDX-License-Identifier: AGPL-3.0-or-later

// Moving a page among its siblings in the in-memory core, held to the Rust core's rule
// (`crates/drusite-core/tests/database.rs`): the index counts the pages shown.

import { describe, expect, it } from "vitest";

import { CoreClient } from "./client";
import { MemoryCore } from "./memory";
import type { PageId } from "./types";

describe("moving a page among its siblings", () => {
  it("counts the pages shown, so pages in the trash above don't shift where it lands", async () => {
    const client = new CoreClient(new MemoryCore("blank").transport);
    const parent = await client.createPage(null, "Parent");
    const ids: PageId[] = [];
    for (const title of ["A", "B", "C", "D", "E"]) ids.push((await client.createPage(parent.id, title)).id);
    await client.deletePage(ids[0]!);
    await client.deletePage(ids[1]!);
    const titles = async () => {
      const pages = await client.listPages();
      const byId = new Map(pages.map((p) => [p.id, p.title]));
      return pages.find((p) => p.id === parent.id)!.children.map((c) => byId.get(c));
    };
    // Shown: C D E. E dropped before D is index 1 among the shown pages other than E.
    await client.movePage(ids[4]!, parent.id, 1);
    expect(await titles()).toEqual(["C", "E", "D"]);
    await client.movePage(ids[3]!, parent.id, 0);
    await client.movePage(ids[2]!, parent.id, 2);
    expect(await titles()).toEqual(["D", "E", "C"]);
  });
});
