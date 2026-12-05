// SPDX-License-Identifier: AGPL-3.0-or-later

// Links in a page: a click (or ⌘/Ctrl-click) opens a web link in a new tab (the apps open the
// system's browser instead, through the core); hovering one, or the cursor in it, shows its
// address with Copy, Edit and Remove; a tap on a touch screen places the cursor and shows the
// same; links Drusite doesn't open (here `file:`) never open. Making links: typed Markdown, a
// typed address, ⌘K, the selection toolbar's Link, and pasting an address over text.

import { type Page, expect, test } from "@playwright/test";

import { lineKey, openApp } from "./helpers";

const DOCS = "https://docs.example.test/using/pages.html";

/** Pastes `html` into the editor, as a copy from a web page would. */
async function paste(page: Page, html: string): Promise<void> {
  await page.evaluate((html) => {
    const data = new DataTransfer();
    data.setData("text/html", html);
    data.setData("text/plain", html.replace(/<[^>]+>/g, ""));
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: data });
    document.querySelector(".editor")!.dispatchEvent(paste);
  }, html);
}

test.beforeEach(async ({ context, page }) => {
  // Nothing leaves the machine: the new tab gets a stand-in page.
  await context.route("https://docs.example.test/**", (route) =>
    route.fulfill({ contentType: "text/html", body: "<title>Docs</title>Docs" }),
  );
  await openApp(page);
  await paste(page, `<p>Read <a href="${DOCS}">the docs</a> first.</p>`);
  await expect(page.locator(".editor a")).toHaveText("the docs");
});

test("a web link shows where it goes", async ({ page }) => {
  await expect(page.locator(".editor a")).toHaveAttribute("title", DOCS);
});

test("⌘/Ctrl-click on a web link opens it in a new tab", async ({ page }) => {
  const popup = page.waitForEvent("popup");
  await page.locator(".editor a").click({ modifiers: ["ControlOrMeta"] });
  const opened = await popup;
  await opened.waitForLoadState();
  expect(opened.url()).toBe(DOCS);
  // The page itself stays where it was.
  await expect(page.locator(".editor")).toBeVisible();
});

test("a click opens a web link; hovering shows its address, Copy, Edit and Remove", async ({ page }) => {
  const link = page.locator(".editor a");
  await link.hover();
  const popover = page.getByRole("group", { name: "Link" });
  await expect(popover).toBeVisible();
  await expect(popover).toContainText(DOCS);
  await expect(popover.getByRole("button", { name: "Copy link" })).toBeVisible();
  await expect(popover.getByRole("button", { name: "Edit link" })).toBeVisible();
  await expect(popover.getByRole("button", { name: "Remove link" })).toBeVisible();

  const popup = page.waitForEvent("popup");
  await link.click();
  const opened = await popup;
  await opened.waitForLoadState();
  expect(opened.url()).toBe(DOCS);
  await expect(page.locator(".editor")).toBeVisible();
});

test("with the cursor in a link, the popover's address opens it", async ({ page }) => {
  // The cursor in the link, by the keyboard: the popover shows for it too.
  await lineKey(page, "end");
  for (let i = 0; i < 9; i++) await page.keyboard.press("ArrowLeft");
  const popover = page.getByRole("group", { name: "Link" });
  await expect(popover).toBeVisible();
  const popup = page.waitForEvent("popup");
  await popover.getByRole("button", { name: /^Open / }).click();
  const opened = await popup;
  await opened.waitForLoadState();
  expect(opened.url()).toBe(DOCS);
  await expect(page.locator(".editor")).toBeFocused();
});

test("Edit changes a link in place, and Remove keeps the text", async ({ page }) => {
  await lineKey(page, "end");
  for (let i = 0; i < 9; i++) await page.keyboard.press("ArrowLeft");
  const popover = page.getByRole("group", { name: "Link" });
  await popover.getByRole("button", { name: "Edit link" }).click();
  const form = page.getByRole("dialog", { name: "Link" });
  await expect(form.getByLabel("Link address or page")).toBeFocused();
  await form.getByLabel("Link address or page").fill("docs.example.test/guide");
  await form.getByLabel("Link text").fill("the guide");
  await page.keyboard.press("Enter");
  await expect(form).toBeHidden();
  await expect(page.locator(".editor a")).toHaveText("the guide");
  await expect(page.locator(".editor a")).toHaveAttribute("href", "https://docs.example.test/guide");

  await page.locator(".editor a").hover();
  await popover.getByRole("button", { name: "Remove link" }).click();
  await expect(page.locator(".editor a")).toHaveCount(0);
  await expect(page.locator(".editor .block").first()).toHaveText("Read the guide first.");
});

test("Escape or leaving the editor hides the popover", async ({ page }) => {
  await lineKey(page, "end");
  for (let i = 0; i < 9; i++) await page.keyboard.press("ArrowLeft");
  const popover = page.getByRole("group", { name: "Link" });
  await expect(popover).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(popover).toBeHidden();
  await expect(page.locator(".editor")).toBeFocused();
  // It stays closed while the cursor moves in that link, and comes back once it's been out.
  await page.keyboard.press("ArrowLeft");
  await expect(popover).toBeHidden();
  await lineKey(page, "end");
  // Back over " first." into "the docs".
  for (let i = 0; i < 8; i++) await page.keyboard.press("ArrowLeft");
  await expect(popover).toBeVisible();
  await page.getByLabel("Page title").click();
  await expect(popover).toBeHidden();
});

test("a link Drusite doesn't open never opens", async ({ page }) => {
  await lineKey(page, "end");
  await page.keyboard.press("Enter");
  await paste(page, `<p><a href="file:///etc/passwd">passwords</a></p>`);
  const link = page.locator(".editor a", { hasText: "passwords" });
  await expect(link).toHaveAttribute("href", "file:///etc/passwd");
  let popups = 0;
  page.on("popup", () => popups++);
  await link.click();
  const popover = page.getByRole("group", { name: "Link" });
  await expect(popover).toContainText("doesn't open this kind of link");
  await expect(popover.getByRole("button", { name: /^Open / })).toHaveCount(0);
  await page.keyboard.press("ArrowLeft");
  await link.click({ modifiers: ["ControlOrMeta"] });
  // Give a tab the time it would take to open.
  await page.waitForTimeout(500);
  expect(popups).toBe(0);
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });
  test.skip(({ browserName }) => browserName === "firefox", "Firefox in Playwright has no touch input");

  test("a tap places the cursor and shows the address, which opens it", async ({ page }) => {
    let popups = 0;
    page.on("popup", () => popups++);
    await page.locator(".editor a").tap();
    const popover = page.getByRole("group", { name: "Link" });
    await expect(popover).toBeVisible();
    await expect(popover).toContainText(DOCS);
    // The tap itself opened nothing: it put the cursor in the link, for editing.
    await page.waitForTimeout(300);
    expect(popups).toBe(0);
    const popup = page.waitForEvent("popup");
    await popover.getByRole("button", { name: /^Open / }).tap();
    const opened = await popup;
    await opened.waitForLoadState();
    expect(opened.url()).toBe(DOCS);
  });
});

test.describe("making links", () => {
  test("typing [text](url) makes a link, and so does an address followed by a space or Enter", async ({ page }) => {
    await lineKey(page, "end");
    await page.keyboard.press("Enter");
    await page.keyboard.type("see [the site](https://example.test/a) and https://example.test/b next");
    await page.keyboard.press("Enter");
    await page.keyboard.type("last https://example.test/c");
    await page.keyboard.press("Enter");
    const links = page.locator(".editor a");
    await expect(links).toHaveCount(4);
    await expect(links.nth(1)).toHaveText("the site");
    await expect(links.nth(1)).toHaveAttribute("href", "https://example.test/a");
    await expect(links.nth(2)).toHaveAttribute("href", "https://example.test/b");
    await expect(links.nth(3)).toHaveAttribute("href", "https://example.test/c");
  });

  test("⌘K on selected text links it; elsewhere ⌘K is still search", async ({ page }) => {
    await lineKey(page, "end");
    await page.keyboard.press("Enter");
    await page.keyboard.type("go to drusite");
    for (let i = 0; i < 7; i++) await page.keyboard.press("Shift+ArrowLeft");
    await page.waitForTimeout(100);
    await page.keyboard.press("ControlOrMeta+k");
    const form = page.getByRole("dialog", { name: "Link" });
    await expect(form.getByLabel("Link text")).toHaveValue("drusite");
    await page.keyboard.type("drusite.dev");
    await page.keyboard.press("Enter");
    await expect(page.locator(".editor a", { hasText: "drusite" })).toHaveAttribute("href", "https://drusite.dev");
    // Nothing selected and not in a link: search.
    await page.keyboard.press("Enter");
    await page.keyboard.press("ControlOrMeta+k");
    await expect(page.getByRole("dialog", { name: /search/i })).toBeVisible();
  });

  test("the selection toolbar's Link, and pasting an address over text", async ({ page }) => {
    await lineKey(page, "end");
    await page.keyboard.press("Enter");
    await page.keyboard.type("one two");
    const block = page.locator(".editor .block").nth(1);
    // Double-click selects "two"; the toolbar shows over it.
    await block.getByText("one two").dblclick({ position: { x: 50, y: 8 } });
    const toolbar = page.getByRole("toolbar", { name: "Format", exact: true });
    await expect(toolbar).toBeVisible();
    await toolbar.getByRole("button", { name: "Link" }).click();
    const form = page.getByRole("dialog", { name: "Link" });
    await page.keyboard.type("example.test/two");
    await page.keyboard.press("Enter");
    await expect(form).toBeHidden();
    await expect(block.locator("a")).toHaveAttribute("href", "https://example.test/two");

    // Pasting an address over selected text links it, keeping the text.
    await lineKey(page, "start");
    for (let i = 0; i < 3; i++) await page.keyboard.press("Shift+ArrowRight");
    await page.waitForTimeout(100);
    await page.evaluate(() => {
      const data = new DataTransfer();
      data.setData("text/plain", "https://example.test/one");
      const paste = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(paste, "clipboardData", { value: data });
      document.querySelector(".editor")!.dispatchEvent(paste);
    });
    await expect(block.locator("a").first()).toHaveText("one");
    await expect(block.locator("a").first()).toHaveAttribute("href", "https://example.test/one");
  });
});
