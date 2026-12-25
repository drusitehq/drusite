// SPDX-License-Identifier: AGPL-3.0-or-later

// The app's frame: the account menu at the foot of the sidebar, and the sidebar closing and
// resizing.

import { expect, test } from "@playwright/test";

import { fromAccountMenu, openApp } from "./helpers";

test.beforeEach(async ({ page }) => {
  await openApp(page);
});

test("the account menu says who and where, and leads to Settings, the trash and signing in", async ({ page }) => {
  const button = page.getByRole("button", { name: /^Account:/ });
  await button.click();
  const menu = page.getByRole("menu", { name: "Account" });
  await expect(menu.getByText("Not signed in")).toBeVisible();
  await expect(button).toContainText("Not signed in");
  await expect(menu.getByRole("menuitem")).toHaveText([/Settings/, /Trash/, /Sign in to sync/]);
  await page.keyboard.press("Escape");
  await expect(menu).toBeHidden();

  await fromAccountMenu(page, "Trash");
  await expect(page.getByRole("dialog", { name: "Trash" })).toBeVisible();
  await page.getByRole("dialog", { name: "Trash" }).getByRole("button", { name: "Close" }).click();

  await fromAccountMenu(page, "Sign in to sync");
  await expect(page.getByRole("dialog", { name: "Settings" }).getByRole("heading", { name: "Account" })).toBeVisible();
});

test("the sidebar closes and opens, from its button and with the keyboard", async ({ page }) => {
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  await page.getByRole("button", { name: "Close sidebar" }).click();
  await expect(sidebar).toBeHidden();
  await page.getByRole("button", { name: "Open sidebar" }).click();
  await expect(sidebar).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Backslash");
  await expect(sidebar).toBeHidden();
  // It stays closed after a reload.
  await page.reload();
  await expect(page.getByRole("button", { name: "Open sidebar" })).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Backslash");
  await expect(sidebar).toBeVisible();
});

test("dragging the sidebar's edge resizes it, within limits, and the width is kept", async ({ page }) => {
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const edge = page.getByRole("separator", { name: "Resize sidebar" });
  const width = async () => (await sidebar.boundingBox())!.width;
  expect(Math.round(await width())).toBe(248);

  const drag = async (dx: number) => {
    const b = (await edge.boundingBox())!;
    await page.mouse.move(b.x + b.width / 2, b.y + 200);
    await page.mouse.down();
    await page.mouse.move(b.x + b.width / 2 + dx / 2, b.y + 200);
    await page.mouse.move(b.x + b.width / 2 + dx, b.y + 200);
    await page.mouse.up();
  };
  await drag(100);
  await expect.poll(width).toBeCloseTo(348, 0);
  await drag(400);
  await expect.poll(width).toBeCloseTo(480, 0);
  await page.reload();
  await expect.poll(width).toBeCloseTo(480, 0);

  // With the keyboard, too, once what was open is again: Home, or the untitled page, which puts the
  // keyboard in its title as it opens.
  await expect(page.locator('[aria-label="Page title"]:focus').or(page.getByRole("button", { name: "Customize" }))).toBeVisible();
  await edge.focus();
  await page.keyboard.press("ArrowLeft");
  await expect.poll(width).toBeCloseTo(464, 0);

  // Dragging well past the narrowest stops there: the sidebar stays open.
  await drag(-450);
  await expect(sidebar).toBeVisible();
  await expect.poll(width).toBeCloseTo(200, 0);

  // A click on the edge closes it, and it opens again as wide as it was.
  await edge.click();
  await expect(sidebar).toBeHidden();
  await page.getByRole("button", { name: "Open sidebar" }).click();
  await expect.poll(width).toBeCloseTo(200, 0);
  await edge.click();
  await expect(sidebar).toBeHidden();
});

test("on a phone, every row of Settings' list is drawn the same", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Pages", exact: true }).last().click();
  await fromAccountMenu(page, "Settings");
  const rows = page.getByRole("navigation", { name: "Settings sections" }).locator(".settings-nav-row");
  await expect(rows.first()).toHaveText(/Account & sync/);
  // Not hovering any of them (the pointer is left where Settings was, over the last row).
  await page.mouse.move(0, 0);
  // Account & sync, the section a desktop opens on, used to lose its card here. (Polled: the
  // row the pointer left fades back over a moment.)
  const backgrounds = () => rows.evaluateAll((all) => all.map((r) => getComputedStyle(r).backgroundColor));
  await expect.poll(async () => new Set(await backgrounds()).size).toBe(1);
  expect((await backgrounds())[0]).not.toBe("rgba(0, 0, 0, 0)");
});

test("on a phone, a long Settings section scrolls, and its boxes go under their labels", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 600 });
  await page.getByRole("button", { name: "Pages", exact: true }).last().click();
  await fromAccountMenu(page, "Settings");
  await page.getByRole("navigation", { name: "Settings sections" }).getByText("AI", { exact: true }).click();
  const body = page.locator(".settings-page-body");
  await expect(body).toContainText("Extra instructions for summaries");
  // The section is taller than the screen: its body scrolls, rather than the window clipping it.
  const scrolled = await body.evaluate((b) => {
    b.scrollTop = 200;
    return b.scrollTop;
  });
  expect(scrolled).toBeGreaterThan(0);
  // The instructions box takes the row's width under its label, not a sliver beside it.
  const label = await page.locator("label[for='ai-instructions']").boundingBox();
  const box = await page.locator("#ai-instructions").boundingBox();
  expect(box!.y).toBeGreaterThanOrEqual(label!.y + label!.height);
  expect(box!.width).toBeGreaterThan(300);
});

test("a menu opens with nothing lit, and the arrow keys light its items", async ({ page }) => {
  const button = page.getByRole("button", { name: /^Account:/ });
  const menu = page.getByRole("menu", { name: "Account" });
  const lit = menu.locator(".menu-item.active");
  await button.click();
  await expect(menu).toBeVisible();
  // Clicked open: no item is lit until the pointer or a key picks one.
  await expect(lit).toHaveCount(0);
  await page.keyboard.press("ArrowDown");
  await expect(lit).toHaveText(/Settings/);
  await page.keyboard.press("Escape");
  await button.click();
  // Up from nothing lights the last item.
  await page.keyboard.press("ArrowUp");
  await expect(lit).toHaveText(/Sign in to sync/);
  await page.keyboard.press("ArrowDown");
  await expect(lit).toHaveText(/Settings/);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog", { name: "Settings" })).toBeVisible();
});

test("the browser tab has Drusite's icon", async ({ page, request }) => {
  const icons = page.locator('head link[rel="icon"]');
  await expect(icons).toHaveCount(2);
  for (const href of await icons.evaluateAll((links) => links.map((l) => (l as HTMLLinkElement).href))) {
    const res = await request.get(href);
    expect(res.status()).toBe(200);
    expect(res.headers()["content-type"]).toContain("image/png");
  }
  await expect(page.locator('head link[rel="apple-touch-icon"]')).toHaveCount(1);
});
