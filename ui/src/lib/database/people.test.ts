// SPDX-License-Identifier: AGPL-3.0-or-later

// Who a people property offers with no server to ask: the people already in the database, on
// every row of it, the ones its first view filters out too.

import { describe, expect, it, vi } from "vitest";

import type { CoreClient } from "../../core/client";
import type { Cell, PageInfo, Person, RowView } from "../../core/types";
import { known, noted, rowsOf, whoCanOpen } from "./people";

const ada: Person = { id: "ada@example.com", name: "Ada", email: "ada@example.com" };
const grace: Person = { id: "grace@example.com", name: "Grace", email: "grace@example.com" };
const page = (id: string, over: Partial<PageInfo> = {}): PageInfo => ({ id, parent: "db", title: id, children: [], kind: "page", icon: null, template: false, ...over }) as never as PageInfo;
const row = (id: string, people: Person[]): RowView => ({ id: id as never, title: id, cells: [{ property: "who", value: { type: "people", value: people }, text: "", pages: [], computed: null, error: null } as Cell] });

/** A database of two rows, signed out; its first view shows `shown` of them. */
function client(shown: RowView[], all: RowView[]): CoreClient {
  const pages = [page("db", { kind: "database", parent: null, children: ["b", "a"] as never }), page("a"), page("b"), page("tpl", { template: true }), page("other", { parent: "elsewhere" as never })];
  return {
    accountStatus: async () => ({ phase: "signedOut", server: null, email: null }),
    listWorkspaces: async () => [],
    listPages: async () => pages,
    queryView: async () => ({ schema: { properties: [{ id: "who", kind: { type: "people" } }] }, groups: [{ rows: shown }], shown: shown.length, total: all.length }),
    rowCells: async (id: string) => ({ schema: null, row: all.find((r) => r.id === id) ?? null }),
  } as never as CoreClient;
}

describe("a database's rows", () => {
  it("are the pages under it, in its order, without a template", async () => {
    expect((await rowsOf(client([], []), "db" as never)).map((p) => p.id)).toEqual(["b", "a"]);
  });
});

describe("the people offered without a server", () => {
  const a = row("a", [ada]);
  const b = row("b", [grace]);

  it("include those only on rows the first view filters out", async () => {
    // The bug: Grace, on a row the view's filter hid, couldn't be picked again.
    const d = await whoCanOpen(client([a], [a, b]), "db" as never);
    expect(d.server).toBe(false);
    expect(d.people.map((c) => c.person.name)).toEqual(["Ada", "Grace"]);
  });

  it("read a row the view leaves out once a session, not on every asking", async () => {
    // The bug: every opening of the database, a row or the picker read every hidden row again.
    const rows = Array.from({ length: 300 }, (_, i) => row(`r${i}`, i === 299 ? [grace] : []));
    const pages = [page("big", { kind: "database", parent: null, children: rows.map((r) => r.id) as never }), ...rows.map((r) => page(r.id, { parent: "big" as never }))];
    let reads = 0;
    let open = 0;
    let most = 0;
    const big = {
      ...client([a], [a, ...rows]),
      listPages: async () => pages,
      rowCells: async (id: string) => {
        reads++;
        most = Math.max(most, ++open);
        await new Promise((r) => setTimeout(r));
        open--;
        return { schema: null, row: rows.find((r) => r.id === id) ?? null };
      },
    } as never as CoreClient;
    // The first answer doesn't wait for a long database's last row: Grace is on it.
    expect((await whoCanOpen(big, "big" as never)).people.map((c) => c.person.name)).toEqual(["Ada"]);
    expect(reads).toBeLessThan(300);
    // A few at a time, never all at once.
    await vi.waitFor(() => expect(reads).toBe(300));
    expect(most).toBeLessThanOrEqual(16);
    expect((await whoCanOpen(big, "big" as never)).people.map((c) => c.person.name)).toEqual(["Ada", "Grace"]);
    expect((await whoCanOpen(big, "big" as never)).people).toHaveLength(2);
    expect(reads).toBe(300);
  });

  it("offer someone typed onto a row from then on, wherever the row is", async () => {
    const c = client([a], [a]);
    noted("typed" as never, [{ id: "Lin@example.com", name: "Lin", email: "Lin@example.com" }, { id: "agent:x", name: "Bot", email: null, agent: true }]);
    expect((await whoCanOpen(c, "typed" as never)).people.map((p) => p.person.name)).toEqual(["Ada", "Lin"]);
    // The answer is kept, so the next list shows at once.
    expect(known("typed" as never)?.people).toHaveLength(2);
  });

  it("are read from the view alone when it shows every row", async () => {
    const all = client([a, b], [a, b]);
    all.rowCells = () => {
      throw new Error("no row needs reading again");
    };
    expect((await whoCanOpen(all, "db" as never)).people.map((c) => c.person.name)).toEqual(["Ada", "Grace"]);
  });
});
