// SPDX-License-Identifier: AGPL-3.0-or-later

// The time zone (Settings → Language & region, core/time.svelte.ts): the device's by default,
// and a zone picked there moves every time shown from an instant (a calendar event, a version
// in the history) and which day Today is. The device here is on UTC; Playwright's clock says
// 10 June 2026, 08:00 UTC, or 20:00 when the day has to differ.

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

test.use({ timezoneId: "UTC" });

async function start(page: Page, at = "2026-06-10T08:00:00Z") {
  await page.clock.install({ time: new Date(at) });
  await openApp(page);
}

async function signInWithCalendar(page: Page) {
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" }),
  );
  const sheet = await openSettings(page, "Calendars");
  await sheet.getByRole("button", { name: "Other CalDAV" }).click();
  const form = sheet.getByRole("form", { name: "Connect a CalDAV account" });
  await form.getByLabel("Server address").fill("https://cloud.example.test");
  await form.getByLabel("User name").fill("ada");
  await form.getByLabel("Password").fill("app-password");
  await form.getByRole("button", { name: "Connect" }).click();
  await expect(form).toHaveCount(0);
  await sheet.getByRole("button", { name: "Close" }).click();
}

/** Picks a zone in Settings → Language & region by searching for it. */
async function chooseZone(page: Page, search: string, shown: string) {
  const sheet = await openSettings(page, "Language & region");
  const auto = sheet.getByRole("switch", { name: "Set time zone automatically" });
  if ((await auto.getAttribute("aria-checked")) === "true") await auto.click();
  await sheet.getByRole("button", { name: "Time zone", exact: true }).click();
  await page.getByRole("combobox", { name: "Search time zones" }).fill(search);
  await page.keyboard.press("Enter");
  await expect(sheet.getByRole("button", { name: "Time zone", exact: true })).toHaveText(shown);
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
}

test("the device's time zone is used until another is chosen", async ({ page }) => {
  await start(page);
  const sheet = await openSettings(page, "Language & region");
  await expect(sheet.getByRole("heading", { name: "Time zone" })).toBeVisible();
  const auto = sheet.getByRole("switch", { name: "Set time zone automatically" });
  await expect(auto).toHaveAttribute("aria-checked", "true");
  // The device's zone, shown but not to be picked while automatic.
  const zone = sheet.getByRole("button", { name: "Time zone", exact: true });
  await expect(zone).toBeDisabled();
  await expect(zone).toHaveText("(UTC+00:00) UTC");
  expect(await page.evaluate(() => localStorage.getItem("drusite.timeZone"))).toBeNull();

  // Off: the zone in use stays until one is picked, and the list searches by place or offset.
  await auto.click();
  await expect(auto).toHaveAttribute("aria-checked", "false");
  await expect(zone).toBeEnabled();
  await zone.click();
  const search = page.getByRole("combobox", { name: "Search time zones" });
  await expect(search).toBeFocused();
  await search.fill("GMT+5:30");
  await expect(page.getByRole("option")).toContainText(["(UTC+05:30) Asia — Kolkata"]);
  await search.fill("new york");
  await expect(page.getByRole("option")).toHaveText(["(UTC−04:00) America — New York"]);
  await search.fill("nowhere at all");
  await expect(page.getByRole("option")).toHaveCount(0);
  await expect(page.getByText("Nothing matches.")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(zone).toHaveText("(UTC+00:00) UTC");

  // On again: back to following the device.
  await auto.click();
  await expect(zone).toBeDisabled();
  expect(await page.evaluate(() => localStorage.getItem("drusite.timeZone"))).toBeNull();
});

test("a chosen zone moves calendar events and history times", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await start(page);
  await page.keyboard.type("Written at eight");
  await signInWithCalendar(page);

  // On the device's clock (UTC): the stand-in's "Design review" is at 23:30, the version at 08:00.
  const upcoming = page.getByRole("list", { name: "Upcoming events" });
  const review = upcoming.getByRole("button", { name: /^Design review/ });
  await expect(review).toContainText("Today 11:30 PM");
  const history = async () => {
    await page.getByRole("button", { name: "Page actions" }).click();
    await page.getByRole("menuitem", { name: "Version history" }).click();
    const dialog = page.getByRole("dialog", { name: "Version history" });
    const time = await dialog.getByRole("option").first().textContent();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    return time;
  };
  expect(await history()).toMatch(/Today at 08:0\d/);

  // Chicago, five hours behind in June.
  await chooseZone(page, "chicago", "(UTC−05:00) America — Chicago");
  await expect(review).toContainText("Today 6:30 PM");
  expect(await history()).toMatch(/Today at 03:0\d/);
  expect(await page.evaluate(() => localStorage.getItem("drusite.timeZone"))).toBe("America/Chicago");

  // Kolkata, five and a half ahead: the review is early tomorrow morning there.
  await chooseZone(page, "kolkata", "(UTC+05:30) Asia — Kolkata");
  await expect(review).toContainText("Tomorrow 5:00 AM");
  expect(await history()).toMatch(/Today at 13:3\d/);

  // And it's kept on the device: still Kolkata after a reload.
  await page.reload();
  await expect(page.locator(".editor")).toBeVisible();
  const sheet = await openSettings(page, "Language & region");
  await expect(sheet.getByRole("switch", { name: "Set time zone automatically" })).toHaveAttribute("aria-checked", "false");
  await expect(sheet.getByRole("button", { name: "Time zone", exact: true })).toHaveText("(UTC+05:30) Asia — Kolkata");
});

test("Today is today in the chosen zone", async ({ page }) => {
  // 20:00 UTC on the 10th is already the 11th in Kolkata.
  await start(page, "2026-06-10T20:00:00Z");
  await page.getByLabel("Page title").fill("Notes");
  const todayRow = page.getByRole("complementary", { name: "Sidebar" }).getByRole("button", { name: "Today", exact: true });
  await todayRow.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Wednesday, 10 June 2026");

  await chooseZone(page, "kolkata", "(UTC+05:30) Asia — Kolkata");
  await todayRow.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Thursday, 11 June 2026");
});
