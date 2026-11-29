// SPDX-License-Identifier: AGPL-3.0-or-later

// Meeting notes on the in-memory core: starting a meeting (consent first, then the models and
// where things go), a recording uploaded, the page it becomes with its Summary, Notes and
// Transcript tabs, and the row's title, attendees, duration and status. The in-memory core
// "transcribes" with made-up words; nothing is reached.

import { expect, type Page, test } from "@playwright/test";

import { openApp } from "./helpers";

/** A short WAV, made here: a tone, so it isn't silence. */
function wav(seconds: number): Buffer {
  const rate = 16_000;
  const n = rate * seconds;
  const b = Buffer.alloc(44 + n * 2);
  b.write("RIFF", 0);
  b.writeUInt32LE(36 + n * 2, 4);
  b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16);
  b.writeUInt16LE(1, 20);
  b.writeUInt16LE(1, 22);
  b.writeUInt32LE(rate, 24);
  b.writeUInt32LE(rate * 2, 28);
  b.writeUInt16LE(2, 32);
  b.writeUInt16LE(16, 34);
  b.write("data", 36);
  b.writeUInt32LE(n * 2, 40);
  for (let i = 0; i < n; i++) b.writeInt16LE(Math.round(Math.sin((i / rate) * 440 * 2 * Math.PI) * 8000), 44 + i * 2);
  return b;
}

async function startSheet(page: Page) {
  await page.getByRole("button", { name: "Meetings" }).first().click();
  const consent = page.getByRole("dialog", { name: "Before you record" });
  await expect(consent).toContainText("Tell everyone in the meeting that you're recording.");
  await consent.getByRole("button", { name: "Got it" }).click();
  return page.getByRole("dialog", { name: "New meeting" });
}

test("an uploaded recording becomes a meeting page with tabs", async ({ page }) => {
  await openApp(page);
  const sheet = await startSheet(page);
  await expect(sheet.getByRole("button", { name: "Transcribe with: Memory transcription" })).toBeVisible();
  await expect(sheet.getByRole("button", { name: "Summarise with: Memory" })).toBeVisible();
  await expect(sheet).toContainText(
    "Audio is saved with the page and synced to your server. It's sent to This server (your server) to transcribe, and the transcript to This server (your server) to summarise.",
  );
  const chooser = page.waitForEvent("filechooser");
  await sheet.getByRole("button", { name: "Upload a file" }).click();
  await (await chooser).setFiles({ name: "standup.wav", mimeType: "audio/wav", buffer: wav(2) });

  // The meeting's page: its title from the summary, its row filled in, the Summary tab first.
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Budget review");
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  await expect(tabs.getByRole("tab", { name: "Summary" })).toHaveAttribute("aria-selected", "true");
  const editor = page.locator(".editor");
  await expect(editor.getByText("Sam: send the draft by Friday")).toBeVisible();
  await expect(editor.getByText("Transcribed by memory-whisper · Summarised by memory")).toBeVisible();
  await expect(editor.getByText("Shall we start?")).toBeHidden();
  await expect(page.getByText("Done", { exact: true })).toBeVisible();

  // The Transcript tab: the recording, playable, then the lines.
  await tabs.getByRole("tab", { name: "Transcript" }).click();
  await expect(editor.locator("audio.attachment-audio")).toHaveCount(1);
  await expect(editor.getByText("Speaker 1: Shall we start?")).toBeVisible();
  await expect(editor.getByText("Sam: send the draft by Friday")).toBeHidden();
  // Arrow keys move between tabs.
  await tabs.getByRole("tab", { name: "Transcript" }).press("ArrowLeft");
  await expect(tabs.getByRole("tab", { name: "Notes" })).toHaveAttribute("aria-selected", "true");

  // The meeting is a row of the Meetings database, listed in the sidebar.
  await page.getByRole("navigation", { name: "Pages" }).getByText("Meetings").click();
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
  await expect(settings.getByLabel("Extra instructions for summaries")).toHaveValue("Use British spelling");
});
