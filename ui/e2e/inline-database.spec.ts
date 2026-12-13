// SPDX-License-Identifier: AGPL-3.0-or-later

// A database in a page looks as it does on its own page: every view, with a property of every
// kind. In a page it sits inside the editor, whose pre-wrap once came down into it and drew the
// spaces and line breaks between a cell's parts, making 1.8.2's rows and headers twice as tall.

import { type Page, expect, test } from "@playwright/test";

import { openApp, wasm } from "./helpers";

test.skip(wasm(), "made through the in-memory core");

async function slash(page: Page, query: string, choice: string): Promise<void> {
  await page.keyboard.type(`/${query}`);
  const menu = page.getByRole("listbox", { name: "Blocks" });
  await menu.getByRole("option", { name: choice, exact: true }).click();
  await expect(menu).toBeHidden();
}

/** A page "Host" with a database in it, a property of every kind and two rows filled in. */
async function inlineEverything(page: Page) {
  await openApp(page);
  await page.keyboard.type("Host");
  await page.keyboard.press("Enter");
  await slash(page, "database", "Database");
  await expect(page.locator(".block-database .db-inline-title")).toHaveText("Database");
  await page.evaluate(async () => {
    const core = window.drusiteMemoryCore!;
    const list = (await core.handle({ type: "listPages" } as never)) as never as { pages: { id: string; title: string; kind: unknown }[] };
    const db = list.pages.find((p) => p.title === "Database")!.id;
    const opts = (names: string[]) => names.map((name, i) => ({ id: `o${i}`, name, color: ["red", "blue", "green"][i % 3], group: null, position: i }));
    const status = [
      { id: "s0", name: "Not started", color: "default", group: "toDo", position: 0 },
      { id: "s1", name: "In progress", color: "blue", group: "inProgress", position: 1 },
    ];
    const props: [string, string, object, object[]][] = [
      ["text", "Text", { type: "text" }, []],
      ["num", "Number", { type: "number", format: "number" }, []],
      ["sel", "Select", { type: "select" }, opts(["Short", "Other"])],
      ["multi", "Tags", { type: "multiSelect" }, opts(["One", "Two"])],
      ["stat", "Stage", { type: "status" }, status],
      ["date", "When", { type: "date" }, []],
      ["ppl", "People", { type: "people" }, []],
      ["files", "Files", { type: "files" }, []],
      ["check", "Done", { type: "checkbox" }, []],
      ["url", "Link", { type: "url" }, []],
      ["mail", "Email", { type: "email" }, []],
      ["tel", "Phone", { type: "phone" }, []],
      ["ct", "Created time", { type: "createdTime" }, []],
      ["cb", "Created by", { type: "createdBy" }, []],
      ["et", "Last edited time", { type: "editedTime" }, []],
      ["eb", "Last edited by", { type: "editedBy" }, []],
    ];
    let position = 10;
    for (const [id, name, kind, options] of props)
      await core.handle({ type: "putProperty", database: db, property: { id, name, kind, options, position: position++, description: null } as never, twinName: null });
    const v = (property: string, value: object) => ({ property, value });
    for (const title of ["Document Dillema", "RSS Dilemma!"])
      await core.handle({
        type: "createRow",
        database: db,
        title,
        after: null,
        values: [
          v("text", { type: "text", value: "Short" }),
          v("num", { type: "number", value: 42 }),
          v("sel", { type: "select", value: "o0" }),
          v("multi", { type: "multiSelect", value: ["o0", "o1"] }),
          v("stat", { type: "status", value: "s1" }),
          v("date", { type: "date", value: { start: "2026-12-09", end: null } }),
          v("ppl", { type: "people", value: [{ id: "ada@example.com", name: "Ada", email: "ada@example.com" }] }),
          v("files", { type: "files", value: [{ name: "plan.pdf", url: "https://example.com/plan.pdf", blob: null }] }),
          v("check", { type: "checkbox", value: true }),
          v("url", { type: "url", value: "https://example.com" }),
          v("mail", { type: "email", value: "ada@example.com" }),
          v("tel", { type: "phone", value: "+1 555 0100" }),
        ],
      } as never);
  });
  await expect(page.locator(".block-database td", { hasText: "RSS Dilemma!" })).toBeVisible();
}

/** The height of everything that makes up a view's rows, headers and cards, in order. */
async function heights(page: Page, within: string): Promise<Record<string, number[]>> {
  return page.evaluate((within) => {
    const root = document.querySelector(within)!;
    const out: Record<string, number[]> = {};
    for (const sel of ["thead th", "tbody tr", "tbody td", ".board-col-head", ".board-col .card", ".card-prop", ".db-list-row", ".gallery-card", ".cal-card", ".db-tab", ".db-tools"])
      out[sel] = [...root.querySelectorAll(sel)].map((e) => Math.round(e.getBoundingClientRect().height));
    return out;
  }, within);
}

const LAYOUTS = ["Board", "List", "Gallery", "Calendar"];

test("each view of a database in a page is laid out as on its own page", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  await inlineEverything(page);
  const inline = page.locator(".database.inline");
  // Every kind of view, added from the database in the page.
  for (const name of LAYOUTS) {
    await inline.getByRole("button", { name: "Add a view" }).click();
    await page.getByRole("menu", { name: "New view" }).getByRole("menuitem", { name, exact: true }).click();
  }
  const views = ["Table", ...LAYOUTS];
  const seen: Record<string, Record<string, number[]>> = {};
  for (const name of views) {
    await inline.getByRole("tab", { name: new RegExp(`^${name}`) }).first().click();
    await page.waitForTimeout(150);
    seen[name] = await heights(page, ".database.inline");
  }
  // No text in the database is laid out as the editor lays out its own (pre-wrap).
  expect(await inline.evaluate((e) => [...e.querySelectorAll("*")].filter((x) => getComputedStyle(x).whiteSpace === "pre-wrap" && !x.matches("textarea, input")).length)).toBe(0);

  await inline.getByRole("button", { name: "Open as full page" }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Database");
  const full = page.locator(".database:not(.inline)");
  for (const name of views) {
    await full.getByRole("tab", { name: new RegExp(`^${name}`) }).first().click();
    await page.waitForTimeout(150);
    const there = await heights(page, ".database:not(.inline)");
    for (const [sel, list] of Object.entries(seen[name]!)) {
      expect(list.length, `${name}: ${sel}`).toBe(there[sel]!.length);
      list.forEach((h, i) => expect(Math.abs(h - there[sel]![i]!), `${name}: ${sel} #${i} is ${h} in the page, ${there[sel]![i]} on its own`).toBeLessThanOrEqual(1));
    }
  }
  // And a table row is one line high, as Notion's.
  expect(Math.max(...seen.Table!["tbody tr"]!)).toBeLessThanOrEqual(40);
  expect(Math.max(...seen.Table!["thead th"]!)).toBeLessThanOrEqual(40);
});
