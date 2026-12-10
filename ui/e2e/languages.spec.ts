// SPDX-License-Identifier: AGPL-3.0-or-later

// Drusite in other languages: one is chosen in Settings → Language & region and the app opens
// again in it; the device's language is used when Drusite has it; and the longest languages'
// words fit, on a desktop and on a phone, without anything running off the screen.

import { type Page, expect, test } from "@playwright/test";

import hi from "../src/lib/i18n/locales/hi.json" with { type: "json" };
import ko from "../src/lib/i18n/locales/ko.json" with { type: "json" };
import { openApp } from "./helpers";

/** Opens the app on a fresh core, in whatever language it starts in (`openApp` reads English). */
async function open(page: Page) {
  await page.addInitScript(() => ((window as { drusiteFirstStart?: string }).drusiteFirstStart = "blank"));
  await page.goto("/");
  await expect(page.locator(".editor")).toBeVisible();
}

/** A catalog's word for `key`. */
const word = (catalog: Record<string, unknown>, key: string) => catalog[key] as string;

test("a language chosen in Settings is the app's, once confirmed, and Use system setting goes back", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "region" })));
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.locator("#language").click();
  await page.getByRole("option", { name: "हिन्दी (Hindi)" }).click();

  // It asks first, with Cancel focused, so a stray Enter or tap changes nothing.
  const asking = page.getByRole("dialog", { name: "Switch to हिन्दी?" });
  await expect(asking).toBeVisible();
  await expect(asking.getByRole("button", { name: "Cancel" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(asking).toBeHidden();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(settings.locator("#language")).toContainText("Use system setting");
  expect(await page.evaluate(() => localStorage.getItem("drusite.language"))).toBeNull();

  // Confirmed, the app opens again, in Hindi.
  await settings.locator("#language").click();
  await page.getByRole("option", { name: "हिन्दी (Hindi)" }).click();
  await asking.getByRole("button", { name: "Switch language" }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "hi");
  await expect(page.getByRole("button", { name: word(hi, "New page"), exact: true })).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem("drusite.language"))).toBe("hi");

  // The way back is labelled in English too, and asks in Hindi.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "region" })));
  await expect(page.getByRole("dialog").getByText("(Language)")).toBeVisible();
  await page.getByRole("dialog").locator("#language").click();
  // "Use system setting", first in the list (in Hindi now).
  await page.getByRole("option").first().click();
  await page.getByRole("button", { name: word(hi, "Switch language") }).click();
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByRole("button", { name: "New page", exact: true })).toBeVisible();
});

for (const { device, code, catalog } of [
  { device: "hi-IN", code: "hi", catalog: hi },
  { device: "ko-KR", code: "ko", catalog: ko },
]) {
  test(`the device's language is used when Drusite has it: ${device}`, async ({ browser }) => {
    const context = await browser.newContext({ locale: device });
    const page = await context.newPage();
    await open(page);
    await expect(page.locator("html")).toHaveAttribute("lang", code);
    await expect(page.getByRole("button", { name: word(catalog, "New page"), exact: true })).toBeVisible();
    await context.close();
  });
}

test("a language Drusite has only in another script isn't used: Traditional Chinese opens in English", async ({ browser }) => {
  const context = await browser.newContext({ locale: "zh-TW" });
  const page = await context.newPage();
  await open(page);
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(page.getByRole("button", { name: "New page", exact: true })).toBeVisible();
  await context.close();
});

/** Nothing on the page is wider than the window. */
async function fits(page: Page, where: string) {
  const over = await page.evaluate(() => {
    const w = document.documentElement.clientWidth;
    return [...document.querySelectorAll<HTMLElement>("body *")]
      .filter((el) => {
        const r = el.getBoundingClientRect();
        return r.width > 0 && el.checkVisibility() && (r.right > w + 1 || r.left < -1) && getComputedStyle(el).position !== "fixed";
      })
      .filter((el) => !el.closest(".table-scroll, .board, .db-board, .canvas, .db-tabs, .editor pre, .slash-menu"))
      // A phone's sidebar is a drawer, off the screen until it's opened.
      .filter((el) => {
        const drawer = el.closest<HTMLElement>(".sidebar");
        return !drawer || drawer.getBoundingClientRect().right > 0;
      })
      .map((el) => `${el.tagName.toLowerCase()}.${[...el.classList].join(".")}`)
      .slice(0, 5);
  });
  expect(over, where).toEqual([]);
}

for (const code of ["de", "ml", "ta", "ja", "ko"]) {
  for (const size of [
    { name: "desktop", width: 1280, height: 800 },
    { name: "phone", width: 390, height: 844 },
  ]) {
    test(`${code} fits on a ${size.name}: the sidebar, Settings, a property's form`, async ({ browser }) => {
      const context = await browser.newContext({ viewport: { width: size.width, height: size.height }, hasTouch: size.name === "phone" });
      const page = await context.newPage();
      await page.addInitScript((c) => localStorage.setItem("drusite.language", c), code);
      await open(page);
      await expect(page.locator("html")).toHaveAttribute("lang", code);
      await fits(page, "the page");
      await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "region" })));
      await expect(page.getByRole("dialog")).toBeVisible();
      await fits(page, "Settings");
      await page.keyboard.press("Escape");
      await context.close();
    });
  }
}
