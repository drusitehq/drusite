// SPDX-License-Identifier: AGPL-3.0-or-later

// The journal: today's entry, its mood, the Journals screen, the filter block and the
// settings, on the in-memory core.

import { expect, test } from "@playwright/test";

import { dayTitle, today } from "../src/journal/dates";
import { choose, openApp, openSettings } from "./helpers";

test("Today opens one entry per day, under the Journal page", async ({ page }) => {
  await openApp(page);
  const title = dayTitle(today());
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await expect(page.getByLabel("Page title")).toHaveValue(title);
  const tree = page.locator(".sidebar .tree");
  await expect(tree.getByText("Journal", { exact: true })).toBeVisible();
  // A second press opens the same entry instead of making another.
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await expect(tree.getByText(title)).toHaveCount(1);
});

test("a mood is picked, changed and cleared", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  const good = page.getByRole("radio", { name: "Good" });
  await good.click();
  await expect(good).toHaveAttribute("aria-checked", "true");
  await page.getByRole("radio", { name: "Great" }).click();
  await expect(good).toHaveAttribute("aria-checked", "false");
  await expect(page.getByRole("radio", { name: "Great" })).toHaveAttribute("aria-checked", "true");
  const mood = () => page.evaluate(() => (window.drusiteMemoryCore ?? window.drusiteWebCore)!.handle({ type: "listPages" }));
  await expect
    .poll(async () => {
      const r = await mood();
      return r.type === "pages" ? r.pages.flatMap((p) => p.properties.filter((x) => x.name === "Mood").map((x) => x.value)) : [];
    })
    .toEqual([{ type: "number", value: 5 }]);
  await page.getByRole("radio", { name: "Great" }).click();
  await expect(page.getByRole("radio", { name: "Great" })).toHaveAttribute("aria-checked", "false");
});

test("Journals shows the calendar, and a day there opens its entry", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("radio", { name: "Okay" }).click();
  await page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "Journals", exact: true }).click();
  const views = page.getByRole("region", { name: "Journals" });
  await expect(views).toBeVisible();
  await expect(views.getByRole("button", { name: /has an entry, Okay/ })).toBeVisible();
  await expect(views.getByText("1 day with a mood · average 3.0 of 5")).toBeVisible();
  await views.getByRole("button", { name: /has an entry/ }).click();
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle(today()));
});

test("a filter block lists matching pages and keeps its query", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("radio", { name: "Great" }).click();
  await page.locator(".editor").click();
  await page.keyboard.type("Notes");
  await page.keyboard.press("Enter");
  await page.keyboard.type("/filter ");
  const widget = page.locator(".query-widget");
  await expect(widget).toBeVisible();
  await expect(widget.getByRole("button", { name: `${dayTitle(today())} Great` })).toBeVisible();
  // A condition nothing passes empties the list.
  await widget.getByRole("button", { name: "Edit filter" }).click();
  await widget.getByRole("button", { name: "Add a condition" }).click();
  const value = widget.getByLabel("Value");
  await value.fill("1");
  await widget.getByLabel("Comparison").selectOption("lessOrEqual");
  await expect(widget.getByText("No pages match.")).toBeVisible();
  // The query is saved in the block.
  await expect
    .poll(() =>
      page.evaluate(async () => {
        const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
        const blocks = (await Promise.all(core.openPages().map(async (id) => await core.blocks(id)))).flat();
        return blocks
          .filter((b) => b.kind.type === "query")
          .map((b) => (b.kind.type === "query" ? JSON.parse(b.kind.query).conditions : null));
      }),
    )
    .toEqual([[{ property: "Mood", comparison: "lessOrEqual", value: { type: "number", value: 1 } }]]);
});

test("settings: a template fills new entries, and weeks can start on Sunday", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("How was {{weekday}}?");
  await page.getByLabel("Page title").fill("Template");
  const sheet = await openSettings(page, "Journal");
  await choose(page, sheet.getByLabel("New entries start from"), "Template");
  await choose(page, sheet.getByLabel("Weeks start on"), "Sunday");
  await sheet.getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: "Today", exact: true }).click();
  const weekday = dayTitle(today()).split(",")[0];
  await expect(page.locator(".editor")).toContainText(`How was ${weekday}?`);
  await page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "Journals", exact: true }).click();
  await expect(page.locator(".jv-calendar th").first()).toHaveText("Sun");
});

test("Journals is a screen of its own, and the Journal page is an ordinary page", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const journals = sidebar.getByRole("button", { name: "Journals", exact: true });
  const todayRow = sidebar.getByRole("button", { name: "Today", exact: true });
  const lit = sidebar.locator(".nav-row.current, .tree-row.current");

  // Today's entry: only Today is lit.
  await expect(todayRow).toHaveClass(/current/);
  await expect(lit).toHaveCount(1);

  // Journals: its screen, only it lit, no page open.
  await journals.click();
  await expect(page.getByRole("region", { name: "Journals" })).toBeVisible();
  await expect(page.getByLabel("Page title")).toHaveCount(0);
  await expect(page.getByRole("navigation", { name: "Breadcrumb" })).toHaveText("Journals");
  await expect(journals).toHaveClass(/current/);
  await expect(lit).toHaveCount(1);

  // The Journal page in the tree: a page, without the calendar, and only its row lit.
  const tree = sidebar.getByRole("treeitem", { name: "Journal" });
  await tree.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Journal");
  await expect(page.getByRole("region", { name: "Journals" })).toHaveCount(0);
  await expect(tree).toHaveClass(/current/);
  await expect(lit).toHaveCount(1);

  // Back returns to Journals, then to today's entry.
  await page.goBack();
  await expect(page.getByRole("region", { name: "Journals" })).toBeVisible();
  await page.goBack();
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle(today()));
});

test("the Journal is a database: entries are its rows, listed in the tree, with its columns", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("radio", { name: "Good" }).click();
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  // The entry is still listed under the Journal in the tree.
  await expect(sidebar.getByRole("treeitem", { name: dayTitle(today()) })).toBeVisible();
  // The entry's own properties are the database's columns, less Date and Mood (shown above).
  const props = page.getByRole("list", { name: "Properties" });
  await expect(props).toBeVisible();
  await expect(props.getByText("Mood", { exact: true })).toHaveCount(0);
  await props.getByRole("button", { name: "Add a property" }).click();
  await page.getByLabel("Property name").fill("Sleep");
  await page.getByRole("button", { name: "Type" }).click();
  await page.getByRole("option", { name: "Number" }).click();
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(props.getByRole("button", { name: "Sleep: Empty" })).toBeVisible();

  // The Journal page is the database: its table shows the entry, its mood and the new column.
  await sidebar.getByRole("treeitem", { name: "Journal" }).click();
  await page.getByRole("tab", { name: "All entries" }).click();
  const table = page.locator(".db-table");
  await expect(table.locator("th", { hasText: "Sleep" })).toBeVisible();
  await expect(table.locator("tr", { hasText: dayTitle(today()) })).toContainText("4");

  // Journals still reads the mood.
  await sidebar.getByRole("button", { name: "Journals", exact: true }).click();
  await expect(page.getByRole("region", { name: "Journals" }).getByRole("button", { name: /has an entry, Good/ })).toBeVisible();
});
