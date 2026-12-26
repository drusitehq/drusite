// SPDX-License-Identifier: AGPL-3.0-or-later

// A canvas (or some of it) as a standalone SVG, for Export: shapes as SVG, text as HTML in
// `foreignObject`, colours resolved from the theme as it is now.

import type { Shape } from "../../core/types";
import { type ById, type Point, box, route, strokePoints } from "./geometry";
import { t } from "../i18n/i18n";
import { type Paint, noteFill } from "./draw";
import { boundsOf } from "./shapes";

/** A frame's label when it has no name. */
const unnamedFrame = () => t("Frame");

// Everything written into the file goes through `esc` or `n`, whatever its type says: a shape pasted
// from the clipboard is only as good as what was copied, and the file may be opened as a page.
const esc = (s: unknown) => String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
const n = (v: unknown) => {
  const r = Math.round(Number(v) * 100) / 100;
  return Number.isFinite(r) ? r : 0;
};

function pathOf(pts: Point[]): string {
  return pts.map((p, i) => `${i ? "L" : "M"}${n(p.x)} ${n(p.y)}`).join(" ");
}

function arrow(tip: Point, from: Point, size: number, fill: string): string {
  const a = Math.atan2(tip.y - from.y, tip.x - from.x);
  const p1 = { x: tip.x - size * Math.cos(a - 0.45), y: tip.y - size * Math.sin(a - 0.45) };
  const p2 = { x: tip.x - size * Math.cos(a + 0.45), y: tip.y - size * Math.sin(a + 0.45) };
  return `<path d="${pathOf([tip, p1, p2])}Z" fill="${esc(fill)}"/>`;
}

export function toSvg(
  shapes: readonly Shape[],
  all: ById,
  p: Paint,
  images: ReadonlyMap<string, HTMLImageElement>,
): { text: string; width: number; height: number } | null {
  const r = boundsOf(shapes, all);
  if (!r) return null;
  const pad = 24;
  const x0 = r.x - pad;
  const y0 = r.y - pad;
  const width = n(Math.ceil(r.w + pad * 2));
  const height = n(Math.ceil(r.h + pad * 2));
  const out: string[] = [];
  const ink = (s: Shape) => p.ink[s.style.color ?? "default"] ?? p.text;
  const order = [...shapes.filter((s) => s.kind === "frame"), ...shapes.filter((s) => s.kind !== "frame")];
  for (const s of order) {
    const b = box(s, all);
    const w = n(s.style.width ?? 2);
    const t = s.rot && s.kind !== "connector" ? ` transform="rotate(${n((s.rot * 180) / Math.PI)} ${n(b.x + b.w / 2)} ${n(b.y + b.h / 2)})"` : "";
    const dash = s.style.dash === "dashed" ? ` stroke-dasharray="${n(w * 4)} ${n(w * 3)}"` : s.style.dash === "dotted" ? ` stroke-dasharray="${w} ${n(w * 2.5)}"` : "";
    const fill = s.style.fill === "solid" ? ink(s) : s.style.fill === "light" ? (p.tag[s.style.color ?? "default"] ?? p.subtle) : "none";
    switch (s.kind) {
      case "note":
        out.push(`<rect x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(b.h)}" rx="4" fill="${esc(noteFill(s, p))}"${t}/>`);
        break;
      case "rect":
        out.push(`<rect x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(b.h)}" rx="${n(Math.min(8, b.w / 4, b.h / 4))}" fill="${esc(fill)}" stroke="${esc(ink(s))}" stroke-width="${w}"${dash}${t}/>`);
        break;
      case "ellipse":
        out.push(`<ellipse cx="${n(b.x + b.w / 2)}" cy="${n(b.y + b.h / 2)}" rx="${n(b.w / 2)}" ry="${n(b.h / 2)}" fill="${esc(fill)}" stroke="${esc(ink(s))}" stroke-width="${w}"${dash}${t}/>`);
        break;
      case "diamond":
      case "triangle": {
        const pts =
          s.kind === "diamond"
            ? [
                { x: b.x + b.w / 2, y: b.y },
                { x: b.x + b.w, y: b.y + b.h / 2 },
                { x: b.x + b.w / 2, y: b.y + b.h },
                { x: b.x, y: b.y + b.h / 2 },
              ]
            : [
                { x: b.x + b.w / 2, y: b.y },
                { x: b.x + b.w, y: b.y + b.h },
                { x: b.x, y: b.y + b.h },
              ];
        out.push(`<path d="${pathOf(pts)}Z" fill="${esc(fill)}" stroke="${esc(ink(s))}" stroke-width="${w}"${dash}${t}/>`);
        break;
      }
      case "line":
      case "connector": {
        const pts = s.kind === "line" ? strokePoints(s, all) : route(s, all);
        if (pts.length < 2) break;
        out.push(`<path d="${pathOf(pts)}" fill="none" stroke="${esc(ink(s))}" stroke-width="${w}" stroke-linecap="round" stroke-linejoin="round"${dash}/>`);
        const size = Math.max(8, w * 4);
        if ((s.style.arrowEnd ?? (s.kind === "connector" ? "arrow" : "none")) === "arrow") out.push(arrow(pts[pts.length - 1]!, pts[pts.length - 2]!, size, ink(s)));
        if (s.style.arrowStart === "arrow") out.push(arrow(pts[0]!, pts[1]!, size, ink(s)));
        break;
      }
      case "ink": {
        const pts = strokePoints(s, all);
        const width = n(n(s.style.width ?? 3) * (s.style.highlight ? 4 : 1));
        out.push(
          `<path d="${pathOf(pts)}" fill="none" stroke="${esc(ink(s))}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"${s.style.highlight ? ' opacity="0.35"' : ""}/>`,
        );
        break;
      }
      case "frame":
        out.push(`<rect x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(b.h)}" rx="6" fill="${esc(p.bg)}" stroke="${esc(p.border)}"/>`);
        out.push(`<text x="${n(b.x)}" y="${n(b.y - 6)}" font-family="${esc(p.font)}" font-size="13" font-weight="500" fill="${esc(p.text2)}">${esc(s.name || unnamedFrame())}</text>`);
        break;
      case "image": {
        const img = s.blob ? images.get(s.blob) : undefined;
        if (img?.complete && img.naturalWidth) {
          // A data URL, so the file stands alone.
          const c = document.createElement("canvas");
          c.width = img.naturalWidth;
          c.height = img.naturalHeight;
          c.getContext("2d")?.drawImage(img, 0, 0);
          out.push(`<image href="${esc(c.toDataURL())}" x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(b.h)}"${t}/>`);
        }
        break;
      }
      case "page":
        out.push(`<rect x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(b.h)}" rx="10" fill="${esc(p.elevated)}" stroke="${esc(p.border)}"/>`);
        break;
    }
    if (s.text && s.kind !== "connector") {
      const size = n({ s: 14, m: 18, l: 26, xl: 40 }[s.style.font ?? (s.kind === "note" || s.kind === "text" ? "m" : "s")] ?? 18);
      const centre = s.kind !== "note" && s.kind !== "text";
      const color = s.kind === "text" && s.style.color && s.style.color !== "default" ? ink(s) : p.text;
      out.push(
        `<foreignObject x="${n(b.x)}" y="${n(b.y)}" width="${n(b.w)}" height="${n(Math.max(b.h, size * 1.6))}"${t}><div xmlns="http://www.w3.org/1999/xhtml" style="font-family:${esc(p.font)};font-size:${size}px;line-height:1.35;color:${esc(color)};white-space:pre-wrap;overflow-wrap:anywhere;box-sizing:border-box;padding:${s.kind === "note" ? 16 : centre ? 8 : 0}px;height:100%;${centre ? "display:flex;align-items:center;justify-content:center;text-align:center;" : ""}">${esc(s.text)}</div></foreignObject>`,
      );
    }
  }
  const text = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${n(x0)} ${n(y0)} ${width} ${height}"><rect x="${n(x0)}" y="${n(y0)}" width="${width}" height="${height}" fill="${esc(p.bg)}"/>${out.join("")}</svg>`;
  return { text, width, height };
}
