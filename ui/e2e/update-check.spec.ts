// SPDX-License-Identifier: AGPL-3.0-or-later

// Check for Updates, by itself: the app asks a few seconds after it starts and every few hours
// while it's open; a newer release shows a notice (Install and restart, What's new, Later) and an
// "Update available" row in the sidebar that stays until it's installed, across restarts; Settings
// › About shows it at once. iOS asks nothing: the App Store updates it. The in-memory core plays
// GitHub (window.drusiteFakeRelease).

import { expect, type Page, test } from "@playwright/test";

import { openApp, wasm } from "./helpers";

const release = (page: Page, version: string | null) =>
  page.evaluate((v) => ((window as { drusiteFakeRelease?: { version: string } | null }).drusiteFakeRelease = v ? { version: v } : null), version);

test("a newer release is noticed at start and every few hours, and stays noticed", async ({ page }) => {
  test.skip(wasm(), "the web app updates with its server");
  await page.clock.install();
  await openApp(page);
  // At start, nothing newer: nothing said.
  await page.clock.runFor(6_000);
  const toast = page.locator(".update-toast");
  const row = page.getByRole("button", { name: /is available: what's new/ });
  await expect(toast).toHaveCount(0);
  await expect(row).toHaveCount(0);

  // A release comes out while the app is open: the next check, hours later, finds it.
  await release(page, "9.9.9");
  await page.clock.runFor(4 * 60 * 60 * 1000);
  await expect(toast).toContainText("Drusite 9.9.9 is available");
  await expect(toast.getByRole("button", { name: "Install and restart" })).toBeVisible();
  await expect(row).toContainText("Update available");
  await expect(row).toContainText("9.9.9");

  // Later puts the notice away; the sidebar still says so, and About shows it without asking.
  await toast.getByRole("button", { name: "Later" }).click();
  await expect(toast).toHaveCount(0);
  await row.click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings).toContainText("Drusite 9.9.9 is available.");
  await expect(settings.getByRole("button", { name: "Install and restart" })).toBeVisible();
  await expect(settings).toContainText("When it starts and every few hours");
});

test("after a restart the update is still shown, and the notice isn't again once put away", async ({ page }) => {
  test.skip(wasm(), "the web app updates with its server");
  await page.addInitScript(() => ((window as { drusiteFakeRelease?: { version: string } }).drusiteFakeRelease = { version: "9.9.9" }));
  await openApp(page);
  const toast = page.locator(".update-toast");
  await expect(toast).toContainText("Drusite 9.9.9 is available", { timeout: 10_000 });
  await toast.getByRole("button", { name: "Later" }).click();
  // localStorage survives the reload, as the apps' does a restart.
  await page.reload();
  const row = page.getByRole("button", { name: /is available: what's new/ });
  await expect(row).toBeVisible();
  await page.waitForTimeout(6_500);
  await expect(toast).toHaveCount(0);
});

test("on a phone the update notice says the whole sentence", async ({ browser }) => {
  test.skip(wasm(), "the web app updates with its server");
  const context = await browser.newContext({
    userAgent: "Mozilla/5.0 (Linux; Android 16; Pixel 10) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0 Mobile Safari/537.36",
    viewport: { width: 412, height: 915 },
  });
  const page = await context.newPage();
  await page.addInitScript(() => ((window as { drusiteFakeRelease?: { version: string } }).drusiteFakeRelease = { version: "9.9.9" }));
  await openApp(page);
  const toast = page.locator(".update-toast");
  await expect(toast).toContainText("Drusite 9.9.9 is available", { timeout: 10_000 });
  const text = toast.locator(".toast-text");
  // The sentence isn't cut short: its box holds all of it.
  expect(await text.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  await context.close();
});

test("iOS asks nothing and offers nothing: the App Store updates it", async ({ browser }) => {
  test.skip(wasm(), "the web app updates with its server");
  const context = await browser.newContext({
    userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 26_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148",
    viewport: { width: 390, height: 844 },
  });
  const page = await context.newPage();
  await page.addInitScript(() => ((window as { drusiteFakeRelease?: { version: string } }).drusiteFakeRelease = { version: "9.9.9" }));
  await openApp(page);
  await page.waitForTimeout(6_500);
  await expect(page.locator(".update-toast")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /is available: what's new/ })).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "about" })));
  const settings = page.getByRole("dialog", { name: "Settings" });
  await expect(settings).toContainText("Updates come from the App Store, or TestFlight for test builds.");
  await expect(settings.getByRole("button", { name: "Check for updates" })).toHaveCount(0);
  await context.close();
});
