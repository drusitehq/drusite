// SPDX-License-Identifier: AGPL-3.0-or-later

// The formatting toolbar over selected text (editor/selection-toolbar.ts): with a mouse, with the
// keyboard (Shift and the arrows, Alt+F10 into it), and on a touch screen, where the bar above
// the keyboard shows the same tools instead of a toolbar floating over the system's menu.

import { expect, test } from "@playwright/test";

import { expectBlocks, lineKey, openApp } from "./helpers";

const paragraph = { type: "paragraph" } as const;

test.describe("with a mouse and a keyboard", () => {
  test.beforeEach(async ({ page }) => {
    await openApp(page);
    await page.keyboard.type("Make this bold and that a heading");
  });

  test("a mouse selection shows it; its buttons format, and show what's on", async ({ page }) => {
    const toolbar = page.getByRole("toolbar", { name: "Format", exact: true });
    await expect(toolbar).toBeHidden();
    const text = page.locator(".editor .block").first();
    // Drag across "Make this".
    const box = (await text.boundingBox())!;
    await page.mouse.move(box.x + 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + 70, box.y + box.height / 2, { steps: 5 });
    // Not while the button is still down.
    await expect(toolbar).toBeHidden();
    await page.mouse.up();
    await expect(toolbar).toBeVisible();
    const bold = toolbar.getByRole("button", { name: "Bold" });
    await expect(bold).toHaveAttribute("aria-pressed", "false");
    // A hint with its shortcut, as in Notion, and no browser tooltip.
    await bold.hover();
    await expect(page.getByRole("tooltip")).toHaveText(/^Bold(⌘|Ctrl\+)B$/);
    await expect(toolbar.locator("button[title]")).toHaveCount(0);
    await bold.click();
    await expect(bold).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".editor strong")).not.toHaveCount(0);
    for (const name of ["Italic", "Underline", "Strikethrough", "Inline code", "Link"]) await expect(toolbar.getByRole("button", { name })).toBeVisible();
    // Turn into: the block becomes a heading, its text kept.
    await toolbar.getByRole("button", { name: /Turn into/ }).click();
    await page.getByRole("menu", { name: "Turn into" }).getByRole("menuitemradio", { name: "Heading 1" }).click();
    await expectBlocks(page, [{ kind: { type: "heading", level: "h1" }, text: "Make this bold and that a heading" }]);
    // A click elsewhere ends the selection, and the toolbar goes.
    await lineKey(page, "end");
    await expect(toolbar).toBeHidden();
  });

  test("a keyboard selection shows it once it settles; Alt+F10 goes into it, Escape comes back", async ({ page }) => {
    for (let i = 0; i < 7; i++) await page.keyboard.press("Shift+ArrowLeft");
    const toolbar = page.getByRole("toolbar", { name: "Format", exact: true });
    await expect(toolbar).toBeVisible();
    await page.keyboard.press("Alt+F10");
    await expect(toolbar.getByRole("button", { name: /Turn into/ })).toBeFocused();
    await page.keyboard.press("ArrowRight");
    await expect(toolbar.getByRole("button", { name: "Bold" })).toBeFocused();
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Enter");
    await expect(page.locator(".editor em")).toHaveText("heading");
    await page.keyboard.press("Escape");
    await expect(page.locator(".editor")).toBeFocused();
    // The selection is still there: ⌘B bolds it.
    await page.keyboard.press("ControlOrMeta+b");
    await expect(page.locator(".editor strong")).toHaveText("heading");
    await expectBlocks(page, [{ kind: paragraph, text: "Make this bold and that a heading" }]);
  });

  test("not in a code block, which has no formatting", async ({ page }) => {
    await page.keyboard.press("Enter");
    await page.keyboard.type("```js");
    await page.keyboard.press("Enter");
    await page.keyboard.type("let a = 1");
    for (let i = 0; i < 5; i++) await page.keyboard.press("Shift+ArrowLeft");
    await page.waitForTimeout(600);
    await expect(page.getByRole("toolbar", { name: "Format", exact: true })).toBeHidden();
  });
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 400, height: 800 } });
  test.skip(({ browserName }) => browserName !== "chromium", "touch screens are Chromium's to emulate (its DevTools protocol)");

  test("the bar above the keyboard shows the formatting while text is selected; nothing floats", async ({ page }) => {
    await openApp(page);
    await page.keyboard.type("tap here");
    // The on-screen keyboard: the window gets shorter, as on Android.
    await page.setViewportSize({ width: 400, height: 450 });
    const bar = page.getByRole("toolbar", { name: "Formatting", exact: true });
    await expect(bar).toBeVisible();
    await expect(bar.getByRole("button", { name: "Add a block" })).toBeVisible();
    for (let i = 0; i < 4; i++) await page.keyboard.press("Shift+ArrowLeft");
    await expect(bar.getByRole("button", { name: "Turn into" })).toBeVisible();
    await expect(bar.getByRole("button", { name: "Add a block" })).toBeHidden();
    await expect(page.getByRole("toolbar", { name: "Format", exact: true })).toBeHidden();
    await bar.getByRole("button", { name: "Strikethrough" }).tap();
    await expect(page.locator(".editor s")).toHaveText("here");
    await expect(bar.getByRole("button", { name: "Strikethrough" })).toHaveAttribute("aria-pressed", "true");
    // Turn into opens its menu and leaves the focus in the page, so the keyboard stays up.
    await bar.getByRole("button", { name: "Turn into" }).tap();
    const menu = page.getByRole("menu", { name: "Turn into" });
    await expect(menu).toBeVisible();
    await expect(page.locator(".editor")).toBeFocused();
    await menu.getByRole("menuitemradio", { name: "Heading 2" }).tap();
    await expect(menu).toBeHidden();
    await expect(page.locator(".editor h2")).toHaveText("tap here");
    await expect(page.locator(".editor")).toBeFocused();
    // The selection gone, the bar is back to its usual buttons.
    await lineKey(page, "end");
    await page.keyboard.press("ArrowLeft");
    await expect(bar.getByRole("button", { name: "Add a block" })).toBeVisible();
  });
});
