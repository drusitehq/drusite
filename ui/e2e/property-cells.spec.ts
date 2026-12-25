// SPDX-License-Identifier: AGPL-3.0-or-later

// Every kind of property in a database, as it shows and as it's edited (DRU-12): a row holding a
// value of each kind, long ones too, in the table, the list, the board and on a phone. Chips
// keep their width (and end in "…" when one is too long), numbers line up on the right, people
// say how many more, options are picked with what's chosen at the top, statuses by their
// groups, dates on a calendar, and a worked-out value opens to be read in full.

import { type Page, expect, test } from "@playwright/test";

import { openApp } from "./helpers";

const LONG =
  "Reads the week's entries and answers them instead of summarising: what it noticed across days and weeks, suggestions to lift me up or keep me going, open to-dos, and calendar reminders for anything time-sensitive.";

/** A database "Everything" with a property of every kind and a row filled in, shown as a table. */
async function everything(page: Page) {
  await openApp(page);
  await page.evaluate(async (long) => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const made = (await core.handle({ type: "createDatabase", parent: null, title: "Projects", inline: false, template: "empty", placed: true })) as never as { page: { id: string } };
    const projects = made.page.id;
    const db = ((await core.handle({ type: "createDatabase", parent: null, title: "Everything", inline: false, template: "empty", placed: true })) as never as { page: { id: string } }).page.id;
    const opts = (names: string[]) => names.map((name, i) => ({ id: `o${i}`, name, color: ["red", "blue", "green", "purple", "orange", "yellow", "pink"][i % 7], group: null, position: i }));
    const status = [
      { id: "s0", name: "Not started", color: "default", group: "toDo", position: 0 },
      { id: "s1", name: "In progress", color: "blue", group: "inProgress", position: 1 },
      { id: "s2", name: "Done", color: "green", group: "complete", position: 2 },
    ];
    const props: [string, string, object, object[]][] = [
      ["text", "Text", { type: "text" }, []],
      ["num", "Number", { type: "number", format: "number" }, []],
      ["sel", "Select", { type: "select" }, opts(["A very long option name that keeps going and going", "Short"])],
      ["multi", "Tags", { type: "multiSelect" }, opts(["Gardening", "Cooking", "Reading long books about history", "Travel"])],
      ["stat", "Stage", { type: "status" }, status],
      ["date", "When", { type: "date" }, []],
      ["ppl", "People", { type: "people" }, []],
      ["files", "Files", { type: "files" }, []],
      ["rel", "Projects", { type: "relation", database: projects, twin: null, mirror: false, single: false }, []],
      ["uid", "ID", { type: "uniqueId", prefix: "TASK" }, []],
    ];
    let position = 10;
    for (const [id, name, kind, options] of props)
      await core.handle({ type: "putProperty", database: db, property: { id, name, kind, options, position: position++, description: null } as never, twinName: null });
    const linked: string[] = [];
    for (const title of ["Kitchen garden", "Reading list", "Trip to Lisbon"]) {
      const r = (await core.handle({ type: "createRow", database: projects, title, values: [], after: null } as never)) as never as { page: { id: string } };
      linked.push(r.page.id);
    }
    const v = (property: string, value: object) => ({ property, value });
    await core.handle({
      type: "createRow",
      database: db,
      title: "Every value",
      after: null,
      values: [
        v("text", { type: "text", value: long }),
        v("num", { type: "number", value: 42 }),
        v("sel", { type: "select", value: "o0" }),
        v("multi", { type: "multiSelect", value: ["o0", "o1", "o2", "o3"] }),
        v("stat", { type: "status", value: "s1" }),
        v("date", { type: "date", value: { start: "2026-12-09", end: null } }),
        v("ppl", {
          type: "people",
          value: [
            { id: "ada@example.com", name: "Ada Lovelace", email: "ada@example.com" },
            { id: "grace@example.com", name: "Grace Hopper", email: "grace@example.com" },
            { id: "alan@example.com", name: "Alan Turing", email: "alan@example.com" },
            { id: "katherine@example.com", name: "Katherine Johnson", email: "katherine@example.com" },
            { id: "edsger@example.com", name: "Edsger Dijkstra", email: "edsger@example.com" },
          ],
        }),
        v("files", { type: "files", value: [{ name: "garden-plan.pdf", url: "https://example.com/garden-plan.pdf", blob: null }] }),
        v("rel", { type: "relation", value: [linked[2]] }),
      ],
    } as never);
  }, LONG);
  await page.locator(".tree-row .tree-title", { hasText: /^Everything$/ }).click();
  await expect(page.locator(".db-table")).toBeVisible();
  await expect(page.locator(".db-table td", { hasText: "Every value" })).toBeVisible();
}

const cellOf = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name}: `) }).first();
const tdOf = (page: Page, name: string) => page.locator(".db-table td", { has: cellOf(page, name) });

test("chips keep their width and a long one ends in …; numbers line up on the right; people say how many more", async ({ page }) => {
  await everything(page);
  // Each tag at its own width, none squeezed: the cell's edge cuts off the rest.
  const tags = tdOf(page, "Tags").locator(".chip");
  await expect(tags).toHaveCount(4);
  // (one longer than the whole cell ends in "…" instead).
  for (const chip of await tags.all())
    expect(await chip.evaluate((el) => el.clientWidth + 1 >= Math.min(el.scrollWidth, el.parentElement!.clientWidth))).toBe(true);
  // A select longer than its column ends in "…".
  const select = tdOf(page, "Select").locator(".chip");
  expect(await select.evaluate((el) => getComputedStyle(el).textOverflow)).toBe("ellipsis");
  expect(await select.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
  // A number on the right.
  expect(await tdOf(page, "Number").locator(".cell-text").evaluate((el) => getComputedStyle(el).textAlign)).toBe("right");
  // Two people and "+3", in sight.
  const people = tdOf(page, "People");
  await people.scrollIntoViewIfNeeded();
  const more = people.locator(".person-more");
  await expect(more).toHaveText("+3");
  const td = (await people.boundingBox())!;
  const pill = (await more.boundingBox())!;
  expect(pill.x + pill.width).toBeLessThanOrEqual(td.x + td.width + 1);
  // Files are links to them.
  await expect(tdOf(page, "Files").locator("a.file-chip", { hasText: "garden-plan.pdf" })).toHaveAttribute("href", "https://example.com/garden-plan.pdf");
});

test("options: what's chosen is at the top with ×, Backspace takes the last off, and the arrows pick", async ({ page }) => {
  await everything(page);
  await cellOf(page, "Tags").click();
  const editor = page.getByRole("dialog", { name: "Edit Tags" });
  const head = editor.locator(".option-head");
  await expect(head.locator(".option-picked")).toHaveCount(4);
  await expect(editor.getByRole("combobox")).toBeFocused();
  // × takes one off.
  await head.getByRole("button", { name: "Remove Cooking" }).click();
  await expect(head.locator(".option-picked")).toHaveCount(3);
  // Backspace in the empty search takes the last off.
  await page.keyboard.press("Backspace");
  await expect(head.locator(".option-picked")).toHaveCount(2);
  await expect(head).not.toContainText("Travel");
  // Typing lights the first match; Enter picks it.
  await page.keyboard.type("Coo");
  await page.keyboard.press("Enter");
  await expect(head.locator(".option-picked")).toHaveCount(3);
  await page.keyboard.press("Escape");
  await expect(tdOf(page, "Tags")).toContainText("Cooking");
  await expect(tdOf(page, "Tags")).not.toContainText("Travel");
});

test("options made one after another in the open editor are all kept", async ({ page }) => {
  await everything(page);
  await cellOf(page, "Tags").click();
  const editor = page.getByRole("dialog", { name: "Edit Tags" });
  const head = editor.locator(".option-head");
  for (const name of ["Sailing", "Chess"]) {
    await page.keyboard.type(name);
    await expect(editor.getByRole("option", { name: `Create ${name}` })).toBeVisible();
    await page.keyboard.press("Enter");
    // Chosen, and shown as chosen, without closing and opening again.
    await expect(head.locator(".option-picked", { hasText: name })).toHaveCount(1);
  }
  // The second once took the first out of the property: both are still options.
  await expect(editor.getByRole("option", { name: "Sailing" })).toHaveAttribute("aria-selected", "true");
  await expect(editor.getByRole("option", { name: "Chess" })).toHaveAttribute("aria-selected", "true");
  // The same name again is that option, not another.
  await page.keyboard.type("sailing");
  await expect(editor.getByRole("option", { name: /^Create/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(tdOf(page, "Tags").locator(".chip")).toHaveCount(6);
  await expect(tdOf(page, "Tags")).toContainText("Sailing");
  await expect(tdOf(page, "Tags")).toContainText("Chess");
  // And they're the property's, in its form.
  await page.locator(".db-table th", { hasText: "Tags" }).getByRole("button").first().click();
  const names = page.getByRole("dialog", { name: "Edit Tags" }).getByLabel("Option name");
  await expect(names).toHaveCount(6);
  await expect(names.nth(4)).toHaveValue("Sailing");
  await expect(names.nth(5)).toHaveValue("Chess");
});

test("something that isn't a number isn't saved as an empty cell", async ({ page }) => {
  await everything(page);
  await cellOf(page, "Number").click();
  const editor = page.getByRole("dialog", { name: "Edit Number" });
  const field = editor.getByLabel("Number");
  await expect(field).toHaveValue("42");
  await field.fill("42 kg");
  await page.keyboard.press("Enter");
  // It once cleared the cell without a word.
  await expect(editor.getByRole("alert")).toHaveText("That isn't a number.");
  await expect(field).toBeFocused();
  await field.fill("1,250.5");
  await page.keyboard.press("Enter");
  await expect(editor).toHaveCount(0);
  await expect(tdOf(page, "Number")).toContainText("1250.5");
  // The keyboard is back on the cell it left, so Enter opens it again.
  await expect(cellOf(page, "Number")).toBeFocused();
});

test("a status is picked from its groups", async ({ page }) => {
  await everything(page);
  await cellOf(page, "Stage").click();
  const editor = page.getByRole("dialog", { name: "Edit Stage" });
  await expect(editor.locator(".option-section")).toHaveText(["To-do", "In progress", "Complete"]);
  await expect(editor.locator(".option-head .status-dot")).toHaveCount(1);
  await editor.getByRole("option", { name: "Done" }).click();
  await expect(editor).toHaveCount(0);
  await expect(tdOf(page, "Stage")).toContainText("Done");
});

test("a date is picked on the calendar, a range by its two ends", async ({ page }) => {
  await everything(page);
  await cellOf(page, "When").click();
  const editor = page.getByRole("dialog", { name: "Edit When" });
  await expect(editor.locator(".date-cal-month")).toHaveText(/2026/);
  await expect(editor.locator(".date-cal-day.picked")).toHaveText("9");
  await editor.getByRole("switch", { name: "End date" }).click();
  const day = (n: number) => editor.locator(".date-cal-day:not(.other)", { hasText: new RegExp(`^${n}$`) });
  await day(14).click();
  await day(18).click();
  await expect(editor.locator(".date-cal-day.between")).toHaveCount(3);
  await editor.getByRole("button", { name: "Done" }).click();
  await expect(tdOf(page, "When")).toContainText("December 14, 2026 → December 18, 2026");
});

test("a worked-out value opens to be read in full", async ({ page }) => {
  await everything(page);
  await cellOf(page, "ID").click();
  const view = page.getByRole("dialog", { name: "Edit ID" });
  await expect(view.locator(".cell-computed")).toHaveText("TASK-1");
});

test("on the row's page, a worked-out value opens too, with Space as with Enter, and the keyboard goes back to it", async ({ page }) => {
  await everything(page);
  await page.locator(".db-table td", { hasText: "Every value" }).hover();
  await page.getByRole("button", { name: "Open", exact: true }).first().click();
  await expect(page.getByLabel("Page title")).toHaveValue("Every value");
  const id = page.getByRole("list", { name: "Properties" }).getByRole("button", { name: /^ID: / });
  // A formula, a rollup, an ID or a time did nothing here, though it opens in the table.
  await id.focus();
  await page.keyboard.press("Space");
  const view = page.getByRole("dialog", { name: "Edit ID" });
  await expect(view.locator(".cell-computed")).toHaveText("TASK-1");
  await page.keyboard.press("Escape");
  await expect(view).toHaveCount(0);
  await expect(id).toBeFocused();
});

test("on the row's page, people are the first three and \"+N\" on one line, and a click shows them all (DRU-22)", async ({ page }) => {
  await everything(page);
  await page.locator(".db-table td", { hasText: "Every value" }).hover();
  await page.getByRole("button", { name: "Open", exact: true }).first().click();
  await expect(page.getByLabel("Page title")).toHaveValue("Every value");
  const value = page.getByRole("list", { name: "Properties" }).getByRole("button", { name: /^People: / });
  await expect(value.locator(".person")).toHaveCount(3);
  await expect(value.locator(".person-more")).toHaveText("+2");
  // All their names on hover, and one line, not a block of every attendee.
  await expect(value.locator(".people-chips")).toHaveAttribute("title", /Ada Lovelace.*Edsger Dijkstra/);
  // On one line, level: every chip's middle at the same height ("+N" is shorter than a name).
  const middles = await value.locator(".person, .person-more").evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().top + e.getBoundingClientRect().height / 2)));
  expect(new Set(middles).size).toBe(1);
  await value.click();
  await expect(page.getByRole("dialog", { name: "Edit People" })).toContainText("Edsger Dijkstra");
});

test("the relation's editor lists every page of its database, and is worked with the keyboard", async ({ page }) => {
  await everything(page);
  // The related database's first view hides a row: it can still be linked.
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = await core.handle({ type: "listPages" });
    if (pages.type !== "pages") throw new Error("no pages");
    const projects = pages.pages.find((p) => p.kind === "database" && p.title === "Projects")!.id;
    const got = await core.handle({ type: "database", database: projects });
    if (got.type !== "database") throw new Error("no schema");
    const view = got.schema.views[0]!;
    await core.handle({ type: "putView", database: projects, view: { ...view, filter: { type: "condition", property: "title", op: "contains", value: { type: "text", value: "Trip" } } } as never });
  });
  const box = (await cellOf(page, "Projects").boundingBox())!;
  await cellOf(page, "Projects").click({ position: { x: box.width - 6, y: box.height / 2 } });
  const editor = page.getByRole("dialog", { name: "Edit Projects" });
  await expect(editor.getByRole("option")).toHaveCount(3);
  await expect(editor.getByRole("option").first()).toContainText("Trip to Lisbon");
  await expect(editor.getByRole("option", { name: "Kitchen garden" })).toHaveAttribute("aria-selected", "false");
  const search = editor.getByRole("combobox", { name: "Search for a page" });
  await expect(search).toBeFocused();
  await page.keyboard.type("read");
  await page.keyboard.press("Enter");
  await expect(editor.getByRole("option", { name: "Reading list" })).toHaveAttribute("aria-selected", "true");
  await page.keyboard.press("Escape");
  await expect(tdOf(page, "Projects")).toContainText("Reading list");
});

test("the relation's editor lists the linked pages first", async ({ page }) => {
  await everything(page);
  // Beside the linked page's chip, which opens that page.
  const box = (await cellOf(page, "Projects").boundingBox())!;
  await cellOf(page, "Projects").click({ position: { x: box.width - 6, y: box.height / 2 } });
  const editor = page.getByRole("dialog", { name: "Edit Projects" });
  await expect(editor.getByRole("option").first()).toContainText("Trip to Lisbon");
  await expect(editor.getByRole("option").first()).toHaveAttribute("aria-selected", "true");
});

test("the list shows every row's title, and its values at their own widths", async ({ page }) => {
  await everything(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "List", exact: true }).click();
  const title = page.locator(".db-list-row .row-title", { hasText: "Every value" });
  await expect(title).toBeVisible();
  expect((await title.boundingBox())!.width).toBeGreaterThan(60);
  for (const prop of await page.locator(".db-list-row .card-prop").all()) {
    const w = (await prop.boundingBox())?.width ?? 0;
    if (w) expect(w).toBeGreaterThan(14);
  }
});

test("on a board, a number reads from the left and a long text stops at three lines", async ({ page }) => {
  await everything(page);
  await page.getByRole("button", { name: "Add a view" }).click();
  await page.getByRole("menuitem", { name: "Board", exact: true }).click();
  const card = page.locator(".card", { hasText: "Every value" });
  await expect(card).toBeVisible();
  expect(await card.locator(".cell-text.number").evaluate((el) => getComputedStyle(el).textAlign)).not.toBe("right");
  const text = card.locator(".cell-text", { hasText: "Reads the week" });
  const lines = await text.evaluate((el) => Math.round(el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight)));
  expect(lines).toBeLessThanOrEqual(3);
});

test("on a phone, every view's tab is in sight", async ({ page }) => {
  await everything(page);
  for (const layout of ["Board", "List", "Gallery"]) {
    await page.getByRole("button", { name: "Add a view" }).click();
    await page.getByRole("menuitem", { name: layout, exact: true }).click();
  }
  await page.setViewportSize({ width: 375, height: 812 });
  for (const tab of await page.getByRole("tab").all()) {
    const b = (await tab.boundingBox())!;
    expect(b.x).toBeGreaterThanOrEqual(0);
    expect(b.x + b.width).toBeLessThanOrEqual(375);
  }
});

test("a long list in an editor scrolls, and leaves its search field its full height", async ({ page }) => {
  await everything(page);
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = ((await core.handle({ type: "listPages" })) as never as { pages: { id: string; title: string }[] }).pages;
    const id = (title: string) => pages.find((p) => p.title === title)!.id;
    const view = (await core.handle({ type: "queryView", database: id("Everything"), view: null, clock: { now: "2026-12-10T12:00", utcOffset: 0 } })) as never as {
      result: { groups: { rows: { id: string }[] }[] };
    };
    const row = view.result.groups[0]!.rows[0]!.id;
    const many = Array.from({ length: 40 }, (_, i) => i + 1);
    const set = (property: string, value: object) => core.handle({ type: "setCell", row, property, value } as never);
    await set("ppl", { type: "people", value: many.map((i) => ({ id: `p${i}@example.com`, name: `Person ${i}`, email: `p${i}@example.com` })) });
    await set("files", { type: "files", value: many.map((i) => ({ name: `plan-${i}.pdf`, url: `https://example.com/plan-${i}.pdf`, blob: null })) });
    for (const i of many) await core.handle({ type: "createRow", database: id("Projects"), title: `Project ${i}`, values: [], after: null } as never);
  });
  // Read again, by way of another page.
  await page.locator(".tree-row .tree-title", { hasText: /^Projects$/ }).click();
  await expect(page.locator(".db-table td", { hasText: "Project 40" })).toBeVisible();
  await page.locator(".tree-row .tree-title", { hasText: /^Everything$/ }).click();
  await expect(page.locator(".db-table td", { hasText: "Every value" })).toBeVisible();
  for (const [width, height] of [[1280, 820], [1280, 420], [390, 844]] as const) {
    await page.setViewportSize({ width, height });
    for (const name of ["People", "Projects", "Files"]) {
      const box = (await cellOf(page, name).boundingBox())!;
      await cellOf(page, name).click({ position: { x: box.width - 4, y: box.height / 2 } });
      const editor = page.getByRole("dialog", { name: `Edit ${name}` });
      const field = editor.locator("input.input");
      await expect(field).toBeVisible();
      // (`offsetHeight`: the popover opens scaled, which a bounding box would count.)
      const { height: got, control } = await field.evaluate((el: HTMLInputElement) => ({ height: el.offsetHeight, control: parseFloat(getComputedStyle(el).lineHeight) }));
      expect(got, `${name} at ${width}×${height}`).toBe(control);
      // The list gives way instead: it scrolls, and nothing runs out of the popover.
      const list = editor.locator(name === "People" ? ".people-body" : ".option-list");
      expect(await list.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);
      expect(await editor.evaluate((el) => el.scrollHeight - el.clientHeight)).toBeLessThanOrEqual(1);
      await page.keyboard.press("Escape");
      await expect(editor).toHaveCount(0);
    }
  }
});
