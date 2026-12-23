// SPDX-License-Identifier: AGPL-3.0-or-later

// Attachments: `/file` picks files, an image shows inline and a document as a card, and the
// block's text is the caption.

import { readFileSync } from "node:fs";

import { expect, test } from "@playwright/test";

import { openApp } from "./helpers";

// A 1×1 PNG (also e2e/fixtures/beach.png).
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8DwHwAFBQIAX8jx0gAAAABJRU5ErkJggg==";
const fixture = (name: string) => new URL(`fixtures/${name}`, import.meta.url).pathname;

test("/file attaches an image and a document, each with a caption", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Trip photos");
  await page.keyboard.press("Enter");
  const chooser = page.waitForEvent("filechooser");
  await page.keyboard.type("/file ");
  await (await chooser).setFiles([fixture("beach.png"), fixture("tickets.pdf")]);

  const image = page.locator(".editor .attachment-image");
  await expect(image).toHaveAttribute("alt", "beach.png");
  await expect(image).toHaveAttribute("src", /^blob:/);
  await expect.poll(() => image.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(1);
  const card = page.locator(".editor .attachment-card");
  await expect(card).toContainText("tickets.pdf");
  await expect(card).toContainText("16 B");
  await expect(card).toHaveAttribute("download", "tickets.pdf");

  // The cursor waits on a new line below; the caption is the block's own text.
  await page.keyboard.type("After the files");
  await expect(page.locator(".editor .block").last()).toHaveText("After the files");
  await page.locator(".editor .block-attachment .attachment-caption").first().click();
  await page.keyboard.type("Low tide");
  await expect(page.locator(".editor .block-attachment").first()).toContainText("Low tide");
});

test("pasting an image attaches it", async ({ page }) => {
  await openApp(page);
  await page.evaluate((b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], "pasted.png", { type: "image/png" }));
    const editor = document.querySelector(".editor")!;
    // Firefox leaves a file out of a ClipboardEvent made by script, so the event carries it as
    // a real paste's would.
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: data });
    editor.dispatchEvent(paste);
  }, PNG);
  await expect(page.locator(".editor .attachment-image")).toHaveAttribute("alt", "pasted.png");
});

/** Pastes files into the page as a real paste would carry them. */
async function paste(page: import("@playwright/test").Page, files: { b64: string; name: string; type: string }[]) {
  await page.evaluate((files) => {
    const data = new DataTransfer();
    for (const f of files) data.items.add(new File([Uint8Array.from(atob(f.b64), (c) => c.charCodeAt(0))], f.name, { type: f.type }));
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: data });
    document.querySelector(".editor")!.dispatchEvent(paste);
  }, files);
}

test("a screenshot pasted from the clipboard is named for when it was pasted, and a Mac's TIFF is kept as PNG", async ({ page, browserName }) => {
  await openApp(page);
  // The clipboard's picture has no name of its own: "image.png", as a browser calls it.
  await paste(page, [{ b64: PNG, name: "image.png", type: "image/png" }]);
  const image = page.locator(".editor .attachment-image");
  await expect(image).toHaveAttribute("alt", /^Pasted image \d{4}-\d\d-\d\d at \d\d\.\d\d\.png$/);
  await expect.poll(() => image.evaluate((i: HTMLImageElement) => i.naturalWidth)).toBe(1);

  // A Mac's clipboard gives a copied picture as TIFF, which most screens can't show: where it
  // can be read (WebKit on a Mac, as in the Mac and iPhone apps), it's kept as a PNG.
  const tiff = readFileSync(fixture("shot.tiff")).toString("base64");
  const readsTiff = await page.evaluate(async (b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    return createImageBitmap(new Blob([bytes], { type: "image/tiff" })).then(
      () => true,
      () => false,
    );
  }, tiff);
  test.skip(browserName !== "webkit" || !readsTiff, "this browser doesn't read TIFF");
  await paste(page, [{ b64: tiff, name: "image.tiff", type: "image/tiff" }]);
  await expect(image).toHaveCount(2);
  await expect(image.last()).toHaveAttribute("alt", /^Pasted image .*\.png$/);
  const kinds = await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = (await core.handle({ type: "listPages" })) as never as { pages: { id: string }[] };
    const out: string[] = [];
    for (const p of pages.pages) {
      const opened = (await core.handle({ type: "openPage", page: p.id })) as never as { view: { blocks: { kind: { type: string; mime?: string } }[] } };
      for (const b of opened.view.blocks) if (b.kind.type === "attachment") out.push(b.kind.mime!);
    }
    return out;
  });
  expect(kinds).toEqual(["image/png", "image/png"]);
});
