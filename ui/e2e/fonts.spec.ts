// SPDX-License-Identifier: AGPL-3.0-or-later

// Fonts by area on the in-memory core's stand-in server: signed out there's nothing to choose.
// Signed in, a serif for the interface changes the sidebar and the slash menu but not a page; an
// installed font for pages changes its title and text but not the sidebar; a file that isn't a
// font is refused; removing the font sends pages back to the default; signing out forgets them.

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

/** The CSS font-family each area is drawn in: the interface (the sidebar) and a page's title and text. */
async function fonts(page: Page) {
  return page.evaluate(() => {
    const f = (sel: string) => getComputedStyle(document.querySelector(sel)!).fontFamily;
    return { sidebar: f('[aria-label="Sidebar"]'), title: f(".page-title"), body: f(".editor") };
  });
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

  // Rows by area: the interface, pages and code.
  await expect(group.locator("#font-interface")).toBeVisible();
  await expect(group.locator("#font-heading")).toHaveCount(0);

  // A built-in serif for the interface: the sidebar changes, a page doesn't.
  await group.locator("#font-interface").click();
  await page.getByRole("option", { name: "Serif" }).click();
  await expect.poll(async () => (await fonts(page)).sidebar).toContain("ui-serif");
  expect((await fonts(page)).title).toMatch(/^ui-sans-serif/);
  expect((await fonts(page)).body).toMatch(/^ui-sans-serif/);

  // A file that isn't a font is refused, and says why.
  await group.locator("input[type=file]").setInputFiles({ name: "notes.ttf", mimeType: "font/ttf", buffer: NodeBuffer.from("not a font at all") });
  await expect(group.getByRole("status")).toContainText("notes.ttf: This isn't a font file");
  await expect(group.getByTestId("installed-font")).toHaveCount(0);

  // An installed font for pages: the title and the text change, the interface doesn't.
  await group.locator("input[type=file]").setInputFiles({ name: "Ada Sans.woff2", mimeType: "font/woff2", buffer: WOFF2 });
  await expect(group.getByRole("status")).toContainText("Installed Ada Sans.");
  await expect(group.getByTestId("installed-font")).toHaveCount(1);
  await group.locator("#font-pages").click();
  await page.getByRole("option", { name: "Ada Sans" }).click();
  await expect.poll(async () => (await fonts(page)).body).toMatch(/^"?Drusite Ada Sans"?, ui-sans-serif/);
  expect((await fonts(page)).title).toMatch(/^"?Drusite Ada Sans"?, ui-sans-serif/);
  expect((await fonts(page)).sidebar).toContain("ui-serif");

  // The slash menu, opened in a page, is the interface's.
  await page.keyboard.press("Escape");
  await page.locator(".editor").click();
  await page.keyboard.type("/");
  const slash = page.locator(".slash-menu");
  await expect(slash).toBeVisible();
  expect(await slash.evaluate((el) => getComputedStyle(el).fontFamily)).toContain("ui-serif");
  await page.keyboard.press("Escape");

  // Removing the font: pages go back to the default, the interface keeps its own.
  sheet = await openSettings(page, "Appearance");
  await group.getByTestId("installed-font").getByRole("button", { name: "Remove" }).click();
  await expect(group.getByRole("status")).toContainText("Text that used it is back to the default");
  await expect.poll(async () => (await fonts(page)).body).toMatch(/^ui-sans-serif/);
  await expect(group.locator("#font-pages")).toContainText("Default");
  expect((await fonts(page)).sidebar).toContain("ui-serif");

  // Signing out forgets the account's fonts on this device.
  await page.keyboard.press("Escape");
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({ server: null, email: null, phase: "signedOut", message: null, serverVersion: null }),
  );
  await expect.poll(async () => (await fonts(page)).sidebar).toMatch(/^ui-sans-serif/);
});

/** A distinct font file for the stand-in server, which tells files apart by their bytes. */
function fontFile(name: string) {
  return { name, mimeType: "font/woff2", buffer: NodeBuffer.from(`wOF2${name}${"\0".repeat(60)}`) };
}

test("installed fonts are listed by family, each opening into its files", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await openApp(page);
  await signIn(page);
  const sheet = await openSettings(page, "Appearance");
  const group = sheet.getByRole("group", { name: "Fonts" });
  await expect(group).toContainText("None yet");

  // Install sits in the section's header, whatever is listed under it.
  const files = group.locator("input[type=file]");
  await files.setInputFiles([fontFile("Ada Sans.woff2"), fontFile("Ada Sans-Bold.woff2"), fontFile("Ada Sans-Italic.woff2"), fontFile("Brine.woff2")]);
  await expect(group.getByRole("status")).toContainText("Installed Ada Sans, Brine.");
  await expect(group).toContainText("2 families · 4 files");
  const families = group.getByTestId("installed-family");
  await expect(families).toHaveCount(2);

  // A family of one file shows it in its row; one of several shows how many, closed.
  await expect(families.nth(1)).toContainText("Brine");
  await expect(families.nth(1)).toContainText("Regular · WOFF2");
  const ada = families.nth(0);
  await expect(ada).toContainText("3 styles");
  await expect(group.getByTestId("installed-font")).toHaveCount(1);
  await ada.getByRole("button", { name: /Ada Sans/ }).click();
  await expect(ada.getByTestId("installed-font")).toHaveCount(3);
  await expect(ada.getByTestId("installed-font").first()).toContainText("Regular");

  // One file goes; then the rest of the family, after a second click.
  await ada.getByRole("button", { name: "Remove Ada Sans Bold" }).click();
  await expect(ada).toContainText("2 styles");
  await ada.getByRole("button", { name: "Remove family…" }).click();
  await ada.getByRole("button", { name: "Remove all 2 files" }).click();
  await expect(group.getByRole("status")).toContainText("Removed Ada Sans.");
  await expect(families).toHaveCount(1);

  // With many families, a filter narrows the list.
  await expect(group.getByLabel("Filter installed fonts")).toHaveCount(0);
  await files.setInputFiles(["Cobalt", "Dune", "Ember", "Fjord", "Garnet"].map((f) => fontFile(`${f}.woff2`)));
  await expect(families).toHaveCount(6);
  await group.getByLabel("Filter installed fonts").fill("fj");
  await expect(families).toHaveCount(1);
  await expect(families).toContainText("Fjord");
  await group.getByLabel("Filter installed fonts").fill("nothing like it");
  await expect(group).toContainText("No installed font matches");
});
