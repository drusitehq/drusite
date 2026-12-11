// SPDX-License-Identifier: AGPL-3.0-or-later

// Draws a canvas's shapes on a 2D canvas: everything but text, which the board lays out as DOM
// over it. Colours are palette names, painted with the theme's tokens (`--ink-*` for strokes,
// `--tag-*` for light fills), so dark mode needs nothing here.

import type { Shape, ShapeId } from "../../core/types";
import { t } from "../i18n/i18n";
import { type ById, type Camera, type Point, type Rect, box, origin, route, strokePoints } from "./geometry";

export const COLORS = ["default", "gray", "red", "orange", "yellow", "green", "blue", "purple", "pink"] as const;
export type ColorName = (typeof COLORS)[number];

/** Each colour's name, as people hear it. */
export const COLOR_NAMES: Record<ColorName, string> = {
  default: t("Default colour"),
  gray: t("gray"),
  red: t("red"),
  orange: t("orange"),
  yellow: t("yellow"),
  green: t("green"),
  blue: t("blue"),
  purple: t("purple"),
  pink: t("pink"),
};

export interface Paint {
  ink: Record<string, string>;
  tag: Record<string, string>;
  bg: string;
  elevated: string;
  subtle: string;
  border: string;
  text: string;
  text2: string;
  accent: string;
  added: string;
  changed: string;
  removed: string;
  font: string;
}

/** The theme's colours, read from CSS custom properties on `el`. */
export function readPaint(el: Element): Paint {
  const css = getComputedStyle(el);
  const v = (name: string) => css.getPropertyValue(name).trim();
  const ink: Record<string, string> = {};
  const tag: Record<string, string> = {};
  for (const c of COLORS) {
    ink[c] = v(`--ink-${c}`) || v("--text");
    tag[c] = v(c === "default" ? "--tag-default" : `--tag-${c}`) || v("--bg-subtle");
  }
  return {
    ink,
    tag,
    bg: v("--bg"),
    elevated: v("--bg-elevated"),
    subtle: v("--bg-subtle"),
    border: v("--border-strong"),
    text: v("--text"),
    text2: v("--text-2"),
    accent: v("--accent"),
    added: v("--accent"),
    changed: v("--warning"),
    removed: v("--danger"),
    // Shapes' text is a page's content: the pages' font.
    font: v("--font-page") || v("--font") || "sans-serif",
  };
}

/** A note's colour when it has none. */
export const NOTE_DEFAULT: ColorName = "yellow";

const color = (s: Shape, p: Paint) => p.ink[s.style.color ?? "default"] ?? p.text;

export function noteFill(s: Shape, p: Paint): string {
  return p.tag[s.style.color ?? NOTE_DEFAULT] ?? p.tag[NOTE_DEFAULT]!;
}

/** How history marks a shape: new, changed, or gone (drawn as a ghost). */
export type Mark = "added" | "changed" | "removed";

export interface DrawState {
  camera: Camera;
  /** Device pixels per CSS pixel. */
  dpr: number;
  width: number;
  height: number;
  selected: ReadonlySet<ShapeId>;
  hover: ShapeId | null;
  marks?: ReadonlyMap<ShapeId, Mark>;
  /** Images by blob, once loaded. */
  images: ReadonlyMap<string, CanvasImageSource>;
  /** A marquee being dragged, in world units. */
  marquee?: Rect | null;
  /** Where snapping lines up, in world units. */
  guides?: { x: number[]; y: number[] };
}

function dashFor(s: Shape, w: number): number[] {
  if (s.style.dash === "dashed") return [w * 4, w * 3];
  if (s.style.dash === "dotted") return [w, w * 2.5];
  return [];
}

function shapePath(ctx: CanvasRenderingContext2D, s: Shape, b: Rect): void {
  ctx.beginPath();
  switch (s.kind) {
    case "ellipse":
      ctx.ellipse(b.x + b.w / 2, b.y + b.h / 2, Math.max(0, b.w / 2), Math.max(0, b.h / 2), 0, 0, Math.PI * 2);
      break;
    case "diamond":
      ctx.moveTo(b.x + b.w / 2, b.y);
      ctx.lineTo(b.x + b.w, b.y + b.h / 2);
      ctx.lineTo(b.x + b.w / 2, b.y + b.h);
      ctx.lineTo(b.x, b.y + b.h / 2);
      ctx.closePath();
      break;
    case "triangle":
      ctx.moveTo(b.x + b.w / 2, b.y);
      ctx.lineTo(b.x + b.w, b.y + b.h);
      ctx.lineTo(b.x, b.y + b.h);
      ctx.closePath();
      break;
    default:
      ctx.roundRect(b.x, b.y, b.w, b.h, Math.min(8, b.w / 4, b.h / 4));
  }
}

function arrowhead(ctx: CanvasRenderingContext2D, tip: Point, from: Point, size: number): void {
  const a = Math.atan2(tip.y - from.y, tip.x - from.x);
  ctx.beginPath();
  ctx.moveTo(tip.x, tip.y);
  ctx.lineTo(tip.x - size * Math.cos(a - 0.45), tip.y - size * Math.sin(a - 0.45));
  ctx.lineTo(tip.x - size * Math.cos(a + 0.45), tip.y - size * Math.sin(a + 0.45));
  ctx.closePath();
  ctx.fill();
}

function polyline(ctx: CanvasRenderingContext2D, pts: Point[]): void {
  ctx.beginPath();
  pts.forEach((p, i) => (i === 0 ? ctx.moveTo(p.x, p.y) : ctx.lineTo(p.x, p.y)));
}

/** A stroke, its width following the pen's pressure. */
function ink(ctx: CanvasRenderingContext2D, s: Shape, all: ById, p: Paint): void {
  const pts = strokePoints(s, all);
  const raw = s.points ?? [];
  const w = s.style.width ?? 3;
  ctx.strokeStyle = color(s, p);
  ctx.fillStyle = color(s, p);
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  if (s.style.highlight) {
    ctx.globalAlpha *= 0.35;
    ctx.lineWidth = w * 4;
    polyline(ctx, pts);
    ctx.stroke();
    return;
  }
  if (pts.length === 1) {
    ctx.beginPath();
    ctx.arc(pts[0]!.x, pts[0]!.y, w / 2, 0, Math.PI * 2);
    ctx.fill();
    return;
  }
  // Pressure varies along the stroke: one segment per width; a mouse's strokes (all one
  // pressure) are one path.
  const pressure = (i: number) => raw[i * 3 + 2] ?? 0.5;
  const same = pts.every((_, i) => pressure(i) === pressure(0));
  if (same) {
    ctx.lineWidth = w * (0.4 + 1.2 * pressure(0));
    polyline(ctx, pts);
    ctx.stroke();
    return;
  }
  for (let i = 1; i < pts.length; i++) {
    ctx.lineWidth = w * (0.4 + 1.2 * (pressure(i - 1) + pressure(i)) * 0.5);
    ctx.beginPath();
    ctx.moveTo(pts[i - 1]!.x, pts[i - 1]!.y);
    ctx.lineTo(pts[i]!.x, pts[i]!.y);
    ctx.stroke();
  }
}

function one(ctx: CanvasRenderingContext2D, s: Shape, all: ById, p: Paint, st: DrawState): void {
  const b = box(s, all);
  const w = s.style.width ?? 2;
  if (s.rot && s.kind !== "connector") {
    const cx = b.x + b.w / 2;
    const cy = b.y + b.h / 2;
    ctx.translate(cx, cy);
    ctx.rotate(s.rot);
    ctx.translate(-cx, -cy);
  }
  switch (s.kind) {
    case "note": {
      ctx.shadowColor = "rgb(24 18 38 / 0.12)";
      ctx.shadowBlur = 8 * st.camera.zoom * st.dpr;
      ctx.shadowOffsetY = 2 * st.camera.zoom * st.dpr;
      ctx.fillStyle = noteFill(s, p);
      ctx.beginPath();
      ctx.roundRect(b.x, b.y, b.w, b.h, 4);
      ctx.fill();
      break;
    }
    case "text":
      break;
    case "rect":
    case "ellipse":
    case "diamond":
    case "triangle": {
      shapePath(ctx, s, b);
      const fill = s.style.fill ?? "none";
      if (fill !== "none") {
        ctx.fillStyle = fill === "solid" ? color(s, p) : (p.tag[s.style.color ?? "default"] ?? p.subtle);
        ctx.fill();
      }
      ctx.strokeStyle = color(s, p);
      ctx.lineWidth = w;
      ctx.setLineDash(dashFor(s, w));
      ctx.stroke();
      break;
    }
    case "line":
    case "connector": {
      const pts = s.kind === "line" ? strokePoints(s, all) : route(s, all);
      if (pts.length < 2) break;
      ctx.strokeStyle = color(s, p);
      ctx.fillStyle = color(s, p);
      ctx.lineWidth = w;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.setLineDash(dashFor(s, w));
      polyline(ctx, pts);
      ctx.stroke();
      ctx.setLineDash([]);
      const head = Math.max(8, w * 4);
      const n = pts.length;
      if ((s.style.arrowEnd ?? (s.kind === "connector" ? "arrow" : "none")) === "arrow") arrowhead(ctx, pts[n - 1]!, pts[n - 2]!, head);
      if (s.style.arrowStart === "arrow") arrowhead(ctx, pts[0]!, pts[1]!, head);
      break;
    }
    case "ink":
      ink(ctx, s, all, p);
      break;
    case "frame": {
      ctx.fillStyle = p.bg;
      ctx.strokeStyle = p.border;
      ctx.lineWidth = 1 / st.camera.zoom;
      ctx.beginPath();
      ctx.roundRect(b.x, b.y, b.w, b.h, 6);
      ctx.fill();
      ctx.stroke();
      const size = 13 / st.camera.zoom;
      ctx.fillStyle = p.text2;
      ctx.font = `500 ${size}px ${p.font}`;
      ctx.textBaseline = "bottom";
      ctx.fillText(s.name || t("Frame"), b.x, b.y - 6 / st.camera.zoom, Math.max(40, b.w));
      break;
    }
    case "image": {
      const img = s.blob ? st.images.get(s.blob) : undefined;
      if (img) ctx.drawImage(img, b.x, b.y, b.w, b.h);
      else {
        ctx.fillStyle = p.subtle;
        ctx.fillRect(b.x, b.y, b.w, b.h);
      }
      break;
    }
    case "page": {
      ctx.shadowColor = "rgb(24 18 38 / 0.10)";
      ctx.shadowBlur = 10 * st.camera.zoom * st.dpr;
      ctx.shadowOffsetY = 2 * st.camera.zoom * st.dpr;
      ctx.fillStyle = p.elevated;
      ctx.beginPath();
      ctx.roundRect(b.x, b.y, b.w, b.h, 10);
      ctx.fill();
      ctx.shadowColor = "transparent";
      ctx.strokeStyle = p.border;
      ctx.lineWidth = 1 / st.camera.zoom;
      ctx.stroke();
      break;
    }
  }
}

/** Draws `shapes` (in stacking order; frames first, then everything else) for `st`. */
export function draw(ctx: CanvasRenderingContext2D, shapes: readonly Shape[], all: ById, p: Paint, st: DrawState): void {
  const { camera: c, dpr } = st;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, st.width * dpr, st.height * dpr);
  ctx.setTransform(c.zoom * dpr, 0, 0, c.zoom * dpr, -c.x * c.zoom * dpr, -c.y * c.zoom * dpr);
  // Frames sit under everything; highlighter strokes under the rest.
  const order = [
    ...shapes.filter((s) => s.kind === "frame"),
    ...shapes.filter((s) => s.kind === "ink" && s.style.highlight),
    ...shapes.filter((s) => s.kind !== "frame" && !(s.kind === "ink" && s.style.highlight)),
  ];
  for (const s of order) {
    ctx.save();
    const mark = st.marks?.get(s.id);
    if (mark === "removed") ctx.globalAlpha = 0.4;
    one(ctx, s, all, p, st);
    ctx.restore();
  }
  // Marks and selection, on top.
  const line = 1.5 / c.zoom;
  for (const s of order) {
    const mark = st.marks?.get(s.id);
    const chosen = st.selected.has(s.id);
    const hovered = st.hover === s.id && !chosen;
    if (!mark && !chosen && !hovered) continue;
    if (s.kind === "connector" && !mark) {
      // A connector is lit along its route, not boxed: the box of a slanted one is mostly empty.
      const pts = route(s, all);
      if (pts.length < 2) continue;
      ctx.save();
      ctx.strokeStyle = p.accent;
      ctx.globalAlpha = hovered ? 0.2 : 0.35;
      ctx.lineWidth = (s.style.width ?? 2) + 8 / c.zoom;
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.beginPath();
      ctx.moveTo(pts[0]!.x, pts[0]!.y);
      for (const q of pts.slice(1)) ctx.lineTo(q.x, q.y);
      ctx.stroke();
      ctx.restore();
      continue;
    }
    const b = s.kind === "connector" || s.kind === "line" || s.kind === "ink" ? outlineBox(s, all) : box(s, all);
    ctx.save();
    if (s.rot && s.kind !== "connector") {
      const cx = b.x + b.w / 2;
      const cy = b.y + b.h / 2;
      ctx.translate(cx, cy);
      ctx.rotate(s.rot);
      ctx.translate(-cx, -cy);
    }
    ctx.strokeStyle = mark ? p[mark] : p.accent;
    ctx.globalAlpha = hovered ? 0.5 : 1;
    ctx.lineWidth = mark ? line * 1.5 : line;
    const pad = 4 / c.zoom;
    ctx.strokeRect(b.x - pad, b.y - pad, b.w + pad * 2, b.h + pad * 2);
    ctx.restore();
  }
  if (st.guides) {
    ctx.strokeStyle = "#e5489a";
    ctx.lineWidth = 1 / c.zoom;
    const v = { x: c.x, y: c.y, w: st.width / c.zoom, h: st.height / c.zoom };
    for (const x of st.guides.x) {
      ctx.beginPath();
      ctx.moveTo(x, v.y);
      ctx.lineTo(x, v.y + v.h);
      ctx.stroke();
    }
    for (const y of st.guides.y) {
      ctx.beginPath();
      ctx.moveTo(v.x, y);
      ctx.lineTo(v.x + v.w, y);
      ctx.stroke();
    }
  }
  if (st.marquee) {
    const m = st.marquee;
    ctx.fillStyle = p.accent;
    ctx.globalAlpha = 0.08;
    ctx.fillRect(m.x, m.y, m.w, m.h);
    ctx.globalAlpha = 1;
    ctx.strokeStyle = p.accent;
    ctx.lineWidth = 1 / c.zoom;
    ctx.strokeRect(m.x, m.y, m.w, m.h);
  }
}

/** The box around a line or stroke's points. */
export function outlineBox(s: Shape, all: ById): Rect {
  const pts = s.kind === "connector" ? route(s, all) : strokePoints(s, all);
  if (pts.length === 0) {
    const o = origin(s, all);
    return { x: o.x, y: o.y, w: 0, h: 0 };
  }
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const q of pts) {
    x0 = Math.min(x0, q.x);
    y0 = Math.min(y0, q.y);
    x1 = Math.max(x1, q.x);
    y1 = Math.max(y1, q.y);
  }
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** Shapes' text drawn on the canvas itself, wrapped to their boxes: for previews, which have no DOM layer. */
export function drawTexts(ctx: CanvasRenderingContext2D, shapes: readonly Shape[], all: ById, p: Paint, c: Camera, dpr: number, title: (s: Shape) => string | null): void {
  ctx.setTransform(c.zoom * dpr, 0, 0, c.zoom * dpr, -c.x * c.zoom * dpr, -c.y * c.zoom * dpr);
  for (const s of shapes) {
    const text = s.kind === "page" ? title(s) : s.text;
    if (!text || s.kind === "connector") continue;
    const size = s.kind === "page" ? 15 : ({ s: 14, m: 18, l: 26, xl: 40 }[s.style.font ?? (s.kind === "note" || s.kind === "text" ? "m" : "s")] ?? 18);
    // Too small to read: a grey bar stands for the text.
    const b = box(s, all);
    const pad = s.kind === "note" || s.kind === "page" ? 16 : s.kind === "text" ? 0 : 8;
    const width = b.w - pad * 2;
    const centre = s.kind !== "note" && s.kind !== "text" && s.kind !== "page";
    ctx.save();
    if (s.rot) {
      ctx.translate(b.x + b.w / 2, b.y + b.h / 2);
      ctx.rotate(s.rot);
      ctx.translate(-(b.x + b.w / 2), -(b.y + b.h / 2));
    }
    ctx.fillStyle = s.kind === "text" && s.style.color && s.style.color !== "default" ? (p.ink[s.style.color] ?? p.text) : p.text;
    ctx.font = `${s.kind === "page" ? 600 : 400} ${size}px ${p.font}`;
    ctx.textBaseline = "top";
    ctx.textAlign = centre ? "center" : "left";
    const lines: string[] = [];
    for (const para of text.split("\n")) {
      let line = "";
      for (const word of para.split(" ")) {
        const next = line ? `${line} ${word}` : word;
        if (line && ctx.measureText(next).width > width) {
          lines.push(line);
          line = word;
        } else line = next;
      }
      lines.push(line);
    }
    const lh = size * 1.35;
    const maxLines = Math.max(1, Math.floor((b.h - pad * 2) / lh));
    const shownLines = s.kind === "text" ? lines : lines.slice(0, maxLines);
    const top = centre ? b.y + (b.h - shownLines.length * lh) / 2 : b.y + pad;
    shownLines.forEach((l, i) => ctx.fillText(l, centre ? b.x + b.w / 2 : b.x + pad, top + i * lh, width));
    ctx.restore();
  }
}
