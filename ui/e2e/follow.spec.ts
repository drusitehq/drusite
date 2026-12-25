// SPDX-License-Identifier: AGPL-3.0-or-later

// What opens from something stays by it as the page scrolls: a list open over a form once stayed
// where it was on the screen while the form went with the page.

import { type Locator, type Page, expect, test } from "@playwright/test";

import { createFromSidebar, openApp } from "./helpers";

/** Scrolls whatever scrolls the page by `by`, with everything open left open. */
async function scroll(page: Page, by: number) {
  const moved = await page.evaluate((by) => {
    let el: HTMLElement | null = document.querySelector("article.page, .tags-screen");
    while (el && !(el.scrollHeight > el.clientHeight + 1 && /auto|scroll/.test(getComputedStyle(el).overflowY))) el = el.parentElement;
    const box = el ?? document.scrollingElement!;
    const was = box.scrollTop;
    box.scrollTop += by;
    return box.scrollTop - was;
  }, by);
  expect(moved).toBe(by);
  await page.waitForTimeout(250);
}

const at = async (l: Locator) => (await l.boundingBox())!;

/** `list` is right by `button`: under it, over it or beside it, neither apart from it nor on it. */
async function isBy(button: Locator, list: Locator) {
  const [b, l] = [await at(button), await at(list)];
  /** How far apart they are along one axis: less than nothing where they overlap. */
  const apart = (p: number, pl: number, q: number, ql: number) => Math.max(q - (p + pl), p - (q + ql));
  const dy = apart(b.y, b.height, l.y, l.height);
  const dx = apart(b.x, b.width, l.x, l.width);
  const near = (d: number) => d >= -1 && d <= 16;
  expect((near(dy) && dx < 0) || (near(dx) && dy < 0), `${dx} across and ${dy} down from what opened it`).toBe(true);
}

/** `list` stays by `button` as the page scrolls, and `button` does move. */
async function staysBy(page: Page, button: Locator, list: Locator) {
  await page.waitForTimeout(250);
  await isBy(button, list);
  for (const by of [60, 50, -80]) {
    const was = (await at(button)).y;
    await scroll(page, by);
    expect(Math.abs((await at(button)).y - was)).toBeGreaterThan(20);
    await isBy(button, list);
  }
}

async function longPage(page: Page) {
  await openApp(page);
  for (let i = 0; i < 40; i++) {
    await page.keyboard.type(`Line ${i}`);
    await page.keyboard.press("Enter");
  }
  await page.evaluate(() => {
    for (let el: HTMLElement | null = document.querySelector("article.page"); el; el = el.parentElement) el.scrollTop = 0;
  });
}

test("a new property's form, and its type list, stay by what they opened from", async ({ page }) => {
  await longPage(page);
  const button = page.getByRole("button", { name: "Add a property" });
  await button.click();
  const form = page.getByRole("dialog", { name: "New property" });
  await staysBy(page, button, form);
  const type = form.getByRole("button", { name: "Type", exact: true });
  await type.click();
  await staysBy(page, type, page.getByRole("dialog", { name: "Property type" }));
  await page.getByRole("option", { name: "Number", exact: true }).click();
  await expect(type).toContainText("Number");
});

test("the tag list stays by its button", async ({ page }) => {
  await longPage(page);
  const button = page.getByRole("button", { name: "Add tag" });
  await button.click();
  await staysBy(page, button, page.getByRole("dialog", { name: "Tags" }));
});

test("a block's menu and its submenu stay by the block, and close once it's out of sight", async ({ page }) => {
  await longPage(page);
  const block = page.locator(".editor .block").nth(6);
  await block.hover();
  const grip = page.getByRole("button", { name: "Block menu" });
  await grip.click();
  const menu = page.getByRole("menu").first();
  await staysBy(page, grip, menu);
  await menu.getByRole("menuitem", { name: /^Colou?r/ }).hover();
  const colors = page.getByRole("menu").nth(1);
  await expect(colors).toBeVisible();
  await staysBy(page, grip, menu);
  await isBy(menu, colors);
  await scroll(page, 900);
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("a row's lists in a database stay by their cell and their form", async ({ page }) => {
  await openApp(page);
  await createFromSidebar(page, "Task board");
  await page.locator(".board-col").first().getByRole("button", { name: "New", exact: true }).click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type("Mulch the beds");
  await page.keyboard.press("Enter");
  for (let i = 0; i < 40; i++) await page.keyboard.press("Enter");
  await page.evaluate(() => {
    for (let el: HTMLElement | null = document.querySelector("article.page"); el; el = el.parentElement) el.scrollTop = 0;
  });
  const add = page.getByRole("button", { name: "Add a property" });
  await add.click();
  const form = page.getByRole("dialog", { name: "New property" });
  await staysBy(page, add, form);
  // The long list, searched: the types a database has.
  const type = form.getByRole("button", { name: "Type", exact: true });
  await type.click();
  const types = page.getByRole("dialog", { name: "Property type" });
  await staysBy(page, type, types);
  await page.getByRole("option", { name: "Number", exact: true }).click();
  // A select in the form (the number's format).
  const format = form.locator("button[aria-haspopup=listbox]").last();
  await format.click();
  await staysBy(page, format, page.locator(".popover").filter({ has: page.getByRole("listbox") }).last());
});

test("a row's menu in the sidebar stays by it as the window changes size", async ({ page }) => {
  await openApp(page);
  await createFromSidebar(page, "Task board");
  await page.setViewportSize({ width: 1100, height: 420 });
  const row = page.getByRole("treeitem").first();
  await row.hover();
  const more = row.getByRole("button", { name: "Page options" });
  await more.click();
  const menu = page.getByRole("menu", { name: "Page options" });
  await page.waitForTimeout(250);
  await isBy(more, menu);
  // The window made smaller moves nothing at the left; the list is by its row still.
  await page.setViewportSize({ width: 1000, height: 600 });
  await page.waitForTimeout(250);
  await isBy(more, menu);
});

test("the editors of a page's own properties stay on their values", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await longPage(page);
  for (const [name, type] of [
    ["Stage", "Status"],
    ["Areas", "Multi-select"],
    ["Owner", "Person"],
    ["Papers", "Files & media"],
    ["Due", "Date"],
  ] as const) {
    await page.getByRole("button", { name: "Add a property" }).click();
    const form = page.getByRole("dialog", { name: "New property" });
    await form.getByLabel("Property name").fill(name);
    await form.getByRole("button", { name: "Type", exact: true }).click();
    await page.getByRole("option", { name: type, exact: true }).click();
    await form.getByRole("button", { name: "Add", exact: true }).click();
    const value = page.getByRole("button", { name: `${name}: Empty` });
    // A day is typed in the form; the others' editors open by themselves.
    if (type === "Date") await value.click();
    const editor = page.getByRole("dialog", { name: `Edit ${name}` });
    await expect(editor).toBeVisible();
    await page.waitForTimeout(250);
    const apart = async () => (await at(editor)).y - (await at(value)).y;
    const before = await apart();
    for (const by of [60, 50, -80]) {
      await scroll(page, by);
      expect(Math.abs((await apart()) - before), `${name}, scrolled ${by}`).toBeLessThan(2);
    }
    await page.keyboard.press("Escape");
    await expect(editor).toHaveCount(0);
  }
});
