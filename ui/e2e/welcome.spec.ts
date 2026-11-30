// SPDX-License-Identifier: AGPL-3.0-or-later

// A new install opens on the Welcome page: an ordinary page, made once. (The other specs start
// from an empty page instead: see openApp.)

import { type Page, expect, test } from "@playwright/test";

import { expectTree, fromAccountMenu, leaf, trashFromTree } from "./helpers";

const WELCOME = "Welcome to Drusite";
const DOCS = "https://docs.drusite.pranavajk.com/using/";
const kind = (k: object) => `.editor > [data-kind='${JSON.stringify(k)}']`;

async function openNew(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.locator(".editor")).toBeVisible();
}

test("a new install opens on the Welcome page: a quick start, with links to the docs", async ({ page }) => {
  await openNew(page);
  await expect(page.getByLabel("Page title")).toHaveValue(WELCOME);
  await expectTree(page, [leaf(WELCOME)]);
  const editor = page.locator(".editor");
  // The editor's own blocks: a heading for each part, and a list of one-line items.
  await expect(editor.getByRole("heading", { level: 2 })).toHaveText(["Quick start", "Get the apps"]);
  await expect(page.locator(kind({ type: "bulleted" }))).toHaveCount(9);
  const links = await editor.locator("a").evaluateAll((all) => all.map((a) => a.getAttribute("href")));
  expect(links).toEqual([
    `${DOCS}pages.html`,
    `${DOCS}journal.html`,
    `${DOCS}search-and-ask.html`,
    `${DOCS}workspaces.html`,
    `${DOCS}encryption.html`,
    `${DOCS}import.html`,
    `${DOCS}agents.html`,
    `${DOCS}install.html`,
    "https://github.com/pranavajk1/drusite",
  ]);
});

test("it's an ordinary page: renamed, edited, and gone for good from the trash", async ({ page }) => {
  await openNew(page);
  const intro = page.locator(kind({ type: "paragraph" })).first();
  await intro.click();
  await page.keyboard.type(" Mine now.");
  await expect(intro).toContainText("Mine now.");
  const title = page.getByLabel("Page title");
  await title.fill("Start here");
  await expectTree(page, [leaf("Start here")]);

  const row = page.locator(".tree-row");
  await row.hover();
  await trashFromTree(row);
  await expect(page.locator(".no-pages")).toBeVisible();
  await fromAccountMenu(page, "Trash");
  const trash = page.getByRole("dialog", { name: "Trash" });
  await trash.getByRole("button", { name: "Delete Start here forever" }).click();
  await expect(trash.locator(".trash-title")).toHaveCount(0);
  await trash.getByRole("button", { name: "Close" }).click();
  await expectTree(page, []);

  // That it stays gone when the app starts again on the same store: e2e/web/browser.spec.ts.
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("the Welcome page fits the screen", async ({ page }) => {
    await openNew(page);
    await expect(page.getByLabel("Page title")).toHaveValue(WELCOME);
    const overflow = await page.locator(".editor").evaluate((el) => el.scrollWidth - el.clientWidth);
    expect(overflow).toBeLessThanOrEqual(0);
    await expect(page.locator(kind({ type: "bulleted" })).first()).toBeInViewport();
  });
});
