// SPDX-License-Identifier: AGPL-3.0-or-later

// A canvas's geometry: where shapes really are (a shape in a frame is placed relative to it),
// what a point hits, connectors' routes, stacking keys, and the spatial index that keeps
// drawing and hit-testing to what's in view.

import type { End, Shape, ShapeId, ShapeKind } from "../../core/types";

export interface Point {
  x: number;
  y: number;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Where the board is looked at from: the world point at the screen's top-left, and the zoom. */
export interface Camera {
  x: number;
  y: number;
  zoom: number;
}

export const MIN_ZOOM = 0.1;
export const MAX_ZOOM = 8;

export const clampZoom = (z: number) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, z));

export const toScreen = (c: Camera, p: Point): Point => ({ x: (p.x - c.x) * c.zoom, y: (p.y - c.y) * c.zoom });
export const toWorld = (c: Camera, p: Point): Point => ({ x: p.x / c.zoom + c.x, y: p.y / c.zoom + c.y });

/** Zooms to `zoom` keeping the world point under screen point `at` where it is. */
export function zoomAt(c: Camera, zoom: number, at: Point): Camera {
  const z = clampZoom(zoom);
  const w = toWorld(c, at);
  return { zoom: z, x: w.x - at.x / z, y: w.y - at.y / z };
}

/** The camera that shows `r` in a `width` × `height` screen with `pad` pixels around it. */
export function fit(r: Rect | null, width: number, height: number, pad = 48, max = 1): Camera {
  if (!r || r.w <= 0 || r.h <= 0 || width <= 0 || height <= 0) return { x: -width / 2, y: -height / 2, zoom: 1 };
  const zoom = clampZoom(Math.min(max, (width - pad * 2) / r.w, (height - pad * 2) / r.h));
  return { zoom, x: r.x + r.w / 2 - width / 2 / zoom, y: r.y + r.h / 2 - height / 2 / zoom };
}

export const visible = (c: Camera, width: number, height: number): Rect => ({ x: c.x, y: c.y, w: width / c.zoom, h: height / c.zoom });

export function union(a: Rect | null, b: Rect): Rect {
  if (!a) return { ...b };
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return { x, y, w: Math.max(a.x + a.w, b.x + b.w) - x, h: Math.max(a.y + a.h, b.y + b.h) - y };
}

export const overlaps = (a: Rect, b: Rect) => a.x <= b.x + b.w && b.x <= a.x + a.w && a.y <= b.y + b.h && b.y <= a.y + a.h;
export const inside = (r: Rect, p: Point) => p.x >= r.x && p.x <= r.x + r.w && p.y >= r.y && p.y <= r.y + r.h;
export const grow = (r: Rect, by: number): Rect => ({ x: r.x - by, y: r.y - by, w: r.w + by * 2, h: r.h + by * 2 });

export type ById = ReadonlyMap<ShapeId, Shape>;

/** The frame a shape is placed in, if that frame is there (one that isn't is ignored). */
export function frameOf(s: Shape, all: ById): Shape | null {
  if (!s.frame) return null;
  const f = all.get(s.frame);
  return f && f.kind === "frame" && f.id !== s.id ? f : null;
}

/** A shape's top-left corner on the board. */
export function origin(s: Shape, all: ById): Point {
  const f = frameOf(s, all);
  return f ? { x: f.at[0] + s.at[0], y: f.at[1] + s.at[1] } : { x: s.at[0], y: s.at[1] };
}

/** A shape's box on the board, before rotation. */
export function box(s: Shape, all: ById): Rect {
  if (s.kind === "connector") return connectorBounds(s, all);
  const o = origin(s, all);
  return { x: o.x, y: o.y, w: s.size[0], h: s.size[1] };
}

/** The box a shape covers once rotated, for culling and selection. */
export function bounds(s: Shape, all: ById): Rect {
  const b = box(s, all);
  if (!s.rot) return b;
  const cx = b.x + b.w / 2;
  const cy = b.y + b.h / 2;
  const cos = Math.abs(Math.cos(s.rot));
  const sin = Math.abs(Math.sin(s.rot));
  const w = b.w * cos + b.h * sin;
  const h = b.w * sin + b.h * cos;
  return { x: cx - w / 2, y: cy - h / 2, w, h };
}

/** `p` in the shape's own frame: unrotated about its centre. */
function local(s: Shape, b: Rect, p: Point): Point {
  if (!s.rot) return p;
  const cx = b.x + b.w / 2;
  const cy = b.y + b.h / 2;
  const cos = Math.cos(-s.rot);
  const sin = Math.sin(-s.rot);
  const dx = p.x - cx;
  const dy = p.y - cy;
  return { x: cx + dx * cos - dy * sin, y: cy + dx * sin + dy * cos };
}

/** `p` (a point in the shape's own, unrotated frame) turned with the shape about its centre. */
function turned(s: Shape, b: Rect, p: Point): Point {
  if (!s.rot) return p;
  const cx = b.x + b.w / 2;
  const cy = b.y + b.h / 2;
  const cos = Math.cos(s.rot);
  const sin = Math.sin(s.rot);
  const dx = p.x - cx;
  const dy = p.y - cy;
  return { x: cx + dx * cos - dy * sin, y: cy + dx * sin + dy * cos };
}

/** Whether a shape can have a connector's end on it. */
export const connectable = (s: Shape) => s.kind !== "connector" && s.kind !== "ink" && s.kind !== "line";

/**
 * The anchor of an end that floats: one on a shape's centre meets the shape's outline on the
 * side facing the connector's other end, and moves round it as either shape moves. Any other
 * anchor is a fixed point, taken out to the outline from the centre.
 */
export const FLOAT: [number, number] = [0.5, 0.5];
export const floats = (anchor: readonly [number, number]) => Math.abs(anchor[0] - 0.5) < 1e-6 && Math.abs(anchor[1] - 0.5) < 1e-6;

/** The corners of a shape's outline, when it's a polygon, around a centre of 0, 0 (a box w × h). */
function polygon(kind: ShapeKind, w: number, h: number): Point[] | null {
  const a = w / 2;
  const b = h / 2;
  if (kind === "diamond")
    return [
      { x: 0, y: -b },
      { x: a, y: 0 },
      { x: 0, y: b },
      { x: -a, y: 0 },
    ];
  if (kind === "triangle")
    return [
      { x: 0, y: -b },
      { x: a, y: b },
      { x: -a, y: b },
    ];
  return null;
}

/** Where a ray from the centre of a `w` × `h` shape, going `d`, leaves its outline: an offset from the centre. */
export function outlineHit(kind: ShapeKind, w: number, h: number, d: Point): Point {
  const len = Math.hypot(d.x, d.y);
  if (len < 1e-9 || w <= 0 || h <= 0) return { x: 0, y: 0 };
  const dx = d.x / len;
  const dy = d.y / len;
  const a = w / 2;
  const b = h / 2;
  let t: number;
  if (kind === "ellipse") t = 1 / Math.hypot(dx / a, dy / b);
  else {
    const poly = polygon(kind, w, h);
    if (poly) {
      t = Infinity;
      for (let i = 0; i < poly.length; i++) {
        const p = poly[i]!;
        const q = poly[(i + 1) % poly.length]!;
        // The ray t·d meets p + s·(q − p) for t > 0 and s in 0–1.
        const ex = q.x - p.x;
        const ey = q.y - p.y;
        const den = dx * ey - dy * ex;
        if (Math.abs(den) < 1e-12) continue;
        const tt = (p.x * ey - p.y * ex) / den;
        const ss = (p.x * dy - p.y * dx) / den;
        if (tt > 0 && ss >= -1e-9 && ss <= 1 + 1e-9) t = Math.min(t, tt);
      }
      if (!Number.isFinite(t)) t = 0;
    } else t = Math.min(Math.abs(dx) < 1e-12 ? Infinity : a / Math.abs(dx), Math.abs(dy) < 1e-12 ? Infinity : b / Math.abs(dy));
  }
  return { x: dx * t, y: dy * t };
}

/** The centre of a shape on the board. */
export function centre(s: Shape, all: ById): Point {
  const b = box(s, all);
  return { x: b.x + b.w / 2, y: b.y + b.h / 2 };
}

/** The point on a shape's outline the way of board point `toward` from its centre, rotation included. */
export function outlineToward(s: Shape, all: ById, toward: Point): Point {
  const b = box(s, all);
  const c = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
  // Into the shape's own frame, out to its outline, and back.
  const q = local(s, b, toward);
  const o = outlineHit(s.kind, b.w, b.h, { x: q.x - c.x, y: q.y - c.y });
  return turned(s, b, { x: c.x + o.x, y: c.y + o.y });
}

/** A fixed anchor's point, out on the shape's outline (a box's side, an ellipse's curve…). */
export function portPoint(s: Shape, all: ById, anchor: readonly [number, number]): Point {
  const b = box(s, all);
  const o = outlineHit(s.kind, b.w, b.h, { x: (anchor[0] - 0.5) * b.w, y: (anchor[1] - 0.5) * b.h });
  return turned(s, b, { x: b.x + b.w / 2 + o.x, y: b.y + b.h / 2 + o.y });
}

const D45 = 0.5 - Math.SQRT1_2 / 2;

/** The points of a shape a connector can be fixed to: its sides' middles, and its corners. */
export function ports(kind: ShapeKind): [number, number][] {
  const sides: [number, number][] = [
    [0.5, 0],
    [1, 0.5],
    [0.5, 1],
    [0, 0.5],
  ];
  switch (kind) {
    case "ellipse":
      return [...sides, [1 - D45, D45], [1 - D45, 1 - D45], [D45, 1 - D45], [D45, D45]];
    case "diamond":
      return [...sides, [0.75, 0.25], [0.75, 0.75], [0.25, 0.75], [0.25, 0.25]];
    case "triangle":
      return [
        [0.5, 0],
        [0.75, 0.5],
        [1, 1],
        [0.5, 1],
        [0, 1],
        [0.25, 0.5],
      ];
    default:
      return [...sides, [1, 0], [1, 1], [0, 1], [0, 0]];
  }
}

/** Where an end is aimed from: its shape's centre when it floats, else its own point. */
function aimOf(end: End, all: ById): Point {
  const s = end.shape ? all.get(end.shape) : undefined;
  if (s && connectable(s)) return floats(end.anchor) ? centre(s, all) : portPoint(s, all, end.anchor);
  return { x: end.at[0], y: end.at[1] };
}

/**
 * Where a connector's end is: on its shape's outline, or where it was left. A floating end
 * meets its shape facing `toward` (the other end), or straight out along `axis` for an elbow.
 */
export function endPoint(end: End, all: ById, toward?: Point, axis?: Point): Point {
  const s = end.shape ? all.get(end.shape) : undefined;
  if (!s || !connectable(s)) return { x: end.at[0], y: end.at[1] };
  if (!floats(end.anchor)) return portPoint(s, all, end.anchor);
  const c = centre(s, all);
  if (axis) return outlineToward(s, all, { x: c.x + axis.x, y: c.y + axis.y });
  return toward ? outlineToward(s, all, toward) : c;
}

/** Which way a connector leaves a shape from `p` on it: out of the nearest side of its box. */
function exitOf(s: Shape, all: ById, p: Point): Point {
  const b = box(s, all);
  const q = local(s, b, p);
  const u = (q.x - b.x) / (b.w || 1);
  const v = (q.y - b.y) / (b.h || 1);
  const d = [
    { d: u, p: { x: -1, y: 0 } },
    { d: 1 - u, p: { x: 1, y: 0 } },
    { d: v, p: { x: 0, y: -1 } },
    { d: 1 - v, p: { x: 0, y: 1 } },
  ].sort((a, b) => a.d - b.d);
  return d[0]!.p;
}

/** A connector's route on the board: straight, or at right angles ("elbow"). */
export function route(s: Shape, all: ById): Point[] {
  if (!s.from || !s.to) return [];
  const aimA = aimOf(s.from, all);
  const aimB = aimOf(s.to, all);
  if (s.style.route !== "elbow") return [endPoint(s.from, all, aimB), endPoint(s.to, all, aimA)];
  // An elbow leaves its first shape along one axis and comes into the other along the same.
  const fromShape = s.from.shape ? all.get(s.from.shape) : undefined;
  let out: Point;
  if (fromShape && connectable(fromShape) && !floats(s.from.anchor)) out = exitOf(fromShape, all, portPoint(fromShape, all, s.from.anchor));
  else {
    const dx = aimB.x - aimA.x;
    const dy = aimB.y - aimA.y;
    out = Math.abs(dx) >= Math.abs(dy) ? { x: Math.sign(dx) || 1, y: 0 } : { x: 0, y: Math.sign(dy) || 1 };
  }
  const back = { x: -out.x, y: -out.y };
  const a = endPoint(s.from, all, aimB, out);
  const b = endPoint(s.to, all, aimA, back);
  if (out.x !== 0) {
    const mx = (a.x + b.x) / 2;
    return [a, { x: mx, y: a.y }, { x: mx, y: b.y }, b];
  }
  const my = (a.y + b.y) / 2;
  return [a, { x: a.x, y: my }, { x: b.x, y: my }, b];
}

function connectorBounds(s: Shape, all: ById): Rect {
  const pts = route(s, all);
  if (pts.length === 0) return { x: s.at[0], y: s.at[1], w: 0, h: 0 };
  let r: Rect | null = null;
  for (const p of pts) r = union(r, { x: p.x, y: p.y, w: 0, h: 0 });
  return r!;
}

/** A line's or stroke's points on the board. */
export function strokePoints(s: Shape, all: ById): Point[] {
  const o = origin(s, all);
  const p = s.points ?? [];
  const out: Point[] = [];
  for (let i = 0; i + 2 < p.length; i += 3) out.push({ x: o.x + p[i]!, y: o.y + p[i + 1]! });
  return out;
}

function distToSegment(p: Point, a: Point, b: Point): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len = dx * dx + dy * dy;
  const t = len === 0 ? 0 : Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len));
  return Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy));
}

export function distToPolyline(p: Point, pts: Point[]): number {
  if (pts.length === 1) return Math.hypot(p.x - pts[0]!.x, p.y - pts[0]!.y);
  let best = Infinity;
  for (let i = 1; i < pts.length; i++) best = Math.min(best, distToSegment(p, pts[i - 1]!, pts[i]!));
  return best;
}

/** Whether world point `p` is on shape `s`; `slop` is the tolerance in world units. */
export function hits(s: Shape, all: ById, p: Point, slop: number): boolean {
  switch (s.kind) {
    case "connector":
      return distToPolyline(p, route(s, all)) <= slop + (s.style.width ?? 2);
    case "ink":
    case "line":
      return distToPolyline(p, strokePoints(s, all)) <= slop + (s.style.width ?? 3);
    case "frame": {
      // A frame is picked by its edge and its name, not its inside, so what's in it can be.
      const b = box(s, all);
      const q = local(s, b, p);
      const onName = q.x >= b.x && q.x <= b.x + Math.max(80, b.w * 0.5) && q.y >= b.y - 24 && q.y <= b.y;
      const outer = inside(grow(b, slop), q);
      const inner = inside(grow(b, -slop), q);
      return onName || (outer && !inner);
    }
    default: {
      const b = box(s, all);
      return inside(grow(b, slop), local(s, b, p));
    }
  }
}

/** The topmost shape at `p` that `pick` accepts. `shapes` is in stacking order. */
export function topAt(shapes: readonly Shape[], all: ById, p: Point, slop: number, pick: (s: Shape) => boolean = () => true): Shape | null {
  for (let i = shapes.length - 1; i >= 0; i--) {
    const s = shapes[i]!;
    if (pick(s) && hits(s, all, p, slop)) return s;
  }
  return null;
}

// ---- Stacking: fractional indexes ----

const DIGITS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/**
 * A key that sorts strictly between `a` and `b` (either may be null for the ends), as strings
 * compare. Keys are base-62 digits; a key never ends in `0`, so there's always room between two.
 */
export function between(a: string | null, b: string | null): string {
  const lo = a ?? "";
  const hi = b;
  let out = "";
  for (let i = 0; ; i++) {
    const da = i < lo.length ? DIGITS.indexOf(lo[i]!) : 0;
    const db = hi !== null && i < hi.length ? DIGITS.indexOf(hi[i]!) : DIGITS.length;
    if (db - da > 1) {
      const mid = Math.floor((da + db) / 2);
      return out + DIGITS[mid];
    }
    out += DIGITS[da];
    if (db - da === 1 && hi !== null) {
      // Same prefix so far, and no room at this digit: go above `lo` from here on.
      return out + bump(lo.slice(i + 1));
    }
  }
}

function bump(rest: string): string {
  let out = "";
  for (let i = 0; ; i++) {
    const d = i < rest.length ? DIGITS.indexOf(rest[i]!) : 0;
    if (d < DIGITS.length - 1) return out + DIGITS[Math.floor((d + DIGITS.length) / 2)];
    out += DIGITS[d];
  }
}

export function byZ(a: Shape, b: Shape): number {
  return a.z < b.z ? -1 : a.z > b.z ? 1 : a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
}

// ---- Strokes ----

/** Ramer–Douglas–Peucker over `x, y, p` triples, keeping points `tolerance` or more off the line. */
export function simplify(points: number[], tolerance: number): number[] {
  const n = points.length / 3;
  if (n <= 2) return points.slice();
  const keep = new Uint8Array(n);
  keep[0] = 1;
  keep[n - 1] = 1;
  const stack: [number, number][] = [[0, n - 1]];
  while (stack.length) {
    const [s, e] = stack.pop()!;
    const a = { x: points[s * 3]!, y: points[s * 3 + 1]! };
    const b = { x: points[e * 3]!, y: points[e * 3 + 1]! };
    let worst = -1;
    let at = -1;
    for (let i = s + 1; i < e; i++) {
      const d = distToSegment({ x: points[i * 3]!, y: points[i * 3 + 1]! }, a, b);
      if (d > worst) {
        worst = d;
        at = i;
      }
    }
    if (worst > tolerance) {
      keep[at] = 1;
      stack.push([s, at], [at, e]);
    }
  }
  const out: number[] = [];
  for (let i = 0; i < n; i++) if (keep[i]) out.push(points[i * 3]!, points[i * 3 + 1]!, points[i * 3 + 2]!);
  return out;
}

// ---- The spatial index ----

const CELL = 512;

/** A uniform grid over the board: which shapes might be in a rectangle, without looking at all. */
export class Grid {
  private cells = new Map<string, Set<ShapeId>>();
  private where = new Map<ShapeId, string[]>();

  constructor(shapes: readonly Shape[], all: ById) {
    for (const s of shapes) this.add(s, all);
  }

  private keys(r: Rect): string[] {
    const out: string[] = [];
    const x0 = Math.floor(r.x / CELL);
    const y0 = Math.floor(r.y / CELL);
    const x1 = Math.floor((r.x + r.w) / CELL);
    const y1 = Math.floor((r.y + r.h) / CELL);
    // A huge shape goes in one catch-all cell rather than thousands. So does one so far out that
    // cells can't be counted there (past 2^53, x + 1 is x), or nowhere (a sum past the largest
    // number): it's looked at every time, rather than the loops below never ending.
    if (![x0, y0, x1, y1].every(Number.isSafeInteger) || (x1 - x0 + 1) * (y1 - y0 + 1) > 64) return ["*"];
    for (let x = x0; x <= x1; x++) for (let y = y0; y <= y1; y++) out.push(`${x},${y}`);
    return out;
  }

  add(s: Shape, all: ById): void {
    this.remove(s.id);
    const keys = this.keys(bounds(s, all));
    for (const k of keys) {
      let c = this.cells.get(k);
      if (!c) this.cells.set(k, (c = new Set()));
      c.add(s.id);
    }
    this.where.set(s.id, keys);
  }

  remove(id: ShapeId): void {
    for (const k of this.where.get(id) ?? []) this.cells.get(k)?.delete(id);
    this.where.delete(id);
  }

  /** IDs of shapes whose bounds may overlap `r`. */
  query(r: Rect): Set<ShapeId> {
    const out = new Set<ShapeId>(this.cells.get("*") ?? []);
    const keys = this.keys(r);
    const all = keys[0] === "*" ? [...this.cells.keys()] : keys;
    for (const k of all) for (const id of this.cells.get(k) ?? []) out.add(id);
    return out;
  }
}
