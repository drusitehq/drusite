// SPDX-License-Identifier: AGPL-3.0-or-later

// A page's icon, cover and description, as Notion has them above a title: added from the row that
// shows on hover, changed from their pickers, kept in the page list (so the sidebar, the
// breadcrumb and search show the icon), and taken away again.

import { expect, test } from "@playwright/test";

import { makePage, openApp } from "./helpers";

const fixture = (name: string) => new URL(`fixtures/${name}`, import.meta.url).pathname;

test("a page gets an icon, a cover and a description, and loses them", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Alps trip");
  const article = page.locator("article.page");
  await article.hover();

  // An icon: Add icon picks one at once; the picker searches by name.
  await page.getByRole("button", { name: "Add icon" }).click();
  const change = page.getByRole("button", { name: "Change icon" });
  await expect(change).toBeVisible();
  await change.click();
  const picker = page.getByRole("dialog", { name: "Page icon" });
  await expect(picker.getByLabel("Search emoji")).toBeFocused();
  await page.keyboard.type("snow-capped");
  await picker.getByRole("button", { name: "snow-capped mountain" }).click();
  await expect(picker).toHaveCount(0);
  await expect(change).toContainText("🏔️");
  await expect(page.locator(".tree-row.current .tree-page-icon")).toHaveText("🏔️");
  await expect(page.locator(".breadcrumb .crumb.current")).toContainText("🏔️");
  // The top bar's icon is the sidebar's size, as far from the title and level with it.
  const spacing = (icon: string, title: string) =>
    page.evaluate(
      ([i, t]) => {
        const a = document.querySelector(i!)!.getBoundingClientRect();
        const b = document.querySelector(t!)!.getBoundingClientRect();
        return { size: Math.round(a.width), gap: Math.round(b.left - a.right), off: Math.abs(Math.round((a.top + a.bottom) / 2 - (b.top + b.bottom) / 2)) };
      },
      [icon, title],
    );
  const crumb = await spacing(".crumb.current .page-icon", ".crumb.current .crumb-text");
  expect(crumb).toEqual(await spacing(".tree-row.current .tree-page-icon", ".tree-row.current .tree-title"));
  expect(crumb.off).toBe(0);

  // A cover: Add cover puts a gradient there; Change cover takes a picture instead.
  await article.hover();
  await page.getByRole("button", { name: "Add cover" }).click();
  const cover = page.getByTestId("page-cover");
  await expect(cover).toBeVisible();
  await cover.hover();
  await page.getByRole("button", { name: "Change cover" }).click();
  const covers = page.getByRole("dialog", { name: "Page cover" });
  await covers.getByRole("button", { name: "Sea" }).click();
  await expect(cover).toHaveAttribute("style", /linear-gradient/);
  await cover.hover();
  await page.getByRole("button", { name: "Change cover" }).click();
  const chooser = page.waitForEvent("filechooser");
  await covers.getByRole("button", { name: "Upload a picture" }).click();
  await (await chooser).setFiles(fixture("beach.png"));
  const picture = cover.locator(".page-cover-image");
  await expect(picture).toHaveAttribute("src", /^blob:/);
  await expect(page.getByRole("button", { name: "Reposition" })).toBeAttached();

  // Moving the picture: the arrow keys, then Escape puts it back and Enter keeps it.
  await cover.hover();
  await page.getByRole("button", { name: "Reposition" }).click();
  await expect(cover.getByRole("status")).toContainText("Drag the picture");
  await page.keyboard.press("ArrowDown");
  await expect(picture).toHaveAttribute("style", /50% 45%/);
  await page.keyboard.press("Escape");
  await expect(picture).toHaveAttribute("style", /50% 50%/);
  await cover.hover();
  await page.getByRole("button", { name: "Reposition" }).click();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("Enter");
  await expect(cover.getByRole("status")).toHaveCount(0);
  await expect
    .poll(() => page.evaluate(async () => (await (window.drusiteMemoryCore ?? window.drusiteWebCore)!.handle({ type: "listPages" })) as unknown))
    .toMatchObject({ pages: [{ title: "Alps trip", cover: { position: 55, image: { type: "image" } } }] });

  // A description, under the title; Enter goes on to the page's text.
  await article.hover();
  await page.getByRole("button", { name: "Add description" }).click();
  const description = page.getByLabel("Page description");
  await expect(description).toBeFocused();
  await page.keyboard.type("Ten days in the mountains.");
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor")).toBeFocused();
  await expect(description).toHaveValue("Ten days in the mountains.");
  await expect(page.getByRole("button", { name: "Add description" })).toHaveCount(0);

  // Another page, and back: it all stays.
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await expect(page.getByTestId("page-cover")).toHaveCount(0);
  await page.locator(".tree-row", { hasText: "Alps trip" }).click();
  await expect(page.getByLabel("Page description")).toHaveValue("Ten days in the mountains.");
  await expect(page.getByRole("button", { name: "Change icon" })).toContainText("🏔️");

  // Taken away: the icon from its picker, the cover from its, the description by emptying it.
  await page.getByRole("button", { name: "Change icon" }).click();
  await page.getByRole("dialog", { name: "Page icon" }).getByRole("button", { name: "Remove" }).click();
  await expect(page.getByRole("button", { name: "Change icon" })).toHaveCount(0);
  await expect(page.locator(".tree-row.current .tree-page-icon")).not.toHaveText("🏔️");
  await page.getByTestId("page-cover").hover();
  await page.getByRole("button", { name: "Change cover" }).click();
  await page.getByRole("dialog", { name: "Page cover" }).getByRole("button", { name: "Remove" }).click();
  await expect(page.getByTestId("page-cover")).toHaveCount(0);
  await page.getByLabel("Page description").fill("");
  await page.locator(".editor").click();
  await expect(page.getByLabel("Page description")).toHaveCount(0);
});

test("a long title wraps at a narrow width instead of being cut off", async ({ page }) => {
  await page.setViewportSize({ width: 380, height: 760 });
  await openApp(page);
  const title = page.getByLabel("Page title");
  const long = "A title long enough to need several lines on a phone's narrow screen";
  await title.fill(long);
  // It's one line of text, whatever is pasted, and it shows all of it.
  await expect(title).toHaveValue(long);
  const fits = (sel: string) =>
    page.locator(sel).evaluate((el: HTMLTextAreaElement) => ({ lines: el.clientHeight / parseFloat(getComputedStyle(el).lineHeight), cut: el.scrollHeight > el.clientHeight + 1 }));
  let t = await fits(".page-title");
  expect(t.lines).toBeGreaterThan(1.5);
  expect(t.cut).toBe(false);

  // Enter goes on to the page's text rather than breaking the title.
  await title.press("End");
  await title.press("Enter");
  await expect(title).toHaveValue(long);

  // Wider, it takes fewer lines: it fits again when the width changes.
  await page.setViewportSize({ width: 1200, height: 760 });
  await expect.poll(async () => (await fits(".page-title")).lines).toBeLessThan(t.lines);
  await page.setViewportSize({ width: 380, height: 760 });
  await expect.poll(async () => (await fits(".page-title")).cut).toBe(false);
  t = await fits(".page-title");
  expect(t.lines).toBeGreaterThan(1.5);
});
