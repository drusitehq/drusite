// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { fits, linesOf } from "./fit";

const row = { width: 100, gap: 10, lines: 1, lead: [], more: 20, tail: [] };

describe("a row of a few things and +N", () => {
  it("wraps as a flex row does", () => {
    expect(linesOf([], 100, 10)).toBe(0);
    expect(linesOf([45, 45], 100, 10)).toBe(1);
    expect(linesOf([45, 46], 100, 10)).toBe(2);
    expect(linesOf([200, 10], 100, 10)).toBe(2);
  });

  it("shows everything that fits, without a +N", () => {
    expect(fits({ ...row, items: [45, 45] })).toBe(2);
    expect(fits({ ...row, items: [] })).toBe(0);
  });

  it("leaves room for +N and what comes after", () => {
    // Three would fit alone, but not with what follows them.
    expect(fits({ ...row, items: [20, 20, 20, 20], tail: [] })).toBe(2);
    expect(fits({ ...row, items: [20, 20, 20], tail: [20] })).toBe(1);
    expect(fits({ ...row, items: [20, 20, 20, 20, 20, 20, 20], lines: 2 })).toBe(5);
    expect(fits({ ...row, items: [20, 20, 20, 20], lead: [30] })).toBe(1);
  });

  it("always shows one", () => {
    expect(fits({ ...row, items: [500, 500] })).toBe(1);
  });
});
