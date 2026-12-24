// SPDX-License-Identifier: AGPL-3.0-or-later

// In another language, nothing the app shows is left in English: every section of Settings, the
// sidebar, a page and its menus, on a production build (where the app's code runs as one chunk,
// so a label translated as its module loads would stay English if it ran before the words came).

import { type Page, expect, test } from "@playwright/test";

import ko from "../src/lib/i18n/locales/ko.json" with { type: "json" };
import { loadApp } from "./helpers";

const catalog = ko as Record<string, string | Record<string, string>>;

/** The English messages on screen (text, labels, placeholders, tooltips) that Korean has words for. */
async function english(page: Page): Promise<string[]> {
  const shown = await page.evaluate(() => {
    const found = new Set<string>();
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const el = n.parentElement;
      const text = n.textContent?.trim();
      if (text && el?.checkVisibility() && !el.closest("[contenteditable], .tree-title, .crumb, .page-title")) found.add(text);
    }
    for (const el of document.querySelectorAll<HTMLElement>("[aria-label], [placeholder], [title]")) {
      if (el.closest("[contenteditable]")) continue;
      for (const a of ["aria-label", "placeholder", "title"]) {
        const v = el.getAttribute(a)?.trim();
        if (v) found.add(v);
      }
    }
    return [...found];
  });
  return shown.filter((text) => {
    const words = catalog[text];
    return typeof words === "string" && words !== text;
  });
}

const SECTIONS = [
  "account",
  "security",
  "notifications",
  "appearance",
  "region",
  "workspace",
  "members",
  "icons",
  "journal",
  "editor",
  "markdown",
  "import",
  "ai",
  "agents",
  "calendars",
  "about",
];

for (const size of [
  { name: "desktop", width: 1280, height: 800 },
  { name: "phone", width: 390, height: 844 },
]) {
  test(`in Korean, nothing is left in English: Settings, the sidebar, a page (${size.name})`, async ({ browser }) => {
    const context = await browser.newContext({ viewport: { width: size.width, height: size.height }, hasTouch: size.name === "phone" });
    const page = await context.newPage();
    await page.addInitScript(() => localStorage.setItem("drusite.language", "ko"));
    await loadApp(page);
    await expect(page.locator(".editor")).toBeVisible();
    await expect(page.locator("html")).toHaveAttribute("lang", "ko");

    // Nothing asked for its words before they were in.
    expect(await page.evaluate(() => [...((window as { drusiteEarlyWords?: Set<string> }).drusiteEarlyWords ?? [])])).toEqual([]);

    const left: Record<string, string[]> = {};
    const look = async (where: string) => {
      const found = await english(page);
      if (found.length) left[where] = found;
    };

    await look("the page");
    for (const section of SECTIONS) {
      await page.evaluate((s) => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: s })), section);
      await expect(page.getByRole("dialog")).toBeVisible();
      // Sections load their parts as they open.
      await page.waitForTimeout(150);
      await look(`Settings → ${section}`);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog")).toBeHidden();
    }
    // Settings' own list of sections (on a phone, its first screen).
    await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "home" })));
    await expect(page.getByRole("dialog")).toBeVisible();
    await look("Settings");
    await page.keyboard.press("Escape");

    expect(left).toEqual({});
    await context.close();
  });
}
