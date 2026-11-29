// SPDX-License-Identifier: AGPL-3.0-or-later

// Several workspaces: the switcher, making one, switching back to the page last open in each,
// renaming, and Members (inviting, roles, the last owner) against the test core's server.

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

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
});

test("a new workspace starts empty, and switching back opens the page last open there", async ({ page }) => {
  await page.getByLabel("Page title").fill("Groceries");
  const switcher = page.getByRole("button", { name: /^Workspace:/ });
  await expect(switcher).toHaveAccessibleName("Workspace: Personal");

  await switcher.click();
  await page.getByRole("menuitem", { name: "New workspace" }).click();
  const dialog = page.getByRole("dialog", { name: "New workspace" });
  await dialog.getByLabel("Name").fill("Work");
  await dialog.getByRole("button", { name: "Make workspace" }).click();
  await expect(switcher).toHaveAccessibleName("Workspace: Work");
  await expect(page.getByText("No pages yet")).toBeVisible();
  await expect(page.locator(".tree").getByText("Groceries")).toHaveCount(0);

  // Back to Personal, at its page.
  await switcher.click();
  await page.getByRole("menuitem", { name: /Personal/ }).click();
  await expect(switcher).toHaveAccessibleName("Workspace: Personal");
  await expect(page.getByLabel("Page title")).toHaveValue("Groceries");
});

test("renaming the workspace in Settings, and Members needs a server", async ({ page }) => {
  const sheet = await openSettings(page, "General");
  const name = sheet.getByLabel("Name and icon");
  await name.fill("Home");
  await sheet.getByRole("button", { name: "Save" }).click();
  await expect(page.getByRole("button", { name: /^Workspace:/ })).toHaveAccessibleName("Workspace: Home");

  await sheet.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "Members" }).click();
  await expect(sheet).toContainText("Sign in to a Drusite server to share Home with other people.");
});

test("inviting people gives a link to send, and roles keep an owner", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.server.addMember("00000000-0000-7000-a000-000000000001", "sam@example.test", "editor");
  });
  const sheet = await openSettings(page, "Members");
  await expect(sheet.locator(".member-row")).toHaveCount(2);
  await expect(sheet).toContainText("You (you)");

  await sheet.getByLabel("Email addresses").fill("kai@example.test, not-an-address");
  await sheet.getByRole("button", { name: "Invite" }).click();
  await expect(sheet.getByRole("alert")).toContainText("isn't an email address");

  await sheet.getByLabel("Email addresses").fill("kai@example.test");
  await sheet.getByRole("button", { name: "Invite" }).click();
  await expect(sheet.getByLabel("Invitation link for kai@example.test")).toHaveValue(/\/join\//);
  await expect(sheet.getByText("Waiting to join")).toBeVisible();
  await expect(sheet.getByText("kai@example.test").first()).toBeVisible();

  // Sam becomes a viewer, then is removed.
  await sheet.getByRole("button", { name: "Role of sam" }).click();
  await page.getByRole("option", { name: "Viewer" }).click();
  await sheet.getByRole("button", { name: "Remove sam" }).click();
  await expect(sheet).toContainText("Their devices delete their copy the next time they connect.");
  await sheet.locator(".member-row").getByRole("button", { name: "Remove", exact: true }).click();
  await expect(sheet.locator(".member-row")).toHaveCount(1);
});
