// SPDX-License-Identifier: AGPL-3.0-or-later

// Private pages and sharing one page: the sidebar's sections, Move to Private and back, and the
// Share popover's Invite tab, against the test core's server.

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

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await openApp(page);
  await page.getByLabel("Page title").fill("Salary review");
});

test("signed out there are no sections and no Move to Private", async ({ page }) => {
  await expect(page.getByRole("navigation", { name: "Pages" })).toBeVisible();
  await page.getByRole("button", { name: "Page actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Move to Private" })).toHaveCount(0);
});

test("a page moves to Private and back, and says who can see it", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Move to Private" }).click();
  const privateTree = page.getByRole("navigation", { name: "Private pages" });
  await expect(privateTree.getByText("Salary review")).toBeVisible();
  await expect(page.locator(".page-access-line")).toContainText("Only you can see this page");

  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Move to Workspace" }).click();
  await expect(privateTree).toHaveCount(0);
  await expect(page.locator(".page-access-line")).toHaveCount(0);
});

test("Share › Invite adds people to a page, and a guest gets a link", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate(() => window.drusiteMemoryCore!.server.addMember("00000000-0000-7000-a000-000000000001", "sam@example.test", "editor"));
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Move to Private" }).click();
  await page.getByRole("button", { name: "Share" }).first().click();
  const share = page.getByRole("dialog", { name: "Share" });
  await expect(share.getByRole("tab", { name: "Invite" })).toHaveAttribute("aria-selected", "true");
  await expect(share).toContainText("Only you can see");

  // A member: added at once.
  await share.getByLabel("Email addresses to share with").fill("sam@example.test");
  await share.getByRole("button", { name: "Invite" }).click();
  await expect(share.locator(".share-person")).toHaveCount(2);
  await expect(page.getByRole("navigation", { name: "Shared with me pages" }).getByText("Salary review")).toBeVisible();

  // Someone outside the workspace: a guest, with a link to send.
  await share.getByLabel("Email addresses to share with").fill("kai@other.test");
  await share.getByRole("button", { name: "Invite" }).click();
  await expect(share.getByLabel("Link for kai@other.test")).toHaveValue(/\/join\//);
  await expect(share.locator(".share-person", { hasText: "Guest" })).toHaveCount(1);

  // The Publish tab is still there.
  await share.getByRole("tab", { name: "Publish" }).click();
  await expect(share.getByText("Publish to web")).toBeVisible();
});
