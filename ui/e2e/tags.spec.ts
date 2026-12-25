// SPDX-License-Identifier: AGPL-3.0-or-later

// Tags: put on a page under its title, found again on the Tags screen and in search.

import { type Page, expect, test } from "@playwright/test";

import { createFromSidebar, makePage, openApp, wasm } from "./helpers";

const row = (page: Page) => page.getByRole("list", { name: "Tags" });
const sidebar = (page: Page) => page.getByRole("complementary").first();

/** Tags the open page, by keyboard, in one go. */
async function tag(page: Page, ...names: string[]) {
  await page.getByRole("button", { name: "Add tag" }).click();
  for (const name of names) {
    await page.keyboard.type(name);
    await page.keyboard.press("Enter");
    await expect(row(page).getByRole("button", { name, exact: true })).toBeVisible();
  }
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Tags" })).toHaveCount(0);
}

async function newPage(page: Page, title: string) {
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.getByLabel("Page title").fill(title);
}

test("a page is tagged, and a tag made once is offered on the next page", async ({ page }) => {
  await openApp(page);
  // Nothing about tags in the sidebar until there is one.
  await expect(page.getByRole("button", { name: "Tags", exact: true })).toHaveCount(0);
  await page.getByLabel("Page title").fill("Bread");
  await tag(page, "Recipes", "weekend");
  await expect(row(page).getByRole("listitem")).toHaveCount(2);
  await newPage(page, "Soup");
  await page.getByRole("button", { name: "Add tag" }).click();
  const picker = page.getByRole("dialog", { name: "Tags" });
  await expect(picker.getByRole("option")).toHaveCount(2);
  await page.keyboard.type("REC");
  // The first match, not a new tag.
  await page.keyboard.press("Enter");
  await expect(row(page).getByRole("button", { name: "Recipes", exact: true })).toBeVisible();
  // It's ticked now, and not lit by typing it: Enter again can't take it off. A click can.
  await page.keyboard.type("recipes");
  await expect(picker.getByRole("option", { selected: true })).toHaveText("Recipes");
  await page.keyboard.press("Enter");
  await expect(row(page).getByRole("listitem")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await row(page).getByRole("button", { name: "Remove Recipes" }).click();
  await expect(row(page)).toHaveCount(0);
});

test("the Tags screen lists a tag's pages, narrows them, and Back returns", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Bread");
  await tag(page, "recipes", "weekend");
  await newPage(page, "Soup");
  await tag(page, "recipes");
  await newPage(page, "Shed");
  await tag(page, "weekend");

  await row(page).getByRole("button", { name: "weekend", exact: true }).click();
  const list = page.getByRole("list", { name: "Pages" }).last();
  await expect(page.getByRole("heading", { name: "Tags", exact: true })).toBeVisible();
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list.getByRole("listitem").first()).toContainText("Shed");
  await page.getByRole("list", { name: "Narrow by" }).getByRole("button", { name: /recipes/ }).click();
  await expect(list.getByRole("listitem")).toHaveCount(1);
  await list.getByRole("button", { name: /Bread/ }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Bread");
  // Choosing tags isn't a step of its own: Back goes to the screen as it was left, then the page.
  await page.goBack();
  await expect(list.getByRole("listitem")).toHaveCount(1);
  await page.goBack();
  await expect(page.getByLabel("Page title")).toHaveValue("Shed");

  await sidebar(page).getByRole("button", { name: "Tags", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Every tagged page" })).toBeVisible();
  await expect(list.getByRole("listitem")).toHaveCount(3);
});

/** Pages with as many tags as a person might ever put on them, in a workspace full of tags. */
async function manyTags(page: Page): Promise<string[]> {
  return page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const call = (c: unknown) => (core as unknown as { transport: { call(c: unknown): Promise<never> } }).transport.call(c);
    const names = Array.from({ length: 60 }, (_, i) => `topic ${String(i + 1).padStart(2, "0")}`);
    for (const [title, tags] of [["Little", names.slice(0, 1)], ["Everything", names]] as const) {
      const made: { page: { id: string } } = await call({ type: "createPage", parent: null, title, placed: false });
      for (const tag of tags) await call({ type: "setPageTag", page: made.page.id, tag, on: true });
    }
    return names;
  });
}

for (const phone of [false, true]) {
  test(`many tags take a line, not the page${phone ? ", on a phone" : ""}: +N lists them all`, async ({ page }) => {
    test.skip(wasm(), "makes its pages through the in-memory core");
    if (phone) await page.setViewportSize({ width: 390, height: 844 });
    await openApp(page);
    const names = await manyTags(page);
    if (phone) await page.getByRole("button", { name: "Pages", exact: true }).click();
    await page.getByRole("treeitem", { name: "Everything" }).click();
    await expect(page.getByLabel("Page title")).toHaveValue("Everything");
    const meta = page.locator(".page-meta");
    await expect(row(page).getByRole("listitem").first()).toBeVisible();
    // One line on a desktop, two on a phone, its buttons included.
    await expect.poll(async () => (await meta.boundingBox())!.height).toBeLessThan(phone ? 110 : 45);
    const shown = await row(page).getByRole("listitem").count();
    expect(shown).toBeGreaterThan(1);
    await expect(page.getByRole("button", { name: "Add tag" })).toBeVisible();
    await page.getByRole("button", { name: `${names.length - shown} more` }).click();
    const list = page.getByRole("dialog", { name: "Tags" });
    await expect(list.getByRole("listitem")).toHaveCount(names.length);
    await page.keyboard.type("44");
    await list.getByRole("button", { name: "Remove topic 44" }).click();
    await expect(page.getByRole("button", { name: `${names.length - shown - 1} more` })).toHaveCount(1);
    await list.getByLabel("Find a tag").fill("45");
    await page.keyboard.press("Enter");

    // The Tags screen: a few lines of tags, and the pages in sight under them.
    await expect(page.getByRole("heading", { name: "Tags", exact: true })).toBeVisible();
    await expect(list).toHaveCount(0);
    const pages = page.getByRole("list", { name: "Pages" }).last();
    await expect(pages.getByRole("listitem")).toHaveCount(1);
    expect((await pages.boundingBox())!.y).toBeLessThan(phone ? 640 : 480);
    await page.locator(".tags-head").getByRole("button", { name: "Remove topic 45" }).click();
    await expect(pages.getByRole("listitem")).toHaveCount(2);
    expect(await page.evaluate(() => document.querySelector(".tags-screen")!.scrollWidth - document.querySelector(".tags-screen")!.clientWidth)).toBeLessThanOrEqual(0);
    await pages.getByRole("button", { name: /^topic/ }).last().click();
    // Any number narrow it, one that every page left has too.
    const narrow = page.locator(".tags-narrow");
    for (const n of ["46", "47", "48", "49"]) {
      await narrow.getByRole("button", { name: / more$/ }).click();
      const more = page.getByRole("dialog", { name: "Narrow by" });
      await more.getByLabel("Find a tag").fill(n);
      await page.keyboard.press("Enter");
      await expect(more).toHaveCount(0);
    }
    await expect(pages.getByRole("listitem")).toHaveCount(1);
    // All five of them count, those behind the row's own +N too.
    const chosen = page.locator(".tags-head");
    const hidden = (await chosen.locator(".fit-more").count()) ? Number((await chosen.locator(".fit-more").innerText()).slice(1)) : 0;
    expect((await chosen.getByRole("listitem").count()) + hidden).toBe(5);
  });
}

test("a tag is renamed, given a colour, merged with another and removed", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Bread");
  await tag(page, "food", "weekend");
  await newPage(page, "Soup");
  await tag(page, "recipes");
  await sidebar(page).getByRole("button", { name: "Tags", exact: true }).click();
  const cloud = page.getByRole("list", { name: "All tags" });
  await cloud.getByRole("button", { name: /^food/ }).click();
  const edit = page.getByRole("dialog", { name: "Edit tag" });
  await page.getByRole("button", { name: "Edit tag" }).click();
  await edit.getByRole("button", { name: "Gray" }).click();
  await expect(cloud.getByRole("button", { name: /^food/ })).toHaveClass(/tag-gray/);
  await edit.getByLabel("Name").fill("cooking");
  await edit.getByRole("button", { name: "Rename" }).click();
  await expect(cloud.getByRole("button", { name: /^cooking/ })).toHaveClass(/tag-gray/);
  await expect(cloud.getByRole("button", { name: /^food/ })).toHaveCount(0);

  await page.getByRole("button", { name: "Edit tag" }).click();
  await edit.getByLabel("Name").fill("Recipes");
  await expect(edit).toContainText("The two will become one.");
  await edit.getByRole("button", { name: "Merge" }).click();
  const merged = cloud.getByRole("button", { name: /^recipes/ });
  await expect(merged).toContainText("2");
  await expect(merged).toHaveAttribute("aria-pressed", "true");

  await page.getByRole("button", { name: "Edit tag" }).click();
  await edit.getByRole("button", { name: "Remove from every page" }).click();
  await expect(edit).toContainText("2 pages lose this tag.");
  await edit.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(merged).toHaveCount(0);
  await expect(cloud.getByRole("button")).toHaveCount(1);
});

test("search filters by tags typed with # or picked, with words or without", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Flour, water, salt");
  await page.getByLabel("Page title").fill("Bread");
  await tag(page, "recipes");
  await newPage(page, "Garden");
  await page.locator(".editor").click();
  await page.keyboard.type("Water the beds");
  await tag(page, "chores");

  await page.keyboard.press("ControlOrMeta+k");
  const box = page.getByRole("dialog", { name: "Search" });
  await page.keyboard.type("water");
  await expect(box.getByRole("option")).toHaveCount(2);
  await page.keyboard.type(" #rec");
  await expect(box.getByRole("option")).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(box.getByLabel("Search your pages")).toHaveValue("water");
  await expect(box.getByRole("option")).toHaveCount(1);
  await expect(box.getByRole("option")).toContainText("Bread");
  // Without words, every page with the tag; Backspace takes the tag off.
  await box.getByLabel("Search your pages").fill("");
  await expect(box.getByRole("option")).toContainText("Bread");
  await page.keyboard.press("Backspace");
  await expect(box.getByRole("button", { name: "Remove recipes" })).toHaveCount(0);
  await box.getByRole("group", { name: "Narrow by" }).getByRole("button", { name: "chores" }).click();
  await expect(box.getByRole("option")).toContainText("Garden");
  await page.keyboard.press("Enter");
  await expect(page.getByLabel("Page title")).toHaveValue("Garden");
});

test("a database, a row, a canvas and a journal day take tags; a locked page keeps them", async ({ page }) => {
  await openApp(page);
  await createFromSidebar(page, "Task board");
  await tag(page, "work");
  await page.locator(".board-col").first().getByRole("button", { name: "New", exact: true }).click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.getByLabel("Page title").fill("Mulch the beds");
  await tag(page, "garden");

  await createFromSidebar(page, "Canvas");
  await page.getByLabel("Canvas title").hover();
  await page.getByRole("button", { name: "Add tag" }).click();
  await page.keyboard.type("garden");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  await expect(row(page).getByRole("button", { name: "garden", exact: true })).toBeVisible();

  // A day not written in yet is made by its first tag.
  await sidebar(page).getByRole("button", { name: "Today", exact: true }).click();
  await tag(page, "garden");
  await row(page).getByRole("button", { name: "garden", exact: true }).click();
  await expect(page.getByRole("list", { name: "Pages" }).last().getByRole("listitem")).toHaveCount(3);

  await sidebar(page).getByRole("button", { name: "Today", exact: true }).click();
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitemcheckbox", { name: "Lock page" }).click();
  await page.keyboard.press("Escape");
  await expect(row(page).getByRole("button", { name: "garden", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Add tag" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Remove garden" })).toHaveCount(0);
});
