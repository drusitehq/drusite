// SPDX-License-Identifier: AGPL-3.0-or-later

import { expect, it } from "vitest";

import type { Shape } from "../../core/types";
import type { Paint } from "./draw";
import { toSvg } from "./export";
import { copies, fromClipboard, toClipboard } from "./shapes";

const paint: Paint = {
  ink: { default: "#111", blue: "#00f" },
  tag: { default: "#eee", yellow: "#ff0" },
  bg: "#fff",
  elevated: "#fff",
  subtle: "#eee",
  border: "#ccc",
  text: "#111",
  text2: "#666",
  accent: "#00f",
  added: "#0f0",
  changed: "#ff0",
  removed: "#f00",
  font: '"Inter", sans-serif',
};

function shape(kind: Shape["kind"], extra: Record<string, unknown> = {}, style: Record<string, unknown> = {}): Shape {
  return {
    id: `s-${kind}`,
    kind,
    at: [0, 0],
    size: [100, 50],
    rot: 0,
    z: "a",
    frame: null,
    group: null,
    style: { color: null, fill: null, width: null, dash: null, font: null, align: null, arrowStart: null, arrowEnd: null, route: null, highlight: null, ...style },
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
  } as unknown as Shape;
}

/** The SVG of shapes pasted from the clipboard, as the board takes them. */
function exported(shapes: Shape[]): { text: string; doc: Document } {
  const pasted = copies(fromClipboard(toClipboard(shapes))!, { x: 0, y: 0 }, () => "a");
  const { text } = toSvg(pasted, new Map(pasted.map((s) => [s.id, s])), paint, new Map())!;
  return { text, doc: new DOMParser().parseFromString(text, "image/svg+xml") };
}

const KINDS: Shape["kind"][] = ["note", "rect", "ellipse", "diamond", "triangle", "line", "connector", "ink", "frame", "page", "text"];
const EVIL = '2"/><script>alert(1)</script><g onload="alert(1)" x="';

it("writes nothing from a pasted shape as markup, whatever its fields hold", () => {
  const end = { shape: null, anchor: null, at: [0, 0] };
  for (const kind of KINDS)
    for (const over of [
      { style: { width: EVIL } },
      { style: { width: EVIL, dash: "dashed" } },
      { style: { width: EVIL, dash: "dotted", highlight: true } },
      { style: { color: EVIL, fill: "solid" } },
      { style: { color: EVIL, fill: "light", font: EVIL } },
      { style: { color: "constructor", fill: "solid", font: "constructor" } },
      { rot: EVIL },
      { size: [EVIL, EVIL] },
      { text: EVIL, name: EVIL },
      { text: [EVIL], name: [EVIL] },
      { points: [EVIL, EVIL, EVIL, 1, 1, 1] },
    ] as { style?: Record<string, unknown> }[]) {
      const { style, ...rest } = over;
      const { text, doc } = exported([shape(kind, { points: [0, 0, 1, 10, 10, 1], from: end, to: { ...end, at: [50, 50] }, text: "hi", ...rest }, style)]);
      expect(doc.querySelector("parsererror"), text).toBeNull();
      expect(doc.querySelector("script, [onload]"), text).toBeNull();
      expect(text).not.toMatch(/NaN|Infinity/);
    }
});

it("keeps what an ordinary shape says", () => {
  const { text, doc } = exported([shape("rect", { text: 'a < b & "c"' }, { width: 3, dash: "dashed", color: "blue", fill: "solid" })]);
  const rect = doc.querySelectorAll("rect")[1]!;
  expect([rect.getAttribute("stroke-width"), rect.getAttribute("stroke-dasharray"), rect.getAttribute("fill")]).toEqual(["3", "12 9", "#00f"]);
  expect(doc.querySelector("foreignObject")!.textContent).toBe('a < b & "c"');
  expect(text).toContain("font-size:14px");
});
