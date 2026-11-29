// SPDX-License-Identifier: AGPL-3.0-or-later

// The apps' native meeting recorder, as the UI sees it, with a stand-in for the platform's half
// (the real ones are in crates/tauri-plugin-drusite): the computer's-sound switch, the bar while
// recording and after a phone call, the finished file attached by its path and transcribed, a
// recording stopped from Android's notification, and one left unfinished offered back on launch.

import { expect, type Page, test } from "@playwright/test";

import { openApp } from "./helpers";

interface Fake {
  calls: { type: string; computerSound?: boolean; meta?: string; id?: string }[];
  status: { recording: boolean; seconds: number; level: number; paused: boolean; interrupted?: boolean; stopped?: boolean };
  unfinished: unknown[];
}

declare global {
  interface Window {
    drusiteFake?: Fake;
  }
}

/** Installs the stand-in before the app loads. `unfinished` is what it says was left. */
async function fakeRecorder(page: Page, unfinished: unknown[] = []) {
  await page.addInitScript((left) => {
    // A WAV with a moment of tone: what the "file on disk" holds.
    const wav = (() => {
      const n = 1600;
      const bytes = new Uint8Array(44 + n * 2);
      const v = new DataView(bytes.buffer);
      const text = (s: string, at: number) => [...s].forEach((c, i) => v.setUint8(at + i, c.charCodeAt(0)));
      text("RIFF", 0);
      v.setUint32(4, 36 + n * 2, true);
      text("WAVEfmt ", 8);
      v.setUint32(16, 16, true);
      v.setUint16(20, 1, true);
      v.setUint16(22, 1, true);
      v.setUint32(24, 16000, true);
      v.setUint32(28, 32000, true);
      v.setUint16(32, 2, true);
      v.setUint16(34, 16, true);
      text("data", 36);
      v.setUint32(40, n * 2, true);
      for (let i = 0; i < n; i++) v.setInt16(44 + i * 2, Math.round(Math.sin(i / 5) * 8000), true);
      return btoa(String.fromCharCode(...bytes));
    })();
    const fake: Fake = {
      calls: [],
      status: { recording: false, seconds: 0, level: 0, paused: false },
      unfinished: left,
    };
    const core = () => (window as unknown as { drusiteMemoryCore: { recordingFiles: Map<string, string> } }).drusiteMemoryCore;
    const finish = (id: string) => {
      const path = `/data/recordings/${id}.ogg`;
      core().recordingFiles.set(path, wav);
      return { id, path, seconds: fake.status.seconds, mime: "audio/ogg" };
    };
    window.drusiteFake = fake;
    (window as unknown as { drusiteFakeRecorder: unknown }).drusiteFakeRecorder = {
      abilities: async () => ({ computerSound: true }),
      start: async (computerSound: boolean, meta: string) => {
        fake.calls.push({ type: "start", computerSound, meta });
        fake.status = { recording: true, seconds: 0, level: 0.4, paused: false };
        return { id: "meeting-1", device: "Desk microphone", computerSound, problem: null };
      },
      note: async (meta: string) => void fake.calls.push({ type: "note", meta }),
      status: async () => {
        if (fake.status.recording && !fake.status.paused) fake.status.seconds += 0.4;
        return { ...fake.status, device: "Desk microphone" };
      },
      pause: async () => void (fake.status.paused = true),
      resume: async () => void (fake.status = { ...fake.status, paused: false, interrupted: false }),
      stop: async () => {
        fake.calls.push({ type: "stop" });
        fake.status = { recording: false, seconds: fake.status.seconds, level: 0, paused: false };
        return finish("meeting-1");
      },
      discard: async () => void fake.calls.push({ type: "discard" }),
      unfinished: async () => {
        for (const r of fake.unfinished as { path: string }[]) core().recordingFiles.set(r.path, wav);
        return fake.unfinished;
      },
      delete: async (id: string) => void fake.calls.push({ type: "delete", id }),
    };
  }, unfinished);
}

async function startSheet(page: Page) {
  await page.getByRole("button", { name: "Meetings" }).first().click();
  const consent = page.getByRole("dialog", { name: "Before you record" });
  await consent.getByRole("button", { name: "Got it" }).click();
  return page.getByRole("dialog", { name: "New meeting" });
}

test("a meeting recorded natively, through a call, becomes a page", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const sheet = await startSheet(page);
  // Desktops can record the computer's sound too.
  const both = sheet.getByRole("switch");
  await expect(sheet).toContainText("Also record the computer's sound");
  await both.click();
  await expect(both).toHaveAttribute("aria-checked", "true");
  await sheet.getByRole("button", { name: "Record" }).click();

  const bar = page.getByRole("status", { name: "Recording" });
  await expect(bar).toBeVisible();
  await expect(bar.locator(".meeting-time")).not.toHaveText("00:00");
  // The tabs are drawn clear: no "Press / for blocks" over them, wherever the cursor starts.
  await expect(page.getByRole("tablist", { name: "Meeting notes" })).toBeVisible();
  await expect(page.locator(".editor .is-empty-current")).toHaveCount(0);
  const calls = () => page.evaluate(() => window.drusiteFake!.calls);
  const start = (await calls()).find((c) => c.type === "start")!;
  expect(start.computerSound).toBe(true);
  // The page is noted beside the recording once it's made, for an unfinished one to go back to.
  await expect.poll(async () => (await calls()).some((c) => c.type === "note" && JSON.parse(c.meta!).page)).toBe(true);

  // A phone call: iOS pauses it, and the bar says why.
  await page.evaluate(() => {
    window.drusiteFake!.status = { ...window.drusiteFake!.status, paused: true, interrupted: true };
  });
  await expect(bar).toContainText("Paused for a call.");
  await bar.getByRole("button", { name: "Resume" }).click();
  await expect(bar).not.toContainText("Paused for a call.");

  await bar.getByRole("button", { name: "Stop" }).click();
  // The file goes to the core by its path; the in-memory core "transcribes" it.
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Budget review");
  await page.getByRole("tablist", { name: "Meeting notes" }).getByRole("tab", { name: "Transcript" }).click();
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(1);
  expect(await page.evaluate(() => window.drusiteMemoryCore!.recordingFiles.size)).toBe(0);
});

test("a recording stopped from the notification is finished", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const sheet = await startSheet(page);
  await sheet.getByRole("button", { name: "Record" }).click();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  // Android's notification: Stop, outside the app.
  await page.evaluate(() => {
    window.drusiteFake!.status = { ...window.drusiteFake!.status, stopped: true };
  });
  await expect(page.getByRole("status", { name: "Recording" })).toBeHidden();
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Budget review");
});

const left = (startedAt: number) => [
  {
    id: "meeting-7",
    path: "/data/recordings/meeting-7.ogg",
    seconds: 32 * 60 + 10,
    mime: "audio/ogg",
    startedAt,
    meta: JSON.stringify({ page: null, title: "Meeting, 28 Nov 2026, 14:05", at: "2026-11-28T14:05" }),
  },
];

test("an unfinished recording is offered back, and transcribed", async ({ page }) => {
  const at = new Date();
  at.setHours(14, 5, 0, 0);
  await fakeRecorder(page, left(at.getTime()));
  await openApp(page);
  const time = at.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  const offer = page.locator(".meeting-unfinished");
  await expect(offer).toHaveText(new RegExp(`A recording from ${time} \\(32 min\\) wasn't finished\\.`));
  await offer.getByRole("button", { name: "Transcribe it" }).click();
  await expect(offer).toBeHidden();
  // Its page was never made: a new meeting takes it, and becomes the summary's.
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Budget review");
  await page.getByRole("tablist", { name: "Meeting notes" }).getByRole("tab", { name: "Transcript" }).click();
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(1);
});

test("an unfinished recording can be deleted", async ({ page }) => {
  await fakeRecorder(page, left(Date.now() - 3 * 24 * 3600 * 1000));
  await openApp(page);
  const offer = page.locator(".meeting-unfinished");
  // Another day: the date is said too.
  await expect(offer).toContainText(", ");
  await offer.getByRole("button", { name: "Delete" }).click();
  await expect(offer).toBeHidden();
  const calls = await page.evaluate(() => window.drusiteFake!.calls);
  expect(calls).toContainEqual({ type: "delete", id: "meeting-7" });
});

test("on a phone, the unfinished recording's sentence keeps its width", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await fakeRecorder(page, left(Date.now() - 60_000));
  await openApp(page);
  const offer = page.locator(".meeting-unfinished");
  await expect(offer).toContainText("wasn't finished.");
  // It used to be a word a line: centred from the middle, it was half the screen wide.
  const text = await offer.locator(".toast-text").boundingBox();
  const button = await offer.getByRole("button", { name: "Transcribe it" }).boundingBox();
  expect(text!.width).toBeGreaterThan(250);
  expect(button!.y).toBeGreaterThanOrEqual(text!.y + text!.height - 1);
});
