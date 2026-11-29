// SPDX-License-Identifier: AGPL-3.0-or-later

// Canvases: making one, notes and shapes, undo, a canvas inside a page, and the pan-and-zoom
// frame budget (docs/phase10.md §1.7).

import { type Page, expect, test } from "@playwright/test";

import type { Shape } from "../src/core/types";
import { openApp, wasm } from "./helpers";

test.skip(wasm(), "the canvas's own tests run on the in-memory core");

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openApp(page);
});

async function newCanvas(page: Page) {
  await page.getByRole("button", { name: "New canvas" }).click();
  const board = page.getByRole("region", { name: /canvas|Untitled/i });
  await expect(page.locator(".canvas-board")).toBeVisible();
  return board;
}

/** The canvas's shapes as the core holds them. */
async function held(page: Page): Promise<Shape[]> {
  return page.evaluate(async () => {
    const core = window.drusiteMemoryCore!;
    const id = core.openPages().find((p) => p !== null)!;
    const r = await core.transport.call({ type: "openPage", page: id });
    await core.transport.call({ type: "closePage", page: id });
    return r.type === "opened" ? r.view.shapes : [];
  });
}

test("a note is made, typed in and kept", async ({ page }) => {
  await newCanvas(page);
  const board = page.locator(".canvas-board");
  const box = (await board.boundingBox())!;
  await page.mouse.dblclick(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.type("Plan the launch");
  await page.keyboard.press("Escape");
  await expect(page.locator(".canvas-label.kind-note")).toHaveText("Plan the launch");
  await expect.poll(async () => (await held(page)).map((s) => [s.kind, s.text])).toEqual([["note", "Plan the launch"]]);
});

test("shapes draw, move and undo", async ({ page }) => {
  await newCanvas(page);
  const box = (await page.locator(".canvas-board").boundingBox())!;
  const at = (x: number, y: number) => ({ x: box.x + x, y: box.y + y });
  await page.getByRole("button", { name: "Rectangle" }).click();
  await page.mouse.move(at(200, 200).x, at(200, 200).y);
  await page.mouse.down();
  await page.mouse.move(at(360, 300).x, at(360, 300).y, { steps: 4 });
  await page.mouse.up();
  await page.keyboard.press("Escape");
  await expect.poll(async () => (await held(page)).map((s) => s.kind)).toEqual(["rect"]);
  const before = (await held(page))[0]!.at;

  // Drag it 100 to the right.
  await page.mouse.move(at(280, 250).x, at(280, 250).y);
  await page.mouse.down();
  await page.mouse.move(at(380, 250).x, at(380, 250).y, { steps: 5 });
  await page.mouse.up();
  await expect.poll(async () => (await held(page))[0]!.at[0]).toBeCloseTo(before[0] + 100, 0);

  // Undo puts it back; Delete takes it away.
  await page.keyboard.press("ControlOrMeta+z");
  await expect.poll(async () => (await held(page))[0]!.at[0]).toBeCloseTo(before[0], 0);
  await page.mouse.click(at(280, 250).x, at(280, 250).y);
  await page.keyboard.press("Delete");
  await expect.poll(async () => (await held(page)).length).toBe(0);
});

test("the screen reader list says what's on the board", async ({ page }) => {
  await newCanvas(page);
  const box = (await page.locator(".canvas-board").boundingBox())!;
  await page.mouse.dblclick(box.x + 300, box.y + 300);
  await page.keyboard.type("Hello");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("list", { name: "Items on this canvas" })).toContainText("Sticky note, yellow: Hello");
});

test("a canvas goes inside a page with /canvas", async ({ page }) => {
  await page.keyboard.type("/canvas");
  await page.keyboard.press("Enter");
  await expect(page.locator(".canvas-embed")).toBeVisible();
  await expect(page.locator(".canvas-preview-empty")).toHaveText("Empty canvas");
  await page.locator(".canvas-embed").getByRole("button", { name: "Open" }).click();
  await expect(page.locator(".canvas-board")).toBeVisible();
});

test("panning a full board stays within the frame budget", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "measured in one engine");
  // 1,000 shapes, half of them notes with text, and 300 strokes, made in the core first.
  await page.evaluate(async () => {
    (window as { drusiteCanvasFrames?: number[] }).drusiteCanvasFrames = [];
    const core = window.drusiteMemoryCore!;
    const made = await core.transport.call({ type: "createCanvas", parent: null, title: "Big board" });
    if (made.type !== "pageCreated") throw new Error("no canvas");
    const id = made.page.id;
    await core.transport.call({ type: "openPage", page: id });
    const style = { color: null, fill: null, width: null, dash: null, font: null, align: null, arrowStart: null, arrowEnd: null, route: null, highlight: null };
    const shape = (i: number, kind: Shape["kind"], at: [number, number], size: [number, number], extra: Partial<Shape> = {}): Shape => ({
      id: `00000000-0000-7000-8000-${String(i).padStart(12, "0")}`,
      kind,
      at,
      size,
      rot: 0,
      z: `a${String(i).padStart(5, "0")}`,
      frame: null,
      group: null,
      style,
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
    });
    const edits = [];
    for (let i = 0; i < 1000; i++) {
      const at: [number, number] = [(i % 40) * 220, Math.floor(i / 40) * 220];
      edits.push({ type: "put" as const, shape: i % 2 ? shape(i, "note", at, [200, 200], { text: `Note ${i}: something to do` }) : shape(i, "rect", at, [200, 140]) });
    }
    for (let i = 0; i < 300; i++) {
      const pts: number[] = [];
      for (let k = 0; k < 60; k++) pts.push(k * 3, Math.sin(k / 5) * 20 + 20, 0.5);
      edits.push({ type: "put" as const, shape: shape(1000 + i, "ink", [(i % 20) * 400, Math.floor(i / 20) * 380], [180, 40], { points: pts }) });
    }
    await core.transport.call({ type: "editCanvas", page: id, edits });
    await core.transport.call({ type: "closePage", page: id });
  });
  await page.getByRole("treeitem", { name: /Big board/ }).or(page.getByText("Big board", { exact: true })).first().click();
  await expect(page.locator(".canvas-board")).toBeVisible();
  const box = (await page.locator(".canvas-board").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  // Zoom out to see most of it, then pan about.
  for (let i = 0; i < 10; i++) await page.mouse.wheel(0, 120);
  await page.keyboard.down("Control");
  for (let i = 0; i < 6; i++) await page.mouse.wheel(0, 80);
  await page.keyboard.up("Control");
  await page.evaluate(() => ((window as { drusiteCanvasFrames?: number[] }).drusiteCanvasFrames!.length = 0));
  for (let i = 0; i < 60; i++) {
    await page.mouse.wheel(i % 20 < 10 ? 40 : -40, 25);
    await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r(null))));
  }
  const frames = await page.evaluate(() => (window as { drusiteCanvasFrames?: number[] }).drusiteCanvasFrames ?? []);
  // Zoomed out far enough that a good part of the board is drawn, not a corner of it.
  const labels = await page.locator(".canvas-label").count();
  console.log(`notes with text in view or near it: ${labels}; zoom ${await page.locator(".canvas-zoom-level").textContent()}`);
  expect(labels).toBeGreaterThan(150);
  expect(frames.length).toBeGreaterThan(20);
  const sorted = [...frames].sort((a, b) => a - b);
  const p95 = sorted[Math.floor(sorted.length * 0.95)]!;
  console.log(`canvas frame p95: ${p95.toFixed(2)} ms over ${frames.length} frames`);
  expect(p95).toBeLessThanOrEqual(16.7);
});
