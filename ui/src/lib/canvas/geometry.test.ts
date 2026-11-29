// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import type { Shape } from "../../core/types";
import { Grid, between, bounds, byZ, fit, hits, origin, route, simplify, zoomAt } from "./geometry";

let n = 0;
function shape(kind: Shape["kind"], at: [number, number], size: [number, number], extra: Partial<Shape> = {}): Shape {
  return {
    id: `00000000-0000-7000-8000-${String(++n).padStart(12, "0")}`,
    kind,
    at,
    size,
    rot: 0,
    z: "a",
    frame: null,
    group: null,
    style: { color: null, fill: null, width: null, dash: null, font: null, align: null, arrowStart: null, arrowEnd: null, route: null, highlight: null },
    text: null,
    from: null,
    to: null,
    points: null,
    blob: null,
    mime: null,
    page: null,
    name: null,
    locked: false,
    ...extra,
  };
}

describe("stacking keys", () => {
  it("always fit between two others", () => {
    const keys = [between(null, null)];
    for (let i = 0; i < 200; i++) keys.push(between(keys[keys.length - 1]!, null));
    for (let i = 0; i < 200; i++) keys.unshift(between(null, keys[0]!));
    for (let i = 0; i < 200; i++) {
      const at = (i * 37) % (keys.length - 1);
      const k = between(keys[at]!, keys[at + 1]!);
      expect(k > keys[at]! && k < keys[at + 1]!).toBe(true);
      keys.splice(at + 1, 0, k);
    }
    expect([...keys].sort()).toEqual(keys);
    expect(new Set(keys).size).toBe(keys.length);
  });

  it("sort ties by ID", () => {
    const a = shape("rect", [0, 0], [1, 1]);
    const b = shape("rect", [0, 0], [1, 1]);
    expect([b, a].sort(byZ)).toEqual([a, b]);
  });
});

describe("frames", () => {
  it("place what's in them relative to their corner", () => {
    const frame = shape("frame", [100, 100], [500, 500]);
    const note = shape("note", [10, 20], [50, 50], { frame: frame.id });
    const all = new Map([frame, note].map((s) => [s.id, s]));
    expect(origin(note, all)).toEqual({ x: 110, y: 120 });
    // A frame that's gone is ignored.
    all.delete(frame.id);
    expect(origin(note, all)).toEqual({ x: 10, y: 20 });
  });
});

describe("hit testing", () => {
  it("follows rotation", () => {
    const s = shape("rect", [0, 0], [200, 20], { rot: Math.PI / 2 });
    const all = new Map([[s.id, s]]);
    expect(hits(s, all, { x: 100, y: 80 }, 0)).toBe(true);
    expect(hits(s, all, { x: 10, y: 10 }, 0)).toBe(false);
    expect(bounds(s, all).h).toBeCloseTo(200);
  });

  it("picks a frame by its edge, not its inside", () => {
    const f = shape("frame", [0, 0], [400, 400]);
    const all = new Map([[f.id, f]]);
    expect(hits(f, all, { x: 200, y: 200 }, 4)).toBe(false);
    expect(hits(f, all, { x: 1, y: 200 }, 4)).toBe(true);
  });

  it("follows connectors to their shapes", () => {
    const a = shape("rect", [0, 0], [100, 100]);
    const b = shape("rect", [300, 0], [100, 100]);
    const c = shape("connector", [0, 0], [0, 0], {
      from: { shape: a.id, anchor: [1, 0.5], at: [0, 0] },
      to: { shape: b.id, anchor: [0, 0.5], at: [0, 0] },
    });
    const all = new Map([a, b, c].map((s) => [s.id, s]));
    expect(route(c, all)).toEqual([
      { x: 100, y: 50 },
      { x: 300, y: 50 },
    ]);
    expect(hits(c, all, { x: 200, y: 52 }, 2)).toBe(true);
    // The end left behind when its shape goes.
    all.delete(b.id);
    expect(route(c, all)[1]).toEqual({ x: 0, y: 0 });
  });
});

describe("the camera", () => {
  it("zooms about a point", () => {
    const c = zoomAt({ x: 0, y: 0, zoom: 1 }, 2, { x: 100, y: 100 });
    expect(c).toEqual({ x: 50, y: 50, zoom: 2 });
  });

  it("fits a box", () => {
    const c = fit({ x: 0, y: 0, w: 1000, h: 500 }, 548, 400, 24);
    expect(c.zoom).toBeCloseTo(0.5);
  });
});

it("simplifies strokes", () => {
  const pts: number[] = [];
  for (let i = 0; i <= 100; i++) pts.push(i, 0.01 * (i % 2), 0.5);
  expect(simplify(pts, 0.5).length).toBe(6);
});

it("finds shapes near a rectangle only", () => {
  const near = shape("rect", [10, 10], [10, 10]);
  const far = shape("rect", [5000, 5000], [10, 10]);
  const all = new Map([near, far].map((s) => [s.id, s]));
  const grid = new Grid([near, far], all);
  expect([...grid.query({ x: 0, y: 0, w: 100, h: 100 })]).toEqual([near.id]);
});
