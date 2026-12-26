// SPDX-License-Identifier: AGPL-3.0-or-later

// Settings → General → End-to-end encryption, against the in-memory core: when it can't be
// changed, the dialog says why. Settings covers the page, so nobody would see it there. The
// change itself is in crates/drusite-server/tests/e2ee.rs.

import { expect, test } from "@playwright/test";

import { openApp, openSettings } from "./helpers";

for (const width of [1280, 390]) {
  test(`why encryption can't be turned on is said in the dialog (${width} wide)`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await openApp(page);
    await page.evaluate(() => {
      const core = window.drusiteMemoryCore!;
      core.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.2.1" });
      const handle = core.handle.bind(core);
      core.handle = async (command) => {
        if (command.type === "api" && command.path === "ws/encryption?checks=files") {
          const status = { encryption: "standard", converting: null, documents: 2, documentsLeft: 0, treesLeft: 0, filesLeft: 0, withoutKeys: [], agents: [] };
          return { type: "api", body: JSON.stringify(status) };
        }
        if (command.type === "setEncryption") throw { code: "invalid", message: "Set up encryption first, in Settings → Security." };
        return handle(command);
      };
    });
    if (width < 700) await page.getByRole("button", { name: "Pages", exact: true }).last().click();
    const sheet = await openSettings(page, "General");
    await sheet.getByRole("button", { name: "Turn on end-to-end encryption" }).click();
    const dialog = page.getByRole("dialog", { name: "Turn on end-to-end encryption?" });
    await dialog.getByRole("button", { name: "Turn on" }).click();
    await expect(dialog.getByRole("alert")).toHaveText("Set up encryption first, in Settings → Security.");
    await expect(dialog.getByRole("alert")).toBeInViewport();

    // Asked again, it starts over.
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await sheet.getByRole("button", { name: "Turn on end-to-end encryption" }).click();
    await expect(dialog.getByRole("alert")).toHaveCount(0);
  });
}
