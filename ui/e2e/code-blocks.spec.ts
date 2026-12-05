// SPDX-License-Identifier: AGPL-3.0-or-later

// Code blocks (editor/codeblock.ts): highlighted in the language detected or chosen, no hint
// inside, and the toolbar at the top right: the language list, Copy, Wrap and ⋯, with the
// mouse and with the keyboard (Alt+F10).

import { expect, test } from "@playwright/test";

import { expectBlocks, openApp } from "./helpers";

test.beforeEach(async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("```");
  await page.keyboard.press("Enter");
});

test("an empty code block has no hint, and a shell command is highlighted as Shell", async ({ page }) => {
  const block = page.locator(".editor pre.block-code");
  await expect(block).toBeVisible();
  await expect(page.locator(".editor .is-empty-current")).toHaveCount(0);
  await page.keyboard.type("sudo lvextend -l +100%FREE /dev/ubuntu-vg/ubuntu-lv");
  await expect(block.locator(".code-lang")).toHaveText("Auto · Shell");
  await expect(block.locator(".hljs-built_in, .hljs-keyword").first()).toBeVisible();
  // The text the core holds is the code, as typed.
  await expectBlocks(page, [{ kind: { type: "code", language: "" }, text: "sudo lvextend -l +100%FREE /dev/ubuntu-vg/ubuntu-lv" }]);
});

test("the language is picked from a searchable list, and highlighting follows it", async ({ page }) => {
  await page.keyboard.type("let total = 1 + 2;");
  const block = page.locator(".editor pre.block-code");
  await block.hover();
  await block.locator(".code-lang").click();
  const menu = page.locator(".code-lang-menu");
  await expect(menu.getByRole("textbox")).toBeFocused();
  await page.keyboard.type("python");
  await menu.getByRole("option", { name: "Python" }).click();
  await expect(block.locator(".code-lang")).toHaveText("Python");
  await expectBlocks(page, [{ kind: { type: "code", language: "python" }, text: "let total = 1 + 2;" }]);
  // Back to Auto-detect.
  await block.locator(".code-lang").click();
  await menu.getByRole("option", { name: /Auto-detect/ }).click();
  await expectBlocks(page, [{ kind: { type: "code", language: "" }, text: "let total = 1 + 2;" }]);
});

test("Copy copies the code, Wrap wraps it and stays, and ⋯ duplicates, turns into and deletes", async ({ page, context, browserName }) => {
  if (browserName === "chromium") await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.keyboard.type(`echo "${"a long line ".repeat(30)}"`);
  const block = page.locator(".editor pre.block-code").first();
  await block.hover();
  await block.getByRole("button", { name: "Copy code" }).click();
  await expect(block.getByRole("button", { name: "Copied" })).toBeVisible();
  if (browserName === "chromium") expect(await page.evaluate(() => navigator.clipboard.readText())).toContain("a long line");

  const wrap = block.getByRole("button", { name: "Wrap lines" });
  await expect(wrap).toHaveAttribute("aria-pressed", "false");
  const scrolls = () => block.evaluate((el) => el.scrollWidth > el.clientWidth + 1);
  expect(await scrolls()).toBe(true);
  await wrap.click();
  await expect(wrap).toHaveAttribute("aria-pressed", "true");
  expect(await scrolls()).toBe(false);
  await expect(block).toHaveClass(/code-wrap/);

  await block.getByRole("button", { name: "More" }).click();
  await page.locator(".code-more-menu").getByRole("menuitem", { name: "Duplicate" }).click();
  await expect(page.locator(".editor pre.block-code")).toHaveCount(2);
  const second = page.locator(".editor pre.block-code").nth(1);
  await second.hover();
  await second.getByRole("button", { name: "More" }).click();
  await page.locator(".code-more-menu").getByRole("menuitem", { name: "Turn into" }).click();
  await page.getByRole("menu", { name: "Turn into" }).getByRole("menuitemradio", { name: "Quote" }).click();
  await expect(page.locator(".editor pre.block-code")).toHaveCount(1);
  await expect(page.locator(".editor blockquote")).toContainText("a long line");
  await block.hover();
  await block.getByRole("button", { name: "More" }).click();
  await page.locator(".code-more-menu").getByRole("menuitem", { name: "Delete" }).click();
  await expect(page.locator(".editor pre.block-code")).toHaveCount(0);
});

test("Alt+F10 in a code block goes to its toolbar; the arrows move along it, Escape comes back", async ({ page }) => {
  await page.keyboard.type("print('hi')");
  await page.keyboard.press("Alt+F10");
  const block = page.locator(".editor pre.block-code");
  await expect(block.locator(".code-lang")).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(block.getByRole("button", { name: "Copy code" })).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  await expect(block.getByRole("button", { name: "Wrap lines" })).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Escape");
  await expect(page.locator(".editor")).toBeFocused();
});

test("a code block nests in a list item, lined up with its text, and Tab indents the code itself", async ({ page }) => {
  // Out of the code block, to a list.
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.keyboard.type("1. Test 1");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await page.keyboard.type("Test 2");
  await page.keyboard.press("Enter");
  // In a list item, ``` makes a code block at the item's level; Tab, while it's empty, nests it.
  await page.keyboard.type("``` ");
  const code = page.locator(".editor pre.block-code").nth(1);
  await expect(code).toHaveAttribute("data-indent", "1");
  await page.keyboard.press("Tab");
  await expect(code).toHaveAttribute("data-indent", "2");
  const item = page.locator(".editor .block-numbered", { hasText: "Test 2" });
  // A nested numbered list is lettered, as in Notion.
  await expect(item).toHaveAttribute("data-number", "a.");
  const textLeft = await item.evaluate((el) => el.getBoundingClientRect().left + parseFloat(getComputedStyle(el).paddingLeft));
  const codeLeft = await code.evaluate((el) => el.getBoundingClientRect().left);
  expect(Math.abs(codeLeft - textLeft)).toBeLessThan(2);
  // Now Tab indents the code, not the block.
  await page.keyboard.type("if a:");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.press("Tab");
  await page.keyboard.type("b()");
  await expect(code).toHaveAttribute("data-indent", "2");
  await expect(code.locator("code")).toHaveText("if a:\n  b()");
});

test("the menus highlight the row under the mouse, the same row the arrow keys move and Enter picks", async ({ page }) => {
  await page.keyboard.type("let a = 1;");
  const block = page.locator(".editor pre.block-code");
  await block.hover();
  await block.locator(".code-lang").click();
  const menu = page.locator(".code-lang-menu");
  const active = menu.locator(".menu-item.active");
  // The current language (Auto-detect) to start with.
  await expect(active).toHaveCount(1);
  await expect(active).toContainText("Auto-detect");
  await menu.getByRole("option", { name: "Go", exact: true }).hover();
  await expect(active).toHaveCount(1);
  await expect(active).toHaveText("Go");
  // The arrows go on from the row the mouse left highlighted; the search keeps the focus.
  await page.keyboard.press("ArrowDown");
  await expect(active).toHaveCount(1);
  const next = (await active.textContent())!;
  expect(next).not.toBe("Go");
  await expect(menu.getByRole("textbox")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(block.locator(".code-lang")).toHaveText(next);

  // ⋯ and Turn into, the same.
  await block.hover();
  await block.getByRole("button", { name: "More actions" }).click();
  const more = page.locator(".code-more-menu");
  await more.getByRole("menuitem", { name: "Delete" }).hover();
  await expect(more.locator(".menu-item.active")).toHaveText("Delete");
  await more.getByRole("menuitem", { name: "Turn into" }).hover();
  await expect(more.locator(".menu-item.active")).toHaveCount(1);
  await expect(more.locator(".menu-item.active")).toHaveText("Turn into");
  await more.getByRole("menuitem", { name: "Turn into" }).click();
  const turn = page.getByRole("menu", { name: "Turn into" });
  await turn.getByRole("menuitemradio", { name: "Quote" }).hover();
  await expect(turn.locator(".menu-item.active")).toHaveCount(1);
  await expect(turn.locator(".menu-item.active")).toHaveText("Quote");
  await page.keyboard.press("ArrowDown");
  await expect(turn.locator(".menu-item.active")).toHaveCount(1);
  await expect(turn.locator(".menu-item.active")).not.toHaveText("Quote");
});

test("the toolbar's buttons have hints on hover, and Copy says Copied", async ({ page, context, browserName }) => {
  if (browserName === "chromium") await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.keyboard.type("echo hi");
  const block = page.locator(".editor pre.block-code");
  await block.hover();
  const hint = page.getByRole("tooltip");
  await block.getByRole("button", { name: "Copy code" }).hover();
  await expect(hint).toHaveText("Copy code");
  // Straight on to the next button: its hint at once.
  await block.getByRole("button", { name: "Wrap lines" }).hover();
  await expect(hint).toHaveText("Wrap lines");
  await block.getByRole("button", { name: "More actions" }).hover();
  await expect(hint).toHaveText("More actions");
  await block.getByRole("button", { name: "Copy code" }).hover();
  await block.getByRole("button", { name: "Copy code" }).click();
  await expect(hint).toHaveText("Copied");
  // No browser tooltip on top of it.
  await expect(block.locator("button[title]")).toHaveCount(0);
  await page.mouse.move(0, 0);
  await expect(hint).toBeHidden();
});
