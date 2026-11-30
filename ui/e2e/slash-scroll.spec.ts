// SPDX-License-Identifier: AGPL-3.0-or-later

// Scrolling the slash menu: the list scrolls under the wheel or a finger and stays where it was
// put; the highlight follows the pointer moving, not rows sliding under a still one; the page
// behind doesn't move; and the menu stays where it opened.

import { type Locator, type Page, expect, test } from "@playwright/test";

import { openApp } from "./helpers";

test.beforeEach(async ({ page }) => {
  await openApp(page);
});

/** Opens the menu on a short window, so its list is shorter than its rows and scrolls. */
async function openMenu(page: Page, lines = 0): Promise<{ menu: Locator; list: Locator }> {
  await page.setViewportSize({ width: 1000, height: 640 });
  for (let i = 0; i < lines; i++) await page.keyboard.type(`Line ${i}\n`);
  await page.keyboard.type("/");
  const menu = page.getByRole("listbox", { name: "Blocks" });
  await expect(menu).toBeVisible();
  const list = menu.locator(".slash-list");
  // It scrolls: more rows than room.
  expect(await list.evaluate((l) => l.scrollHeight > l.clientHeight + 40)).toBe(true);
  return { menu, list };
}

const active = (menu: Locator) => menu.locator('[role="option"][aria-selected="true"]');
const scrollTop = (list: Locator) => list.evaluate((l) => l.scrollTop);
/** A few frames, for anything that reacts to the scroll to have done so. */
const settle = (page: Page) => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(r, 50)))));

test("wheel-scrolling the slash menu scrolls it, and the highlight stays under a still pointer", async ({ page }) => {
  const { menu, list } = await openMenu(page);
  // Point at the second row: that one's highlighted.
  const row = (await menu.getByRole("option", { name: "Heading 1" }).boundingBox())!;
  await page.mouse.move(row.x + row.width / 2, row.y + row.height / 2);
  await expect(active(menu)).toHaveText(/Heading 1/);
  // Scroll, without moving the pointer, a notch at a time as a wheel does.
  for (let i = 0; i < 4; i++) {
    await page.mouse.wheel(0, 40);
    await settle(page);
  }
  // The list moved, and stays moved: nothing snapped it back to the highlight.
  const moved = await scrollTop(list);
  expect(moved).toBeGreaterThan(60);
  await settle(page);
  expect(await scrollTop(list)).toBe(moved);
  // Rows slid under the pointer; the highlight didn't follow them.
  await expect(active(menu)).toHaveText(/Heading 1/);
  // Moving the pointer moves it.
  await page.mouse.move(row.x + row.width / 2 + 5, row.y + row.height / 2 + 2);
  await expect(active(menu)).not.toHaveText(/Heading 1/);
  expect(await scrollTop(list)).toBe(moved);
});

test("scrolling the slash menu to its end doesn't scroll the page", async ({ page }) => {
  // A page long enough to scroll, with the menu opened near its top.
  for (let i = 0; i < 40; i++) await page.keyboard.type(`Line ${i}\n`);
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.type("/");
  const menu = page.getByRole("listbox", { name: "Blocks" });
  await expect(menu).toBeVisible();
  const scroller = () =>
    page.evaluate(() => {
      // Every scrolled element but the menu's list: the page's own scroller among them.
      let sum = 0;
      for (const el of [document.scrollingElement!, ...document.querySelectorAll("*")])
        if (!el.closest(".slash-menu")) sum += el.scrollTop;
      return sum;
    });
  const before = await scroller();
  const box = (await menu.locator(".slash-list").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let i = 0; i < 20; i++) await page.mouse.wheel(0, 120);
  await settle(page);
  expect(await scroller()).toBe(before);
  const list = menu.locator(".slash-list");
  expect(await list.evaluate((l) => Math.abs(l.scrollTop + l.clientHeight - l.scrollHeight) <= 1)).toBe(true);
});

test("arrow keys keep the slash menu's highlight in view", async ({ page }) => {
  const { menu, list } = await openMenu(page);
  const inView = () =>
    menu.evaluate((m) => {
      const l = m.querySelector(".slash-list")!.getBoundingClientRect();
      const a = m.querySelector('[aria-selected="true"]')!.getBoundingClientRect();
      return a.top >= l.top - 1 && a.bottom <= l.bottom + 1;
    });
  for (let i = 0; i < 17; i++) {
    await page.keyboard.press("ArrowDown");
    expect(await inView(), `after ${i + 1} down`).toBe(true);
  }
  await expect(active(menu)).toHaveText(/Meeting notes/);
  // Up from the bottom: the list scrolls only once the highlight reaches its top.
  const atEnd = await scrollTop(list);
  await page.keyboard.press("ArrowUp");
  expect(await scrollTop(list)).toBe(atEnd);
  // Around the end, to the top and back.
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await expect(active(menu)).toHaveText(/^Text/);
  expect(await inView()).toBe(true);
  await page.keyboard.press("ArrowUp");
  await expect(active(menu)).toHaveText(/Meeting notes/);
  expect(await inView()).toBe(true);
});

test("the slash menu stays where it opened while its list scrolls", async ({ page }) => {
  const { menu, list } = await openMenu(page, 9);
  const before = (await menu.boundingBox())!;
  const box = (await list.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  for (let i = 0; i < 6; i++) {
    await page.mouse.wheel(0, 60);
    await settle(page);
    expect(await menu.boundingBox()).toEqual(before);
  }
  expect(await scrollTop(list)).toBeGreaterThan(0);
});

test.describe("with a finger", () => {
  test.use({ hasTouch: true });

  test("touch-scrolling the slash menu scrolls it, and not the page", async ({ page, browserName }) => {
    // A real touch scroll (the compositor's, with fling and overscroll) is Chromium's to make.
    test.skip(browserName !== "chromium", "touch gestures come from Chromium's DevTools protocol");
    for (let i = 0; i < 40; i++) await page.keyboard.type(`Line ${i}\n`);
    await page.keyboard.press("ControlOrMeta+Home");
    await page.setViewportSize({ width: 1000, height: 640 });
    await page.keyboard.type("/");
    const menu = page.getByRole("listbox", { name: "Blocks" });
    await expect(menu).toBeVisible();
    const list = menu.locator(".slash-list");
    const pageScroll = () =>
      page.evaluate(() => {
        let sum = 0;
        for (const el of [document.scrollingElement!, ...document.querySelectorAll("*")])
          if (!el.closest(".slash-menu")) sum += el.scrollTop;
        return sum;
      });
    const before = await pageScroll();
    const menuBox = (await menu.boundingBox())!;
    const box = (await list.boundingBox())!;
    // Nothing about the menu changes while it's scrolled: not its box, not its rows. (Moving it
    // or remaking its rows on each scroll event is what fought the finger.)
    await menu.evaluate((m) => {
      const w = window as unknown as { menuChanges: number };
      w.menuChanges = 0;
      new MutationObserver((records) => (w.menuChanges += records.length)).observe(m, {
        attributes: true,
        childList: true,
        subtree: true,
        attributeFilter: ["style", "class", "aria-selected"],
      });
    });
    const cdp = await page.context().newCDPSession(page);
    const swipe = (distance: number) =>
      cdp.send("Input.synthesizeScrollGesture", {
        x: Math.round(box.x + box.width / 2),
        y: Math.round(box.y + box.height / 2),
        yDistance: distance,
        gestureSourceType: "touch",
        speed: 1200,
      });
    // A finger up: the list scrolls down, and stays.
    await swipe(-150);
    await settle(page);
    const moved = await scrollTop(list);
    expect(moved).toBeGreaterThan(60);
    await settle(page);
    expect(await scrollTop(list)).toBe(moved);
    // Past its end: the page behind doesn't take the rest.
    await swipe(-1200);
    await settle(page);
    expect(await pageScroll()).toBe(before);
    expect(await menu.boundingBox()).toEqual(menuBox);
    await expect(menu).toBeVisible();
    expect(await page.evaluate(() => (window as unknown as { menuChanges: number }).menuChanges)).toBe(0);
  });
});
