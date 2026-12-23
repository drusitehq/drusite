// SPDX-License-Identifier: AGPL-3.0-or-later

// A day of the journal that another device wrote in too: an entry that arrives while the day is open
// and empty, two entries for one day made one, and a page that comes back because it was written in
// while another device deleted it.

import { type Page, expect, test } from "@playwright/test";

import { today } from "../src/journal/dates";
import { openApp } from "./helpers";

/** Makes the entry for `date` in the core, as another device's would come in, and writes in it. */
function write(page: Page, date: string, text: string): Promise<string> {
  return page.evaluate(
    async ([date, text]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const r = await core.handle({ type: "openJournalDay", date: date! });
      if (r.type !== "journalDay") throw new Error(r.type);
      const opened = await core.handle({ type: "openPage", page: r.page.id });
      if (opened.type !== "opened") throw new Error(opened.type);
      await core.handle({ type: "edit", page: r.page.id, edits: [{ type: "insertText", block: opened.view.blocks[0]!.id, pos: 0, text: text! }] });
      await core.handle({ type: "closePage", page: r.page.id });
      return r.page.id;
    },
    [date, text] as const,
  );
}

/** Gives an entry another day. */
function move(page: Page, entry: string, date: string): Promise<void> {
  return page.evaluate(
    async ([entry, date]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      await core.handle({ type: "setProperty", page: entry!, name: "Date", value: { type: "date", value: date! } });
    },
    [entry, date] as const,
  );
}

const openToday = (page: Page) => page.getByRole("button", { name: "Today", exact: true }).click();

test("a day open and empty shows the entry another device made for it", async ({ page }) => {
  await openApp(page);
  // Written in under another day, so it comes in as today's with its text, as it does from sync.
  const entry = await write(page, "2026-01-02", "Rain all morning.");
  await openToday(page);
  await expect(page.locator(".page.journal-page")).toBeVisible();
  await expect(page.locator(".editor .block").first()).toHaveText("");
  await move(page, entry, today());
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  // And it's the entry that's written in now.
  await page.locator(".editor .block").first().click();
  await page.keyboard.press("End");
  await page.keyboard.type(" Sun later.");
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning. Sun later.");
});

test("two entries for one day are brought together", async ({ page }) => {
  await openApp(page);
  const first = await write(page, today(), "Rain all morning.");
  const second = await write(page, "2026-01-02", "Dinner with Sam.");
  await openToday(page);
  const strip = page.locator(".same-day");
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  await expect(strip).toHaveCount(0);
  await move(page, second, today());
  await expect(strip).toContainText("There's another entry for this day.");
  await strip.getByRole("button", { name: "Open it" }).click();
  await expect(page.locator(".editor .block").first()).toHaveText(/Dinner with Sam\.|Rain all morning\./);
  await strip.getByRole("button", { name: "Bring them together" }).click();
  await expect(strip).toHaveCount(0);
  await expect(page.getByText("They're one entry now.")).toBeVisible();
  const blocks = page.locator(".editor .block");
  await expect(blocks).toHaveCount(2);
  expect((await blocks.allTextContents()).map((t) => t.trim()).sort()).toEqual(["Dinner with Sam.", "Rain all morning."]);
  // The other one is in the trash, and Today shows this one.
  const trashed = await page.evaluate(async () => {
    const r = await (window.drusiteMemoryCore ?? window.drusiteWebCore)!.handle({ type: "trash" });
    return r.type === "trash" ? r.pages.map((p) => p.id) : [];
  });
  expect([first, second]).toContain(trashed[0]);
  expect(trashed).toHaveLength(1);
});

test("a page deleted elsewhere while it was written in says it's back", async ({ page }) => {
  await openApp(page);
  test.skip(!(await page.evaluate(() => !!window.drusiteMemoryCore)), "the event is made up here");
  const kept = (pages: { id: string; title: string }[]) =>
    page.evaluate((pages) => (window.drusiteMemoryCore as unknown as { emit(e: unknown): void }).emit({ type: "pagesKept", pages }), pages);
  const id = await write(page, today(), "Rain all morning.");
  await kept([{ id, title: "Garden plan" }]);
  const toast = page.locator(".toast", { hasText: "Garden plan" });
  await expect(toast).toContainText("“Garden plan” was deleted on another device while you were writing in it here, so it's back.");
  await toast.getByRole("button", { name: "Open it" }).click();
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  await expect(toast).toHaveCount(0);
  await kept([
    { id, title: "Garden plan" },
    { id: "00000000-0000-7000-8000-000000000001", title: "Recipes" },
  ]);
  const both = page.locator(".toast", { hasText: "2 pages were deleted" });
  await expect(both).toBeVisible();
  await both.getByRole("button", { name: "OK" }).click();
  await expect(both).toHaveCount(0);
});
