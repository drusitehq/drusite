// SPDX-License-Identifier: AGPL-3.0-or-later

// A property's type list: opened from the Type row or the type's icon beside the name, rows with
// icons in groups, the current one ticked, picked by mouse or keyboard, filtered by typing, and a
// sheet on a phone. Escape closes the list and leaves the form open.

import { type Page, expect, test } from "@playwright/test";

import { openApp, createFromSidebar } from "./helpers";

async function newTable(page: Page) {
  await openApp(page);
  await createFromSidebar(page, "Task board");
  await page.getByRole("tab", { name: "All tasks" }).click();
  await expect(page.locator(".db-table")).toBeVisible();
}

const form = (page: Page) => page.getByRole("dialog", { name: "New property" });
const typeRow = (page: Page) => form(page).getByRole("button", { name: "Type", exact: true });
const list = (page: Page) => page.getByRole("listbox", { name: "Property type" });

/** The type a column was saved as, read back from its own form. */
async function expectSavedType(page: Page, column: string, type: string) {
  await page.locator(".db-table th", { hasText: column }).getByRole("button").click();
  const edit = page.getByRole("dialog", { name: `Edit ${column}` });
  await expect(edit.getByRole("button", { name: "Type", exact: true })).toHaveText(type);
  await page.keyboard.press("Escape");
  await expect(edit).toHaveCount(0);
}

test("a type is picked with the mouse, from the Type row or the icon", async ({ page }) => {
  await newTable(page);
  await page.getByRole("button", { name: "Add a property" }).last().click();
  await expect(form(page).getByLabel("Property name")).toBeFocused();
  await form(page).getByLabel("Property name").fill("Points");

  await typeRow(page).click();
  await expect(list(page)).toBeVisible();
  // Grouped, with the current type ticked.
  for (const group of ["Basic", "Advanced", "Automatic"]) await expect(list(page).getByRole("group", { name: group })).toBeVisible();
  await expect(list(page).getByRole("option", { name: "Text" })).toHaveAttribute("aria-selected", "true");
  await list(page).getByRole("option", { name: "Number" }).click();
  await expect(list(page)).toHaveCount(0);
  await expect(typeRow(page)).toHaveText("Number");
  // The type's settings show under it.
  await expect(form(page).getByRole("button", { name: "Number format" })).toBeVisible();

  // The icon beside the name opens the same list.
  await form(page).getByRole("button", { name: "Change type" }).click();
  await expect(list(page).getByRole("option", { name: "Number" })).toHaveAttribute("aria-selected", "true");
  await list(page).getByRole("option", { name: "Checkbox" }).click();
  await expect(typeRow(page)).toHaveText("Checkbox");

  await form(page).getByRole("button", { name: "Add", exact: true }).click();
  await expect(form(page)).toHaveCount(0);
  await expectSavedType(page, "Points", "Checkbox");
});

test("a type is picked with the keyboard: arrows, typing to filter, Enter", async ({ page }) => {
  await newTable(page);
  await page.getByRole("button", { name: "Add a property" }).last().click();
  await page.keyboard.type("Due back");
  // The Type row: Down opens it, as a select's button. (WebKit's Tab, as Safari's, skips buttons.)
  await typeRow(page).focus();
  await page.keyboard.press("ArrowDown");
  await expect(list(page)).toBeVisible();
  const search = page.getByRole("textbox", { name: "Search for a type" });
  await expect(search).toBeFocused();

  // Typing filters the list; Enter picks the first match.
  await page.keyboard.type("dat");
  await expect(list(page).getByRole("option")).toHaveText(["Date"]);
  await page.keyboard.press("Enter");
  await expect(list(page)).toHaveCount(0);
  await expect(typeRow(page)).toHaveText("Date");
  await expect(typeRow(page)).toBeFocused();

  // Enter opens it again on the current type; Down moves to the next.
  await page.keyboard.press("Enter");
  await expect(list(page).getByRole("option", { name: "Date" })).toHaveClass(/active/);
  await page.keyboard.press("ArrowDown");
  await expect(list(page).getByRole("option", { name: "Person" })).toHaveClass(/active/);
  await page.keyboard.press("Enter");
  await expect(typeRow(page)).toHaveText("Person");

  // Escape closes the list, and only the list.
  await page.keyboard.press("Enter");
  await expect(list(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(list(page)).toHaveCount(0);
  await expect(form(page)).toBeVisible();
  await expect(typeRow(page)).toBeFocused();

  // Enter in the name adds it; Escape from the form would have given up.
  await form(page).getByLabel("Property name").press("Enter");
  await expect(form(page)).toHaveCount(0);
  await expectSavedType(page, "Due back", "Person");
});

test("Escape in a setting's list closes that list, and the form stays", async ({ page }) => {
  await newTable(page);
  await page.getByRole("button", { name: "Add a property" }).last().click();
  await typeRow(page).click();
  await list(page).getByRole("option", { name: "Number" }).click();
  await form(page).getByRole("button", { name: "Number format" }).click();
  await expect(page.getByRole("listbox", { name: "Number format" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("listbox", { name: "Number format" })).toHaveCount(0);
  await expect(form(page)).toBeVisible();
  await expect(form(page).getByRole("button", { name: "Number format" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(form(page)).toHaveCount(0);
});

test.describe("on a phone", () => {
  test("the type list is a sheet, picked from by touch or by keyboard", async ({ page }) => {
    await newTable(page);
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole("button", { name: "Add a property" }).last().click();
    await form(page).getByLabel("Property name").fill("Stage");
    await typeRow(page).click();
    await expect(list(page)).toBeVisible();

    // A sheet across the bottom of the screen, not a popover by the row.
    const sheet = page.locator(".pick-list");
    const box = (await sheet.boundingBox())!;
    expect(box.x).toBe(0);
    expect(box.width).toBe(390);
    await expect.poll(async () => Math.round((await sheet.boundingBox())!.y + (await sheet.boundingBox())!.height)).toBe(844);
    // The keyboard isn't brought up over it: the list has the focus.
    await expect(list(page)).toBeFocused();

    await list(page).getByRole("option", { name: "Status" }).click();
    await expect(list(page)).toHaveCount(0);
    await expect(form(page)).toBeVisible();
    await expect(typeRow(page)).toHaveText("Status");

    // A tap on the dimmed page closes the list, and the form stays.
    await typeRow(page).click();
    await expect(list(page)).toBeVisible();
    await page.mouse.click(195, 40);
    await expect(list(page)).toHaveCount(0);
    await expect(form(page)).toBeVisible();

    // With a keyboard: a letter jumps to the next type starting with it.
    await typeRow(page).focus();
    await page.keyboard.press("ArrowDown");
    await expect(list(page)).toBeFocused();
    await page.keyboard.press("f");
    await expect(list(page).getByRole("option", { name: "Files & media" })).toHaveClass(/active/);
    await page.keyboard.press("f");
    await expect(list(page).getByRole("option", { name: "Formula" })).toHaveClass(/active/);
    await page.keyboard.press("Enter");
    await expect(typeRow(page)).toHaveText("Formula");

    // A formula needs one before it's added.
    await form(page).getByRole("textbox", { name: "Formula" }).fill("1 + 1");
    await form(page).getByRole("button", { name: "Add", exact: true }).click();
    await expect(form(page)).toHaveCount(0);
  });
});

test("a page's own property picks its type from the same list", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Some text");
  await page.getByRole("button", { name: "Add a property" }).click();
  const pageForm = page.getByRole("dialog", { name: "New property" });
  await pageForm.getByLabel("Property name").fill("Hours");
  await pageForm.getByRole("button", { name: "Type", exact: true }).click();
  // A database's, without those that need one; found by typing.
  await expect(list(page).getByRole("option")).toHaveCount(16);
  await expect(list(page).getByText("Advanced")).toHaveCount(0);
  await page.keyboard.type("num");
  await expect(list(page).getByRole("option")).toHaveText(["Number"]);
  await page.keyboard.press("Enter");
  await expect(pageForm.getByRole("button", { name: "Type", exact: true })).toHaveText("Number");
  await pageForm.getByLabel("Property value").fill("3");
  await pageForm.getByRole("button", { name: "Add", exact: true }).click();
  await expect(pageForm).toHaveCount(0);
  await expect(page.locator(".property", { hasText: "Hours" })).toContainText("3");
});
