// SPDX-License-Identifier: AGPL-3.0-or-later

// A page's properties, added and given up on: the page's own text stays on screen throughout, as
// the core holds it. A database row's "Add a property" popover once took the row's text with it
// when it closed (Cancel, Escape, a click outside, or Add), until the page was opened again. Only
// the production build did it, which is why these tests run on one (playwright.config.ts).

import { type Page, expect, test } from "@playwright/test";

import { expectBlocks, openApp, createFromSidebar } from "./helpers";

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

test.describe("a page's own property", () => {
  const add = async (page: Page, name: string, type: string, value: string) => {
    await page.getByRole("button", { name: "Add a property" }).click();
    const form = page.getByRole("dialog", { name: "New property" });
    await form.getByLabel("Property name").fill(name);
    if (type !== "Text") {
      await form.getByRole("button", { name: "Change type" }).click();
      await page.getByRole("option", { name: type, exact: true }).click();
    }
    await form.getByLabel("Property value").fill(value);
    await form.getByRole("button", { name: "Add", exact: true }).click();
    await expect(form).toHaveCount(0);
  };
  const value = (page: Page, name: string, shown: string | RegExp) =>
    page.getByRole("button", { name: typeof shown === "string" ? `${name}: ${shown}` : shown, exact: true });

  test.beforeEach(async ({ page }) => {
    await openApp(page);
    await writeTwoLines(page);
  });

  test("text and a number are changed in place", async ({ page }) => {
    await add(page, "Owner", "Text", "Sam");
    await value(page, "Owner", "Sam").click();
    await page.getByRole("textbox", { name: "Owner" }).fill("Alex");
    await page.keyboard.press("Enter");
    await expect(value(page, "Owner", "Alex")).toBeVisible();
    // A click away saves too, as in a database.
    await value(page, "Owner", "Alex").click();
    await page.getByRole("textbox", { name: "Owner" }).fill("Kim");
    await page.getByLabel("Page title").click();
    await expect(value(page, "Owner", "Kim")).toBeVisible();
    // Emptied, it's still there to fill in.
    await value(page, "Owner", "Kim").click();
    await page.getByRole("textbox", { name: "Owner" }).fill("");
    await page.keyboard.press("Enter");
    await expect(value(page, "Owner", "Empty")).toBeVisible();

    await add(page, "Rating", "Number", "4");
    await value(page, "Rating", "4").click();
    const field = page.getByRole("textbox", { name: "Rating" });
    await field.fill("lots");
    await page.keyboard.press("Enter");
    await expect(page.getByRole("alert")).toHaveText("That isn't a number.");
    await field.fill("4.5");
    await page.keyboard.press("Enter");
    await expect(value(page, "Rating", "4.5")).toBeVisible();
    await expectBlocks(page, [first, second]);
  });

  test("a date is picked again from a month, with no time or end", async ({ page }) => {
    await add(page, "Due", "Date", "2026-12-10");
    await value(page, "Due", /^Due: /).click();
    const editor = page.getByRole("dialog", { name: "Edit Due" });
    await expect(editor.getByLabel("Date", { exact: true })).toHaveValue("2026-12-10");
    await expect(editor.getByText("Include time")).toHaveCount(0);
    await expect(editor.getByText("End date")).toHaveCount(0);
    await editor.getByLabel("Date", { exact: true }).fill("2027-01-22");
    await editor.getByRole("button", { name: "Done" }).click();
    await expect(value(page, "Due", /^Due: .*2027/)).toContainText("22");
  });

  test("its name and type are changed from its name, never over another's", async ({ page }) => {
    await add(page, "Owner", "Text", "Sam");
    await add(page, "Place", "Text", "Shed");
    await page.getByRole("button", { name: "Owner", exact: true }).click();
    const form = page.getByRole("dialog", { name: "Edit property" });
    await expect(form.getByLabel("Property value")).toHaveValue("Sam");
    await form.getByLabel("Property name").fill("Place");
    await expect(form.getByRole("alert")).toHaveText("Another property has this name.");
    await expect(form.getByRole("button", { name: "Save" })).toBeDisabled();
    await form.getByLabel("Property name").fill("Editor");
    await form.getByRole("button", { name: "Save" }).click();
    await expect(value(page, "Editor", "Sam")).toBeVisible();
    await expect(page.getByRole("button", { name: "Owner", exact: true })).toHaveCount(0);
    await expect(value(page, "Place", "Shed")).toBeVisible();

    await page.getByRole("button", { name: "Editor", exact: true }).click();
    await form.getByRole("button", { name: "Change type" }).click();
    await page.getByRole("option", { name: "Number", exact: true }).click();
    await form.getByLabel("Property value").fill("7");
    await form.getByRole("button", { name: "Save" }).click();
    await expect(value(page, "Editor", "7")).toBeVisible();
  });

  test("a locked page's stay as they are", async ({ page }) => {
    await add(page, "Owner", "Text", "Sam");
    await page.getByRole("button", { name: "Page actions" }).click();
    await page.getByRole("menuitemcheckbox", { name: "Lock page" }).click();
    await page.keyboard.press("Escape");
    await expect(value(page, "Owner", "Sam")).toBeDisabled();
    await expect(page.getByRole("button", { name: "Owner", exact: true })).toBeDisabled();
  });
});

// A database row's page adds a property to the whole database, in a popover.
test.describe("a database row", () => {
  test.beforeEach(async ({ page }) => {
    await openApp(page);
    await createFromSidebar(page, "Task board");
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
