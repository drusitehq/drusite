// SPDX-License-Identifier: AGPL-3.0-or-later

// The journal: today's entry, its mood, the Journals screen, the filter block and the
// settings, on the in-memory core.

import { type Page, expect, test } from "@playwright/test";

import { dayTitle, today } from "../src/journal/dates";
import { choose, openApp, openSettings } from "./helpers";

/** The journal entries the core holds: their titles and text. */
async function entries(page: Page): Promise<{ title: string; text: string }[]> {
  return page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const r = await core.handle({ type: "listPages" });
    if (r.type !== "pages") return [];
    return Promise.all(
      r.pages
        .filter((p) => p.kind === "journal")
        .map(async (p) => ({
          title: p.title,
          text: (await core.blocks(p.id)).map((b) => b.spans.map((s) => s.text).join("")).join("\n"),
        })),
    );
  });
}

/** The titles of the pages the core holds. */
async function titles(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const r = await core.handle({ type: "listPages" });
    return r.type === "pages" ? r.pages.map((p) => p.title) : [];
  });
}

/** Marks the open page as a template, from its ⋯ menu: only templates can be the journal's. */
async function markAsTemplate(page: Page) {
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Use as template" }).click();
  await expect(page.getByRole("banner").getByText("Template", { exact: true }).last()).toBeVisible();
}

test("Today opens ready to write, and the first keystroke makes its one entry", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Notes");
  const title = dayTitle(today());
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const todayRow = sidebar.getByRole("button", { name: "Today", exact: true });
  const tree = page.locator(".sidebar .tree");
  await todayRow.click();
  // The day, ready to write: its date as the title, the mood picker, the editor. No dialog.
  await expect(page.getByLabel("Page title")).toHaveValue(title);
  await expect(page.getByRole("radio", { name: "Good" })).toBeVisible();
  await expect(page.locator(".editor")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(todayRow).toHaveClass(/current/);
  // ...with nothing stored: no entry, no Journal page.
  await expect(tree.getByText("Journal", { exact: true })).toHaveCount(0);
  expect(await entries(page)).toEqual([]);

  // Left without a change, it leaves nothing behind.
  await page.getByRole("treeitem", { name: "Notes" }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Notes");
  expect(await entries(page)).toEqual([]);
  await expect(tree.getByText("Journal", { exact: true })).toHaveCount(0);

  // The first keystroke makes the entry, and everything typed lands in it.
  await todayRow.click();
  await expect(page.getByLabel("Page title")).toHaveValue(title);
  await page.locator(".editor").click();
  await page.keyboard.type("Slept well");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Long walk");
  await expect(tree.getByText("Journal", { exact: true })).toBeVisible();
  await expect(tree.getByText(title)).toHaveCount(1);
  await expect.poll(() => entries(page)).toEqual([{ title, text: "Slept well\nLong walk" }]);
  await expect(todayRow).toHaveClass(/current/);

  // Today again opens that entry instead of making another.
  await page.getByRole("treeitem", { name: "Notes" }).click();
  await todayRow.click();
  await expect(page.locator(".editor")).toContainText("Slept wellLong walk");
  await expect(tree.getByText(title)).toHaveCount(1);
  expect(await entries(page)).toHaveLength(1);
});

test("a calendar day opens ready to write, with the template; the mood picker makes the entry", async ({ page }) => {
  await openApp(page);
  // A template with a heading, as a person might set one up.
  await page.keyboard.type("How was {{weekday}}?");
  await page.getByLabel("Page title").fill("Template");
  await markAsTemplate(page);
  const sheet = await openSettings(page, "Journal");
  await choose(page, sheet.getByLabel("New entries start from"), "Template");
  await sheet.getByRole("button", { name: "Close" }).click();
  // Today's entry, written in, so the journal and its calendar exist.
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("radio", { name: "Okay" }).click();
  await expect.poll(async () => (await entries(page)).length).toBe(1);

  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  await sidebar.getByRole("button", { name: "Journals", exact: true }).click();
  const views = page.getByRole("region", { name: "Journals" });
  // An earlier day: the 1st, or the day before when today is the 1st (last month's page).
  const now = new Date();
  const lastMonth = now.getDate() === 1;
  const other = new Date(now.getFullYear(), now.getMonth(), lastMonth ? 0 : 1);
  const iso = `${other.getFullYear()}-${String(other.getMonth() + 1).padStart(2, "0")}-${String(other.getDate()).padStart(2, "0")}`;
  const label = other.toLocaleDateString(undefined, { dateStyle: "full" });
  const pick = async () => {
    if (lastMonth) await views.getByRole("button", { name: "Previous month" }).click();
    await views.getByRole("button", { name: label, exact: true }).click();
  };
  await pick();

  // The day with the template's content as it will be, and nothing stored.
  const weekday = dayTitle(iso).split(",")[0];
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle(iso));
  await expect(page.locator(".editor")).toContainText(`How was ${weekday}?`);
  expect(await entries(page)).toHaveLength(1);

  // Browsing on stores nothing either.
  await sidebar.getByRole("button", { name: "Journals", exact: true }).click();
  await pick();
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle(iso));
  expect(await entries(page)).toHaveLength(1);

  // A mood is a change: it makes the entry from the template, and the mood is on it.
  await page.getByRole("radio", { name: "Great" }).click();
  await expect(page.getByRole("radio", { name: "Great" })).toHaveAttribute("aria-checked", "true");
  await expect
    .poll(async () => (await entries(page)).find((e) => e.title === dayTitle(iso))?.text)
    .toBe(`How was ${weekday}?`);
  expect(await entries(page)).toHaveLength(2);
  await sidebar.getByRole("button", { name: "Journals", exact: true }).click();
  if (lastMonth) await views.getByRole("button", { name: "Previous month" }).click();
  await expect(views.getByRole("button", { name: `${label}, has an entry, Great` })).toBeVisible();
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
  await markAsTemplate(page);
  const sheet = await openSettings(page, "Journal");
  await choose(page, sheet.getByLabel("New entries start from"), "Template");
  await choose(page, sheet.getByLabel("Weeks start on"), "Sunday");
  await sheet.getByRole("button", { name: "Close" }).click();
  await page.getByRole("button", { name: "Today", exact: true }).click();
  const weekday = dayTitle(today()).split(",")[0];
  await expect(page.locator(".editor")).toContainText(`How was ${weekday}?`);
  // Written in, the day has its entry, and the journal its screen.
  await page.getByRole("radio", { name: "Okay" }).click();
  await page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "Journals", exact: true }).click();
  await expect(page.locator(".jv-calendar th").first()).toHaveText("Sun");
});

test("Journals is a screen of its own, and the Journal page is an ordinary page", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("radio", { name: "Okay" }).click();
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
  await page.getByRole("button", { name: "Type", exact: true }).click();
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

test("the sidebar shows the journal by year, then month, newest first", async ({ page }) => {
  // It's 30 November 2026 here, whatever day the tests run.
  await page.clock.setFixedTime(new Date(2026, 10, 30, 12));
  // A page, and entries made in no particular order, as an import might.
  const start = async () => {
    await page.getByLabel("Page title").fill("Notes");
    await expect.poll(() => titles(page)).toContain("Notes");
    await page.evaluate(async () => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      for (const date of ["2025-07-04", "2026-11-02", "2026-10-20", "2026-11-30", "2025-12-24"]) {
        await core.handle({ type: "openJournalDay", date });
      }
    });
  };
  await openApp(page);
  await start();
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const journal = page.locator(".tree-row").filter({ has: page.locator(".tree-title", { hasText: /^Journal$/ }) });
  await journal.getByRole("button", { name: "Expand" }).click();

  /** The journal's rows as the sidebar shows them, groups with whether they're open. */
  const shown = () =>
    page.evaluate(() => {
      const journal = [...document.querySelectorAll(".tree li")].find(
        (li) => li.querySelector(":scope > .tree-row .tree-title")?.textContent === "Journal",
      );
      return [...(journal?.querySelectorAll(".tree-row") ?? [])].slice(1).map((row) => {
        const group = row.getAttribute("data-group");
        const title = row.querySelector(".tree-title")!.textContent!.trim();
        return group ? `${title} ${row.getAttribute("aria-expanded") === "true" ? "▾" : "▸"}` : title;
      });
    });
  // This year and this month open; the rest folded. Counts, not empty months.
  await expect.poll(shown).toEqual([
    "2026 · 3 ▾",
    "November · 2 ▾",
    dayTitle("2026-11-30"),
    dayTitle("2026-11-02"),
    "October · 1 ▸",
    "2025 · 2 ▸",
  ]);

  // What's opened and folded stays so.
  await sidebar.getByRole("treeitem", { name: "2025, 2 entries" }).click();
  await sidebar.getByRole("treeitem", { name: "December 2025, 1 entry" }).click();
  await sidebar.getByRole("treeitem", { name: "November 2026, 2 entries" }).click();
  const folded = ["2026 · 3 ▾", "November · 2 ▸", "October · 1 ▸", "2025 · 2 ▾", "December · 1 ▾", dayTitle("2025-12-24"), "July · 1 ▸"];
  await expect.poll(shown).toEqual(folded);
  // (The in-memory core starts afresh on each load: the same days again. The browser's keeps them.)
  await page.reload();
  // A new store opens on its first page; the browser's, which kept its pages, on Home.
  await expect(page.locator(".editor").or(page.getByTestId("home"))).toBeVisible();
  if ((await entries(page)).length === 0) await start();
  await expect(journal).toBeVisible();
  const caret = journal.locator(".tree-caret");
  if ((await caret.getAttribute("aria-expanded")) !== "true") await caret.click();
  await expect.poll(shown).toEqual(folded);

  // Nothing lands on a group, and an entry stays in its month.
  const held = () =>
    page.evaluate(async () => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const r = await core.handle({ type: "listPages" });
      return r.type === "pages" ? r.pages.map((p) => [p.title, p.parent, p.children, p.day]) : [];
    });
  const before = await held();
  const row = (title: string) => page.locator(".tree-row").filter({ has: page.locator(".tree-title", { hasText: new RegExp(`^${title}$`) }) });
  await row("Notes").dragTo(sidebar.getByRole("treeitem", { name: "2025, 2 entries" }));
  await row(dayTitle("2025-12-24")).dragTo(sidebar.getByRole("treeitem", { name: "October 2026, 1 entry" }));
  await row(dayTitle("2025-12-24")).dragTo(row("Journal"));
  expect(await held()).toEqual(before);

  // Opening an entry opens its year and month, and lights it there.
  await sidebar.getByRole("button", { name: "Journals", exact: true }).click();
  await page
    .getByRole("region", { name: "Journals" })
    .getByRole("button", { name: /(November 2, 2026|2 November 2026), has an entry/ })
    .click();
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle("2026-11-02"));
  await expect.poll(shown).toContain("November · 2 ▾");
  await expect(page.locator(".tree-row.current .tree-title")).toHaveText(dayTitle("2026-11-02"));
  // Today too, though Today is what's lit then.
  await sidebar.getByRole("treeitem", { name: "2026, 3 entries" }).click();
  await expect.poll(shown).toEqual(["2026 · 3 ▸", "2025 · 2 ▾", "December · 1 ▾", dayTitle("2025-12-24"), "July · 1 ▸"]);
  await sidebar.getByRole("button", { name: "Today", exact: true }).click();
  await expect(page.getByLabel("Page title")).toHaveValue(dayTitle("2026-11-30"));
  await expect.poll(shown).toContain(dayTitle("2026-11-30"));
  await expect(sidebar.getByRole("button", { name: "Today", exact: true })).toHaveClass(/current/);
});

test("Add icon, Add cover and a description on a day not written in make its entry, and stay on it", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Notes");
  const title = dayTitle(today());
  const todayRow = page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "Today", exact: true });
  const look = () =>
    page.evaluate(async (t) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const r = await core.handle({ type: "listPages" });
      const p = r.type === "pages" ? r.pages.find((x) => x.title === t) : undefined;
      return p ? { icon: p.icon?.type ?? null, cover: p.cover?.image.type ?? null, description: p.description } : null;
    }, title);
  await todayRow.click();
  await expect(page.getByLabel("Page title")).toHaveValue(title);
  expect(await look()).toBeNull();

  // Each was refused once with "UUID parsing failed": the day had no page yet.
  await page.locator("article.page").hover();
  await page.getByRole("button", { name: "Add icon" }).click();
  await expect(page.getByRole("button", { name: "Change icon" })).toBeVisible();
  await expect.poll(look).toMatchObject({ icon: "emoji" });
  await page.locator("article.page").hover();
  await page.getByRole("button", { name: "Add cover" }).click();
  await expect.poll(look).toMatchObject({ icon: "emoji", cover: "gradient" });
  await page.locator("article.page").hover();
  await page.getByRole("button", { name: "Add description" }).click();
  await page.keyboard.type("A slow Sunday");
  await expect.poll(look).toMatchObject({ description: "A slow Sunday" });
  await expect(page.getByRole("alert")).toHaveCount(0);
  // One entry, the day's.
  expect(await entries(page)).toHaveLength(1);
});
