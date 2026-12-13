// SPDX-License-Identifier: AGPL-3.0-or-later

// A page's properties, added and given up on: the page's own text stays on screen throughout, as
// the core holds it. A database row's "Add a property" popover once took the row's text with it
// when it closed (Cancel, Escape, a click outside, or Add), until the page was opened again. Only
// the production build did it, which is why these tests run on one (playwright.config.ts).

import { type Page, expect, test } from "@playwright/test";

import { expectBlocks, openApp } from "./helpers";

const paragraph = { type: "paragraph" } as const;
const first = { kind: paragraph, text: "First line" };
const second = { kind: paragraph, text: "Second line" };

async function writeTwoLines(page: Page) {
  await page.keyboard.type("First line");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Second line");
  await expectBlocks(page, [first, second]);
}

test.describe("a page", () => {
  test.beforeEach(async ({ page }) => {
    await openApp(page);
    await writeTwoLines(page);
  });

  for (const how of ["the Cancel button", "Escape"] as const) {
    test(`giving up on a new property with ${how} keeps the page's text`, async ({ page }) => {
      for (let round = 0; round < 3; round++) {
        await page.getByRole("button", { name: "Add a property" }).click();
        await page.getByLabel("Property name").fill(round === 1 ? "Owner" : "");
        if (how === "Escape") await page.keyboard.press("Escape");
        else await page.getByRole("button", { name: "Cancel" }).click();
        await expect(page.getByRole("form", { name: "Add a property" })).toHaveCount(0);
        await expectBlocks(page, [first, second]);
      }
      // And the text is still the editor's: typing goes on at the end.
      await page.locator(".editor").getByText("Second line").click();
      await page.keyboard.press("End");
      await page.keyboard.type("!");
      await expectBlocks(page, [first, { kind: paragraph, text: "Second line!" }]);
    });
  }

  test("adding a property, then removing it, keeps the page's text", async ({ page }) => {
    await page.getByRole("button", { name: "Add a property" }).click();
    await page.getByLabel("Property name").fill("Owner");
    await page.getByLabel("Property value").fill("Sam");
    await page.getByRole("button", { name: "Add", exact: true }).click();
    await expect(page.getByText("Sam", { exact: true })).toBeVisible();
    await expectBlocks(page, [first, second]);
    // Remove shows on hover (the form was a popover over the page, not where the row is now).
    await page.locator(".property", { hasText: "Owner" }).hover();
    await page.getByRole("button", { name: "Remove Owner" }).click();
    await expect(page.getByText("Sam", { exact: true })).toHaveCount(0);
    await expectBlocks(page, [first, second]);
  });
});

// A database row's page adds a property to the whole database, in a popover.
test.describe("a database row", () => {
  test.beforeEach(async ({ page }) => {
    await openApp(page);
    await page.getByRole("button", { name: "New task board" }).click();
    await page.locator(".board-col").first().getByRole("button", { name: "New", exact: true }).click();
    await expect(page.getByLabel("Page title")).toBeFocused();
    await page.keyboard.type("Mulch the beds");
    await page.keyboard.press("Enter");
    await expect(page.locator(".editor")).toBeFocused();
    await writeTwoLines(page);
  });

  for (const how of ["the Cancel button", "Escape", "a click outside"] as const) {
    test(`giving up on a new property with ${how} keeps the row's text`, async ({ page }) => {
      for (let round = 0; round < 3; round++) {
        await page.getByRole("button", { name: "Add a property" }).click();
        const form = page.getByRole("dialog", { name: "New property" });
        await expect(form).toBeVisible();
        if (how === "Escape") await page.keyboard.press("Escape");
        else if (how === "a click outside") await page.getByLabel("Page title").click();
        else await form.getByRole("button", { name: "Cancel" }).click();
        await expect(form).toHaveCount(0);
        await expectBlocks(page, [first, second]);
      }
    });
  }

  test("adding a property keeps the row's text", async ({ page }) => {
    await page.getByRole("button", { name: "Add a property" }).click();
    const form = page.getByRole("dialog", { name: "New property" });
    await form.getByLabel("Property name").fill("Points");
    await form.getByRole("button", { name: "Add", exact: true }).click();
    await expect(form).toHaveCount(0);
    await expect(page.getByRole("button", { name: /^Points:/ })).toBeVisible();
    await expectBlocks(page, [first, second]);
  });
});
