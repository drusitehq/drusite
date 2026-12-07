// SPDX-License-Identifier: AGPL-3.0-or-later

// The system's bars: the Android app passes in the room its navigation bar (three buttons, a
// gesture handle, a tablet's taskbar), status bar and cutout take (MainActivity.kt,
// core/insets.ts), and nothing the app draws goes under them. Here a stand-in for the app's
// bridge gives them, as Android's WebView may report no safe areas of its own.

import { expect, test, type Page } from "@playwright/test";

import { fromAccountMenu, openApp } from "./helpers";

/** What the Android app reports at start: a status bar, and a tablet's 3-button taskbar. */
async function withBars(page: Page, bars: string) {
  await page.addInitScript((b) => {
    (window as { DrusiteInsets?: { get(): string } }).DrusiteInsets = { get: () => b };
  }, bars);
}

/** Android telling the page its bars changed: rotation, a new navigation mode, the keyboard. */
async function barsChange(page: Page, top: number, right: number, bottom: number, left: number) {
  await page.evaluate(([t, r, b, l]) => window.drusiteInsets!(t!, r!, b!, l!), [top, right, bottom, left]);
}

const box = async (page: Page, selector: string) => (await page.locator(selector).first().boundingBox())!;

test.describe("a tablet", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the sidebar's account button, the page's end and dialogs stay above the taskbar", async ({ page }) => {
    await withBars(page, "24,0,56,0");
    await openApp(page);
    const h = 800;

    // The account button is the sidebar's last row: above the taskbar, not under it.
    const account = await box(page, ".account-button");
    expect(account.y + account.height).toBeLessThanOrEqual(h - 56);
    // The sidebar's own top clears the status bar.
    expect((await box(page, ".sidebar-head")).y).toBeGreaterThanOrEqual(24);
    // The page's end scrolls up clear of it too.
    expect(await page.locator(".content").evaluate((el) => getComputedStyle(el).paddingBottom)).toBe("56px");

    // A dialog sits inside what the bars leave.
    await fromAccountMenu(page, "Settings");
    const dialog = await box(page, ".modal");
    expect(dialog.y).toBeGreaterThanOrEqual(24);
    expect(dialog.y + dialog.height).toBeLessThanOrEqual(h - 56);
  });

  test("a change to the bars moves things at once: gesture navigation, then a side cutout", async ({ page }) => {
    await withBars(page, "24,0,56,0");
    await openApp(page);
    const h = 800;
    const accountBottom = async () => {
      const b = await box(page, ".account-button");
      return b.y + b.height;
    };
    expect(await accountBottom()).toBeLessThanOrEqual(h - 56);

    // Gesture navigation: a thin handle, so the button goes back down, nearer the edge.
    await barsChange(page, 24, 0, 16, 0);
    await expect.poll(accountBottom).toBeGreaterThan(h - 56);
    expect(await accountBottom()).toBeLessThanOrEqual(h - 16);

    // Landscape with a cutout or a navigation bar at the left: the sidebar's rows keep clear.
    await barsChange(page, 24, 0, 0, 40);
    await expect.poll(async () => (await box(page, ".account-button")).x).toBeGreaterThanOrEqual(40);
    // ... and at the right, the top bar's buttons.
    await barsChange(page, 24, 48, 0, 0);
    await expect
      .poll(async () => {
        const more = (await page.getByRole("button", { name: "Page actions" }).boundingBox())!;
        return more.x + more.width;
      })
      .toBeLessThanOrEqual(1280 - 48);
  });

  test("a menu opened near the bottom stays above the taskbar", async ({ page }) => {
    await withBars(page, "24,0,56,0");
    await openApp(page);
    await page.getByRole("button", { name: /^Account:/ }).click();
    const menu = page.getByRole("menu", { name: "Account" });
    await expect(menu).toBeVisible();
    const m = (await menu.boundingBox())!;
    expect(m.y + m.height).toBeLessThanOrEqual(800 - 56);
  });
});

test.describe("a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("the tab bar and the page list keep clear of the navigation bar", async ({ page }) => {
    await withBars(page, "32,0,48,0");
    await openApp(page);
    // The tab bar's buttons sit above the 3-button bar, its background running on under it.
    const bar = await box(page, ".tabbar");
    expect(bar.y + bar.height).toBe(844);
    expect(await page.locator(".tabbar").evaluate((el) => getComputedStyle(el).paddingBottom)).toBe("48px");
    // The top bar's buttons sit under the status bar.
    expect(await page.locator(".topbar").evaluate((el) => getComputedStyle(el).paddingTop)).toBe("32px");
  });
});

test("with no bars to report (desktops, browsers) nothing moves", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await openApp(page);
  const account = await box(page, ".account-button");
  const foot = await box(page, ".sidebar-foot");
  // The foot's own padding below the button, and nothing more.
  expect(Math.round(foot.y + foot.height)).toBe(800);
  expect(account.y + account.height).toBeGreaterThan(800 - 16);
  expect(await page.locator(".content").evaluate((el) => getComputedStyle(el).paddingBottom)).toBe("0px");
});
