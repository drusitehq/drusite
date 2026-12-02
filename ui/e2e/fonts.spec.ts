// SPDX-License-Identifier: AGPL-3.0-or-later

// Fonts on the in-memory core's stand-in server: signed out there's nothing to choose; signed
// in, a built-in serif for headings and an installed font for body text show in the page, a
// file that isn't a font is refused, and removing the font sends body text back to the default.

import { type FileChooser, type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

async function signIn(page: Page) {
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "ada@example.test",
      phase: "online",
      message: null,
      serverVersion: "1.3.3",
    }),
  );
}

/** The CSS font-family the page title and the body text are drawn in. */
async function fonts(page: Page) {
  return page.evaluate(() => ({
    title: getComputedStyle(document.querySelector(".page-title")!).fontFamily,
    body: getComputedStyle(document.querySelector(".editor")!).fontFamily,
  }));
}

/** What Playwright takes as a file's bytes (a Node Buffer; the UI's types don't include Node's). */
type Bytes = Extract<Parameters<FileChooser["setFiles"]>[0], { buffer: unknown }>["buffer"];
const NodeBuffer = (globalThis as unknown as { Buffer: { from(s: string): Bytes } }).Buffer;

/** A font file's first bytes, enough for the stand-in server (the real one parses it). */
const WOFF2 = NodeBuffer.from(`wOF2${"\0".repeat(60)}`);

test("fonts are chosen and installed in the account, and fall back when removed", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await openApp(page);

  let sheet = await openSettings(page, "Appearance");
  const group = sheet.getByRole("group", { name: "Fonts" });
  await expect(group).toContainText("Sign in to a Drusite server to choose them");
  await page.keyboard.press("Escape");

  await signIn(page);
  sheet = await openSettings(page, "Appearance");
  await expect(group).toContainText("Kept in your account");
  await expect(group).toContainText("None yet");

  // A built-in serif for headings.
  await group.locator("#font-heading").click();
  await page.getByRole("option", { name: "Serif" }).click();
  await expect.poll(async () => (await fonts(page)).title).toContain("ui-serif");
  expect((await fonts(page)).body).toContain("ui-sans-serif");

  // A file that isn't a font is refused, and says why.
  await group.locator("input[type=file]").setInputFiles({ name: "notes.ttf", mimeType: "font/ttf", buffer: NodeBuffer.from("not a font at all") });
  await expect(group.getByRole("status")).toContainText("notes.ttf: This isn't a font file");
  await expect(group.getByTestId("installed-font")).toHaveCount(0);

  // An installed font, chosen for body text.
  await group.locator("input[type=file]").setInputFiles({ name: "Ada Sans.woff2", mimeType: "font/woff2", buffer: WOFF2 });
  await expect(group.getByRole("status")).toContainText("Installed Ada Sans.");
  await expect(group.getByTestId("installed-font")).toHaveCount(1);
  await group.locator("#font-body").click();
  await page.getByRole("option", { name: "Ada Sans" }).click();
  await expect.poll(async () => (await fonts(page)).body).toMatch(/^"?Drusite Ada Sans"?, ui-sans-serif/);
  // Headings keep their own choice.
  expect((await fonts(page)).title).toContain("ui-serif");

  // Removing it: body text goes back to the default.
  await group.getByTestId("installed-font").getByRole("button", { name: "Remove" }).click();
  await expect(group.getByRole("status")).toContainText("Text that used it is back to the default");
  await expect.poll(async () => (await fonts(page)).body).toMatch(/^ui-sans-serif/);
  await expect(group.locator("#font-body")).toContainText("Default");

  // Signing out forgets the account's fonts on this device.
  await page.keyboard.press("Escape");
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({ server: null, email: null, phase: "signedOut", message: null, serverVersion: null }),
  );
  await expect.poll(async () => (await fonts(page)).title).toMatch(/^ui-sans-serif/);
});
