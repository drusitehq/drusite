// SPDX-License-Identifier: AGPL-3.0-or-later

// Updates & analytics: the page's updates from its history, a view counted after five seconds
// in the foreground, the views chart, and "Show your view history".

import { type Page, expect, test } from "@playwright/test";

import { openApp, wasm } from "./helpers";

async function signIn(page: Page): Promise<void> {
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "you@example.test",
      phase: "online",
      message: null,
      serverVersion: null,
    }),
  );
}

async function openPanel(page: Page) {
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Updates & analytics" }).click();
  const panel = page.getByRole("region", { name: "Updates and analytics" });
  await expect(panel).toBeVisible();
  return panel;
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await openApp(page);
});

test("updates show what changed, version by version", async ({ page }) => {
  test.skip(wasm(), "it moves the in-memory core's clock");
  await page.keyboard.type("A first line");
  await page.evaluate(() => window.drusiteMemoryCore!.history.advance(3600));
  await page.keyboard.press("Enter");
  await page.keyboard.type("Then a second");
  const panel = await openPanel(page);
  await expect(panel.locator(".update")).toHaveCount(2);
  await expect(panel.locator(".update").first().locator("ins")).toContainText("Then a second");
  await expect(panel.locator(".update").last()).toContainText("created");
  await panel.locator(".update").first().getByRole("button", { name: "Open in version history" }).click();
  await expect(page.getByRole("dialog", { name: "Version history" })).toBeVisible();
});

test("all pages need the server, and analytics too", async ({ page }) => {
  const panel = await openPanel(page);
  await panel.getByRole("button", { name: "Which updates" }).click();
  await page.getByRole("option", { name: "All pages" }).click();
  await expect(panel).toContainText("Updates for all pages come from your server.");
  await panel.getByRole("tab", { name: "Analytics" }).click();
  await expect(panel).toContainText("Analytics need your server: views are counted there.");
});

test("a page looked at for five seconds is a view, and view history can be turned off", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.keyboard.type("Read me");
  await page.waitForTimeout(5600);
  const panel = await openPanel(page);
  await panel.getByRole("tab", { name: "Analytics" }).click();
  await expect(panel.getByRole("heading", { name: /Views/ })).toContainText("(1 total)");
  await expect(panel.locator(".chart-bar.members")).toHaveCount(1);
  await expect(panel).toContainText("these are your own views");
  // With someone else in the workspace, viewers show, and you can leave the list.
  await page.evaluate(() => window.drusiteMemoryCore!.server.addMember("00000000-0000-7000-a000-000000000001", "sam@example.test", "editor"));
  await panel.getByRole("tab", { name: "Updates" }).click();
  await panel.getByRole("tab", { name: "Analytics" }).click();
  await expect(panel.locator(".who-row", { hasText: "(you)" })).toHaveCount(1);
  await panel.getByRole("button", { name: "Show your view history" }).click();
  await page.getByRole("option", { name: "Don't allow" }).click();
  await expect(panel.locator(".who-row", { hasText: "(you)" })).toHaveCount(0);
});

test("on a phone the panel takes the whole screen", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const panel = await openPanel(page);
  const box = await panel.boundingBox();
  expect(box?.y).toBe(0);
  expect(box?.height).toBe(844);
  await panel.getByRole("button", { name: "Close" }).click();
  await expect(panel).toBeHidden();
});
