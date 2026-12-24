// SPDX-License-Identifier: AGPL-3.0-or-later

import { beforeEach, describe, expect, it } from "vitest";

import { placeBelow, placeBeside } from "./floating";

/** A 1280×800 window, as the screenshots' desktop. */
beforeEach(() => {
  Object.defineProperty(window, "innerWidth", { value: 1280, configurable: true });
  Object.defineProperty(window, "innerHeight", { value: 800, configurable: true });
  Object.defineProperty(window, "visualViewport", { value: null, configurable: true });
});

const cell = (left: number, top: number, width = 200, height = 34) => new DOMRect(left, top, width, height);

describe("placeBeside", () => {
  it("puts a form right of its cell, its top on the cell's, when it fits there", () => {
    expect(placeBeside(cell(400, 300), { width: 340, height: 460 })).toEqual({ top: 300, left: 604 });
  });

  it("goes left of a cell at the window's right, moved up to end inside the window", () => {
    // Row 5's Due cell, at the table's right end: no room right of it.
    expect(placeBeside(cell(992, 418), { width: 340, height: 500 })).toEqual({ top: 292, left: 648 });
  });

  it("is null when neither side has the room, or the window not the height", () => {
    expect(placeBeside(cell(260, 348, 900), { width: 280, height: 460 })).toBeNull();
    expect(placeBeside(cell(400, 300), { width: 340, height: 900 })).toBeNull();
  });
});

describe("placeBelow with fit", () => {
  it("is cut short only when it fits neither below nor above", () => {
    expect(placeBelow(cell(400, 100), { width: 280, height: 460 }, false, { fit: true, roomiest: true }).maxHeight).toBeUndefined();
    const cut = placeBelow(cell(400, 380), { width: 280, height: 460 }, false, { fit: true, roomiest: true });
    expect(cut.maxHeight).toBeLessThan(460);
  });

  it("stays on its side as what opened it moves, while a useful part has room there", () => {
    const size = { width: 280, height: 380 };
    // Opened over a field with no room under it; the page scrolls it up, where neither side has all.
    const over = placeBelow(cell(400, 480), size, false, { fit: true });
    expect(over.above).toBe(true);
    const still = placeBelow(cell(400, 380), size, false, { fit: true, above: over.above });
    expect(still).toMatchObject({ above: true, top: 8, maxHeight: 368 });
    // Scrolled further, there's too little: it goes under, whole.
    expect(placeBelow(cell(400, 120), size, false, { fit: true, above: true })).toEqual({ top: 158, left: 400, minWidth: undefined, above: false });
  });
});
