// SPDX-License-Identifier: AGPL-3.0-or-later

// A journal entry is named after its day: its title can't be typed over (on its page or in the
// Journal database's table), and a new Date renames it. A template in the journal keeps any name.

import { expect, test } from "@playwright/test";

import { openApp } from "./helpers";

test("a journal entry's title is its day's, and follows its Date", async ({ page }) => {
  await openApp(page);
  await page.getByRole("button", { name: "Today" }).first().click();
  const title = page.getByLabel("Page title");
  await expect(title).toHaveAttribute("readonly", "");
  await expect(title).toHaveAttribute("title", "A journal entry is named after its day");
  const day = await title.inputValue();
  await title.click();
  await page.keyboard.type("Rain");
  await expect(title).toHaveValue(day);

  // Writing in it makes the entry; the core refuses another name, and a new Date renames it.
  await page.locator(".editor").click();
  await page.keyboard.type("Walked to the lake.");
  const result = await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = await core.handle({ type: "listPages" });
    if (pages.type !== "pages") throw new Error(pages.type);
    const entry = pages.pages.find((p) => p.kind === "journal" && p.day)!;
    let refused = "";
    try {
      await core.handle({ type: "renamePage", page: entry.id, title: "Rain" });
    } catch (e) {
      refused = String(e instanceof Error ? e.message : JSON.stringify(e));
    }
    await core.handle({ type: "setProperty", page: entry.id, name: "Date", value: { type: "date", value: "2025-02-03" } });
    const after = await core.handle({ type: "listPages" });
    return { refused, title: after.type === "pages" ? after.pages.find((p) => p.id === entry.id)!.title : "" };
  });
  expect(result.refused).toContain("named after its day");
  expect(result.title).toBe("Monday, 3 February 2025");
});
