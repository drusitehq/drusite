// SPDX-License-Identifier: AGPL-3.0-or-later

// A dialog opened from inside another (a confirm from Settings) sits over the whole window: centred
// in it, with its backdrop dimming all of it, as one opened from the page does. It once rendered
// inside the Settings sheet, whose open animation made it the box `position: fixed` measured from,
// so the confirm sat at the window's left and dimmed only a band of it.

import { type Locator, type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

async function signIn(page: Page): Promise<void> {
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "you@example.test",
      phase: "online",
      message: null,
      serverVersion: null,
    }),
  );
}

/** The dialog's box and its backdrop's, and what's drawn at the window's corners. */
async function placement(dialog: Locator) {
  return dialog.evaluate((el) => {
    const backdrop = el.parentElement!;
    const box = el.getBoundingClientRect();
    const cover = backdrop.getBoundingClientRect();
    const w = window.innerWidth;
    const h = window.innerHeight;
    const corners = [
      [2, 2],
      [w - 3, 2],
      [2, h - 3],
      [w - 3, h - 3],
    ].map(([x, y]) => backdrop.contains(document.elementFromPoint(x!, y!)));
    const text = el.querySelector("p")!.getBoundingClientRect();
    return { w, h, box, cover, corners, inset: text.left - box.left };
  });
}

test("a confirm opened from Settings is centred in the window, and dims all of it", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await page.setViewportSize({ width: 1280, height: 820 });
  await openApp(page);
  await signIn(page);
  const sheet = await openSettings(page, "General");
  await sheet.getByRole("button", { name: "Turn on end-to-end encryption" }).click();
  const confirm = page.getByRole("dialog", { name: "Turn on end-to-end encryption?" });
  await expect(confirm).toBeVisible();
  // Its opening animation done.
  await page.waitForTimeout(400);

  const p = await placement(confirm);
  expect(Math.abs(p.box.left + p.box.width / 2 - p.w / 2)).toBeLessThan(2);
  expect(Math.abs(p.box.top + p.box.height / 2 - p.h / 2)).toBeLessThan(2);
  expect([p.cover.left, p.cover.top, p.cover.width, p.cover.height]).toEqual([0, 0, p.w, p.h]);
  expect(p.corners).toEqual([true, true, true, true]);
  // Its text is inset as its title is.
  expect(p.inset).toBeGreaterThanOrEqual(16);

  // Cancel closes it and leaves Settings open.
  await confirm.getByRole("button", { name: "Cancel" }).click();
  await expect(confirm).toHaveCount(0);
  await expect(sheet).toBeVisible();
});

test("on a phone the confirm is a sheet along the bottom of the whole screen", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await page.setViewportSize({ width: 390, height: 844 });
  await openApp(page);
  await signIn(page);
  await page.getByRole("button", { name: "Pages", exact: true }).last().click();
  const sheet = await openSettings(page, "General");
  await sheet.getByRole("button", { name: "Turn on end-to-end encryption" }).click();
  const confirm = page.getByRole("dialog", { name: "Turn on end-to-end encryption?" });
  await expect(confirm).toBeVisible();
  await page.waitForTimeout(400);

  const p = await placement(confirm);
  expect([p.box.left, p.box.width]).toEqual([0, p.w]);
  expect(Math.abs(p.box.bottom - p.h)).toBeLessThan(2);
  expect([p.cover.left, p.cover.top, p.cover.width, p.cover.height]).toEqual([0, 0, p.w, p.h]);
  expect(p.inset).toBeGreaterThanOrEqual(16);
});
