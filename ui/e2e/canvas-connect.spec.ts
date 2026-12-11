// SPDX-License-Identifier: AGPL-3.0-or-later

// Connecting shapes on a canvas: a connector's ends float to the sides facing each other and
// follow the shapes, or fix to a shape's points (shown while aiming, the one in reach lit); an end
// moves to another point by its handle; and the arrows round a selected shape add a connected one,
// as draw.io's do: a click copies the shape that way, a drag connects to another shape or, dropped
// on nothing, offers shapes to put there, as resting on an arrow does.

import { type Page, expect, test } from "@playwright/test";

import type { Shape } from "../src/core/types";
import { openApp, wasm } from "./helpers";

test.skip(wasm(), "the canvas's own tests run on the in-memory core");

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

const kinds = async (page: Page) => (await held(page)).map((s) => s.kind).sort();
const one = async (page: Page, kind: Shape["kind"]) => (await held(page)).filter((s) => s.kind === kind);

/** A new canvas, and a way to turn board points (the middle of the board is 0, 0 on the canvas) into the page's. */
async function newCanvas(page: Page) {
  await page.getByRole("button", { name: "New canvas" }).click();
  const board = page.locator(".canvas-board");
  await expect(board).toBeVisible();
  const box = (await board.boundingBox())!;
  return (x: number, y: number) => ({ x: box.x + x, y: box.y + y });
}

/** A shape of the toolbar's `tool`, its default size, centred on board point `x, y`. */
async function place(page: Page, tool: string, at: { x: number; y: number }) {
  await page.getByRole("button", { name: tool, exact: true }).click();
  await page.mouse.click(at.x, at.y);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
}

async function drag(page: Page, from: { x: number; y: number }, to: { x: number; y: number }) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 8 });
  await page.mouse.up();
}

/** Where an element's middle is on the page. */
async function middle(page: Page, selector: string, n = 0) {
  const b = (await page.locator(selector).nth(n).boundingBox())!;
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
}

const FLOAT = [0.5, 0.5];

/** Within a pixel: handles sit on half pixels. */
const near = (got: number, want: number) => expect(Math.abs(got - want)).toBeLessThanOrEqual(1);

test.describe("connecting shapes", () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await openApp(page);
  });

  test("a connector's ends meet the sides facing each other, wherever it was started, and follow the shapes", async ({ page }) => {
    const at = await newCanvas(page);
    // A rectangle (170–330 across, 250–350 down) and an ellipse (570–730, 250–350).
    await place(page, "Rectangle", at(250, 300));
    await place(page, "Ellipse", at(650, 300));
    // Started low down in the rectangle, as in the bug: the end is still on its right side.
    await page.getByRole("button", { name: "Connector", exact: true }).click();
    await drag(page, at(230, 335), at(660, 310));
    await expect.poll(async () => (await one(page, "connector")).length).toBe(1);
    const [c] = await one(page, "connector");
    expect(c!.from!.anchor).toEqual(FLOAT);
    expect(c!.to!.anchor).toEqual(FLOAT);
    const ends = page.locator(".canvas-handle.end");
    await expect(ends).toHaveCount(2);
    let a = await middle(page, ".canvas-handle.end", 0);
    let b = await middle(page, ".canvas-handle.end", 1);
    near(a.x, at(330, 0).x);
    near(a.y, at(0, 300).y);
    near(b.x, at(570, 0).x);

    // The ellipse dragged down: the ends turn to face each other.
    await page.mouse.click(at(450, 650).x, at(450, 650).y);
    await drag(page, at(650, 320), at(650, 520));
    await page.mouse.click(at(458, 404).x, at(458, 404).y);
    await expect(ends).toHaveCount(2);
    a = await middle(page, ".canvas-handle.end", 0);
    b = await middle(page, ".canvas-handle.end", 1);
    // Out of the rectangle's right side, into the ellipse's curve facing it.
    near(a.x, at(330, 0).x);
    near(a.y, at(0, 340).y);
    near(b.x, at(587.5, 0).x);
    near(b.y, at(0, 468.8).y);
  });

  test("a shape's points show while a connector's aimed at it; the one in reach is lit, and the end stays there", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 300));
    await place(page, "Ellipse", at(650, 300));
    await page.getByRole("button", { name: "Connector", exact: true }).click();
    // Over the ellipse, away from its points: all eight show, none lit.
    await page.mouse.move(at(660, 310).x, at(660, 310).y);
    await expect(page.locator(".canvas-port")).toHaveCount(8);
    await expect(page.locator(".canvas-port.lit")).toHaveCount(0);
    // By its top: that one's lit.
    await page.mouse.move(at(652, 254).x, at(652, 254).y);
    await expect(page.locator(".canvas-port.lit")).toHaveCount(1);
    await page.mouse.down();
    // Over the rectangle: its eight (sides and corners), the left side's lit.
    await page.mouse.move(at(400, 300).x, at(400, 300).y, { steps: 4 });
    await page.mouse.move(at(173, 302).x, at(173, 302).y, { steps: 6 });
    await expect(page.locator(".canvas-port")).toHaveCount(8);
    await expect(page.locator(".canvas-port.lit")).toHaveCount(1);
    await page.mouse.up();
    await expect(page.locator(".canvas-port")).toHaveCount(0);
    const [c] = await one(page, "connector");
    expect(c!.from!.anchor).toEqual([0.5, 0]);
    expect(c!.to!.anchor).toEqual([0, 0.5]);

    // Its start moved by its handle, round to the ellipse's bottom.
    const start = await middle(page, ".canvas-handle.end", 0);
    near(start.y, at(0, 250).y);
    await drag(page, start, at(651, 348));
    await expect.poll(async () => (await one(page, "connector"))[0]!.from!.anchor).toEqual([0.5, 1]);
    // And off the points onto the shape itself: it floats again.
    await drag(page, await middle(page, ".canvas-handle.end", 0), at(640, 300));
    await expect.poll(async () => (await one(page, "connector"))[0]!.from!.anchor).toEqual(FLOAT);
  });

  test("a connector dragged by its line moves, letting go of its shapes; undo puts it back on them", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 300));
    await place(page, "Rectangle", at(650, 300));
    await page.mouse.click(at(250, 300).x, at(250, 300).y);
    await drag(page, await middle(page, '.canvas-quick[data-dir="right"]'), at(660, 310));
    await expect.poll(async () => (await one(page, "connector")).length).toBe(1);
    await page.mouse.click(at(450, 650).x, at(450, 650).y);
    await drag(page, at(450, 300), at(450, 450));
    const [a] = (await one(page, "rect")).sort((x, y) => x.at[0] - y.at[0]);
    await expect.poll(async () => (await one(page, "connector"))[0]!.from!.shape).toBeNull();
    const [c] = await one(page, "connector");
    expect(c!.to!.shape).toBeNull();
    // Where its ends were drawn (the sides facing each other), 150 lower.
    expect(c!.from!.at).toEqual([a!.at[0] + 160, a!.at[1] + 50 + 150]);
    expect(c!.to!.at).toEqual([a!.at[0] + 400, a!.at[1] + 50 + 150]);
    await page.keyboard.press("ControlOrMeta+z");
    await expect.poll(async () => (await one(page, "connector"))[0]!.from!.shape).toBe(a!.id);
  });

  test("a selected shape's arrows add a connected copy that way, and Alt and an arrow key does too, in one undo", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 300));
    await page.mouse.click(at(250, 300).x, at(250, 300).y);
    await expect(page.locator(".canvas-quick")).toHaveCount(4);
    await page.mouse.click(...xy(await middle(page, '.canvas-quick[data-dir="right"]')));
    // A rectangle the same size, a gap to the right, centred on it; ready to type in.
    await expect.poll(() => kinds(page)).toEqual(["connector", "rect", "rect"]);
    await expect(page.locator("textarea.canvas-editor")).toBeFocused();
    await page.keyboard.type("Next");
    await page.keyboard.press("Escape");
    const [a, b] = (await one(page, "rect")).sort((x, y) => x.at[0] - y.at[0]);
    expect(b!.at[0] - a!.at[0]).toBe(240);
    expect(b!.at[1]).toBe(a!.at[1]);
    expect(b!.size).toEqual(a!.size);
    expect(b!.text).toBe("Next");
    const [c] = await one(page, "connector");
    expect(c!.from).toMatchObject({ shape: a!.id, anchor: FLOAT });
    expect(c!.to).toMatchObject({ shape: b!.id, anchor: FLOAT });

    // The new one's still selected: Alt and Down adds one under it.
    await page.keyboard.press("Alt+ArrowDown");
    await expect.poll(() => kinds(page)).toEqual(["connector", "connector", "rect", "rect", "rect"]);
    await page.keyboard.press("Escape");
    const below = (await one(page, "rect")).find((r) => r.id !== a!.id && r.id !== b!.id)!;
    expect(below.at).toEqual([b!.at[0], b!.at[1] + 180]);
    // Undo takes the shape and its connector together.
    await page.keyboard.press("Escape");
    await page.keyboard.press("ControlOrMeta+z");
    await expect.poll(() => kinds(page)).toEqual(["connector", "rect", "rect"]);
  });

  test("an arrow dragged to another shape connects to it; dropped on nothing, it offers shapes to put there", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 300));
    await place(page, "Ellipse", at(650, 300));
    await page.mouse.click(at(250, 300).x, at(250, 300).y);
    await drag(page, await middle(page, '.canvas-quick[data-dir="right"]'), at(660, 310));
    await expect.poll(async () => (await one(page, "connector")).length).toBe(1);
    const [rect] = await one(page, "rect");
    const [ellipse] = await one(page, "ellipse");
    expect((await one(page, "connector"))[0]).toMatchObject({ from: { shape: rect!.id, anchor: FLOAT }, to: { shape: ellipse!.id, anchor: FLOAT } });
    await expect(page.getByRole("menu", { name: "Add a connected shape" })).toBeHidden();

    // From its bottom arrow to empty board: the shapes to pick, and a diamond put where it was dropped.
    await page.mouse.click(at(250, 300).x, at(250, 300).y);
    await drag(page, await middle(page, '.canvas-quick[data-dir="down"]'), at(250, 560));
    const picker = page.getByRole("menu", { name: "Add a connected shape" });
    await expect(picker).toBeVisible();
    // The shape's own kind first.
    await expect(picker.getByRole("menuitem").first()).toHaveAccessibleName("Rectangle");
    await picker.getByRole("menuitem", { name: "Diamond" }).click();
    await expect(picker).toBeHidden();
    await page.keyboard.press("Escape");
    const [diamond] = await one(page, "diamond");
    expect(diamond!.at[0] + diamond!.size[0] / 2).toBeCloseTo(rect!.at[0] + rect!.size[0] / 2, 0);
    expect(diamond!.at[1] + diamond!.size[1] / 2).toBeCloseTo(rect!.at[1] + 310, 0);
    const lines = await one(page, "connector");
    expect(lines).toHaveLength(2);
    expect(lines.find((l) => l.to?.shape === diamond!.id)).toMatchObject({ from: { shape: rect!.id } });
  });

  test("resting on an arrow offers other shapes to add that way; Escape puts them away", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 400));
    await page.mouse.click(at(250, 400).x, at(250, 400).y);
    const up = await middle(page, '.canvas-quick[data-dir="up"]');
    await page.mouse.move(up.x, up.y, { steps: 3 });
    const picker = page.getByRole("menu", { name: "Add a connected shape" });
    await expect(picker).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(picker).toBeHidden();
    await page.mouse.move(up.x + 40, up.y + 40);
    await page.mouse.move(up.x, up.y, { steps: 3 });
    await expect(picker).toBeVisible();
    await picker.getByRole("menuitem", { name: "Ellipse" }).click();
    await page.keyboard.press("Escape");
    const [rect] = await one(page, "rect");
    const [ellipse] = await one(page, "ellipse");
    // Above it: a gap of 80 between them, centred on it.
    expect(ellipse!.at[1] + ellipse!.size[1]).toBe(rect!.at[1] - 80);
    expect(ellipse!.at[0] + ellipse!.size[0] / 2).toBe(rect!.at[0] + rect!.size[0] / 2);
    expect((await one(page, "connector"))[0]).toMatchObject({ from: { shape: rect!.id }, to: { shape: ellipse!.id } });
  });

  test("the shapes offered by an arrow at the board's edge stay on the board", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(110, 300));
    await page.mouse.click(at(110, 300).x, at(110, 300).y);
    const left = await middle(page, '.canvas-quick[data-dir="left"]');
    await page.mouse.move(left.x, left.y, { steps: 3 });
    const picker = page.getByRole("menu", { name: "Add a connected shape" });
    await expect(picker).toBeVisible();
    const board = (await page.locator(".canvas-board").boundingBox())!;
    const box = (await picker.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(board.x);
    expect(box.y).toBeGreaterThanOrEqual(board.y);
  });

  test("a copy goes past what's already beside the shape, not on it", async ({ page }) => {
    const at = await newCanvas(page);
    await place(page, "Rectangle", at(250, 300));
    await place(page, "Rectangle", at(490, 300));
    await page.mouse.click(at(250, 300).x, at(250, 300).y);
    await page.keyboard.press("Alt+ArrowRight");
    await page.keyboard.press("Escape");
    await expect.poll(async () => (await one(page, "rect")).length).toBe(3);
    const xs = (await one(page, "rect")).map((r) => r.at[0]).sort((a, b) => a - b);
    expect(xs[2]! - xs[0]!).toBe(440);
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });
  test.skip(({ browserName }) => browserName !== "chromium", "touch screens are Chromium's to emulate");

  test("a tap on a shape's arrow adds a connected copy", async ({ page }) => {
    await openApp(page);
    await page.getByRole("button", { name: "Pages", exact: true }).last().tap();
    const at = await newCanvas(page);
    // The tools are above the tab bar, not under it, with the board's Add icon row above it.
    const tools = (await page.getByRole("toolbar", { name: "Canvas tools" }).boundingBox())!;
    const tabs = (await page.getByRole("button", { name: "Pages", exact: true }).last().boundingBox())!;
    expect(tools.y + tools.height).toBeLessThanOrEqual(tabs.y);
    expect(await page.evaluate(() => [...document.querySelectorAll("*")].every((e) => e.scrollTop === 0))).toBe(true);
    await page.getByRole("button", { name: "Rectangle", exact: true }).tap();
    await page.touchscreen.tap(at(195, 200).x, at(195, 200).y);
    // Its label's field: 16px text, drawn at the label's 14, so iOS doesn't zoom the app into it.
    const field = page.locator("textarea.canvas-editor");
    await expect(field).toHaveCSS("font-size", "16px");
    expect((await field.boundingBox())!.width).toBeCloseTo(160, 0);
    await expect(page.locator(".canvas-quick")).toHaveCount(4);
    await page.touchscreen.tap(...xy(await middle(page, '.canvas-quick[data-dir="down"]')));
    await expect.poll(() => kinds(page)).toEqual(["connector", "rect", "rect"]);
    // No keyboard pushed up over it on a phone: it's selected, not being typed in.
    await expect(page.locator("textarea.canvas-editor")).toHaveCount(0);
  });
});

function xy(p: { x: number; y: number }): [number, number] {
  return [p.x, p.y];
}
