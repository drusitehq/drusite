// SPDX-License-Identifier: AGPL-3.0-or-later

// The page outline: a strip of dashes by the page with three or more headings, which opens into
// the headings and jumps to one; the page menu's Outline where there's no room; folded toggles.

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings } from "./helpers";

/** Types a long page: headings with paragraphs between, so the page scrolls. */
async function typeSections(page: Page, headings: string[]): Promise<void> {
  for (const [i, h] of headings.entries()) {
    await page.keyboard.type(`${i === 0 ? "# " : "## "}${h}`);
    await page.keyboard.press("Enter");
    for (let n = 0; n < 12; n++) {
      await page.keyboard.type(`Line ${n} of ${h}.`);
      await page.keyboard.press("Enter");
    }
  }
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openApp(page);
});

test("two headings get no outline, three do", async ({ page }) => {
  const strip = page.getByRole("navigation", { name: "Outline" });
  await page.keyboard.type("# One");
  await page.keyboard.press("Enter");
  await page.keyboard.type("# Two");
  await page.keyboard.press("Enter");
  await expect(strip).toHaveCount(0);
  await page.keyboard.type("## Three");
  await expect(strip).toBeVisible();
  await expect(page.locator(".outline-dash")).toHaveCount(3);
  // An empty heading isn't listed.
  await page.keyboard.press("Enter");
  await page.keyboard.type("# ");
  await expect(page.locator(".outline-dash")).toHaveCount(3);
});

test("hovering opens the headings; clicking one scrolls there and marks it current", async ({ page }) => {
  await typeSections(page, ["Alpha", "Beta", "Gamma", "Delta"]);
  await page.evaluate(() => window.scrollTo(0, 0));
  const strip = page.getByRole("navigation", { name: "Outline" });
  await strip.hover();
  const rows = strip.locator(".outline-row");
  await expect(rows).toHaveText(["Alpha", "Beta", "Gamma", "Delta"]);
  await expect(rows.nth(1)).toHaveClass(/level-2/);

  await rows.nth(2).click();
  await expect(strip.locator(".outline-card")).toHaveCount(0);
  const gamma = page.locator(".editor h2, .editor [data-kind*='heading']").filter({ hasText: "Gamma" }).first();
  await expect.poll(async () => (await gamma.boundingBox())?.y ?? Infinity).toBeLessThan(200);
  await expect(page.locator(".outline-dash").nth(2)).toHaveClass(/current/);

  // Scrolling back to the top: nothing above the first heading is current until it's passed.
  await page.evaluate(() => window.scrollTo(0, 0));
  await expect(page.locator(".outline-dash").nth(2)).not.toHaveClass(/current/);
});

test("the keyboard reaches the outline, moves through it and jumps", async ({ page }) => {
  await typeSections(page, ["Alpha", "Beta", "Gamma"]);
  await page.evaluate(() => window.scrollTo(0, 0));
  await page.locator(".outline-focus").focus();
  const rows = page.locator(".outline-row");
  await expect(rows).toHaveCount(3);
  await rows.first().focus();
  await page.keyboard.press("ArrowDown");
  await expect(rows.nth(1)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator(".outline-dash").nth(1)).toHaveClass(/current/);
});

test("a heading in a folded toggle is greyed, and jumping to it unfolds the toggle", async ({ page }) => {
  await page.keyboard.type("# One");
  await page.keyboard.press("Enter");
  await page.keyboard.type("# Two");
  await page.keyboard.press("Enter");
  await page.keyboard.type("/toggle");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Details");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await page.keyboard.type("## Hidden");
  await page.locator(".toggle-arrow").click();
  await expect(page.locator(".toggle-arrow")).toHaveAttribute("aria-expanded", "false");

  const strip = page.getByRole("navigation", { name: "Outline" });
  await strip.hover();
  const hidden = strip.locator(".outline-row", { hasText: "Hidden" });
  await expect(hidden).toHaveClass(/tucked/);
  await hidden.click();
  await expect(page.locator(".toggle-arrow")).toHaveAttribute("aria-expanded", "true");
  await expect(page.locator(".editor [data-kind]").filter({ hasText: "Hidden" })).toBeVisible();
});

test("a narrow window has Outline in the page menu instead of the strip", async ({ page }) => {
  await typeSections(page, ["Alpha", "Beta", "Gamma"]);
  await page.setViewportSize({ width: 420, height: 800 });
  await expect(page.getByRole("navigation", { name: "Outline" })).toHaveCount(0);
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Outline" }).click();
  const sheet = page.getByRole("dialog", { name: "Outline" });
  await expect(sheet.locator(".outline-row")).toHaveText(["Alpha", "Beta", "Gamma"]);
  await sheet.locator(".outline-row", { hasText: "Gamma" }).click();
  await expect(sheet).toHaveCount(0);
  const gamma = page.locator(".editor [data-kind]").filter({ hasText: /^Gamma$/ });
  await expect.poll(async () => (await gamma.boundingBox())?.y ?? Infinity).toBeLessThan(250);
});

test("Settings › Appearance turns it off on this device", async ({ page }) => {
  await typeSections(page, ["Alpha", "Beta", "Gamma"]);
  await expect(page.getByRole("navigation", { name: "Outline" })).toBeVisible();
  const sheet = await openSettings(page, "Appearance");
  await sheet.getByRole("switch", { name: "Show page outline" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("navigation", { name: "Outline" })).toHaveCount(0);
  await page.getByRole("button", { name: "Page actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Outline" })).toHaveCount(0);
});
