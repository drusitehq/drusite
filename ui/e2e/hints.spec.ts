// SPDX-License-Identifier: AGPL-3.0-or-later

// Every button that's only an icon says what it does when the pointer rests on it, as in Notion:
// a small dark hint, with its shortcut when it has one. Cells' Copy says "Copy to clipboard",
// then "Copied".

import { type Locator, type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, createFromSidebar } from "./helpers";

const hintBox = (page: Page) => page.getByRole("tooltip");

/** The visible buttons on the page that are only an icon (no word of their own). */
async function iconButtons(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    // The last screen's marks go: the sidebar's buttons stay from one screen to the next.
    for (const e of document.querySelectorAll("[data-hint-audit]")) e.removeAttribute("data-hint-audit");
    const out: string[] = [];
    let n = 0;
    for (const b of document.querySelectorAll<HTMLElement>('button, [role="button"]')) {
      const r = b.getBoundingClientRect();
      const style = getComputedStyle(b);
      if (!r.width || !r.height || style.visibility === "hidden" || Number(style.opacity) === 0) continue;
      // A cell is a value to edit, not a control: Notion gives it no hint either.
      if (b.closest("[data-no-hint]")) continue;
      // A switch is named by the words beside it, as Notion's toggles are.
      if (b.getAttribute("role") === "switch") continue;
      // A button whose popup is open shows it, not a hint about it.
      if (b.getAttribute("aria-expanded") === "true" && b.hasAttribute("aria-haspopup")) continue;
      if (r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth) continue;
      // What's on top at its middle is it (or inside it): not a button under a popover.
      const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (!top || !b.contains(top)) continue;
      const text = (b.innerText ?? "").replace(/\s+/g, "");
      if (text && /[\p{L}\p{N}]{2}/u.test(text)) continue;
      b.dataset.hintAudit = String(n++);
      out.push(b.getAttribute("aria-label") ?? b.outerHTML.slice(0, 80));
    }
    return out;
  });
}

/**
 * What's wrong with the hint showing for `button`, if anything: words outside its box, a line
 * more than its label has (too long a label, wrapped), off the screen, or not beside its button
 * (centred over it, unless held in from the window's edge).
 */
async function misfit(page: Page, button: Locator): Promise<string | null> {
  const box = await button.boundingBox();
  return hintBox(page).evaluate((tip, b) => {
    const r = tip.getBoundingClientRect();
    const label = tip.firstChild?.textContent ?? "";
    const line = parseFloat(getComputedStyle(tip).lineHeight);
    const pad = parseFloat(getComputedStyle(tip).paddingTop) + parseFloat(getComputedStyle(tip).paddingBottom);
    if (tip.scrollWidth > tip.clientWidth + 1 || tip.scrollHeight > tip.clientHeight + 1) return "words outside its box";
    if (Math.round((r.height - pad) / line) > label.split("\n").length) return "wraps: too long a label";
    if (r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) return "off the screen";
    if (!b) return null;
    const beside = Math.abs(r.bottom + 6 - b.y) <= 2 || Math.abs(b.y + b.height + 6 - r.top) <= 2;
    const held = r.left <= 5 || r.right >= innerWidth - 5;
    if (!beside || (!held && Math.abs(r.left + r.width / 2 - (b.x + b.width / 2)) > 1)) return "not at its button";
    return null;
  }, box);
}

/** Rests the pointer on each icon button, and says which showed no hint, or one that doesn't fit. */
async function withoutHints(page: Page): Promise<string[]> {
  const names = await iconButtons(page);
  expect(names.length).toBeGreaterThan(0);
  const missing: string[] = [];
  for (let i = 0; i < names.length; i++) {
    const b = page.locator(`[data-hint-audit="${i}"]`);
    if (!(await b.isVisible())) continue;
    await b.hover();
    try {
      await expect(hintBox(page)).toBeVisible({ timeout: 1500 });
      await expect(hintBox(page)).not.toHaveText("");
    } catch {
      missing.push(names[i]!);
      continue;
    }
    const wrong = await misfit(page, b);
    if (wrong) missing.push(`${names[i]!} (${wrong})`);
  }
  // Off everything, ready for the next screen.
  await page.mouse.move(1, 1);
  return missing;
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await openApp(page);
});

test("every icon-only button has a hint: the sidebar, the top bar and a page, its blocks' handles", async ({ page }) => {
  await page.keyboard.type("A page");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Some text");
  await page.locator(".editor .block").first().hover();
  expect(await withoutHints(page)).toEqual([]);
});

test("every icon-only button has a hint: each section of Settings", async ({ page }) => {
  const sheet = await openSettings(page, "General");
  const sections = sheet.getByRole("navigation", { name: "Settings sections" }).getByRole("button");
  const missing: string[] = [];
  for (const name of await sections.allInnerTexts()) {
    await sections.filter({ hasText: name.trim() }).first().click();
    for (const m of await withoutHints(page)) missing.push(`${name.trim()}: ${m}`);
  }
  expect(missing).toEqual([]);
});

test("every icon-only button has a hint: Ask", async ({ page }) => {
  await page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: /^Ask/ }).click();
  await expect(page.getByRole("textbox").last()).toBeVisible();
  expect(await withoutHints(page)).toEqual([]);
});

test("every icon-only button has a hint: a database, its views and a row's cells", async ({ page }) => {
  await createFromSidebar(page, "Task board");
  await expect(page.locator(".database")).toBeVisible();
  // A row's own page, with its properties.
  await page.locator(".db-new").click();
  await expect(page.getByRole("list", { name: "Properties" })).toBeVisible();
  await page.getByLabel("Page title").fill("Water the plants");
  const missing = (await withoutHints(page)).map((m) => `row page: ${m}`);
  await page.locator(".tree-row .tree-title", { hasText: /^Tasks$/ }).click();
  // The board.
  await expect(page.locator(".board-col .card").first()).toBeVisible();
  await page.locator(".board-col .card").first().hover();
  missing.push(...(await withoutHints(page)).map((m) => `board: ${m}`));
  // The table, a row under the pointer.
  await page.locator(".db-tab", { hasText: /^All tasks/ }).click();
  await page.locator(".db-table tbody tr").first().hover();
  missing.push(...(await withoutHints(page)).map((m) => `table: ${m}`));
  // Its panels: view settings, filter and sort; and a date's editor.
  for (const name of ["View settings", "Filter", "Sort"]) {
    await page.locator(".database").getByRole("button", { name, exact: true }).click();
    missing.push(...(await withoutHints(page)).map((m) => `${name}: ${m}`));
    await page.keyboard.press("Escape");
  }
  const due = page.locator(".db-table tbody tr").first().locator("td").nth(4);
  await due.click();
  missing.push(...(await withoutHints(page)).map((m) => `date editor: ${m}`));
  await page.keyboard.press("Escape");
  expect(missing).toEqual([]);
});

test("every icon-only button has a hint: a database inside a page, and its cells", async ({ page }) => {
  await page.keyboard.type("Thoughts!");
  await page.keyboard.press("Enter");
  await page.keyboard.type("/database");
  const menu = page.getByRole("listbox", { name: "Blocks" });
  await menu.getByRole("option", { name: "Database", exact: true }).click();
  const inline = page.locator(".database.inline");
  await expect(inline).toBeVisible();
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const list = (await core.handle({ type: "listPages" } as never)) as never as { pages: { id: string; title: string }[] };
    const db = list.pages.find((p) => p.title === "Database")!.id;
    await core.handle({ type: "putProperty", database: db, property: { id: "url", name: "URL", kind: { type: "url" }, options: [], position: 5, description: null } as never, twinName: null });
    await core.handle({ type: "createRow", database: db, title: "RSS Dilemma!", after: null, values: [{ property: "url", value: { type: "url", value: "https://google.com" } }] } as never);
  });
  await expect(inline.getByText("RSS Dilemma!")).toBeVisible();
  await inline.locator("td", { hasText: "google.com" }).hover();
  expect(await withoutHints(page)).toEqual([]);
  await inline.getByRole("button", { name: "Filter", exact: true }).hover();
  await expect(hintBox(page)).toHaveText("Filter");
});

test("every icon-only button has a hint: a canvas, with its tools' keys", async ({ page }) => {
  await createFromSidebar(page, "Canvas");
  await expect(page.locator(".canvas-board")).toBeVisible();
  expect(await withoutHints(page)).toEqual([]);
  await page.getByRole("button", { name: "Rectangle", exact: true }).hover();
  await expect(hintBox(page)).toHaveText("RectangleR");
  await expect(page.getByRole("button", { name: "Rectangle", exact: true })).not.toHaveAttribute("title");
});

test("a cell's Copy says Copy to clipboard, then Copied; Edit says Edit", async ({ page, context, browserName }) => {
  if (browserName === "chromium") await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const made = (await core.handle({ type: "createDatabase", parent: null, title: "Links", inline: false, template: "empty", placed: true })) as never as { page: { id: string } };
    const db = made.page.id;
    await core.handle({ type: "putProperty", database: db, property: { id: "url", name: "URL", kind: { type: "url" }, options: [], position: 5, description: null } as never, twinName: null });
    await core.handle({ type: "createRow", database: db, title: "Search", after: null, values: [{ property: "url", value: { type: "url", value: "https://google.com" } }] } as never);
  });
  await page.locator(".tree-row .tree-title", { hasText: /^Links$/ }).click();
  const cell = page.locator(".db-table td", { hasText: "google.com" });
  await cell.hover();
  const copy = cell.getByRole("button", { name: "Copy URL" });
  await copy.hover();
  await expect(hintBox(page)).toHaveText("Copy to clipboard");
  await expect(copy).not.toHaveAttribute("title");
  await copy.click();
  await expect(hintBox(page)).toHaveText("Copied");
  await cell.getByRole("button", { name: "Edit URL" }).hover();
  await expect(hintBox(page)).toHaveText("Edit");
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });
  test.skip(({ browserName }) => browserName !== "chromium", "touch screens are Chromium's to emulate");

  test("a tap shows no hint", async ({ page }) => {
    const more = page.getByRole("button", { name: "Page actions" });
    await more.tap();
    await expect(hintBox(page)).toHaveCount(0);
  });
});
