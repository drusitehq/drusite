// SPDX-License-Identifier: AGPL-3.0-or-later

// Meeting notes on the in-memory core: starting a meeting (consent first, then the models and
// where things go), a recording uploaded, the page it becomes with its Summary, Notes and
// Transcript tabs, and the row's title, attendees, duration and status. The in-memory core
// "transcribes" with made-up words; nothing is reached.

import { expect, type FileChooser, type Page, test } from "@playwright/test";

import { openApp } from "./helpers";

/** What Playwright takes as a file's bytes (a Node Buffer; the UI's types don't include Node's). */
type Bytes = Extract<
  Parameters<FileChooser["setFiles"]>[0],
  { buffer: unknown }
>["buffer"];
const NodeBuffer = (
  globalThis as unknown as { Buffer: { from(b: ArrayBuffer): Bytes } }
).Buffer;

/** A short WAV, made here: a tone, so it isn't silence. */
function wav(seconds: number): Bytes {
  const rate = 16_000;
  const n = rate * seconds;
  const bytes = new ArrayBuffer(44 + n * 2);
  const v = new DataView(bytes);
  const text = (at: number, s: string) =>
    [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
  text(0, "RIFF");
  v.setUint32(4, 36 + n * 2, true);
  text(8, "WAVEfmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, 1, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * 2, true);
  v.setUint16(32, 2, true);
  v.setUint16(34, 16, true);
  text(36, "data");
  v.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++)
    v.setInt16(
      44 + i * 2,
      Math.round(Math.sin((i / rate) * 440 * 2 * Math.PI) * 8000),
      true,
    );
  return NodeBuffer.from(bytes);
}

async function startSheet(page: Page) {
  await page.getByRole("button", { name: "Meetings" }).first().click();
  const consent = page.getByRole("dialog", { name: "Before you record" });
  await expect(consent).toContainText(
    "Tell everyone in the meeting that you're recording.",
  );
  await consent.getByRole("button", { name: "Got it" }).click();
  return page.getByRole("dialog", { name: "New meeting" });
}

test("an uploaded recording becomes a meeting page with tabs", async ({
  page,
}) => {
  await openApp(page);
  const sheet = await startSheet(page);
  await expect(
    sheet.getByRole("button", {
      name: "Transcribe with: Memory transcription",
    }),
  ).toBeVisible();
  await expect(
    sheet.getByRole("button", { name: "Summarise with: Memory" }),
  ).toBeVisible();
  await expect(sheet).toContainText(
    "Audio is saved with the page and synced to your server. It's sent to This server (your server) to transcribe, and the transcript to This server (your server) to summarise.",
  );
  const chooser = page.waitForEvent("filechooser");
  await sheet.getByRole("button", { name: "Upload a file" }).click();
  await (
    await chooser
  ).setFiles({ name: "standup.wav", mimeType: "audio/wav", buffer: wav(2) });

  // The meeting's page: its title from the summary, its row filled in, the Summary tab first.
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue(
    "Budget review",
  );
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  await expect(tabs.getByRole("tab", { name: "Summary" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const editor = page.locator(".editor");
  await expect(editor.getByText("Sam: send the draft by Friday")).toBeVisible();
  await expect(
    editor.getByText("Transcribed by memory-whisper · Summarised by memory"),
  ).toBeVisible();
  await expect(editor.getByText("Shall we start?")).toBeHidden();
  await expect(page.getByText("Done", { exact: true })).toBeVisible();

  // The Transcript tab: the recording, playable, then the lines.
  await tabs.getByRole("tab", { name: "Transcript" }).click();
  await expect(editor.locator("audio.attachment-audio")).toHaveCount(1);
  await expect(editor.getByText("Speaker 1: Shall we start?")).toBeVisible();
  await expect(editor.getByText("Sam: send the draft by Friday")).toBeHidden();
  // Arrow keys move between tabs.
  await tabs.getByRole("tab", { name: "Transcript" }).press("ArrowLeft");
  await expect(tabs.getByRole("tab", { name: "Notes" })).toHaveAttribute(
    "aria-selected",
    "true",
  );

  // The meeting is a row of the Meetings database, listed in the sidebar.
  await page
    .getByRole("navigation", { name: "Pages" })
    .getByText("Meetings")
    .click();
  await expect(page.locator(".database")).toContainText("Budget review");
});

test("extra instructions for summaries are kept", async ({ page }) => {
  await openApp(page);
  // Settings › AI keeps extra instructions for summaries.
  await page.keyboard.press("ControlOrMeta+,");
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("button", { name: "AI" }).click();
  const box = settings.getByLabel("Extra instructions for summaries");
  await box.fill("Use British spelling");
  await box.blur();
  await settings.getByRole("button", { name: "Close" }).click();
  await page.keyboard.press("ControlOrMeta+,");
  await settings.getByRole("button", { name: "AI" }).click();
  await expect(
    settings.getByLabel("Extra instructions for summaries"),
  ).toHaveValue("Use British spelling");
});
