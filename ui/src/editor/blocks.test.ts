// SPDX-License-Identifier: AGPL-3.0-or-later

// How a numbered list's items are marked, by how deeply the list is nested, as in Notion.

import { describe, expect, it } from "vitest";

import { listMarker } from "./blocks";

describe("list markers", () => {
  it("number a list, letter a list nested in it, and use Roman numerals one deeper, then again", () => {
    expect([1, 2, 10].map((n) => listMarker(n, 0))).toEqual(["1", "2", "10"]);
    expect([1, 2, 26, 27, 28, 52, 53].map((n) => listMarker(n, 1))).toEqual(["a", "b", "z", "aa", "ab", "az", "ba"]);
    expect([1, 4, 9, 14, 40, 1994].map((n) => listMarker(n, 2))).toEqual(["i", "iv", "ix", "xiv", "xl", "mcmxciv"]);
    expect(listMarker(3, 3)).toBe("3");
    expect(listMarker(3, 4)).toBe("c");
  });
});
