// SPDX-License-Identifier: AGPL-3.0-or-later

// Expand in sidebar, in a page's ⋯ menu and its row's: opening a page inside one that's off leaves
// the sidebar folded (the outermost folded page's row lit), the choice holds for the pages inside,
// a page inside can choose otherwise, and choosing again at the top holds for all of them.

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
  // The hit for the page itself (results come as the search answers).
  await box.getByRole("option").getByRole("button", { name: new RegExp(`^${title}\\b`) }).first().click();
  await expect(page.getByLabel("Page title")).toHaveValue(title);
}

async function pageMenu(page: Page) {
  await page.getByRole("button", { name: "Page actions" }).click();
  return page.getByRole("menu", { name: "Page actions" });
}

test("Expand in sidebar: off holds for the pages inside, and one inside can choose otherwise", async ({ page }) => {
  await openApp(page);
  const lab = await make(page, "Sigma Lab");
  const apps = await make(page, "Apps", lab);
  const drusite = await make(page, "Drusite", apps);

  // By default, opening a page deep inside unfolds the way to it.
  await row(page, "Sigma Lab").locator(".tree-title").click();
  const menu = await pageMenu(page);
  const expand = menu.getByRole("menuitemcheckbox", { name: "Expand in sidebar" });
  await expect(expand).toHaveAttribute("aria-checked", "true");
  await expand.click();
  await expect(expand).toHaveAttribute("aria-checked", "false");
  await page.keyboard.press("Escape");

  // Off at the top: the tree stays folded, and Sigma Lab's row is lit for the page inside it.
  await expect(row(page, "Apps")).toHaveCount(0);
  await openBySearch(page, "Drusite");
  await expect(row(page, "Apps")).toHaveCount(0);
  await expect(row(page, "Sigma Lab")).toHaveClass(/current/);

  // Apps chooses otherwise, from its row's menu: opening Drusite unfolds Apps (inside Sigma Lab).
  await row(page, "Sigma Lab").getByRole("button", { name: "Expand" }).click();
  await row(page, "Apps").hover();
  await row(page, "Apps").getByRole("button", { name: "Page options" }).click();
  const options = page.getByRole("menu", { name: "Page options" });
  const appsExpand = options.getByRole("menuitemcheckbox", { name: "Expand in sidebar" });
  await expect(appsExpand).toHaveAttribute("aria-checked", "false");
  await appsExpand.click();
  await expect(appsExpand).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");
  await row(page, "Apps").getByRole("button", { name: "Collapse" }).click();
  await row(page, "Sigma Lab").locator(".tree-title").click();
  await openBySearch(page, "Drusite");
  await expect(row(page, "Drusite")).toHaveClass(/current/);

  // Choosing again at the top holds for everything inside: Apps' own choice goes.
  const held = await page.evaluate(
    async ([lab, apps]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      await core.handle({ type: "setPageExpand", page: lab!, expand: true });
      const res = await core.handle({ type: "listPages" });
      return res.type === "pages" ? res.pages.find((p) => p.id === apps)?.expand : "?";
    },
    [lab, apps] as const,
  );
  expect(held).toBeNull();
  void drusite;
});
