// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import type { PageInfo, PageKind } from "../core/types";
import { groupJournal, groupsOf } from "./groups";

function page(id: string, day: string | null, kind: PageKind = "journal"): PageInfo {
  return {
    id,
    parent: "journal",
    title: id,
    children: [],
    kind,
    properties: [],
    published: false,
    section: "workspace",
    icon: null,
    cover: null,
    description: "",
    day,
    template: false,
    locked: false,
    tags: [],
    expand: null,
  };
}

function group(pages: PageInfo[]) {
  return groupJournal(
    pages.map((p) => p.id),
    new Map(pages.map((p) => [p.id, p])),
  );
}

describe("the journal's groups", () => {
  it("go newest year, month and day first, whatever order the entries were made in", () => {
    const { years, rest } = group([
      page("mar-2025", "2025-03-14"),
      page("nov-30", "2026-11-30"),
      page("jan-2026", "2026-01-02"),
      page("nov-02", "2026-11-02"),
      page("dec-2025", "2025-12-31"),
      page("nov-15", "2026-11-15"),
    ]);
    expect(rest).toEqual([]);
    expect(years.map((y) => [y.key, y.count])).toEqual([
      ["2026", 4],
      ["2025", 2],
    ]);
    expect(years[0]!.months).toEqual([
      { key: "2026-11", month: 11, label: "November", entries: ["nov-30", "nov-15", "nov-02"] },
      { key: "2026-01", month: 1, label: "January", entries: ["jan-2026"] },
    ]);
    expect(years[1]!.months.map((m) => [m.label, m.entries])).toEqual([
      ["December", ["dec-2025"]],
      ["March", ["mar-2025"]],
    ]);
  });

  it("leave out years and months without entries", () => {
    const { years } = group([page("a", "2020-05-01"), page("b", "2023-08-09")]);
    expect(years.map((y) => y.key)).toEqual(["2023", "2020"]);
    expect(years.flatMap((y) => y.months.map((m) => m.key))).toEqual(["2023-08", "2020-05"]);
  });

  it("put two entries for one day newest made first", () => {
    const { years } = group([page("first", "2026-11-30"), page("second", "2026-11-30")]);
    expect(years[0]!.months[0]!.entries).toEqual(["second", "first"]);
  });

  it("go by the entry's day, not its title", () => {
    const renamed = { ...page("renamed", "2026-02-03"), title: "Saturday, 26 December 2026" };
    expect(group([renamed]).years[0]!.months[0]!.key).toBe("2026-02");
  });

  it("leave what has no day to after them, in its order", () => {
    const { years, rest } = group([
      page("undated", null),
      page("dated", "2026-11-30"),
      page("a page", null, "page"),
      page("odd", "someday"),
    ]);
    expect(years.flatMap((y) => y.months.flatMap((m) => m.entries))).toEqual(["dated"]);
    expect(rest).toEqual(["undated", "a page", "odd"]);
  });

  it("skip children the tree doesn't know", () => {
    const pages = [page("a", "2026-11-30")];
    const { years, rest } = groupJournal(["a", "gone"], new Map(pages.map((p) => [p.id, p])));
    expect(years[0]!.count).toBe(1);
    expect(rest).toEqual([]);
  });

  it("name a day's year and month", () => {
    expect(groupsOf("2026-11-30")).toEqual(["2026", "2026-11"]);
    expect(groupsOf("not a day")).toBeNull();
  });
});
