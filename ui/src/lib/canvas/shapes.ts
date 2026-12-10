// SPDX-License-Identifier: AGPL-3.0-or-later

// Making and changing shapes: new ones of each kind, moving and resizing, snapping to others,
// which frame a shape lands in, copies for paste, and the reading order screen readers and Tab
// follow.

import type { PageId, Shape, ShapeId, ShapeKind, ShapeStyle } from "../../core/types";
import { plural, t } from "../i18n/i18n";
import { COLOR_NAMES, type ColorName } from "./draw";
import { type ById, type Point, type Rect, between, bounds, box, frameOf, inside, origin, union } from "./geometry";

export type Tool =
  | "select"
  | "hand"
  | "note"
  | "text"
  | "rect"
  | "ellipse"
  | "diamond"
  | "triangle"
  | "connector"
  | "line"
  | "pen"
  | "highlighter"
  | "eraser"
  | "frame"
  | "page"
  | "image";

export const EMPTY_STYLE: ShapeStyle = {
  color: null,
  fill: null,
  width: null,
  dash: null,
  font: null,
  align: null,
  arrowStart: null,
  arrowEnd: null,
  route: null,
  highlight: null,
};

/** A UUIDv7, as the core makes them, so shapes sort by when they were made. */
export function newShapeId(): ShapeId {
  const ms = Date.now();
  const b = crypto.getRandomValues(new Uint8Array(16));
  for (let i = 0; i < 6; i++) b[i] = Math.floor(ms / 2 ** (8 * (5 - i))) & 0xff;
  b[6] = (b[6]! & 0x0f) | 0x70;
  b[8] = (b[8]! & 0x3f) | 0x80;
  const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

const HAS_TEXT: ReadonlySet<ShapeKind> = new Set(["note", "text", "rect", "ellipse", "diamond", "triangle", "connector"]);
export const hasText = (k: ShapeKind) => HAS_TEXT.has(k);

/** Default sizes, in canvas units. */
export const SIZES: Partial<Record<ShapeKind, [number, number]>> = {
  note: [200, 200],
  text: [240, 32],
  rect: [160, 100],
  ellipse: [160, 100],
  diamond: [160, 120],
  triangle: [160, 120],
  frame: [640, 400],
  page: [280, 200],
};

export function make(kind: ShapeKind, at: Point, size: [number, number], z: string): Shape {
  return {
    id: newShapeId(),
    kind,
    at: [at.x, at.y],
    size,
    rot: 0,
    z,
    frame: null,
    group: null,
    style: { ...EMPTY_STYLE },
    text: hasText(kind) ? "" : null,
    from: null,
    to: null,
    points: null,
    blob: null,
    mime: null,
    page: null,
    name: null,
    locked: false,
  };
}

export function topZ(shapes: readonly Shape[]): string {
  return between(shapes.length ? shapes[shapes.length - 1]!.z : null, null);
}

export function bottomZ(shapes: readonly Shape[]): string {
  return between(null, shapes.length ? shapes[0]!.z : null);
}

/** `s` moved by `d`, its connector ends with it when they're free. */
export function moved(s: Shape, d: Point): Shape {
  const out: Shape = { ...s, at: [s.at[0] + d.x, s.at[1] + d.y] };
  if (s.kind === "connector") {
    const shift = (e: Shape["from"]) => (e && !e.shape ? { ...e, at: [e.at[0] + d.x, e.at[1] + d.y] as [number, number] } : e);
    out.from = shift(s.from);
    out.to = shift(s.to);
  }
  return out;
}

/** A shape resized to `r` (a box on the board); strokes and lines are scaled to fit. */
export function resized(s: Shape, r: Rect, all: ById): Shape {
  const f = frameOf(s, all);
  const at: [number, number] = f ? [r.x - f.at[0], r.y - f.at[1]] : [r.x, r.y];
  const out: Shape = { ...s, at, size: [Math.max(1, r.w), Math.max(1, r.h)] };
  if (s.points && (s.kind === "ink" || s.kind === "line")) {
    const sx = s.size[0] > 0 ? r.w / s.size[0] : 1;
    const sy = s.size[1] > 0 ? r.h / s.size[1] : 1;
    out.points = s.points.map((v, i) => (i % 3 === 0 ? v * sx : i % 3 === 1 ? v * sy : v));
  }
  return out;
}

/** The box around several shapes. */
export function boundsOf(shapes: Iterable<Shape>, all: ById): Rect | null {
  let r: Rect | null = null;
  for (const s of shapes) r = union(r, bounds(s, all));
  return r;
}

/**
 * Snaps a moving box to the edges and centres of `others`, within `within` units. Returns the
 * nudge to add, and where the guides go.
 */
export function snap(moving: Rect, others: Rect[], within: number): { d: Point; guides: { x: number[]; y: number[] } } {
  const xs = [moving.x, moving.x + moving.w / 2, moving.x + moving.w];
  const ys = [moving.y, moving.y + moving.h / 2, moving.y + moving.h];
  let bx: { d: number; at: number } | null = null;
  let by: { d: number; at: number } | null = null;
  for (const o of others) {
    for (const ox of [o.x, o.x + o.w / 2, o.x + o.w])
      for (const x of xs) {
        const d = ox - x;
        if (Math.abs(d) <= within && (!bx || Math.abs(d) < Math.abs(bx.d))) bx = { d, at: ox };
      }
    for (const oy of [o.y, o.y + o.h / 2, o.y + o.h])
      for (const y of ys) {
        const d = oy - y;
        if (Math.abs(d) <= within && (!by || Math.abs(d) < Math.abs(by.d))) by = { d, at: oy };
      }
  }
  return { d: { x: bx?.d ?? 0, y: by?.d ?? 0 }, guides: { x: bx ? [bx.at] : [], y: by ? [by.at] : [] } };
}

/**
 * Puts a shape in the frame its centre is over now (or none), keeping it where it is on the
 * board. Frames themselves are never in frames.
 */
export function placeInFrame(s: Shape, all: ById, frames: readonly Shape[]): Shape {
  if (s.kind === "frame") return s.frame ? { ...s, frame: null } : s;
  const o = origin(s, all);
  const b = box(s, all);
  const c = { x: b.x + b.w / 2, y: b.y + b.h / 2 };
  let target: Shape | null = null;
  for (let i = frames.length - 1; i >= 0; i--) {
    const f = frames[i]!;
    if (inside(box(f, all), c)) {
      target = f;
      break;
    }
  }
  if ((target?.id ?? null) === (frameOf(s, all)?.id ?? null)) return s;
  const at: [number, number] = target ? [o.x - target.at[0], o.y - target.at[1]] : [o.x, o.y];
  return { ...s, frame: target?.id ?? null, at };
}

/** Copies of `shapes` with new IDs, shifted by `d`, their frames and connectors kept among themselves. */
export function copies(shapes: readonly Shape[], d: Point, z: () => string): Shape[] {
  const ids = new Map(shapes.map((s) => [s.id, newShapeId()]));
  return shapes.map((s) => {
    const out: Shape = structuredClone(s);
    out.id = ids.get(s.id)!;
    out.z = z();
    if (s.frame && ids.has(s.frame)) out.frame = ids.get(s.frame)!;
    else if (s.frame) out.frame = null;
    if (!out.frame) out.at = [s.at[0] + d.x, s.at[1] + d.y];
    const end = (e: Shape["from"]) =>
      e && { ...e, shape: e.shape && ids.has(e.shape) ? ids.get(e.shape)! : null, at: [e.at[0] + d.x, e.at[1] + d.y] as [number, number] };
    out.from = end(s.from);
    out.to = end(s.to);
    out.group = s.group ? `${s.group}~` : null;
    return out;
  });
}

/** Clipboard format: shapes as JSON, under one key other apps won't use. */
export const CLIP_KEY = "drusiteShapes";

export function toClipboard(shapes: readonly Shape[]): string {
  return JSON.stringify({ [CLIP_KEY]: shapes });
}

export function fromClipboard(text: string): Shape[] | null {
  try {
    const v = JSON.parse(text) as Record<string, unknown>;
    const list = v?.[CLIP_KEY];
    return Array.isArray(list) ? (list as Shape[]).filter((s) => s && typeof s.id === "string" && typeof s.kind === "string") : null;
  } catch {
    return null;
  }
}

/** Reading order: frames left to right, top to bottom, each followed by what's in it; then the rest. */
export function readingOrder(shapes: readonly Shape[], all: ById): Shape[] {
  const rowOf = (s: Shape) => {
    const b = box(s, all);
    return [Math.round(b.y / 80), b.x] as const;
  };
  const cmp = (a: Shape, b: Shape) => {
    const [ra, xa] = rowOf(a);
    const [rb, xb] = rowOf(b);
    return ra - rb || xa - xb;
  };
  const frames = shapes.filter((s) => s.kind === "frame").sort(cmp);
  const out: Shape[] = [];
  for (const f of frames) {
    out.push(f);
    out.push(...shapes.filter((s) => frameOf(s, all)?.id === f.id).sort(cmp));
  }
  out.push(...shapes.filter((s) => s.kind !== "frame" && !frameOf(s, all)).sort(cmp));
  return out;
}

/** What a screen reader hears for a shape. */
export function describe(s: Shape, all: ById, title: (p: PageId) => string | null): string {
  const text = (s.text ?? "").trim();
  const c = s.style.color && s.style.color !== "default" ? (COLOR_NAMES[s.style.color as ColorName] ?? s.style.color) : "";
  /** A shape's name, then its colour, then its text. */
  const named = (shape: string, text: string) => {
    const coloured = c ? t("{shape}, {color}", { shape, color: c }) : shape;
    return text ? t("{shape}: {text}", { shape: coloured, text }) : coloured;
  };
  switch (s.kind) {
    case "note":
      return named(t("Sticky note"), text || t("empty"));
    case "text":
      return t("{shape}: {text}", { shape: t("Text"), text: text || t("empty") });
    case "frame": {
      const n = [...all.values()].filter((x) => x.frame === s.id).length;
      return plural(n, "Frame {name}, {n} item", "Frame {name}, {n} items", { name: s.name || t("Frame") });
    }
    case "connector": {
      const name = (id: ShapeId | null | undefined) => {
        const x = id ? all.get(id) : undefined;
        return x ? (x.text?.trim() || x.name || x.kind) : t("a point");
      };
      const line = t("Connector from {from} to {to}", { from: name(s.from?.shape), to: name(s.to?.shape) });
      return text ? t("{shape}: {text}", { shape: line, text }) : line;
    }
    case "ink":
      return s.style.highlight ? t("Highlighter stroke") : t("Pen stroke");
    case "line":
      return t("Line");
    case "image":
      return s.name ? t("{shape}: {text}", { shape: t("Image"), text: s.name }) : t("Image");
    case "page":
      return t("{shape}: {text}", { shape: t("Page"), text: (s.page && title(s.page)) || t("No access") });
    default: {
      const shape: Partial<Record<ShapeKind, string>> = { rect: t("Rect"), ellipse: t("Ellipse"), diamond: t("Diamond"), triangle: t("Triangle") };
      return named(shape[s.kind] ?? `${s.kind[0]!.toUpperCase()}${s.kind.slice(1)}`, text);
    }
  }
}
