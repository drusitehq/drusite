// SPDX-License-Identifier: AGPL-3.0-or-later

import { beforeEach, describe, expect, it } from "vitest";

import { layout, partOfDay, recent, SECTIONS, visited } from "./home";

beforeEach(() => localStorage.clear());

describe("recent pages", () => {
  it("put the latest first, once each, and keep 24", () => {
    for (let i = 0; i < 30; i++) visited(`p${i}`);
    visited("p10");
    const ids = recent();
    expect(ids[0]).toBe("p10");
    expect(ids.filter((id) => id === "p10")).toHaveLength(1);
    expect(ids).toHaveLength(24);
  });

  it("survive a damaged entry", () => {
    localStorage.setItem("drusite.recent", "{not json");
    expect(recent()).toEqual([]);
  });
});

describe("Home's layout", () => {
  it("has every section once, a saved order first and new ones after", () => {
    localStorage.setItem("drusite.home", JSON.stringify({ order: ["pages", "pages", "gone", "recent"], hidden: ["create", "gone"] }));
    const l = layout();
    expect(l.order.slice(0, 2)).toEqual(["pages", "recent"]);
    expect([...l.order].sort()).toEqual([...SECTIONS].sort());
    expect(l.hidden).toEqual(["create"]);
  });
});

describe("the greeting", () => {
  it("follows the hour", () => {
    expect([4, 5, 11, 12, 17, 18, 23].map(partOfDay)).toEqual(["evening", "morning", "morning", "afternoon", "afternoon", "evening", "evening"]);
  });
});
