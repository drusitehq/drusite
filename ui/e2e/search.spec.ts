// SPDX-License-Identifier: AGPL-3.0-or-later

// Quick find: ⌘K / Ctrl-K, results as you type, and a hit opens its page at the block.

import { expect, test } from "@playwright/test";

import { makePage, openApp } from "./helpers";

test("search finds a block on another page and opens it there", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Groceries: eggs, oat milk");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Call the plumber about the heron-shaped tap");
  await page.getByLabel("Page title").fill("Errands");
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));

  await page.keyboard.press("ControlOrMeta+k");
  const box = page.getByRole("dialog", { name: "Search" });
  await expect(box.getByLabel("Search your pages")).toBeFocused();
  await page.keyboard.type("plumb");
  const hit = box.getByRole("option").first();
  await expect(hit).toContainText("Errands");
  await expect(hit).toContainText("Call the plumber");
  await page.keyboard.press("Enter");
  await expect(box).toBeHidden();
  await expect(page.getByLabel("Page title")).toHaveValue("Errands");
  // The cursor is in the block that matched, once the page's document is open (on the
  // WebAssembly core that's a few milliseconds after its title shows).
  await expect(page.locator(".editor")).toBeFocused();
  await page.keyboard.type("» ");
  await expect(page.locator(".editor .block").nth(1)).toHaveText("» Call the plumber about the heron-shaped tap");
});

test("search says when nothing matches, and Escape closes it", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Search ⌘K" }).click();
  const box = page.getByRole("dialog", { name: "Search" });
  await page.keyboard.type("zebra");
  await expect(box.getByText("Nothing matches “zebra”.")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(box).toBeHidden();
});

test("search opened while a page is still opening keeps the keyboard", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Errands");
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.getByLabel("Page title").fill("Harbour");
  // Slow to open, as a big page on a slow device: a page takes the cursor once it's there. (The web
  // app's own core takes its time by itself.)
  await page.evaluate(() => {
    const transport = window.drusiteMemoryCore?.transport;
    if (!transport) return;
    const call = transport.call.bind(transport);
    transport.call = async (command) => {
      if (command.type === "openPage") await new Promise((r) => setTimeout(r, 700));
      return call(command);
    };
  });
  await page.locator(".tree-title", { hasText: "Errands" }).click();
  await page.keyboard.press("ControlOrMeta+k");
  const box = page.getByRole("dialog", { name: "Search" });
  const field = box.getByLabel("Search your pages");
  await expect(field).toBeFocused();
  // The page is open under it.
  await expect(page.locator(".editor")).toBeVisible();
  await expect(page.getByLabel("Page title")).toHaveValue("Errands");
  await expect(field).toBeFocused();
  await page.keyboard.type("harb");
  await expect(field).toHaveValue("harb");
  await expect(box.getByRole("option").first()).toContainText("Harbour");
});
