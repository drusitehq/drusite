// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { allTags, cleanTag, findTags, hasTags, newest, tagKey, typedTag } from "./tags";

const page = (...names: string[]) => ({ tags: names.map((name) => ({ name, color: "red" as const })) });

describe("tags", () => {
  it("cleans and compares names as the core does", () => {
    expect(cleanTag(" #Weekend  plans\n")).toBe("Weekend plans");
    expect(cleanTag("a, b")).toBe("a b");
    expect(cleanTag(" # ")).toBe("");
    expect(tagKey("Recipes")).toBe(tagKey("#recipes "));
    expect(tagKey("Cafe\u0301")).toBe(tagKey("CAFÉ"));
    expect(tagKey("cafe")).not.toBe(tagKey("café"));
    expect(cleanTag("x".repeat(200))).toHaveLength(60);
  });

  it("counts each tag's pages", () => {
    const tags = allTags([page("Recipes", "weekend"), page("recipes"), page()]);
    expect(tags.map((t) => [t.name, t.count])).toEqual([
      ["Recipes", 2],
      ["weekend", 1],
    ]);
  });

  it("knows a page with all the tags asked for", () => {
    expect(hasTags(page("Recipes", "weekend"), ["recipes", "Weekend"])).toBe(true);
    expect(hasTags(page("Recipes"), ["recipes", "weekend"])).toBe(false);
    expect(hasTags(page(), [])).toBe(true);
  });

  it("finds a tag by its start, then by a word's, then anywhere, the most used first", () => {
    const tags = [
      { name: "Home lab", count: 1 },
      { name: "Lab", count: 1 },
      { name: "Labour", count: 5 },
      { name: "Collab", count: 9 },
      { name: "Été", count: 1 },
    ].map((t) => ({ ...t, color: "red" as const }));
    expect(findTags(tags, "lab").map((t) => t.name)).toEqual(["Labour", "Lab", "Home lab", "Collab"]);
    expect(findTags(tags, "ete").map((t) => t.name)).toEqual(["Été"]);
    expect(findTags(tags, "")).toHaveLength(5);
  });

  it("sees a tag being typed at the end of a search", () => {
    expect(typedTag("soup #we")).toEqual({ before: "soup", letters: "we" });
    expect(typedTag("#")).toEqual({ before: "", letters: "" });
    expect(typedTag("#week end")).toEqual({ before: "", letters: "week end" });
    expect(typedTag("C# basics")).toBeNull();
    expect(typedTag("soup")).toBeNull();
  });

  it("puts the newest pages first", () => {
    expect(newest([{ id: "01a" }, { id: "01c" }, { id: "01b" }]).map((p) => p.id)).toEqual(["01c", "01b", "01a"]);
  });
});
