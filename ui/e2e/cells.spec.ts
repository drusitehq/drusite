// SPDX-License-Identifier: AGPL-3.0-or-later

// Working with a database row's values (DRU-12), as in Notion: a long value is cut off at its
// column's edge (or wraps, where the column wraps) instead of widening the column; a cell's editor
// opens over the cell, wherever the table is scrolled, and shows all of what's typed; columns are
// resized by dragging their edge; a link in a cell opens, and its Edit button edits it; Copy
// copies a value; a file is uploaded to a files cell. And a page's table resizes its columns too.
// An address typed without its scheme is still a link; text that isn't one is refused.

import { type FileChooser, type Page, expect, test } from "@playwright/test";

import { openApp } from "./helpers";

/** What Playwright takes as a file's bytes (a Node Buffer; the UI's types don't include Node's). */
type Bytes = Extract<Parameters<FileChooser["setFiles"]>[0], { buffer: unknown }>["buffer"];
const NodeBuffer = (globalThis as unknown as { Buffer: { from(s: string): Bytes } }).Buffer;

const LONG =
  "Reads the week's entries and answers them instead of summarising: what it noticed across days and weeks, suggestions to lift me up or keep me going, open to-dos, and calendar reminders for anything time-sensitive.";

/** A task board's table view, with a row and a text, a URL and a files property. */
async function table(page: Page) {
  await openApp(page);
  await page.getByRole("button", { name: "New task board" }).click();
  await expect(page.getByRole("tab", { name: "Board" })).toHaveAttribute("aria-selected", "true");
  // Its properties and a row, through the core (the forms have tests of their own).
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = await core.handle({ type: "listPages" });
    if (pages.type !== "pages") throw new Error("no pages");
    const db = pages.pages.find((p) => p.kind === "database")!.id;
    const add = (id: string, name: string, kind: object, position: number) =>
      core.handle({ type: "putProperty", database: db, property: { id, name, kind, options: [], position, description: null } as never, twinName: null });
    await add("does", "Does", { type: "text" }, 10);
    await add("site", "Site", { type: "url" }, 11);
    await add("notes", "Notes", { type: "text" }, 12);
    await add("files", "Files", { type: "files" }, 13);
    await core.handle({ type: "createRow", database: db, title: "Weekly review", values: [], after: null } as never);
  });
  await page.getByRole("tab", { name: "All tasks" }).click();
  await expect(page.locator(".db-table")).toBeVisible();
  // Every property shows in the table view.
  for (const name of ["Does", "Site", "Notes", "Files"]) {
    if (await page.locator(".db-table th", { hasText: name }).count()) continue;
    await page.getByRole("button", { name: "View settings" }).click();
    await page.getByRole("dialog", { name: "View settings" }).getByRole("button", { name: /^Properties/ }).click();
    await page.getByRole("dialog", { name: "View settings" }).getByRole("button", { name: `Show ${name}` }).click();
    await page.keyboard.press("Escape");
  }
  await expect(page.locator(".db-table th", { hasText: "Files" })).toBeVisible();
}

const cell = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name}: `) }).first();

async function setText(page: Page, name: string, text: string) {
  await cell(page, name).click();
  const field = page.getByRole("dialog", { name: `Edit ${name}` }).getByLabel(name);
  await expect(field).toBeFocused();
  await field.fill(text);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog", { name: `Edit ${name}` })).toHaveCount(0);
}

test("a long value is cut off at its column's edge, and the column keeps its width", async ({ page }) => {
  await table(page);
  const th = page.locator(".db-table th", { hasText: "Does" });
  const before = (await th.boundingBox())!.width;
  await setText(page, "Does", LONG);
  await expect(page.locator(".db-table td", { hasText: "Reads the week" })).toBeVisible();
  // The column is as wide as it was (Notion's 200px), not as wide as the text.
  expect(Math.round((await th.boundingBox())!.width)).toBe(Math.round(before));
  const td = page.locator(".db-table td", { hasText: "Reads the week" });
  expect(Math.round((await td.boundingBox())!.width)).toBe(Math.round(before));
  // One line, cut off with an ellipsis.
  const text = td.locator(".cell-text");
  expect(await text.evaluate((el) => getComputedStyle(el).textOverflow)).toBe("ellipsis");
  expect(await text.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
});

test("a cell's editor opens over the cell however far the table is scrolled, and shows all its text", async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 800 });
  await table(page);
  await setText(page, "Does", LONG);
  await setText(page, "Notes", LONG);
  // Scrolled sideways, as far as it goes.
  const scroller = page.locator(".table-scroll");
  await scroller.evaluate((el) => (el.scrollLeft = el.scrollWidth));
  const scrolled = await scroller.evaluate((el) => el.scrollLeft);
  expect(scrolled).toBeGreaterThan(0);

  const notes = cell(page, "Notes");
  const box = (await notes.boundingBox())!;
  await notes.click();
  const editor = page.getByRole("dialog", { name: "Edit Notes" });
  await expect(editor).toBeVisible();
  const at = (await editor.boundingBox())!;
  const now = (await notes.boundingBox())!;
  // Over the cell: its top-left corner on the cell's (as it is now, brought into view if it had
  // to be), not shifted by how far the table was scrolled.
  expect(Math.abs(at.x - now.x)).toBeLessThanOrEqual(2);
  expect(Math.abs(at.y - now.y)).toBeLessThanOrEqual(2);
  expect(at.width).toBeGreaterThanOrEqual(now.width - 1);
  expect(Math.abs(now.x - box.x)).toBeLessThan(now.width + 300);
  // All of its text shows, on several lines, without scrolling the field.
  const field = editor.getByLabel("Notes");
  await expect(field).toHaveValue(LONG);
  // (Once the editor has its width: the field fits its text again a frame after it's placed.)
  const measure = () => field.evaluate((el) => ({ scroll: el.scrollHeight, client: el.clientHeight, line: parseFloat(getComputedStyle(el).lineHeight) }));
  await expect.poll(async () => (await measure()).scroll - (await measure()).client).toBeLessThanOrEqual(2);
  const sizes = await measure();
  expect(sizes.client).toBeGreaterThan(sizes.line * 2);
  // Typing grows it; Escape keeps what was typed, as Notion does.
  await field.press("End");
  await page.keyboard.type(" And one more thing.");
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  await expect(page.locator(".db-table td", { hasText: "one more thing" })).toHaveCount(1);

  // The editor follows its cell as the table scrolls under it. The cell starts well inside the
  // table, so a scroll moves it rather than leaving it held at the table's edge.
  const inside = async () => {
    const c = (await cell(page, "Does").boundingBox())!;
    const t = (await scroller.boundingBox())!;
    await scroller.evaluate((el, by) => (el.scrollLeft += by), c.x - t.x - 120);
  };
  await inside();
  await cell(page, "Does").click();
  const does = page.getByRole("dialog", { name: "Edit Does" });
  await expect(does).toBeVisible();
  // (A long value's editor is wider than its cell, and may sit left of it to stay in the
  // window: it's how far it moves that says it follows.)
  const first = (await does.boundingBox())!.x;
  const cellFirst = (await cell(page, "Does").boundingBox())!.x;
  // Scrolled on, so the cell moves left, away from the window's edge.
  await scroller.evaluate((el) => (el.scrollLeft += 60));
  await expect.poll(async () => Math.round((await does.boundingBox())!.x)).not.toBe(Math.round(first));
  const moved = (await cell(page, "Does").boundingBox())!.x - cellFirst;
  expect(moved).toBeLessThan(-30);
  await expect.poll(async () => Math.abs((await does.boundingBox())!.x - first - moved)).toBeLessThanOrEqual(2);
  await page.keyboard.press("Escape");
});

test("a column is resized by dragging its edge, and keeps its width", async ({ page }) => {
  await table(page);
  const th = page.locator(".db-table th", { hasText: "Does" });
  const before = (await th.boundingBox())!;
  const edge = th.getByRole("separator", { name: "Resize Does" });
  await th.scrollIntoViewIfNeeded();
  const e = (await edge.boundingBox())!;
  await page.mouse.move(e.x + e.width / 2, e.y + e.height / 2);
  await page.mouse.down();
  for (let i = 1; i <= 6; i++) await page.mouse.move(e.x + e.width / 2 + i * 20, e.y + e.height / 2);
  await page.mouse.up();
  await expect.poll(async () => Math.round((await th.boundingBox())!.width)).toBe(Math.round(before.width + 120));
  // It's the view's: there after the view is shown again.
  await page.getByRole("tab", { name: "Board" }).click();
  await page.getByRole("tab", { name: "All tasks" }).click();
  await expect.poll(async () => Math.round((await page.locator(".db-table th", { hasText: "Does" }).boundingBox())!.width)).toBe(Math.round(before.width + 120));
  // The keyboard's way: Left narrows it.
  await page.locator(".db-table th", { hasText: "Does" }).getByRole("separator").focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(async () => Math.round((await page.locator(".db-table th", { hasText: "Does" }).boundingBox())!.width)).toBe(Math.round(before.width + 110));
});

test("Wrap content, in a column's menu, wraps that column's cells once it's saved", async ({ page }) => {
  await table(page);
  await setText(page, "Does", LONG);
  const td = page.locator(".db-table td", { hasText: "Reads the week" });
  const short = (await td.boundingBox())!.height;
  await page.locator(".db-table th", { hasText: "Does" }).getByRole("button").first().click();
  const form = page.getByRole("dialog", { name: "Edit Does" });
  await form.getByRole("switch", { name: "Wrap content" }).click();
  // It waits for Save with the rest of the form, so Cancel gives it up too.
  await expect(td).not.toHaveClass(/wrap/);
  await form.getByRole("button", { name: "Save" }).click();
  await expect(form).toHaveCount(0);
  await expect(td).toHaveClass(/wrap/);
  await expect.poll(async () => (await td.boundingBox())!.height).toBeGreaterThan(short * 2);
  // Only that column.
  await expect(page.locator(".db-table td.wrap")).toHaveCount(1);
  // Switched and given up, it stays as it was.
  await page.locator(".db-table th", { hasText: "Does" }).getByRole("button").first().click();
  await form.getByRole("switch", { name: "Wrap content" }).click();
  await form.getByRole("button", { name: "Cancel" }).click();
  await expect(td).toHaveClass(/wrap/);
});

test("a link in a cell opens; Edit edits it; Copy copies a value", async ({ page }) => {
  await table(page);
  await setText(page, "Site", "https://example.com/garden");
  const link = page.locator(".db-table td a.cell-link", { hasText: "example.com/garden" });
  await expect(link).toBeVisible();
  // Its click opens it (in a browser, a new tab: here, caught), and doesn't start an edit.
  await page.evaluate(() => {
    (window as unknown as { opened: string[] }).opened = [];
    window.open = ((url: string) => {
      (window as unknown as { opened: string[] }).opened.push(url);
      return null;
    }) as typeof window.open;
  });
  await link.click();
  expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toEqual(["https://example.com/garden"]);
  await expect(page.getByRole("dialog", { name: "Edit Site" })).toHaveCount(0);
  // Edit, on hover, edits it.
  const td = page.locator(".db-table td", { has: page.locator("a.cell-link") });
  await td.hover();
  await td.getByRole("button", { name: "Edit Site" }).click();
  const field = page.getByRole("dialog", { name: "Edit Site" }).getByLabel("Site");
  await expect(field).toHaveValue("https://example.com/garden");
  await field.fill("https://example.com/orchard");
  await page.keyboard.press("Enter");
  await expect(page.locator(".db-table td a.cell-link", { hasText: "example.com/orchard" })).toBeVisible();
  // Copy, on hover, copies it.
  await page.evaluate(() => {
    (window as unknown as { copied: string[] }).copied = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (s: string) => void (window as unknown as { copied: string[] }).copied.push(s) },
    });
  });
  await td.hover();
  await td.getByRole("button", { name: "Copy Site" }).click();
  expect(await page.evaluate(() => (window as unknown as { copied: string[] }).copied)).toEqual(["https://example.com/orchard"]);
  await expect(td.getByRole("button", { name: "Copied" })).toBeVisible();
});

test("an address typed without its scheme is a link that opens; what isn't an address is refused", async ({ page }) => {
  await table(page);
  await setText(page, "Site", "example.com/garden");
  // Kept with its scheme: the link once showed, and went nowhere.
  const link = page.locator(".db-table td a.cell-link", { hasText: "example.com/garden" });
  await expect(link).toHaveAttribute("href", "https://example.com/garden");
  // Not an address: said under the field, and the cell keeps what it had.
  const td = page.locator(".db-table td", { has: page.locator("a.cell-link") });
  await td.hover();
  await td.getByRole("button", { name: "Edit Site" }).click();
  const editor = page.getByRole("dialog", { name: "Edit Site" });
  await editor.getByLabel("Site").fill("see Sam");
  await page.keyboard.press("Enter");
  await expect(editor.getByRole("alert")).toHaveText("Type a web address, like example.com.");
  await expect(editor.getByLabel("Site")).toHaveAttribute("aria-invalid", "true");
  // Leaving once more gives it up.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  await expect(link).toHaveAttribute("href", "https://example.com/garden");
});

test("an IP address is a link; an address of another kind is kept as text", async ({ page }) => {
  await table(page);
  // Once refused: the last part of the host is one character.
  await setText(page, "Site", "192.168.1.1");
  await expect(page.locator(".db-table td a.cell-link", { hasText: "192.168.1.1" })).toHaveAttribute("href", "https://192.168.1.1");
  // A click on the link would follow it: the cell's Edit button opens the editor.
  const td = page.locator(".db-table td", { has: page.locator("a.cell-link") });
  await td.hover();
  await td.getByRole("button", { name: "Edit Site" }).click();
  const editor = page.getByRole("dialog", { name: "Edit Site" });
  await editor.getByLabel("Site").fill("obsidian://open?vault=Notes");
  await page.keyboard.press("Enter");
  await expect(editor).toHaveCount(0);
  // Drusite doesn't open it, so it's no link; it's what was typed all the same.
  await expect(page.locator(".db-table td", { hasText: "obsidian://open?vault=Notes" })).toHaveCount(1);
  await expect(page.locator(".db-table td a.cell-link")).toHaveCount(0);
});

test("a file is uploaded to a files cell", async ({ page }) => {
  await table(page);
  await cell(page, "Files").click();
  const editor = page.getByRole("dialog", { name: "Edit Files" });
  await editor.locator("input[type=file]").setInputFiles({ name: "plan.txt", mimeType: "text/plain", buffer: NodeBuffer.from("beans, then peas") });
  await expect(editor.locator("a.cell-link", { hasText: "plan.txt" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".db-table td", { hasText: "plan.txt" })).toBeVisible();
});

test("on a phone, a text cell's editor is a sheet that shows all of its text", async ({ page }) => {
  await table(page);
  await setText(page, "Does", LONG);
  await page.setViewportSize({ width: 390, height: 844 });
  await cell(page, "Does").click();
  const editor = page.getByRole("dialog", { name: "Edit Does" });
  await expect(editor).toHaveClass(/db-sheet/);
  const field = editor.getByLabel("Does");
  await expect(field).toHaveValue(LONG);
  const sizes = await field.evaluate((el) => ({ scroll: el.scrollHeight, client: el.clientHeight }));
  expect(sizes.scroll).toBeLessThanOrEqual(sizes.client + 2);
});

test("a page's table: a column is resized by dragging its edge, and keeps its width", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("/table");
  await expect(page.locator(".slash-menu [data-index]").first()).toContainText("Table");
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor .block-table")).toBeVisible();
  await page.keyboard.type("Crop");
  const first = page.locator(".editor .tbl-grid tr").first().locator("td").first();
  const before = (await first.boundingBox())!;
  await page.locator(".editor .block-table").hover();
  const edge = page.locator(".editor .tbl-resize").first();
  await expect(edge).toBeAttached();
  const e = (await edge.boundingBox())!;
  await page.mouse.move(e.x + e.width / 2, e.y + 10);
  await page.mouse.down();
  for (let i = 1; i <= 5; i++) await page.mouse.move(e.x + e.width / 2 + i * 20, e.y + 10);
  await page.mouse.up();
  await expect.poll(async () => Math.round((await first.boundingBox())!.width)).toBe(Math.round(before.width + 100));
  // The table holds the widths, so they're there wherever it's shown.
  const kind = JSON.parse((await page.locator(".editor .block-table").getAttribute("data-kind"))!) as { widths?: number[] };
  expect(kind.widths?.[0]).toBe(Math.round(before.width + 100));
  // A column added before it keeps it with its column.
  await first.click();
  await page.locator(".editor .tbl-col-handle").click();
  await page.getByRole("menuitem", { name: /Insert left/ }).click();
  await expect
    .poll(async () => (JSON.parse((await page.locator(".editor .block-table").getAttribute("data-kind"))!) as { widths?: number[] }).widths)
    .toEqual(expect.arrayContaining([Math.round(before.width + 100)]));
  const widths = (JSON.parse((await page.locator(".editor .block-table").getAttribute("data-kind"))!) as { widths: number[] }).widths;
  expect(widths[0]).toBe(0);
  expect(widths[1]).toBe(Math.round(before.width + 100));
});

test("a long value wraps on a board's card, and the column keeps its width", async ({ page }) => {
  await table(page);
  await setText(page, "Does", LONG);
  await page.getByRole("tab", { name: "Board" }).click();
  const col = page.locator(".board-col").first();
  const card = col.locator(".card", { hasText: "Weekly review" });
  await expect(card).toContainText("Reads the week");
  expect(Math.round((await col.boundingBox())!.width)).toBe(260);
  expect((await card.boundingBox())!.height).toBeGreaterThan(100);
});
