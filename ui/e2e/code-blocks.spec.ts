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
