// SPDX-License-Identifier: AGPL-3.0-or-later

// A database view's controls: the filter (a rule per property, with the value its type takes),
// the sorts, the pills that say what's set, and the view's menu. Each test seeds a database
// through the core, then works the controls as a person would and checks the rows the view shows.

import { type Page, expect, test } from "@playwright/test";

import { openApp } from "./helpers";

/** Saturday 12 December 2026, noon: "today" for every relative date here. */
const NOW = new Date(2026, 11, 12, 12);

const ADA = { id: "ada@example.org", name: "Ada Lovelace", email: "ada@example.org" };
const GRACE = { id: "grace@example.org", name: "Grace Hopper", email: "grace@example.org" };

/** A "Projects" database with a property of each kind a filter treats differently, and six rows. */
async function projects(page: Page) {
  await page.clock.setFixedTime(NOW);
  await openApp(page);
  await page.evaluate(
    async ({ ADA, GRACE }) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const h = (c: unknown) => core.handle(c as never) as Promise<never>;
      await h({ type: "createDatabase", parent: null, title: "Projects", inline: false, template: "empty" });
      const pages = ((await h({ type: "listPages" })) as { pages: { id: string; kind: string; title: string }[] }).pages;
      const db = pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
      const opt = (id: string, name: string, color: string, group: string | null, position: number) => ({ id, name, color, group, position });
      const props = [
        { id: "status", name: "Status", kind: { type: "status" }, options: [opt("todo", "Not started", "default", "toDo", 1), opt("doing", "In progress", "blue", "inProgress", 2), opt("done", "Done", "green", "complete", 3)] },
        { id: "tags", name: "Tags", kind: { type: "multiSelect" }, options: [opt("design", "Design", "pink", null, 1), opt("eng", "Engineering", "blue", null, 2)] },
        { id: "owner", name: "Owner", kind: { type: "people" }, options: [] },
        { id: "due", name: "Due", kind: { type: "date" }, options: [] },
        { id: "estimate", name: "Estimate", kind: { type: "number", format: "number" }, options: [] },
        { id: "shipped", name: "Shipped", kind: { type: "checkbox" }, options: [] },
        { id: "notes", name: "Notes", kind: { type: "text" }, options: [] },
      ];
      let position = 1;
      for (const p of props) await h({ type: "putProperty", database: db, property: { ...p, position: position++, description: null }, twinName: null });
      const rows: [string, string | null, string[], unknown[], unknown, number | null, boolean, string][] = [
        ["Website redesign", "doing", ["design", "eng"], [ADA], { start: "2026-12-12", end: null }, 8, false, "Homepage first"],
        ["Mobile onboarding", "todo", ["design"], [GRACE], { start: "2026-12-15", end: "2026-12-18" }, 5, false, ""],
        ["Search relevance", "doing", ["eng"], [ADA, GRACE], { start: "2026-12-10", end: null }, 13, false, "Waiting on review"],
        ["Quarterly report", "done", [], [GRACE], { start: "2026-11-20", end: null }, 2, true, ""],
        ["Billing migration", "todo", ["eng"], [], { start: "2027-01-20", end: null }, 21, false, ""],
        ["Brand refresh", null, [], [], null, null, false, ""],
      ];
      for (const [title, status, tags, owner, due, estimate, shipped, notes] of rows) {
        const values: unknown[] = [];
        if (status) values.push({ property: "status", value: { type: "status", value: status } });
        if (tags.length) values.push({ property: "tags", value: { type: "multiSelect", value: tags } });
        if (owner.length) values.push({ property: "owner", value: { type: "people", value: owner } });
        if (due) values.push({ property: "due", value: { type: "date", value: due } });
        if (estimate !== null) values.push({ property: "estimate", value: { type: "number", value: estimate } });
        if (shipped) values.push({ property: "shipped", value: { type: "checkbox", value: true } });
        if (notes) values.push({ property: "notes", value: { type: "text", value: notes } });
        await h({ type: "createRow", database: db, title, values, after: null });
      }
      const schema = ((await h({ type: "database", database: db })) as { schema: { views: Record<string, unknown>[] } }).schema;
      const shown = ["title", "status", "tags", "owner", "due", "estimate", "shipped", "notes"].map((id) => ({ id, width: null }));
      await h({ type: "putView", database: db, view: { ...schema.views[0], name: "All", properties: shown } });
    },
    { ADA, GRACE },
  );
  // On a phone the pages are in a drawer.
  const drawer = page.locator(".topbar-menu");
  if ((await drawer.isVisible()) && (await drawer.getAttribute("aria-expanded")) !== "true") await drawer.click();
  await page.locator(".tree-row .tree-title", { hasText: /^Projects$/ }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);
}

/** The titles of the rows the table shows, in order. */
const titles = (page: Page) => page.locator(".db-table tbody tr .row-title").allTextContents();
const database = (page: Page) => page.locator(".database");
const toolbar = (page: Page, name: "Filter" | "Sort" | "View settings") => database(page).locator(".db-tools").getByRole("button", { name, exact: true });
const pills = (page: Page) => page.locator(".db-rules .rule-pill");

/** Starts a rule on `property` from the Filter button (or "+ Filter" once there are rules). */
async function addRule(page: Page, property: string) {
  const more = page.locator(".db-rules").getByRole("button", { name: "Add a filter" });
  if (await more.count()) await more.click();
  else await toolbar(page, "Filter").click();
  await page.getByRole("dialog", { name: "Filter by" }).getByRole("option", { name: property, exact: true }).click();
}

/** Picks `option` in the select named `label` of the popover that's open. */
async function choose(page: Page, label: string, option: string | RegExp) {
  await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: label, exact: true }).click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

/** The view's filter, as the core holds it. */
const storedFilter = (page: Page) =>
  page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = (await core.handle({ type: "listPages" })) as { type: string; pages: { id: string; kind: string; title: string }[] };
    const db = pages.pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
    const r = (await core.handle({ type: "database", database: db } as never)) as never as { schema: { views: { filter: unknown }[] } };
    return r.schema.views[0]!.filter;
  });

test("a new rule asks for its property first, and filters nothing until it has a value", async ({ page }) => {
  await projects(page);
  await addRule(page, "Status");
  // The rule is there, waiting: every row still shows, and nothing says rows are hidden.
  await expect(pills(page)).toHaveText(["Status"]);
  await expect(page.locator(".db-foot")).toHaveCount(0);
  expect(await titles(page)).toHaveLength(6);
  // Its value is a status, with the statuses' colours and the three groups.
  const rule = page.getByRole("dialog", { name: "Filter" });
  await rule.getByRole("button", { name: "Status", exact: true }).click();
  const list = page.getByRole("listbox", { name: "Status" });
  await expect(list.getByRole("option")).toHaveText(["To-do", "In progress", "Complete", "Not started", "In progress", "Done"]);
  await expect(list.locator(".swatch.tag-green")).toHaveCount(1);
  await list.getByRole("option", { name: "Done" }).click();
  await expect(pills(page)).toHaveText(["Status: Done"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Quarterly report"]);
  await expect(page.locator(".db-foot")).toContainText("1 of 6 shown");
  // "Is not", from the same card.
  await choose(page, "Condition", "Is not");
  await expect(pills(page)).toHaveText(["Status: Is not Done"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(5);
  // A whole group of statuses.
  await choose(page, "Condition", /^Is$/);
  await choose(page, "Status", "To-do");
  // (A row made without a status starts as the first one, as in Notion: "Brand refresh".)
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Mobile onboarding", "Billing migration", "Brand refresh"]);
});

test("a person is filtered by who they are, picked from a list", async ({ page }) => {
  await projects(page);
  await addRule(page, "Owner");
  const rule = page.getByRole("dialog", { name: "Filter" });
  // No field to type a name into: the people the database's rows name.
  await expect(rule.getByRole("textbox")).toHaveCount(0);
  await rule.getByRole("button", { name: "Owner", exact: true }).click();
  await page.getByRole("option", { name: /Ada Lovelace/ }).click();
  await expect(pills(page)).toHaveText(["Owner: Ada Lovelace"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Search relevance"]);
  expect(await storedFilter(page)).toEqual({ type: "and", filters: [{ type: "condition", property: "owner", op: "contains", value: { type: "id", value: "ada@example.org" } }] });
  await choose(page, "Condition", "Does not contain");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(4);
  await choose(page, "Condition", "Is empty");
  await expect(pills(page)).toHaveText(["Owner: Is empty"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Billing migration", "Brand refresh"]);
});

test("a date is filtered by a day picked from a month, a day counted from today, or a range", async ({ page }) => {
  await projects(page);
  await addRule(page, "Due");
  const rule = page.getByRole("dialog", { name: "Filter" });
  // The app's own month, not the browser's date field.
  await expect(rule.locator('input[type="date"]')).toHaveCount(0);
  await rule.getByRole("button", { name: "Day", exact: true }).click();
  const day = page.getByRole("dialog", { name: "Day" });
  await expect(day.getByRole("grid", { name: "December 2026" })).toBeVisible();
  await day.getByRole("radio", { name: "Today" }).click();
  await expect(pills(page)).toHaveText(["Due: Today"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign"]);
  // A day of the month: a range that covers it counts.
  await rule.getByRole("button", { name: "Day", exact: true }).click();
  await page.getByRole("dialog", { name: "Day" }).getByRole("gridcell", { name: /December 16, 2026/ }).click();
  await expect(pills(page)).toHaveText(["Due: Dec 16, 2026"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Mobile onboarding"]);
  // Before today.
  await choose(page, "Condition", "Is before");
  await rule.getByRole("button", { name: "Day", exact: true }).click();
  await page.getByRole("dialog", { name: "Day" }).getByRole("radio", { name: "Today" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Search relevance", "Quarterly report"]);
  // Between two days, both counted in.
  await choose(page, "Condition", "Is between");
  await expect(rule.getByRole("button", { name: "From", exact: true })).toHaveText("Today");
  await rule.getByRole("button", { name: "To", exact: true }).click();
  await page.getByRole("dialog", { name: "To" }).getByRole("gridcell", { name: /December 15, 2026/ }).click();
  await expect(pills(page)).toHaveText(["Due: Today → Dec 15, 2026"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Mobile onboarding"]);
  // Within a span of the calendar.
  await choose(page, "Condition", "Is within");
  await choose(page, "Span", "This month");
  await expect(pills(page)).toHaveText(["Due: This month"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Mobile onboarding", "Search relevance"]);
  await choose(page, "Condition", "Is empty");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Brand refresh"]);
});

test("text and numbers are typed, and apply as the typing stops", async ({ page }) => {
  await projects(page);
  await addRule(page, "Name");
  const rule = page.getByRole("dialog", { name: "Filter" });
  await expect(rule.getByRole("textbox", { name: "Value" })).toBeFocused();
  await page.keyboard.type("re");
  // No Enter, no click away.
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Search relevance", "Quarterly report", "Brand refresh"]);
  await expect(pills(page)).toHaveText(["Name: re"]);
  // Typed and left: what was typed still counts.
  await page.keyboard.type("d");
  await page.keyboard.press("Escape");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign"]);
  await pills(page).first().click();
  await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Remove filter" }).click();
  await expect(pills(page)).toHaveCount(0);
  // A number: nothing typed filters nothing, and it isn't read as 0.
  await addRule(page, "Estimate");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);
  await choose(page, "Condition", "≥");
  await page.getByRole("dialog", { name: "Filter" }).getByRole("textbox", { name: "Value" }).fill("13");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Search relevance", "Billing migration"]);
  await expect(pills(page)).toHaveText(["Estimate: ≥ 13"]);
});

test("rules line up in one list, joined by And or Or", async ({ page }) => {
  await projects(page);
  await addRule(page, "Status");
  await choose(page, "Status", "Done");
  await page.keyboard.press("Escape");
  await addRule(page, "Shipped");
  await page.keyboard.press("Escape");
  await expect(pills(page)).toHaveText(["Status: Done", "Shipped: Checked"]);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Quarterly report"]);
  // The whole list, from the bar's button.
  await toolbar(page, "Filter").click();
  const list = page.getByRole("dialog", { name: "Filter" });
  await expect(list.locator(".rule-row")).toHaveCount(2);
  await list.getByRole("button", { name: "Add a filter" }).click();
  await page.getByRole("dialog", { name: "Filter by" }).getByRole("option", { name: "Tags", exact: true }).click();
  await expect(list.locator(".rule-row")).toHaveCount(3);
  await list.locator(".rule-row").nth(2).getByRole("button", { name: "Tags", exact: true }).click();
  await page.getByRole("option", { name: "Design" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(0);
  await expect(database(page).getByText("No rows match this view's filter.")).toBeVisible();
  // Every field of every rule is the same height, and each column starts at the same place.
  const boxes = await list.locator(".rule-row").evaluateAll((rows) =>
    rows.map((row) => [...row.querySelectorAll<HTMLElement>(".select, .rule-input, .rule-join")].map((el) => ({ h: Math.round(el.getBoundingClientRect().height), x: Math.round(el.getBoundingClientRect().left) }))),
  );
  const fields = boxes.flatMap((row) => row.slice(1));
  expect(new Set(fields.map((b) => b.h)).size).toBe(1);
  for (const column of [1, 2, 3]) expect(new Set(boxes.map((row) => row[column]!.x)).size).toBe(1);
  // "Or": any one of them will do.
  await list.getByRole("button", { name: "How the rules combine" }).click();
  await page.getByRole("option", { name: "Or" }).click();
  await expect(list.locator(".rule-row").nth(2).locator(".rule-join")).toHaveText("Or");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Mobile onboarding", "Quarterly report"]);
  expect(((await storedFilter(page)) as { type: string }).type).toBe("or");
  // Rules joined by "or" are one thing: one pill.
  await page.keyboard.press("Escape");
  await expect(pills(page)).toHaveText(["3 rules"]);
  // Delete filter takes them all.
  await pills(page).first().click();
  await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Delete filter" }).click();
  await expect(page.locator(".db-rules")).toHaveCount(0);
  expect(await storedFilter(page)).toBeNull();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);
});

test("a row made in a filtered view gets what the filter asks for", async ({ page }) => {
  await projects(page);
  await addRule(page, "Status");
  await choose(page, "Status", "Done");
  await page.keyboard.press("Escape");
  await database(page).locator(".db-new").click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type("Year in review");
  await expect(page.locator(".row-props .chip", { hasText: "Done" })).toBeVisible();
  await page.locator(".breadcrumb .crumb").first().click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Quarterly report", "Year in review"]);
});

test("sorts: one from the bar, more in the list, moved to say which decides", async ({ page }) => {
  await projects(page);
  await toolbar(page, "Sort").click();
  await page.getByRole("dialog", { name: "Sort by" }).getByRole("option", { name: "Estimate", exact: true }).click();
  await expect(pills(page)).toHaveText(["Estimate"]);
  // Rows without a value come last.
  await expect.poll(() => titles(page)).toEqual(["Quarterly report", "Mobile onboarding", "Website redesign", "Search relevance", "Billing migration", "Brand refresh"]);
  await pills(page).first().click();
  const sort = page.getByRole("dialog", { name: "Sort" });
  await sort.getByRole("button", { name: "Direction", exact: true }).click();
  await page.getByRole("option", { name: "Descending" }).click();
  await expect.poll(() => titles(page)).toEqual(["Billing migration", "Search relevance", "Website redesign", "Mobile onboarding", "Quarterly report", "Brand refresh"]);
  // A second sort, then first: it decides, and the estimate breaks its ties.
  await sort.getByRole("button", { name: "Add a sort" }).click();
  const offered = page.getByRole("dialog", { name: "Sort by" });
  // A property sorted by already isn't offered again.
  await expect(offered.getByRole("option", { name: "Estimate", exact: true })).toHaveCount(0);
  await offered.getByRole("option", { name: "Status", exact: true }).click();
  await expect(sort.locator(".sort-row")).toHaveCount(2);
  await sort.getByRole("button", { name: "Move Status up" }).click();
  await expect(sort.locator(".sort-row").first()).toHaveAttribute("aria-label", "Sort by Status");
  await expect.poll(() => titles(page)).toEqual(["Billing migration", "Mobile onboarding", "Brand refresh", "Search relevance", "Website redesign", "Quarterly report"]);
  await page.keyboard.press("Escape");
  await expect(pills(page)).toHaveText(["2 sorts"]);
  await pills(page).first().click();
  await page.getByRole("dialog", { name: "Sort" }).getByRole("button", { name: "Delete sort" }).click();
  await expect(page.locator(".db-rules")).toHaveCount(0);
  await expect.poll(() => titles(page)).toEqual(["Website redesign", "Mobile onboarding", "Search relevance", "Quarterly report", "Billing migration", "Brand refresh"]);
});

test("a locked database is still filtered and sorted, on this screen only, until Reset", async ({ page }) => {
  await projects(page);
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menu", { name: "Page actions" }).getByRole("menuitemcheckbox", { name: "Lock database" }).click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("button", { name: "Locked" })).toBeVisible();
  // The view itself stays as it is.
  await expect(toolbar(page, "View settings")).toBeDisabled();
  await expect(page.getByRole("button", { name: "Add a view" })).toHaveCount(0);

  await addRule(page, "Name");
  // Typed once the rule's field has the focus: before then, on a slow machine, it goes nowhere.
  await expect(page.getByRole("dialog", { name: "Filter" }).getByRole("textbox", { name: "Value" })).toBeFocused();
  await page.keyboard.type("re");
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveText(["Website redesign", "Search relevance", "Quarterly report", "Brand refresh"]);
  await page.keyboard.press("Escape");
  await toolbar(page, "Sort").click();
  await page.getByRole("dialog", { name: "Sort by" }).getByRole("option", { name: "Estimate", exact: true }).click();
  await page.keyboard.press("Escape");
  await expect(pills(page)).toHaveText(["Estimate", "Name: re"]);
  await expect.poll(() => titles(page)).toEqual(["Quarterly report", "Website redesign", "Search relevance", "Brand refresh"]);
  await expect(page.locator(".db-rules")).toContainText("Only for you");

  // Nothing of it reached the view: not its filter, not its sorts.
  expect(await storedFilter(page)).toBeNull();
  const sorts = await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = (await core.handle({ type: "listPages" })) as { type: string; pages: { id: string; kind: string; title: string }[] };
    const db = pages.pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
    const r = (await core.handle({ type: "database", database: db } as never)) as never as { schema: { views: { sorts: unknown[] }[] } };
    return r.schema.views[0]!.sorts;
  });
  expect(sorts).toEqual([]);

  await page.locator(".db-rules").getByRole("button", { name: "Reset", exact: true }).click();
  await expect(page.locator(".db-rules")).toHaveCount(0);
  await expect.poll(() => titles(page)).toEqual(["Website redesign", "Mobile onboarding", "Search relevance", "Quarterly report", "Billing migration", "Brand refresh"]);
});

test("the bar's buttons say what's open, close on a second press, and get the focus back", async ({ page }) => {
  await projects(page);
  for (const name of ["Filter", "Sort", "View settings"] as const) {
    const button = toolbar(page, name);
    await expect(button).toHaveAttribute("aria-expanded", "false");
    await button.click();
    await expect(button).toHaveAttribute("aria-expanded", "true");
    await expect(page.getByRole("dialog")).toHaveCount(1);
    await button.click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await button.click();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(button).toBeFocused();
  }
});

test("the view's menu: its name, its properties, its group, a copy, and its place", async ({ page }) => {
  await projects(page);
  await toolbar(page, "View settings").click();
  const menu = page.getByRole("dialog", { name: "View settings" });
  // Nothing is cut off at the menu's edge.
  for (const row of await menu.locator(".view-menu-row").all()) {
    const fits = await row.evaluate((el) => {
      const menu = el.closest(".db-popover")!.getBoundingClientRect();
      return [...el.querySelectorAll("*")].every((n) => n.getBoundingClientRect().right <= menu.right + 0.5 && n.scrollWidth <= n.clientWidth + 1);
    });
    expect(fits).toBe(true);
  }
  await expect(menu.locator(".view-menu-row")).toContainText(["Layout", "Properties", "Filter", "Sort", "Group"]);
  // A name typed and left is the view's name.
  await menu.getByRole("textbox", { name: "View name" }).fill("Everything");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("tab", { name: "Everything" })).toHaveAttribute("aria-selected", "true");
  // The open view's tab opens the same menu.
  await page.getByRole("tab", { name: "Everything" }).click();
  await menu.getByRole("button", { name: /^Properties/ }).click();
  await menu.getByRole("button", { name: "Hide Notes" }).click();
  await expect(page.locator(".db-table th", { hasText: "Notes" })).toHaveCount(0);
  await expect(menu.getByRole("list", { name: "Hidden" }).getByText("Notes")).toBeVisible();
  // The title can't be hidden, and the first property can't move up.
  await expect(menu.getByRole("button", { name: "Hide Name" })).toBeDisabled();
  await expect(menu.getByRole("button", { name: "Move Name up" })).toBeDisabled();
  await menu.getByRole("button", { name: "Move Status down" }).click();
  await expect(page.locator(".db-table th .th-name")).toHaveText(["Name", "Tags", "Status", "Owner", "Due", "Estimate", "Shipped"]);
  await menu.getByRole("button", { name: "Show Notes" }).click();
  await expect(page.locator(".db-table th", { hasText: "Notes" })).toBeVisible();
  // Grouped by status: a group each, headed as a status is drawn.
  await menu.getByRole("button", { name: "Back" }).click();
  await menu.getByRole("button", { name: /^Group/ }).click();
  await menu.getByRole("button", { name: "Group by", exact: true }).click();
  await page.getByRole("option", { name: "Status" }).click();
  await expect(page.locator(".db-group-head .status-chip")).toHaveText(["Not started", "In progress", "Done"]);
  await expect(page.locator(".db-group-head .group-name.none")).toHaveText("No Status");
  // A group hidden from the menu, and said under the view.
  await menu.getByRole("switch", { name: "Show Done" }).click();
  await expect(page.locator(".db-group-head .status-chip")).toHaveText(["Not started", "In progress"]);
  await expect(page.locator(".db-foot")).toContainText("1 in hidden groups");
  await menu.getByRole("switch", { name: "Show Done" }).click();
  await expect(page.locator(".db-foot")).toHaveCount(0);
  await menu.getByRole("button", { name: "Group by", exact: true }).click();
  await page.getByRole("option", { name: "None" }).click();
  await expect(page.locator(".db-group-head")).toHaveCount(0);
  // A copy, with the same layout, after it; moved before it; then deleted.
  await menu.getByRole("button", { name: "Back" }).click();
  await menu.getByRole("button", { name: "Duplicate view" }).click();
  await expect(page.getByRole("tab")).toHaveText(["Everything", "Everything copy"]);
  await expect(page.getByRole("tab", { name: "Everything copy" })).toHaveAttribute("aria-selected", "true");
  await page.getByRole("tab", { name: "Everything copy" }).click();
  await menu.getByRole("button", { name: "Move left" }).click();
  await expect(page.getByRole("tab")).toHaveText(["Everything copy", "Everything"]);
  await menu.getByRole("button", { name: "Delete view" }).click();
  await menu.getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("tab")).toHaveText(["Everything"]);
  await expect(page.getByRole("tab", { name: "Everything" })).toHaveAttribute("aria-selected", "true");
});

test("a database's chrome is in the interface's font; its title and cells in the page's", async ({ page }) => {
  await projects(page);
  await page.evaluate(() => document.documentElement.style.setProperty("--font-page", "Georgia, serif"));
  const fonts = await page.evaluate(() =>
    [".db-tab", ".db-new", ".th-btn", ".db-table td .row-title", ".page-title"].map((s) => getComputedStyle(document.querySelector(s)!).fontFamily.includes("Georgia")),
  );
  expect(fonts).toEqual([false, false, false, true, true]);
});

test("on a touch phone the filter is a sheet, and a rule a card of fields a thumb can hit", async ({ browser, browserName }) => {
  test.skip(browserName === "firefox", "Firefox has no touch phone to emulate");
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await projects(page);
  expect(await page.evaluate(() => matchMedia("(pointer: coarse)").matches)).toBe(true);
  await addRule(page, "Status");
  await choose(page, "Status", "Done");
  await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Done" }).click();
  await expect(pills(page)).toHaveText(["Status: Done"]);
  await toolbar(page, "Filter").click();
  const sheet = page.getByRole("dialog", { name: "Filter" });
  await expect(sheet).toBeVisible();
  // Once it has slid up: across the screen, on its bottom edge.
  await expect.poll(async () => Math.round((await sheet.boundingBox())!.y + (await sheet.boundingBox())!.height)).toBe(844);
  const box = (await sheet.boundingBox())!;
  expect(Math.round(box.x)).toBe(0);
  expect(Math.round(box.width)).toBe(390);
  // Headed by what it is, and Done.
  await expect(sheet.locator(".sheet-heading-title")).toHaveText("Filter");
  // Nothing wider than the sheet, and every field a thumb can hit.
  const fields = await sheet.locator(".rule-row .select").evaluateAll((els) => els.map((el) => ({ right: el.getBoundingClientRect().right, height: el.getBoundingClientRect().height })));
  expect(fields.length).toBeGreaterThan(0);
  for (const f of fields) {
    expect(f.right).toBeLessThanOrEqual(390);
    // A touch screen's row: 40px.
    expect(f.height).toBeGreaterThanOrEqual(40);
  }
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(sheet).toHaveCount(0);
});

test("on a phone, a text rule takes the typing at once, and a locked database's Reset stays in sight", async ({ browser, browserName }) => {
  test.skip(browserName === "firefox", "Firefox has no touch phone to emulate");
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await projects(page);
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menu", { name: "Page actions" }).getByRole("menuitemcheckbox", { name: "Lock database" }).click();
  await page.keyboard.press("Escape");
  await toolbar(page, "Sort").click();
  await page.getByRole("dialog", { name: "Sort by" }).getByRole("option", { name: "Estimate", exact: true }).click();
  await page.keyboard.press("Escape");

  // A text rule opens on its field, which has the focus; the field that held it for the
  // keyboard meanwhile (iOS's) is gone.
  await addRule(page, "Name");
  const sheet = page.getByRole("dialog", { name: "Filter" });
  await expect(sheet.getByRole("textbox", { name: "Value" })).toBeFocused();
  await expect(page.locator('body > input[aria-hidden="true"]')).toHaveCount(0);
  await page.keyboard.type("re");
  await sheet.getByRole("button", { name: "Done" }).click();
  await addRule(page, "Status");
  await choose(page, "Status", "Done");
  await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Done" }).click();
  await expect(pills(page)).toHaveText(["Estimate", "Name: re", "Status: Done"]);

  // More than the row holds: it scrolls, and Reset stays at its end, where New ends above it.
  const rules = page.locator(".db-rules");
  expect(await rules.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
  const reset = rules.getByRole("button", { name: "Reset", exact: true });
  await expect(reset).toBeInViewport({ ratio: 1 });
  const right = async (l: typeof reset) => Math.round((await l.boundingBox())!.x + (await l.boundingBox())!.width);
  expect(await right(reset)).toBe(await right(page.locator(".db-new")));
  await reset.click();
  await expect(rules).toHaveCount(0);
});

test("a row's handle opens its menu: a copy after it, and the trash with Undo", async ({ page }) => {
  await projects(page);
  const row = page.locator(".db-table tbody tr", { hasText: "Search relevance" });
  await row.hover();
  await row.getByRole("button", { name: "Row actions" }).click();
  await page.getByRole("menu", { name: "Row actions" }).getByRole("menuitem", { name: "Duplicate" }).click();
  // The copy comes right after it, with its values.
  await expect.poll(() => titles(page)).toEqual(["Website redesign", "Mobile onboarding", "Search relevance", "Search relevance (copy)", "Quarterly report", "Billing migration", "Brand refresh"]);
  const copy = page.locator(".db-table tbody tr", { hasText: "Search relevance (copy)" });
  await expect(copy.locator(".status-chip")).toHaveText("In progress");
  await expect(copy.locator("td").nth(6)).toHaveText("13");
  // A right-click opens the same menu.
  await copy.locator("td").nth(6).click({ button: "right" });
  await page.getByRole("menu", { name: "Row actions" }).getByRole("menuitem", { name: "Delete" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);
  // Undo puts it back, and opens it.
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Search relevance (copy)");
  await page.locator(".breadcrumb .crumb").first().click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(7);
});

test("a row is dragged by its handle to another place, where the view isn't sorted", async ({ page }) => {
  await projects(page);
  const row = page.locator(".db-table tbody tr", { hasText: "Billing migration" });
  await row.hover();
  const handle = (await row.getByRole("button", { name: "Row actions" }).boundingBox())!;
  const target = (await page.locator(".db-table tbody tr", { hasText: "Mobile onboarding" }).boundingBox())!;
  await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await page.mouse.down();
  for (let i = 1; i <= 6; i++) await page.mouse.move(handle.x + handle.width / 2, handle.y + ((target.y + 4 - handle.y) * i) / 6);
  // A line shows where it lands.
  await expect(page.locator(".db-table tr.drop-before .row-title")).toHaveText("Mobile onboarding");
  await page.mouse.up();
  await expect.poll(() => titles(page)).toEqual(["Website redesign", "Billing migration", "Mobile onboarding", "Search relevance", "Quarterly report", "Brand refresh"]);
  // No menu opened by the drag.
  await expect(page.getByRole("menu")).toHaveCount(0);
  // Sorted, rows are where the sort puts them: the handle only opens the menu.
  await toolbar(page, "Sort").click();
  await page.getByRole("dialog", { name: "Sort by" }).getByRole("option", { name: "Name", exact: true }).click();
  await expect.poll(() => titles(page)).toEqual(["Billing migration", "Brand refresh", "Mobile onboarding", "Quarterly report", "Search relevance", "Website redesign"]);
  const first = page.locator(".db-table tbody tr").first();
  await first.hover();
  const h = (await first.getByRole("button", { name: "Row actions" }).boundingBox())!;
  await page.mouse.move(h.x + 8, h.y + 8);
  await page.mouse.down();
  await page.mouse.move(h.x + 8, h.y + 120, { steps: 5 });
  await page.mouse.up();
  await expect.poll(() => titles(page)).toEqual(["Billing migration", "Brand refresh", "Mobile onboarding", "Quarterly report", "Search relevance", "Website redesign"]);
});

test("rows are ticked in the margin and done to together from the bar", async ({ page }) => {
  await projects(page);
  const row = (title: string) => page.locator(".db-table tbody tr", { hasText: title });
  const tick = (title: string) => page.getByRole("checkbox", { name: `Select “${title}”` });
  const bar = page.getByRole("toolbar", { name: "Selected rows" });
  // The handle and checkbox are in the page's margin: the table's rules start where they did.
  await row("Website redesign").hover();
  const box = (await tick("Website redesign").boundingBox())!;
  const title = (await row("Website redesign").locator(".row-title").boundingBox())!;
  expect(box.x + box.width).toBeLessThan(title.x);
  await tick("Website redesign").click();
  await expect(bar).toContainText("1 selected");
  // Shift ticks every row from the last one ticked.
  await tick("Search relevance").click({ modifiers: ["Shift"] });
  await expect(bar).toContainText("3 selected");
  for (const t of ["Website redesign", "Mobile onboarding", "Search relevance"]) await expect(tick(t)).toBeChecked();
  await expect(tick("Quarterly report")).not.toBeChecked();
  const all = page.getByRole("checkbox", { name: "Select all" });
  expect(await all.evaluate((el: HTMLInputElement) => el.indeterminate)).toBe(true);

  // A value set on all of them; they stay ticked.
  await bar.getByRole("button", { name: "Actions" }).click();
  const menu = page.getByRole("menu", { name: "Actions" });
  await menu.getByRole("menuitem", { name: "Edit property" }).click();
  await page.getByRole("menuitem", { name: "Status", exact: true }).click();
  await page.getByRole("option", { name: "Done" }).click();
  for (const t of ["Website redesign", "Mobile onboarding", "Search relevance"]) await expect(row(t).locator(".status-chip")).toHaveText("Done");
  await expect(bar).toContainText("3 selected");

  // Moved together, in their order, to the end.
  await bar.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menu", { name: "Actions" }).getByRole("menuitem", { name: "Move…" }).click();
  const move = page.getByRole("dialog", { name: "Move record" });
  await expect(move).toContainText("Arrange 3 records");
  await move.getByRole("button", { name: "To the end" }).click();
  await expect.poll(() => titles(page)).toEqual(["Quarterly report", "Billing migration", "Brand refresh", "Website redesign", "Mobile onboarding", "Search relevance"]);
  await move.getByRole("button", { name: "Close" }).click();

  // To the trash together, and back with one Undo.
  await bar.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menu", { name: "Actions" }).getByRole("menuitem", { name: "Delete" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(3);
  await expect(bar).toHaveCount(0);
  await expect(page.locator(".toast")).toContainText("Moved 3 pages to the trash");
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);

  // Select all, then Escape lets them go.
  await page.locator(".db-table thead").hover();
  await all.click();
  await expect(bar).toContainText("6 selected");
  await page.keyboard.press("Escape");
  await expect(bar).toHaveCount(0);
  await expect(page.locator(".db-table tr.picked")).toHaveCount(0);
});

test("on a phone, Select in a row's menu shows the checkboxes, and a tap ticks a row", async ({ browser, browserName }) => {
  test.skip(browserName === "firefox", "Firefox has no touch phone to emulate");
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await projects(page);
  await expect(page.locator(".db-table .row-check")).toHaveCount(0);
  await page.locator(".db-table tbody tr", { hasText: "Mobile onboarding" }).locator("td").nth(2).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Select", exact: true }).click();
  const bar = page.getByRole("toolbar", { name: "Selected rows" });
  await expect(bar).toContainText("1 selected");
  await expect(page.locator(".db-table tbody .row-check")).toHaveCount(6);
  // A tap on a row ticks it rather than opening it.
  await page.locator(".db-table tbody tr", { hasText: "Brand refresh" }).locator(".row-title").tap();
  await expect(bar).toContainText("2 selected");
  await expect(page.locator(".db-table tr.picked")).toHaveCount(2);
  // The bar is in sight, over the tab bar.
  await expect(bar).toBeInViewport({ ratio: 1 });
  await bar.getByRole("button", { name: "Done" }).click();
  await expect(page.locator(".db-table .row-check")).toHaveCount(0);
  await context.close();
});

test("a board's cards, a list's rows and a gallery's cards are ticked too", async ({ page }) => {
  await projects(page);
  const bar = page.getByRole("toolbar", { name: "Selected rows" });
  const tick = (title: string) => page.getByRole("checkbox", { name: `Select “${title}”` });
  const items = { Board: ".board .card", List: ".db-list-item", Gallery: ".gallery-card" } as const;
  for (const layout of ["Board", "List", "Gallery"] as const) {
    await page.getByRole("button", { name: "Add a view" }).click();
    await page.getByRole("menuitem", { name: layout }).click();
    const item = (title: string) => page.locator(items[layout], { hasText: title }).first();
    await expect(item("Website redesign")).toBeVisible();
    await expect(bar).toHaveCount(0);
    // ⌘ (Ctrl) ticks a card or row rather than opening it; its checkbox ticks another.
    await item("Website redesign").click({ modifiers: ["ControlOrMeta"] });
    await expect(bar).toContainText("1 selected");
    await expect(page.getByLabel("Page title")).toHaveValue("Projects");
    await item("Billing migration").hover();
    await tick("Billing migration").click();
    await expect(bar).toContainText("2 selected");
    await expect(page.locator(`${items[layout]}.picked`)).toHaveCount(2);
    if (layout === "Board") {
      // Done to together, as a table's rows are.
      await bar.getByRole("button", { name: "Actions" }).click();
      await page.getByRole("menu", { name: "Actions" }).getByRole("menuitem", { name: "Delete" }).click();
      await expect(page.locator(".board .card")).toHaveCount(4);
      await page.getByRole("button", { name: "Undo" }).click();
      await expect(page.locator(".board .card")).toHaveCount(6);
    } else {
      await page.keyboard.press("Escape");
      await expect(bar).toHaveCount(0);
    }
  }
});

test("on a phone, a list's rows are picked after Select, a tap ticking each", async ({ browser, browserName }) => {
  test.skip(browserName === "firefox", "Firefox has no touch phone to emulate");
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
  const page = await context.newPage();
  await projects(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "List" }).click();
  await expect(page.locator(".db-list-item .pick-box")).toHaveCount(0);
  await page.locator(".db-list-row", { hasText: "Quarterly report" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Select", exact: true }).click();
  const bar = page.getByRole("toolbar", { name: "Selected rows" });
  await expect(bar).toContainText("1 selected");
  await page.locator(".db-list-row", { hasText: "Brand refresh" }).tap();
  await expect(bar).toContainText("2 selected");
  // Every checkbox on the screen, none past its left edge.
  for (const x of await page.locator(".db-list-item .pick-box").evaluateAll((els) => els.map((el) => el.getBoundingClientRect().left))) expect(x).toBeGreaterThanOrEqual(0);
  await bar.getByRole("button", { name: "Done" }).click();
  await expect(page.locator(".db-list-item .pick-box")).toHaveCount(0);
  await context.close();
});

test("rows are picked with the keyboard, a box drawn over cards, and Back; a value set on many is undone", async ({ page }) => {
  await projects(page);
  const bar = page.getByRole("toolbar", { name: "Selected rows" });
  const tick = (title: string) => page.getByRole("checkbox", { name: `Select “${title}”` });
  const picked = () => page.locator(".database [data-row].picked .row-title").allTextContents();

  // ↓ moves to the next row, Shift+↓ ticks the rows on the way, ⌘A ticks them all.
  await page.locator(".db-table tbody tr", { hasText: "Website redesign" }).hover();
  await tick("Website redesign").click();
  await page.keyboard.press("ArrowDown");
  await expect.poll(picked).toEqual(["Mobile onboarding"]);
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Shift+ArrowDown");
  await expect.poll(picked).toEqual(["Mobile onboarding", "Search relevance", "Quarterly report"]);
  await page.keyboard.press("Shift+ArrowUp");
  await expect.poll(picked).toEqual(["Mobile onboarding", "Search relevance"]);

  // A value set on them all, and the bar's Undo puts back what each had.
  await bar.getByRole("button", { name: "Actions" }).click();
  await page.getByRole("menu", { name: "Actions" }).getByRole("menuitem", { name: "Edit property" }).click();
  // A checkbox is ticked on them all at once.
  await page.getByRole("menuitem", { name: "Shipped", exact: true }).click();
  const shipped = (title: string) => page.locator(".db-table tbody tr", { hasText: title }).locator("td").nth(7).locator("input");
  await expect(shipped("Mobile onboarding")).toBeChecked();
  await expect(shipped("Search relevance")).toBeChecked();
  await bar.getByRole("button", { name: "Undo" }).click();
  await expect(shipped("Mobile onboarding")).not.toBeChecked();
  await expect(shipped("Search relevance")).not.toBeChecked();
  await expect(bar.getByRole("button", { name: "Undo" })).toHaveCount(0);

  // ⌘A, then Back lets them all go, as it closes a menu.
  await page.keyboard.press("ControlOrMeta+a");
  await expect(bar).toContainText("6 selected");
  await page.goBack();
  await expect(bar).toHaveCount(0);
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(6);

  // On a board, a box drawn from between the cards ticks those it crosses.
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "Board" }).click();
  const first = (await page.locator(".board .card", { hasText: "Mobile onboarding" }).boundingBox())!;
  const second = (await page.locator(".board .card", { hasText: "Billing migration" }).boundingBox())!;
  const col = (await page.locator(".board-col", { has: page.locator(".card", { hasText: "Mobile onboarding" }) }).boundingBox())!;
  await page.mouse.move(col.x + 4, first.y - 6);
  await page.mouse.down();
  await page.mouse.move(col.x + 40, second.y + 10, { steps: 6 });
  await expect(page.locator(".block-select-band")).toBeVisible();
  await page.mouse.up();
  await expect(page.locator(".block-select-band")).toHaveCount(0);
  await expect(page.locator(".board .card.picked")).toHaveText([/Mobile onboarding/, /Billing migration/]);
  // The click that ends the box opened nothing.
  await expect(page.getByLabel("Page title")).toHaveValue("Projects");
  // Delete sends the picked rows to the trash.
  await page.keyboard.press("Delete");
  await expect(page.locator(".board .card")).toHaveCount(4);
});

test("a gallery's cards: their size, and their cover or none", async ({ page }) => {
  await projects(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "Gallery" }).click();
  await expect(page.locator(".gallery-card")).toHaveCount(6);
  // No row has a cover: the cards are their text, not each under an empty strip.
  await expect(page.locator(".gallery-cover").first()).toBeHidden();
  const width = async () => Math.round((await page.locator(".gallery-card").first().boundingBox())!.width);
  const medium = await width();
  await toolbar(page, "View settings").click();
  const menu = page.getByRole("dialog", { name: "View settings" });
  await menu.getByRole("button", { name: "Card size", exact: true }).click();
  await page.getByRole("option", { name: "Small" }).click();
  await expect.poll(width).toBeLessThan(medium);
  await menu.getByRole("button", { name: "Card size", exact: true }).click();
  await page.getByRole("option", { name: "Large" }).click();
  await expect.poll(width).toBeGreaterThan(medium);
  // The cover: the row's page cover, a files property's first picture, or none.
  await menu.getByRole("button", { name: "Card cover", exact: true }).click();
  await expect(page.getByRole("option")).toHaveText(["None", "Page cover"]);
  await page.getByRole("option", { name: "None" }).click();
  const stored = await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = (await core.handle({ type: "listPages" })) as { type: string; pages: { id: string; kind: string; title: string }[] };
    const db = pages.pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
    const r = (await core.handle({ type: "database", database: db } as never)) as never as { schema: { views: { layout: string; cardSize?: string; hideCover?: boolean }[] } };
    const v = r.schema.views.find((x) => x.layout === "gallery")!;
    return { cardSize: v.cardSize, hideCover: v.hideCover };
  });
  expect(stored).toEqual({ cardSize: "large", hideCover: true });
});

test("groups fold away: a board's column to a strip that still takes a card, a table's to its head", async ({ page }) => {
  await projects(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "Board" }).click();
  const col = (name: string) => page.locator(".board-col", { has: page.locator(".board-col-head", { hasText: name }) });
  await expect(col("Done").locator(".card")).toHaveCount(1);
  await col("Done").getByRole("button", { name: "Collapse Done" }).click();
  // A strip: no cards, its name and count still there.
  await expect(col("Done").locator(".card")).toHaveCount(0);
  await expect(col("Done").locator(".board-count")).toHaveText("1");
  expect(Math.round((await col("Done").boundingBox())!.width)).toBeLessThan(60);
  await expect(col("Done").getByRole("button", { name: "Expand Done" })).toHaveAttribute("aria-expanded", "false");
  // A card dropped on the strip goes into the group.
  const card = page.locator(".card", { hasText: "Mobile onboarding" });
  const a = (await card.boundingBox())!;
  const b = (await col("Done").boundingBox())!;
  await page.mouse.move(a.x + 20, a.y + 10);
  await page.mouse.down();
  for (let i = 1; i <= 8; i++) await page.mouse.move(a.x + 20 + ((b.x + b.width / 2 - a.x - 20) * i) / 8, a.y + 10 + ((b.y + 80 - a.y - 10) * i) / 8);
  await page.mouse.up();
  await expect(col("Done").locator(".board-count")).toHaveText("2");
  // The view keeps it, so it's folded on every device and on another visit.
  const kept = await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = (await core.handle({ type: "listPages" })) as { pages: { id: string; kind: string; title: string }[] };
    const db = pages.pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
    const r = (await core.handle({ type: "database", database: db } as never)) as never as { schema: { views: { layout: string; group: { collapsed?: string[] } | null }[] } };
    return r.schema.views.find((v) => v.layout === "board")!.group?.collapsed;
  });
  expect(kept).toEqual(["done"]);
  await page.getByRole("tab", { name: "All" }).click();
  await page.getByRole("tab", { name: "Board" }).click();
  await expect(col("Done").locator(".card")).toHaveCount(0);
  await col("Done").getByRole("button", { name: "Expand Done" }).click();
  await expect(col("Done").locator(".card")).toHaveCount(2);
  // The + in a column's head adds a card to it.
  await col("In progress").hover();
  await col("In progress").getByRole("button", { name: "New in In progress" }).click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.locator(".breadcrumb .crumb").first().click();
  await expect(col("In progress").locator(".card")).toHaveCount(3);

  // A grouped table: a group folds to its head.
  await page.getByRole("tab", { name: "All" }).click();
  await toolbar(page, "View settings").click();
  const menu = page.getByRole("dialog", { name: "View settings" });
  await menu.getByRole("button", { name: /^Group/ }).click();
  await menu.getByRole("button", { name: "Group by", exact: true }).click();
  await page.getByRole("option", { name: "Status" }).click();
  await page.keyboard.press("Escape");
  // Six rows, and the one made on the board.
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(7);
  await page.getByRole("button", { name: "Collapse In progress" }).click();
  await expect(page.locator(".db-table tbody tr .row-title")).toHaveCount(4);
  await expect(page.locator(".db-group-head", { hasText: "In progress" }).locator(".board-count")).toHaveText("3");
});

test("a card dragged to another column follows the pointer and selects no text", async ({ page }) => {
  await projects(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "Board" }).click();
  const col = (name: string) => page.locator(".board-col", { has: page.locator(".board-col-head", { hasText: name }) });
  const selected = () => page.evaluate(() => String(window.getSelection()));
  const drag = async (title: string, to: string) => {
    const card = page.locator(".board .card", { hasText: title });
    const a = (await card.locator(".row-title").boundingBox())!;
    const c = (await card.boundingBox())!;
    const b = (await col(to).boundingBox())!;
    // Pressed on the title's words, and moved as a hand does: in small steps.
    const from = { x: a.x + 10, y: a.y + a.height / 2 };
    // Into its first 40px: a column at the right may run past the window.
    const end = { x: b.x + 40, y: b.y + 60 };
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    // Up to the heads' row, along it over the other columns' heads and counts, then down into the
    // column: 20 unhurried steps, as a hand moves.
    const head = (await col(to).locator(".board-col-head").boundingBox())!;
    const row = head.y + head.height / 2;
    const path: [number, number][] = [];
    for (let i = 1; i <= 3; i++) path.push([from.x, from.y + ((row - from.y) * i) / 3]);
    for (let i = 1; i <= 14; i++) path.push([from.x + ((end.x - from.x) * i) / 14, row]);
    for (let i = 1; i <= 3; i++) path.push([end.x, row + ((end.y - row) * i) / 3]);
    for (const [i, [x, y]] of path.entries()) {
      await page.mouse.move(x, y);
      await page.waitForTimeout(16);
      if (i === 10) {
        // Halfway there: the card goes with the pointer, and nothing on the board is selected.
        const ghost = (await page.locator(".drag-ghost").boundingBox())!;
        expect(Math.abs(ghost.x - (x - (from.x - c.x)))).toBeLessThan(12);
        expect(Math.abs(ghost.y - (y - (from.y - c.y)))).toBeLessThan(12);
        expect(await selected()).toBe("");
      }
    }
    await expect(col(to)).toHaveClass(/drop-over/);
    const counts = await page.locator(".board-col").evaluateAll((cols) => cols.map((c) => c.querySelectorAll(".card").length));
    const fromIndex = await page.locator(".board-col").evaluateAll((cols, t) => cols.findIndex((c) => [...c.querySelectorAll(".card")].some((k) => k.textContent?.includes(t))), title);
    const toIndex = await page.locator(".board-col").evaluateAll((cols, name) => cols.findIndex((c) => c.querySelector(".board-col-head")?.textContent?.includes(name)), to);
    await page.mouse.up();
    await expect(page.locator(".drag-ghost")).toHaveCount(0);
    await expect(col(to).locator(".card", { hasText: title })).toHaveCount(1);
    // Only that card moved: every other column keeps what it had.
    counts[fromIndex]! -= 1;
    counts[toIndex]! += 1;
    await page.waitForTimeout(500);
    expect(await page.locator(".board-col").evaluateAll((cols) => cols.map((c) => c.querySelectorAll(".card").length))).toEqual(counts);
    expect(await selected()).toBe("");
  };
  await drag("Mobile onboarding", "Done");
  // Again at once, and back: a drag left nothing behind that stops the next.
  await drag("Mobile onboarding", "In progress");
  // A box drawn from between the cards ticks them, and selects no text either.
  const box = (await col("In progress").boundingBox())!;
  await page.mouse.move(box.x + 4, box.y + 40);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width + 300, box.y + 200, { steps: 12 });
  expect(await selected()).toBe("");
  await page.mouse.up();
  expect(await selected()).toBe("");
});
