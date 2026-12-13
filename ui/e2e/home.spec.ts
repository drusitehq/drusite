// SPDX-License-Identifier: AGPL-3.0-or-later

// Home (DESIGN.md §7.17) and the New page dialog every + opens (§7.18).

import { type Page, expect, test } from "@playwright/test";

import { expectTree, leaf, makePage, openApp } from "./helpers";

const home = (page: Page) => page.getByTestId("home");
const dialog = (page: Page) => page.getByRole("dialog", { name: "New page" });

async function openHome(page: Page) {
  await page.getByRole("button", { name: "Home", exact: true }).first().click();
  await expect(home(page)).toBeVisible();
}

test.beforeEach(async ({ page }) => {
  await openApp(page);
});

test("Home greets, lists the pages edited and opened lately and the workspace's, and opens them", async ({ page }) => {
  await page.getByLabel("Page title").fill("Groceries");
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.getByLabel("Page title").fill("Reading list");

  await openHome(page);
  await expect(page.getByRole("navigation", { name: "Breadcrumb" })).toHaveText("Home");
  await expect(page.locator(".nav-row.current")).toHaveText("Home");
  await expect(page.locator(".tree-row.current")).toHaveCount(0);
  await expect(home(page).getByRole("heading", { level: 1 })).toHaveText(/^Good (morning|afternoon|evening)$/);
  // No page's own controls on Home.
  await expect(page.getByRole("button", { name: "Page actions" })).toHaveCount(0);

  // The pages worked on, as the large cards, each saying when.
  const edited = home(page).getByRole("list", { name: "Recently edited" });
  // Reading list's title is saved as it's left for Home: Home shows it as it lands.
  await expect(edited.locator(".home-card-title")).toHaveText(["Reading list", "Groceries"]);
  await expect(edited.locator(".home-card-meta").first()).toContainText("Edited just now");
  // The pages opened, as a smaller row of chips.
  const viewed = home(page).getByRole("list", { name: "Recently viewed" });
  await expect(viewed.locator(".home-chip-title")).toHaveText(["Reading list", "Groceries"]);
  const pages = home(page).getByRole("region", { name: "In this workspace" });
  await expect(pages.locator(".home-row-title")).toHaveText(["Groceries", "Reading list"]);
  // New page is Start something's (and the sidebar's), not a button at this list's far end.
  await expect(pages.getByRole("button", { name: "New page" })).toHaveCount(0);

  await viewed.getByRole("button", { name: /Groceries/ }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Groceries");
  await expect(home(page)).toHaveCount(0);
  // Back returns to Home: opened, not edited, Groceries moves up the chips only.
  await page.goBack();
  await expect(home(page)).toBeVisible();
  await expect(viewed.locator(".home-chip-title")).toHaveText(["Groceries", "Reading list"]);
  await expect(edited.locator(".home-card-title")).toHaveText(["Reading list", "Groceries"]);
});

test("Customize hides sections and moves them, and Reset puts them back", async ({ page }) => {
  await openHome(page);
  const titles = home(page).locator(".home-section-title");
  await expect(titles).toHaveText(["Recently edited", "Recently viewed", "Start something", "In this workspace"]);

  await home(page).getByRole("button", { name: "Customize" }).click();
  const create = home(page).getByRole("region", { name: "Start something" });
  await create.getByRole("button", { name: "Hide" }).click();
  await expect(create.getByText("Hidden")).toBeVisible();
  const pages = home(page).getByRole("region", { name: "In this workspace" });
  await pages.getByRole("button", { name: "Move up" }).click();
  await home(page).getByRole("button", { name: "Done" }).click();
  await expect(titles).toHaveText(["Recently edited", "Recently viewed", "In this workspace"]);

  // Kept on this device: it's the same after leaving Home and coming back.
  await page.locator(".tree-row").first().click();
  await openHome(page);
  await expect(titles).toHaveText(["Recently edited", "Recently viewed", "In this workspace"]);

  await home(page).getByRole("button", { name: "Customize" }).click();
  await home(page).getByRole("button", { name: "Reset" }).click();
  await home(page).getByRole("button", { name: "Done" }).click();
  await expect(titles).toHaveText(["Recently edited", "Recently viewed", "Start something", "In this workspace"]);
});

test("New page asks first: Esc makes nothing, Create makes the kind chosen, named, where chosen", async ({ page }) => {
  await page.getByLabel("Page title").fill("Projects");
  const row = page.locator(".tree-row", { hasText: "Projects" });
  await row.hover();
  await row.getByRole("button", { name: "Add a page inside" }).click();
  await expect(dialog(page)).toBeVisible();
  await expect(dialog(page).getByRole("textbox", { name: "Name" })).toBeFocused();
  await expect(dialog(page).getByRole("button", { name: "Where" })).toHaveText(/Projects/);
  await page.keyboard.press("Escape");
  await expect(dialog(page)).toHaveCount(0);
  await expectTree(page, [leaf("Projects")]);

  await row.hover();
  await row.getByRole("button", { name: "Add a page inside" }).click();
  await dialog(page).getByRole("textbox", { name: "Name" }).fill("Roadmap");
  await dialog(page).getByRole("radio", { name: "Task board" }).click();
  await expect(dialog(page).getByRole("radio", { name: "Task board" })).toHaveAttribute("aria-checked", "true");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expectTree(page, [{ title: "Projects", children: [leaf("Roadmap")] }]);
  await expect(page.getByRole("navigation", { name: "Breadcrumb" })).toContainText("Roadmap");
  await expect(page.getByRole("tab", { name: /Board/ }).first()).toBeVisible();
});

test("the sidebar has no New page row, and Home's tiles open the dialog on their kind", async ({ page }) => {
  // Only the + by "Pages" and on rows make pages there, and they ask first.
  await expect(page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "New page" })).toHaveCount(0);
  await openHome(page);
  await home(page).getByRole("button", { name: /^Canvas/ }).click();
  await expect(dialog(page).getByRole("radio", { name: "Canvas" })).toHaveAttribute("aria-checked", "true");
  await expect(dialog(page).getByRole("button", { name: "Where" })).toHaveText(/Top level/);
  // Arrow keys move the choice, as in radio buttons.
  await dialog(page).getByRole("radio", { name: "Canvas" }).focus();
  await page.keyboard.press("ArrowLeft");
  await expect(dialog(page).getByRole("radio", { name: "Task board" })).toBeFocused();
  await expect(dialog(page).getByRole("radio", { name: "Task board" })).toHaveAttribute("aria-checked", "true");
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("Home is the first tab, and the tab bar's New page opens the dialog", async ({ page }) => {
    const tabs = page.getByRole("navigation", { name: "Main" });
    await tabs.getByRole("button", { name: "Home" }).click();
    await expect(home(page)).toBeVisible();
    await expect(tabs.getByRole("button", { name: "Home" })).toHaveAttribute("aria-current", "page");
    // The page's cards, tiles and lists fit the screen.
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    expect(overflow).toBeLessThanOrEqual(0);

    await tabs.getByRole("button", { name: "New page" }).click();
    await expect(dialog(page)).toBeVisible();
    await dialog(page).getByRole("button", { name: "Create" }).click();
    await expect(page.getByLabel("Page title")).toBeFocused();
  });
});
