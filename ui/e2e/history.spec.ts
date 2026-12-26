// SPDX-License-Identifier: AGPL-3.0-or-later

// Version history: the list grouped by a window, a version's changes highlighted, naming one,
// and restoring as a new edit with Undo.

import { type Page, expect, test } from "@playwright/test";

import { openApp, wasm } from "./helpers";

/** Moves the in-memory core's clock on, so the next edit is a version of its own. */
async function later(page: Page, seconds: number): Promise<void> {
  await page.evaluate((s) => window.drusiteMemoryCore!.history.advance(s), seconds);
}

async function openHistory(page: Page) {
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Version history" }).click();
  const dialog = page.getByRole("dialog", { name: "Version history" });
  await expect(dialog).toBeVisible();
  return dialog;
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await openApp(page);
});

test("versions are grouped by the window, newest first, and show their changes", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await page.keyboard.type("First draft");
  await later(page, 3600);
  await page.keyboard.press("Enter");
  await page.keyboard.type("Added an hour later");

  const dialog = await openHistory(page);
  const rows = dialog.getByRole("option");
  // Grouped by 10 minutes: the first hour's typing is one version, the later typing another.
  await expect(rows).toHaveCount(2);
  await expect(rows.first()).toContainText("Current version");
  await expect(rows.last()).toContainText("Created by You");

  // The current version highlights what was added since the one before.
  await expect(dialog.locator(".version-page ins")).toContainText(["Added an hour later"]);
  await expect(dialog.locator(".version-count")).toHaveText("1 change");
  await dialog.getByRole("button", { name: "Next change" }).click();
  await expect(dialog.locator(".version-count")).toHaveText("1 / 1 change");

  // Grouped by a day, it's all one version.
  await dialog.getByRole("button", { name: "Group by" }).click();
  await page.getByRole("option", { name: "1 day" }).click();
  await expect(rows).toHaveCount(1);
});

test("restoring a version is a new edit, with Undo", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await page.keyboard.type("Keep this");
  await later(page, 3600);
  await page.keyboard.press("Enter");
  await page.keyboard.type("Then this");

  const dialog = await openHistory(page);
  const rows = dialog.getByRole("option");
  await expect(rows).toHaveCount(2);
  // The current version can't be restored onto itself.
  await expect(dialog.getByRole("button", { name: "Restore this version" })).toBeDisabled();
  await rows.last().click();
  await dialog.getByRole("button", { name: "Restore this version" }).click();
  await expect(dialog.getByRole("alertdialog")).toContainText("This is saved as a new change");
  await dialog.getByRole("alertdialog").getByRole("button", { name: "Restore" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".editor")).toHaveText("Keep this");
  await expect(page.getByRole("status")).toContainText("Restored the version from");

  // History kept everything, and the restore is its own version.
  const again = await openHistory(page);
  await expect(again.getByRole("option")).toHaveCount(3);
  await expect(again.getByRole("option").first()).toContainText("restored the version from");
  await again.getByRole("button", { name: "Close" }).first().click();

  // Undo puts back what was there.
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.locator(".editor")).toContainText("Then this");
});

test("a version can be named, and the list can show only named ones", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await page.keyboard.type("Before the rewrite");
  await later(page, 3600);
  await page.keyboard.type(" and after");

  const dialog = await openHistory(page);
  const rows = dialog.getByRole("option");
  await rows.last().hover();
  await rows.last().getByRole("button", { name: "Name this version" }).click();
  await dialog.getByLabel("Version name").fill("The first one");
  await page.keyboard.press("Enter");
  await expect(rows.last()).toContainText("The first one");

  const only = dialog.getByRole("switch", { name: "Only named versions" });
  // It stays in the list's column, whatever the fonts, not under the version beside it.
  const list = await dialog.getByRole("complementary", { name: "Versions" }).boundingBox();
  const box = await only.boundingBox();
  expect(box!.x + box!.width).toBeLessThanOrEqual(list!.x + list!.width);
  await only.click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("The first one");
});

test("a page with no changes says so", async ({ page }) => {
  const dialog = await openHistory(page);
  await expect(dialog).toContainText("No changes yet. Versions appear here as the page is edited.");
});

test("on a phone the list comes first and a version opens over it", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await page.keyboard.type("One");
  await later(page, 3600);
  await page.keyboard.type(" two");
  await page.setViewportSize({ width: 390, height: 800 });
  const dialog = await openHistory(page);
  await expect(dialog.getByRole("region", { name: "Selected version" })).toBeHidden();
  await dialog.getByRole("option").last().click();
  await expect(dialog.getByRole("region", { name: "Selected version" })).toBeVisible();
  await dialog.getByRole("button", { name: "Back to versions" }).click();
  await expect(dialog.getByRole("option").first()).toBeVisible();
});

/** A page with `n` versions, an hour apart. */
async function manyVersions(page: Page, n: number): Promise<void> {
  await page.keyboard.type("Start");
  await page.evaluate((n) => {
    const core = window.drusiteMemoryCore!;
    const id = [...core.history["snaps"].keys()].at(-1)!;
    const blocks = core.history["snaps"].get(id)!.at(-1)!.blocks;
    for (let i = 1; i < n; i += 1) {
      core.history.advance(3600);
      core.history.record(id, { title: `Draft ${i}`, blocks, properties: [] });
    }
  }, n);
}

for (const [name, size] of [
  ["desktop", { width: 1280, height: 820 }],
  ["phone", { width: 390, height: 800 }],
] as const) {
  test(`a long history comes in parts on a ${name}`, async ({ page }) => {
    test.skip(wasm(), "it moves the in-memory core's clock");
    await manyVersions(page, 2000);
    await page.setViewportSize(size);
    const dialog = await openHistory(page);
    const rows = dialog.getByRole("option");
    await expect(rows).toHaveCount(50);
    await expect(rows.first()).toHaveAttribute("aria-setsize", "-1");
    const third = await rows.nth(2).textContent();

    // Earlier ones come after those that were there, with the first of them focused.
    const more = dialog.getByRole("button", { name: "Show more" });
    await more.click();
    await expect(rows).toHaveCount(100);
    await expect(rows.nth(50)).toBeFocused();
    expect(await rows.nth(2).textContent()).toBe(third);
    // The same from the keyboard: the button is what comes after the last row.
    await rows.last().focus();
    await page.keyboard.press("Tab");
    if (!(await more.evaluate((b) => b === document.activeElement))) await page.keyboard.press("Tab");
    await expect(more).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(rows).toHaveCount(150);
    await expect(rows.nth(100)).toBeFocused();

    // One from further down opens with its changes, also the last that's listed so far.
    await rows.last().press("Enter");
    await expect(dialog.locator(".version-count")).toHaveText("1 change");
    await expect(dialog.getByRole("region", { name: "Selected version" })).toBeVisible();
  });
}

test("an old named version is among the named ones before the list has come to it", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await manyVersions(page, 120);
  await page.evaluate(() => {
    const { history } = window.drusiteMemoryCore!;
    const id = [...history["snaps"].keys()].at(-1)!;
    const all = history.history(id, 600, { limit: 200 }).versions;
    history.name(id, all.at(-2)!.id, "Long ago");
  });
  const dialog = await openHistory(page);
  const rows = dialog.getByRole("option");
  await expect(rows).toHaveCount(50);
  await expect(dialog).not.toContainText("Long ago");
  await dialog.getByRole("switch", { name: "Only named versions" }).click();
  await expect(rows).toHaveCount(1);
  await expect(dialog.getByRole("button", { name: "Show more" })).toHaveCount(0);
  await rows.first().click();
  await expect(dialog.locator(".version-count")).toHaveText("1 change");

  // It can be renamed there, and restored.
  await rows.first().hover();
  await rows.first().getByRole("button", { name: "Rename “Long ago”" }).click();
  await dialog.getByLabel("Version name").fill("The start");
  await page.keyboard.press("Enter");
  await expect(rows.first()).toContainText("The start");
  await dialog.getByRole("button", { name: "Restore this version" }).click();
  await dialog.getByRole("alertdialog").getByRole("button", { name: "Restore" }).click();
  await expect(dialog).toHaveCount(0);
});

test("a short history has nothing more to show", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await manyVersions(page, 3);
  const dialog = await openHistory(page);
  await expect(dialog.getByRole("option")).toHaveCount(3);
  await expect(dialog.getByRole("option").last()).toHaveAttribute("aria-setsize", "3");
  await expect(dialog.getByRole("button", { name: "Show more" })).toHaveCount(0);
});

/** With the memory core and with the real one: every rename is a version of its own. */
test("every version is reached, and an old one is named, opened and restored", async ({ page }) => {
  await page.evaluate(async () => {
    localStorage.setItem("drusite.historyWindow", "0");
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = await core.handle({ type: "listPages" });
    if (pages.type !== "pages") throw new Error(pages.type);
    for (let i = 1; i <= 70; i += 1) await core.handle({ type: "renamePage", page: pages.pages[0]!.id, title: `Draft ${i}` });
  });
  const dialog = await openHistory(page);
  const rows = dialog.getByRole("option");
  await expect(rows).toHaveCount(50);
  // The last that's listed so far has its changes, though the one before it isn't there yet.
  await rows.nth(49).click();
  await expect(dialog.locator(".version-page")).toContainText("Draft 20");
  await expect(dialog.locator(".version-page")).toContainText("Draft 21");
  await dialog.getByRole("button", { name: "Show more" }).click();
  await expect(dialog.getByRole("button", { name: "Show more" })).toHaveCount(0);
  await rows.nth(60).click();
  await expect(dialog.locator(".version-page")).toContainText("Draft 10");

  await rows.nth(60).getByRole("button", { name: "Name this version" }).click();
  await dialog.getByLabel("Version name").fill("The tenth");
  await page.keyboard.press("Enter");
  await expect(rows.nth(60)).toContainText("The tenth");
  await dialog.getByRole("switch", { name: "Only named versions" }).click();
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("The tenth");
  await dialog.getByRole("button", { name: "Restore this version" }).click();
  await dialog.getByRole("alertdialog").getByRole("button", { name: "Restore" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByLabel("Page title")).toHaveValue("Draft 10");
});
