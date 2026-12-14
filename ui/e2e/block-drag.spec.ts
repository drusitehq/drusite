// SPDX-License-Identifier: AGPL-3.0-or-later

// Moving blocks by their handle's grip, as a person does: press the grip, move the pointer, let
// go. Straight up or down from the grip (along the page's margin) moves the block between others;
// only dropping it on another block's own left or right edge puts the two side by side.

import { type Page, expect, test } from "@playwright/test";

import { expectBlocks, openApp } from "./helpers";

const bulleted = { type: "bulleted" } as const;

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await openApp(page);
  await page.keyboard.type("- One");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Two");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Three");
  await expectBlocks(page, [
    { kind: bulleted, text: "One" },
    { kind: bulleted, text: "Two" },
    { kind: bulleted, text: "Three" },
  ]);
});

const block = (page: Page, text: string) => page.locator(".editor > .block", { hasText: new RegExp(`^${text}$`) });

/** Presses `text`'s grip and moves the pointer in steps to (x, y), the grip's own x unless given. */
async function dragGrip(page: Page, text: string, to: (b: { x: number; y: number; width: number; height: number }) => { x?: number; y: number }, target: string) {
  await block(page, text).hover();
  const grip = page.locator(".block-handle-grip");
  await expect(grip).toBeVisible();
  const g = (await grip.boundingBox())!;
  const t = (await block(page, target).boundingBox())!;
  const end = to(t);
  const start = { x: g.x + g.width / 2, y: g.y + g.height / 2 };
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(end.x ?? start.x, end.y, { steps: 12 });
  await page.mouse.up();
}

test("dragged straight up by the grip, a block moves above another, not beside it", async ({ page }) => {
  await dragGrip(page, "Three", (b) => ({ y: b.y + 4 }), "One");
  await expectBlocks(page, [
    { kind: bulleted, text: "Three" },
    { kind: bulleted, text: "One" },
    { kind: bulleted, text: "Two" },
  ]);
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

test("dragged straight down by the grip, a block moves below another, not beside it", async ({ page }) => {
  await dragGrip(page, "One", (b) => ({ y: b.y + b.height - 4 }), "Three");
  await expectBlocks(page, [
    { kind: bulleted, text: "Two" },
    { kind: bulleted, text: "Three" },
    { kind: bulleted, text: "One" },
  ]);
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

test("a block swaps with the one next to it, up and down", async ({ page }) => {
  await dragGrip(page, "Two", (b) => ({ y: b.y + 3 }), "One");
  await expectBlocks(page, [
    { kind: bulleted, text: "Two" },
    { kind: bulleted, text: "One" },
    { kind: bulleted, text: "Three" },
  ]);
  await dragGrip(page, "Two", (b) => ({ y: b.y + b.height - 3 }), "One");
  await expectBlocks(page, [
    { kind: bulleted, text: "One" },
    { kind: bulleted, text: "Two" },
    { kind: bulleted, text: "Three" },
  ]);
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

test("dropped on another block's right edge, the two go side by side", async ({ page }) => {
  await dragGrip(page, "Three", (b) => ({ x: b.x + b.width - 10, y: b.y + b.height / 2 }), "One");
  await expect(page.locator(".editor .columns .column")).toHaveCount(2);
  await expect(page.locator(".editor .columns .column").first()).toContainText("One");
  await expect(page.locator(".editor .columns .column").last()).toContainText("Three");
});

test("dropped on another block's text at its left edge, the two go side by side, it on the left", async ({ page }) => {
  // Past the bullet, well onto the first letters.
  const textLeft = await block(page, "One").evaluate((el) => el.getBoundingClientRect().left + parseFloat(getComputedStyle(el).paddingLeft));
  await dragGrip(page, "Three", (b) => ({ x: textLeft + 36, y: b.y + b.height / 2 }), "One");
  await expect(page.locator(".editor .columns .column")).toHaveCount(2);
  await expect(page.locator(".editor .columns .column").first()).toContainText("Three");
  await expect(page.locator(".editor .columns .column").last()).toContainText("One");
});

test("a hand that drifts sideways while dragging up still moves the block", async ({ page }) => {
  // The pointer wanders right of the grip as it goes up, as a hand does.
  await block(page, "Three").hover();
  const g = (await page.locator(".block-handle-grip").boundingBox())!;
  const one = (await block(page, "One").boundingBox())!;
  await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
  await page.mouse.down();
  await page.mouse.move(g.x + g.width / 2 + 30, one.y + 4, { steps: 12 });
  await page.mouse.up();
  await expectBlocks(page, [
    { kind: bulleted, text: "Three" },
    { kind: bulleted, text: "One" },
    { kind: bulleted, text: "Two" },
  ]);
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

for (const [name, typed, kind] of [
  ["paragraphs", "", { type: "paragraph" }],
  ["to-dos", "[] ", { type: "todo", checked: false }],
] as const) {
  test(`${name} move up and down by the grip, drifting a little, never into columns`, async ({ page }) => {
    // Start over with three of this kind.
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Backspace");
    for (const [i, text] of ["Alpha", "Beta", "Gamma"].entries()) {
      if (i) await page.keyboard.press("Enter");
      if (!i || kind.type === "paragraph") await page.keyboard.type(typed);
      await page.keyboard.type(text);
    }
    await expectBlocks(page, ["Alpha", "Beta", "Gamma"].map((text) => ({ kind, text })));
    for (const [moving, target, half, order] of [
      ["Gamma", "Alpha", "top", ["Gamma", "Alpha", "Beta"]],
      ["Gamma", "Beta", "bottom", ["Alpha", "Beta", "Gamma"]],
      ["Alpha", "Beta", "bottom", ["Beta", "Alpha", "Gamma"]],
    ] as const) {
      await block(page, moving).hover();
      const g = (await page.locator(".block-handle-grip").boundingBox())!;
      const t = (await block(page, target).boundingBox())!;
      await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
      await page.mouse.down();
      await page.mouse.move(g.x + g.width / 2 + 20, half === "top" ? t.y + 4 : t.y + t.height - 4, { steps: 12 });
      await page.mouse.up();
      await expectBlocks(page, order.map((text) => ({ kind, text })));
    }
    await expect(page.locator(".editor .columns")).toHaveCount(0);
  });
}

test("dragged below the last block, a block goes to the very end", async ({ page }) => {
  await block(page, "One").hover();
  const g = (await page.locator(".block-handle-grip").boundingBox())!;
  const ed = (await page.locator(".editor").boundingBox())!;
  await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
  await page.mouse.down();
  await page.mouse.move(g.x + g.width / 2 + 10, ed.y + ed.height + 20, { steps: 12 });
  await page.mouse.up();
  await expectBlocks(page, ["Two", "Three", "One"].map((text) => ({ kind: bulleted, text })));
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

test("dragged well into another block's text, low down, a block nests under it", async ({ page }) => {
  const textLeft = await block(page, "One").evaluate((el) => el.getBoundingClientRect().left + parseFloat(getComputedStyle(el).paddingLeft));
  await dragGrip(page, "Three", (b) => ({ x: textLeft + 80, y: b.y + b.height - 4 }), "One");
  await expectBlocks(page, [
    { kind: bulleted, text: "One", indent: 0 },
    { kind: bulleted, text: "Three", indent: 1 },
    { kind: bulleted, text: "Two", indent: 0 },
  ]);
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});

test("in a column, a block moves up and down by its grip and stays in its column", async ({ page }) => {
  // One and Three side by side; then Two into One's column, under it.
  await dragGrip(page, "Three", (b) => ({ x: b.x + b.width - 10, y: b.y + b.height / 2 }), "One");
  await expect(page.locator(".editor .columns .column")).toHaveCount(2);
  const inColumn = (text: string) => page.locator(".editor .column .block", { hasText: new RegExp(`^${text}$`) });
  const two = page.locator(".editor > .block", { hasText: /^Two$/ });
  await two.hover();
  let g = (await page.locator(".block-handle-grip").boundingBox())!;
  let t = (await inColumn("One").boundingBox())!;
  await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
  await page.mouse.down();
  await page.mouse.move(t.x - 10, t.y + t.height - 4, { steps: 12 });
  await page.mouse.up();
  const first = page.locator(".editor .column").first();
  await expect(first.locator(".block")).toHaveText(["One", "Two"]);
  // Two back above One, from its grip, inside the column.
  await inColumn("Two").hover();
  g = (await page.locator(".block-handle-grip").boundingBox())!;
  t = (await inColumn("One").boundingBox())!;
  await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
  await page.mouse.down();
  await page.mouse.move(g.x + g.width / 2 + 15, t.y + 4, { steps: 12 });
  await page.mouse.up();
  await expect(first.locator(".block")).toHaveText(["Two", "One"]);
  await expect(page.locator(".editor .columns .column")).toHaveCount(2);
});

test("the only block dragged out of a column takes the column, and the row, with it", async ({ page }) => {
  await dragGrip(page, "Three", (b) => ({ x: b.x + b.width - 10, y: b.y + b.height / 2 }), "One");
  await expect(page.locator(".editor .columns .column")).toHaveCount(2);
  // Three, alone in the right column, back under Two by its grip.
  const three = page.locator(".editor .column .block", { hasText: /^Three$/ });
  await three.hover();
  const g = (await page.locator(".block-handle-grip").boundingBox())!;
  const two = (await block(page, "Two").boundingBox())!;
  await page.mouse.move(g.x + g.width / 2, g.y + g.height / 2);
  await page.mouse.down();
  await page.mouse.move(two.x - 10, two.y + two.height - 4, { steps: 12 });
  await page.mouse.up();
  await expectBlocks(page, ["One", "Two", "Three"].map((text) => ({ kind: bulleted, text, indent: 0 })));
  await expect(page.locator(".editor .columns")).toHaveCount(0);
});
