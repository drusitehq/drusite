// SPDX-License-Identifier: AGPL-3.0-or-later

// Lock page (database, canvas) in a page's ⋯ menu, as in Notion: a locked page reads as it is (no
// typing, no title, no properties, no icon or cover), the top bar says "Locked", and that button
// unlocks it; a locked database keeps its properties and views but still takes rows, and is still
// filtered and sorted on one screen without saving it.

import { type Page, expect, test } from "@playwright/test";

import { openApp } from "./helpers";

/** Makes a page with the core, under `parent`, and returns its ID. */
function make(page: Page, title: string, parent: string | null = null, kind: "page" | "tasks" = "page"): Promise<string> {
  return page.evaluate(
    async ([title, parent, kind]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const res =
        kind === "tasks"
          ? await core.handle({ type: "createDatabase", parent, title: title!, inline: false, template: "tasks" })
          : await core.handle({ type: "createPage", parent, title: title! });
      if (res.type === "pageCreated") return res.page.id;
      if (res.type === "databaseCreated") return res.page.id;
      throw new Error(res.type);
    },
    [title, parent, kind] as const,
  );
}

/** The sidebar row of the page titled `title`. */
const row = (page: Page, title: string) =>
  page.locator(".tree-row").filter({ has: page.locator(".tree-title", { hasText: new RegExp(`^${title}$`) }) });

/** Opens a page from search, as a page elsewhere in the tree would be reached. */
async function openBySearch(page: Page, title: string) {
  await page.keyboard.press("ControlOrMeta+k");
  const box = page.getByRole("dialog", { name: "Search" });
  await page.keyboard.type(title);
  await expect(box.getByRole("option").first()).toContainText(title);
  await page.keyboard.press("Enter");
  await expect(page.getByLabel("Page title")).toHaveValue(title);
}

async function pageMenu(page: Page) {
  await page.getByRole("button", { name: "Page actions" }).click();
  return page.getByRole("menu", { name: "Page actions" });
}

test("a locked page reads as it is until it's unlocked", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Keep this as it is.");
  await page.getByLabel("Page title").fill("Runbook");

  const menu = await pageMenu(page);
  const lock = menu.getByRole("menuitemcheckbox", { name: "Lock page" });
  await expect(lock).toHaveAttribute("aria-checked", "false");
  await lock.click();
  // The menu stays open, so the switch is seen to move.
  await expect(lock).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");

  const locked = page.getByRole("button", { name: "Locked" });
  await expect(locked).toBeVisible();
  await expect(page.getByLabel("Page title")).toHaveAttribute("readonly", "");
  await expect(page.locator(".editor")).toHaveAttribute("contenteditable", "false");
  await expect(page.getByRole("button", { name: "Add a property" })).toHaveCount(0);
  await page.locator("article.page").hover();
  await expect(page.getByRole("button", { name: "Add icon" })).toHaveCount(0);

  // Typing changes nothing, in the page and in the core.
  await page.locator(".editor").click();
  await page.keyboard.type("XYZ");
  await expect(page.locator(".editor")).toHaveText("Keep this as it is.");

  // The top bar's button unlocks it.
  await locked.click();
  await expect(locked).toHaveCount(0);
  await expect(page.locator(".editor")).toHaveAttribute("contenteditable", "true");
  await page.locator(".editor").click();
  await page.keyboard.press("End");
  await page.keyboard.type(" Changed.");
  await expect(page.locator(".editor")).toHaveText("Keep this as it is. Changed.");
});

test("a locked database keeps its properties and views but still takes rows", async ({ page }) => {
  await openApp(page);
  const db = await make(page, "Tasks", null, "tasks");
  await row(page, "Tasks").locator(".tree-title").click();
  await expect(page.getByRole("tab", { name: /Board/ })).toBeVisible();

  const menu = await pageMenu(page);
  await menu.getByRole("menuitemcheckbox", { name: "Lock database" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Locked" })).toBeVisible();

  await expect(page.getByRole("button", { name: "Add a view" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "View settings" })).toBeDisabled();
  // Filter and Sort still work, on this screen only (database-views.spec.ts).
  await expect(page.getByRole("button", { name: "Sort" })).toBeEnabled();
  // A row still comes.
  await page.locator(".db-new").click();
  await expect
    .poll(() =>
      page.evaluate(async (db) => {
        const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
        const res = await core.handle({ type: "listPages" });
        return res.type === "pages" ? res.pages.filter((p) => p.parent === db).length : -1;
      }, db),
    )
    .toBe(1);
});
