// SPDX-License-Identifier: AGPL-3.0-or-later

// Tables (editor/table.ts), typed, moved through and changed with a real keyboard, mouse and
// finger, and pasted as Markdown and HTML; and pasting into a block that keeps it what it is.

import { type Page, expect, test } from "@playwright/test";

import type { BlockKind } from "../src/core/types";
import { expectBlocks, openApp } from "./helpers";

const C = "\u001f";
const R = "\u001e";
const table = (rows: string[][]) => rows.map((r) => r.join(C)).join(R);
const kind = (headerRow = true, headerColumn = false): BlockKind => ({ type: "table", headerRow, headerColumn });
const paragraph: BlockKind = { type: "paragraph" };

async function paste(page: Page, data: Record<string, string>) {
  await page.locator(".editor").evaluate((el, d) => {
    const t = new DataTransfer();
    for (const [k, v] of Object.entries(d)) t.setData(k, v);
    // Firefox leaves the data out of a ClipboardEvent made by script (as in editor.spec.ts).
    const e = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(e, "clipboardData", { value: t });
    el.dispatchEvent(e);
  }, data);
}

async function newTable(page: Page) {
  await page.keyboard.type("/table");
  await expect(page.locator(".slash-menu [data-index]").first()).toContainText("Table");
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor .block-table")).toBeVisible();
}

test("a table from the slash menu is typed into with Tab, Enter and the arrows, and never breaks", async ({ page }) => {
  await openApp(page);
  await newTable(page);
  await page.keyboard.type("Key");
  await page.keyboard.press("Tab");
  await page.keyboard.type("For");
  await page.keyboard.press("Enter");
  await page.keyboard.type("**search**");
  // ← at a cell's start goes to the end of the one before. (By arrows: Home is no line start
  // in WebKit on a Mac.)
  for (let i = 0; i < "search".length + 1; i++) await page.keyboard.press("ArrowLeft");
  await page.keyboard.type("ALPHA_TOKEN");
  // ↑ goes to the cell above.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.type("s");
  // Backspace at a cell's start joins nothing; Shift-Enter is a line in the cell.
  await page.keyboard.press("ArrowDown");
  await expect.poll(() => page.evaluate(() => getSelection()!.anchorNode?.parentElement?.closest("td")?.textContent)).toBe("ALPHA_TOKEN");
  const first = page.locator(".editor .block-table tbody > tr").nth(1).locator("td").first();
  await first.click({ position: { x: 3, y: 10 } });
  await page.keyboard.press("Backspace");
  for (let i = 0; i < "ALPHA_TOKEN".length; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type("and Ask");
  // Tab in the last cell adds a row.
  await page.locator(".editor .block-table td").nth(8).click();
  await page.keyboard.press("Tab");
  await page.keyboard.type("BETA_TOKEN");
  await expectBlocks(page, [
    {
      kind: kind(),
      text: table([
        ["Keys", "For", ""],
        ["ALPHA_TOKEN\nand Ask", "search", ""],
        ["", "", ""],
        ["BETA_TOKEN", "", ""],
      ]),
    },
    { kind: paragraph, text: "" },
  ]);
  await expect(page.locator(".editor .block-table strong")).toHaveText("search");
  // ⌘Enter leaves the table for the line after it.
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.keyboard.type("after");
  await expectBlocks(page, [{ kind: kind() }, { kind: paragraph, text: "after" }]);
});

test("the row and column handles insert, move and delete, and set the headers", async ({ page }) => {
  await openApp(page);
  await newTable(page);
  await page.keyboard.type("a");
  await page.keyboard.press("Tab");
  await page.keyboard.type("b");
  const grid = page.locator(".editor .block-table");
  const cell = (r: number, c: number) => grid.locator("tbody > tr").nth(r).locator("td").nth(c);
  await cell(0, 1).hover();
  const colHandle = grid.locator(".tbl-col-handle");
  await expect(colHandle).toBeVisible();
  await colHandle.click();
  const menu = page.locator(".tbl-menu");
  await menu.getByRole("menuitem", { name: "Move left" }).click();
  await cell(1, 0).hover();
  await grid.locator(".tbl-row-handle").click();
  // The row is selected, as cells, while its menu is open.
  await expect(cell(1, 0)).toHaveClass(/cell-selected/);
  await expect(cell(1, 1)).toHaveClass(/cell-selected/);
  await menu.getByRole("menuitem", { name: "Delete row" }).click();
  await cell(0, 2).hover();
  await colHandle.click();
  await menu.getByRole("menuitemcheckbox", { name: "Header column" }).click();
  await grid.hover();
  await grid.locator(".tbl-add-col").click();
  await expectBlocks(page, [
    {
      kind: kind(true, true),
      text: table([
        ["b", "a", "", ""],
        ["", "", "", ""],
      ]),
    },
    { kind: paragraph, text: "" },
  ]);
  // The header row's cells look like headings.
  expect(await cell(0, 1).evaluate((el) => getComputedStyle(el).fontWeight)).toBe("600");
});

test("a pipe table pasted as text, or an HTML table, is a table; pasted in a cell it fills the cells", async ({ page }) => {
  await openApp(page);
  await paste(page, {
    "text/plain": "| Key | For |\n|---|---|\n| `ALPHA_TOKEN` | database URL |\n| `BETA_TOKEN` | search, through [docs](https://example.com) |",
  });
  await expectBlocks(page, [
    {
      kind: kind(),
      text: table([
        ["Key", "For"],
        ["ALPHA_TOKEN", "database URL"],
        ["BETA_TOKEN", "search, through docs"],
      ]),
    },
  ]);
  await expect(page.locator(".editor .block-table code").first()).toHaveText("ALPHA_TOKEN");
  await expect(page.locator(".editor .block-table a")).toHaveAttribute("href", "https://example.com");

  // From a sheet: an HTML table, two cells pasted into the second row's first.
  await page.locator(".editor .block-table tbody > tr").nth(1).locator("td").nth(0).click();
  await page.keyboard.press("ControlOrMeta+a");
  await paste(page, {
    "text/html": "<google-sheets-html-origin><table><tbody><tr><td>one</td><td>two</td><td>three</td></tr></tbody></table></google-sheets-html-origin>",
    "text/plain": "one\ttwo\tthree",
  });
  await expectBlocks(page, [
    {
      kind: kind(),
      text: table([
        ["Key", "For", ""],
        ["one", "two", "three"],
        ["BETA_TOKEN", "search, through docs", ""],
      ]),
    },
  ]);
});

test("a code block holding a pipe table turns into the table", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("```table");
  await page.keyboard.press("Enter");
  await page.keyboard.type("| a | b |");
  await page.keyboard.press("Enter");
  await page.keyboard.type("|---|---|");
  await page.keyboard.press("Enter");
  await page.keyboard.type("| c | d |");
  const block = page.locator(".editor pre.block-code");
  await block.hover();
  await block.getByRole("button", { name: "Turn into table" }).click();
  await expectBlocks(page, [{ kind: kind(), text: table([["a", "b"], ["c", "d"]]) }]);
});

test("pasting into an empty bullet, to-do or callout keeps it, and lines carry a list on", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("- ");
  await paste(page, { "text/html": "<p>milk</p><p>eggs</p>", "text/plain": "milk\neggs" });
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expectBlocks(page, [
    { kind: { type: "bulleted" }, text: "milk" },
    { kind: { type: "bulleted" }, text: "eggs" },
    { kind: paragraph, text: "" },
  ]);
  await page.keyboard.type("! ");
  await paste(page, { "text/html": "<p>Remember this</p>", "text/plain": "Remember this" });
  await expectBlocks(page, [
    { kind: { type: "bulleted" }, text: "milk" },
    { kind: { type: "bulleted" }, text: "eggs" },
    { kind: { type: "callout", icon: "💡" }, text: "Remember this" },
  ]);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 375, height: 800 }, hasTouch: true, isMobile: true });
  test.skip(({ browserName }) => browserName === "firefox", "Firefox in Playwright has no touch input");

  test("a wide table scrolls sideways instead of squeezing, and the handles are there to tap", async ({ page }) => {
    await openApp(page);
    await newTable(page);
    await page.keyboard.type("A long heading");
    const scroller = page.locator(".editor .tbl-scroll");
    // Three columns of at least 120px are wider than a phone's page.
    expect(await scroller.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
    const widths = await page.locator(".editor .block-table tbody > tr").first().locator("td").evaluateAll((tds) => tds.map((td) => td.getBoundingClientRect().width));
    expect(Math.min(...widths)).toBeGreaterThanOrEqual(120);
    // No hover on a touch screen: the cursor's cell has its handles, big enough for a finger.
    const handle = page.locator(".editor .tbl-row-handle");
    await expect(handle).toBeVisible();
    const box = (await handle.boundingBox())!;
    expect(box.height).toBeGreaterThanOrEqual(32);
    // Beside the table, on the screen.
    expect(box.x).toBeGreaterThanOrEqual(0);
    await handle.tap();
    await page.locator(".tbl-menu").getByRole("menuitem", { name: "Insert below" }).tap();
    await expect(page.locator(".editor .block-table tbody > tr")).toHaveCount(4);
    await page.locator(".editor .tbl-add-row").tap();
    await expect(page.locator(".editor .block-table tbody > tr")).toHaveCount(5);
    // The table's own handle, above its left edge on a phone (the margin is too narrow), on the
    // screen and clear of the first column's handle; its menu has the switches.
    const tableHandle = page.locator(".editor .tbl-table-handle");
    await expect(tableHandle).toBeVisible();
    const t = (await tableHandle.boundingBox())!;
    expect(t.x).toBeGreaterThanOrEqual(0);
    await page.locator(".editor .block-table td").first().tap();
    const col = (await page.locator(".editor .tbl-col-handle").boundingBox())!;
    expect(t.x + t.width).toBeLessThanOrEqual(col.x);
    await tableHandle.tap();
    await expect(page.getByRole("menuitemcheckbox", { name: "Fit to width" })).toBeVisible();
    await page.keyboard.press("Escape");
    // Scrolled sideways, the row's handle stays at the table's visible left edge, on the screen.
    await page.locator(".editor .block-table td").first().tap();
    await scroller.evaluate((el) => (el.scrollLeft = 150));
    await expect.poll(async () => (await handle.boundingBox())?.x ?? -1).toBeGreaterThanOrEqual(0);
  });
});
