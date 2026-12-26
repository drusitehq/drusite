// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import type { Shape } from "../../core/types";
import { FLOAT, Grid, between, bounds, byZ, fit, hits, origin, outlineHit, portPoint, ports, route, simplify, zoomAt } from "./geometry";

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

describe("connectors' ends", () => {
  const close = (p: { x: number; y: number }, x: number, y: number) => {
    expect(p.x).toBeCloseTo(x, 6);
    expect(p.y).toBeCloseTo(y, 6);
  };

  it("leave each kind of shape at its outline, not its box", () => {
    // A 200 × 100 box, out to the right, up, and at 45°.
    close(outlineHit("rect", 200, 100, { x: 1, y: 0 }), 100, 0);
    close(outlineHit("rect", 200, 100, { x: 1, y: 1 }), 50, 50);
    close(outlineHit("ellipse", 200, 100, { x: 0, y: -1 }), 0, -50);
    const e = outlineHit("ellipse", 200, 100, { x: 1, y: 1 });
    expect((e.x / 100) ** 2 + (e.y / 50) ** 2).toBeCloseTo(1, 9);
    // A diamond's side, x/100 + y/50 = 1, met along 45°.
    const d = outlineHit("diamond", 200, 100, { x: 1, y: 1 });
    expect(d.x / 100 + d.y / 50).toBeCloseTo(1, 9);
    expect(d.x).toBeCloseTo(d.y, 9);
    // A triangle's left side at half height is a quarter in, not the box's edge.
    close(outlineHit("triangle", 200, 100, { x: -1, y: 0 }), -50, 0);
    close(outlineHit("triangle", 200, 100, { x: 0, y: 1 }), 0, 50);
    close(outlineHit("triangle", 200, 100, { x: 0, y: -1 }), 0, -50);
  });

  it("float to the sides facing each other, and turn as the shapes move", () => {
    const a = shape("rect", [0, 0], [100, 100]);
    const b = shape("ellipse", [300, 0], [100, 100]);
    const c = shape("connector", [0, 0], [0, 0], {
      from: { shape: a.id, anchor: FLOAT, at: [0, 0] },
      to: { shape: b.id, anchor: FLOAT, at: [0, 0] },
    });
    const all = new Map([a, b, c].map((s) => [s.id, s]));
    expect(route(c, all)).toEqual([
      { x: 100, y: 50 },
      { x: 300, y: 50 },
    ]);
    // The ellipse below: out of the rectangle's bottom, into the ellipse's top.
    all.set(b.id, { ...b, at: [0, 300] });
    const [p, q] = route(c, all);
    close(p!, 50, 100);
    close(q!, 50, 300);
  });

  it("at a fixed point stay there, on the outline, the shape turned or not", () => {
    const t = shape("triangle", [0, 0], [200, 100]);
    const all = new Map([[t.id, t]]);
    // The box's left middle, taken in to the triangle's side.
    close(portPoint(t, all, [0, 0.5]), 50, 50);
    // Every point offered is on the outline already.
    for (const kind of ["rect", "ellipse", "diamond", "triangle"] as const) {
      const s = shape(kind, [0, 0], [200, 100]);
      const m = new Map([[s.id, s]]);
      for (const a of ports(kind)) close(portPoint(s, m, a), a[0] * 200, a[1] * 100);
    }
    // Turned a quarter: the top's middle is at the right.
    const r = shape("rect", [0, 0], [200, 100], { rot: Math.PI / 2 });
    close(portPoint(r, new Map([[r.id, r]]), [0.5, 0]), 150, 50);
  });

  it("as an elbow, leave and arrive along one axis", () => {
    const a = shape("rect", [0, 0], [100, 100]);
    const b = shape("rect", [300, 200], [100, 100]);
    const c = shape("connector", [0, 0], [0, 0], {
      from: { shape: a.id, anchor: FLOAT, at: [0, 0] },
      to: { shape: b.id, anchor: FLOAT, at: [0, 0] },
    });
    c.style = { ...c.style, route: "elbow" };
    const all = new Map([a, b, c].map((s) => [s.id, s]));
    expect(route(c, all)).toEqual([
      { x: 100, y: 50 },
      { x: 200, y: 50 },
      { x: 200, y: 250 },
      { x: 300, y: 250 },
    ]);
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

it("keeps a shape at any position, however far out, and finds it there", () => {
  const near = shape("rect", [0, 0], [10, 10]);
  // Far out but still counted in cells, past where they can be, and past the largest number.
  const out = [1e12, 4.7e18, -4.7e18, 1e300, 1.7e308].map((x) => shape("rect", [x, -x], [1000, 1000]));
  const nowhere = [NaN, Infinity].map((x) => shape("rect", [x, 0], [10, 10]));
  const shapes = [near, ...out, ...nowhere];
  const all = new Map(shapes.map((s) => [s.id, s]));
  const grid = new Grid(shapes, all);
  expect(grid.query({ x: 0, y: 0, w: 100, h: 100 })).toContain(near.id);
  for (const s of out) expect(grid.query(bounds(s, all))).toContain(s.id);
  // Moved back, it's an ordinary shape again.
  const back = { ...out[1]!, at: [5000, 5000] as [number, number] };
  grid.add(back, new Map(all).set(back.id, back));
  expect(grid.query({ x: 0, y: 0, w: 100, h: 100 })).not.toContain(back.id);
});
