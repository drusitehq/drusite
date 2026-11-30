// SPDX-License-Identifier: AGPL-3.0-or-later

// Links in a page: ⌘/Ctrl-click opens a web link in a new tab (the apps open the system's browser
// instead, through the core), a plain click only puts the cursor there and shows the address
// with an Open button, and links Drusite doesn't open (here `file:`) never open.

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

test("a plain click edits, and shows the address with Open", async ({ page }) => {
  let popups = 0;
  page.on("popup", () => popups++);
  await page.locator(".editor a").click();
  const popover = page.getByRole("group", { name: "Link" });
  await expect(popover).toBeVisible();
  await expect(popover).toContainText(DOCS);
  // Still editing: typing goes into the link's text.
  await page.keyboard.type("X");
  await expect(page.locator(".editor .block").first()).toContainText("X");
  expect(popups).toBe(0);

  const popup = page.waitForEvent("popup");
  await popover.getByRole("button", { name: "Open" }).click();
  const opened = await popup;
  await opened.waitForLoadState();
  expect(opened.url()).toBe(DOCS);
  // Open keeps the cursor in the page.
  await expect(page.locator(".editor")).toBeFocused();

  // Moving the cursor out of the link hides it.
  await lineKey(page, "end");
  await expect(popover).toBeHidden();
});

test("Escape or leaving the editor hides the popover", async ({ page }) => {
  await page.locator(".editor a").click();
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
  await expect(popover.getByRole("button", { name: "Open" })).toBeHidden();
  await page.keyboard.press("ArrowLeft");
  await link.click({ modifiers: ["ControlOrMeta"] });
  // Give a tab the time it would take to open.
  await page.waitForTimeout(500);
  expect(popups).toBe(0);
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });
  test.skip(({ browserName }) => browserName === "firefox", "Firefox in Playwright has no touch input");

  test("a tap shows the address, and Open opens it", async ({ page }) => {
    await page.locator(".editor a").tap();
    const popover = page.getByRole("group", { name: "Link" });
    await expect(popover).toBeVisible();
    await expect(popover).toContainText(DOCS);
    const popup = page.waitForEvent("popup");
    await popover.getByRole("button", { name: "Open" }).tap();
    const opened = await popup;
    await opened.waitForLoadState();
    expect(opened.url()).toBe(DOCS);
  });
});
