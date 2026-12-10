// SPDX-License-Identifier: AGPL-3.0-or-later

// A date with an end and a time, as a meeting from the calendar has: the editor gives the end a
// time of its own beside its date, keeps it when it's opened again, moves it with the start and
// won't save an end before the start; the cell, the row's page and the calendar show the range.
// On a desktop and as a sheet on a touch phone.

import { type Page, expect, test } from "@playwright/test";

import { MONTHS } from "../src/journal/dates";
import { openApp } from "./helpers";

const RANGE = "December 9, 2026 10:30 AM → 11:05 AM";

/** Sets the Due date of the open editor to December 9, 10:30 to 11:05. */
async function enterRange(page: Page) {
  const editor = page.getByRole("dialog", { name: "Edit Due" });
  await editor.locator(`input[aria-label="Start date"]`).fill("2026-12-09");
  await editor.getByRole("switch", { name: "Include time" }).click();
  await editor.locator(`input[aria-label="Start time"]`).fill("10:30");
  await editor.getByRole("switch", { name: "End date" }).click();
  // A new end starts on the same day, an hour on.
  await expect(editor.locator(`input[aria-label="End date"]`)).toHaveValue(
    "2026-12-09",
  );
  await expect(editor.locator(`input[aria-label="End time"]`)).toHaveValue(
    "11:30",
  );
  await editor.locator(`input[aria-label="End time"]`).fill("11:05");
  await editor.getByRole("button", { name: "Done" }).click();
  await expect(editor).toBeHidden();
}

/** The open editor shows December 9, 10:30 to 11:05, ends and times on. */
async function seesRange(page: Page) {
  const editor = page.getByRole("dialog", { name: "Edit Due" });
  await expect(editor.locator(`input[aria-label="Start date"]`)).toHaveValue(
    "2026-12-09",
  );
  await expect(editor.locator(`input[aria-label="Start time"]`)).toHaveValue(
    "10:30",
  );
  await expect(editor.locator(`input[aria-label="End date"]`)).toHaveValue(
    "2026-12-09",
  );
  await expect(editor.locator(`input[aria-label="End time"]`)).toHaveValue(
    "11:05",
  );
  await expect(
    editor.getByRole("switch", { name: "End date" }),
  ).toHaveAttribute("aria-checked", "true");
  await expect(
    editor.getByRole("switch", { name: "Include time" }),
  ).toHaveAttribute("aria-checked", "true");
  return editor;
}

test("a date range with times is edited, shown in full, and opens with both times", async ({
  page,
}) => {
  await openApp(page);
  await page.getByRole("button", { name: "New task board" }).click();
  await page.getByRole("tab", { name: "All tasks" }).click();
  await page.getByRole("button", { name: "New", exact: true }).first().click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type("Planning");
  await page.locator(".breadcrumb .crumb").first().click();

  await page.getByRole("button", { name: "Due: Empty" }).click();
  await enterRange(page);
  await expect(page.locator(".db-table td", { hasText: RANGE })).toBeVisible();

  // Opened again, the end keeps its time.
  await page.getByRole("button", { name: `Due: ${RANGE}` }).click();
  const editor = await seesRange(page);
  // Moving the start moves the end with it.
  await editor.locator(`input[aria-label="Start time"]`).fill("11:00");
  await expect(editor.locator(`input[aria-label="End time"]`)).toHaveValue(
    "11:35",
  );
  // An end before the start is flagged, and can't be saved.
  await editor.locator(`input[aria-label="End time"]`).fill("10:00");
  await expect(editor.getByRole("alert")).toHaveText(
    "The end is before the start.",
  );
  await expect(editor.getByRole("button", { name: "Done" })).toBeDisabled();
  await editor.locator(`input[aria-label="End time"]`).fill("12:00");
  await expect(editor.getByRole("alert")).toHaveCount(0);
  await editor.getByRole("button", { name: "Done" }).click();
  const moved = "December 9, 2026 11:00 AM → 12:00 PM";
  await expect(page.locator(".db-table td", { hasText: moved })).toBeVisible();

  // Turning the time off drops both times; the end stays.
  await page.getByRole("button", { name: `Due: ${moved}` }).click();
  await page.getByRole("switch", { name: "Include time" }).click();
  await expect(page.locator(`input[aria-label="End time"]`)).toHaveCount(0);
  await page.getByRole("button", { name: "Done" }).click();
  await expect(
    page.getByRole("button", {
      name: "Due: December 9, 2026 → December 9, 2026",
    }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Due: December 9, 2026", exact: true }),
  ).toBeVisible();

  // Back to the range, then on the row's page and in the calendar.
  await page
    .getByRole("button", { name: "Due: December 9, 2026", exact: true })
    .click();
  await page.getByRole("switch", { name: "Include time" }).click();
  await page.locator(`input[aria-label="Start time"]`).fill("10:30");
  await page.locator(`input[aria-label="End time"]`).fill("11:05");
  await page.getByRole("button", { name: "Done" }).click();
  await expect(page.locator(".db-table td", { hasText: RANGE })).toBeVisible();

  await page.getByRole("tab", { name: "Calendar" }).click();
  const month = page.locator(".cal-month");
  // The calendar opens on this month: step to December 2026.
  const index = async () => {
    const [m = "", y = "0"] = ((await month.textContent()) ?? "").split(" ");
    return Number(y) * 12 + MONTHS.indexOf(m);
  };
  for (
    let i = 0, n = await index();
    i < 120 && n !== 2026 * 12 + 11;
    i++, n = await index()
  ) {
    await page
      .getByRole("button", {
        name: n < 2026 * 12 + 11 ? "Next month" : "Previous month",
      })
      .click();
  }
  await expect(month).toHaveText("December 2026");
  const card = page.locator(".cal-card", { hasText: "Planning" });
  await expect(card.locator(".cal-card-time")).toHaveText("10:30 → 11:05 AM");

  await card.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Planning");
  await expect(page.locator(".row-props")).toContainText(RANGE);
  await page.getByRole("button", { name: `Due: ${RANGE}` }).click();
  await seesRange(page);
});

test("on a touch phone, the date editor is a sheet with an end time, and keeps it", async ({
  browser,
}) => {
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
  });
  const page = await context.newPage();
  await page.goto("/");
  await expect(page.locator(".editor")).toBeVisible();
  await page.getByRole("button", { name: "Pages" }).first().click();
  await page.getByRole("button", { name: "New task board" }).click();
  await page.getByRole("tab", { name: "All tasks" }).click();
  await page.getByRole("button", { name: "New", exact: true }).first().click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type("Planning");
  await page.getByRole("button", { name: "Pages" }).first().click();
  await page.locator(".tree").getByText("Tasks", { exact: true }).click();

  await page.getByRole("button", { name: "Due: Empty" }).click();
  const sheet = page.locator(".db-sheet");
  await expect(sheet).toBeVisible();
  await enterRange(page);
  await expect(
    page.getByRole("button", { name: `Due: ${RANGE}` }),
  ).toBeVisible();

  await page.getByRole("button", { name: `Due: ${RANGE}` }).click();
  const editor = await seesRange(page);
  // It fits the screen, its fields are 16 px (iOS zooms into smaller ones) and touch-sized,
  // and the end's time sits under the start's.
  const box = (await sheet.boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(390);
  for (const name of ["Start date", "Start time", "End date", "End time"]) {
    const field = editor.locator(`input[aria-label="${name}"]`);
    expect(await field.evaluate((el) => getComputedStyle(el).fontSize)).toBe(
      "16px",
    );
    expect((await field.boundingBox())!.height).toBeGreaterThanOrEqual(44);
    const b = (await field.boundingBox())!;
    expect(b.x + b.width).toBeLessThanOrEqual(390);
  }
  const start = (await editor
    .locator(`input[aria-label="Start time"]`)
    .boundingBox())!;
  const end = (await editor
    .locator(`input[aria-label="End time"]`)
    .boundingBox())!;
  expect(Math.abs(start.x - end.x)).toBeLessThan(1);
  expect(end.y).toBeGreaterThan(start.y);
  await context.close();
});
