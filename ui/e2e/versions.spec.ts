// SPDX-License-Identifier: AGPL-3.0-or-later

// The app's version and the server's are in Settings → About, once: Account & sync has no About
// block of its own any more.

import { expect, test } from "@playwright/test";

import { openApp, openSettings } from "./helpers";

test("the versions are in About, not in Account & sync", async ({ page }) => {
  await openApp(page);
  const sheet = await openSettings(page, "Account & sync");
  await expect(sheet.getByRole("group", { name: "About" })).toHaveCount(0);
  await expect(sheet.getByText("App version")).toHaveCount(0);
  await expect(sheet.getByText("Server version")).toHaveCount(0);

  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "ada@example.test",
      phase: "online",
      message: null,
      serverVersion: "0.1.0-alpha.7",
    }),
  );
  await expect(sheet.getByText("ada@example.test").first()).toBeVisible();
  await expect(sheet.getByText("Server version")).toHaveCount(0);

  await sheet.getByRole("navigation", { name: "Settings sections" }).getByRole("button", { name: "About" }).click();
  await expect(sheet.getByText(/^Drusite \d+\.\d+\.\d+/).first()).toBeVisible();
  await expect(sheet.getByText("https://notes.example.test/ · Drusite 0.1.0-alpha.7")).toBeVisible();
});
