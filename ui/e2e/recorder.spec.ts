// SPDX-License-Identifier: AGPL-3.0-or-later

// The apps' native meeting recorder, as the UI sees it, with a stand-in for the platform's half
// (the real ones are in crates/tauri-plugin-drusite): the computer's-sound switch, the controls
// in the meeting's tab bar while recording, paused and after a phone call, the finished file
// attached by its path and transcribed into the same page, a calendar meeting recorded into
// itself (from its button and from the page's ⋯), a recording stopped from Android's
// notification, and one left unfinished offered back on launch.

import { expect, type FileChooser, type Page, test } from "@playwright/test";

import { openApp } from "./helpers";

/** What Playwright takes as a file's bytes (a Node Buffer; the UI's types don't include Node's). */
type Bytes = Extract<Parameters<FileChooser["setFiles"]>[0], { buffer: unknown }>["buffer"];
const NodeBuffer = (globalThis as unknown as { Buffer: { from(s: string): Bytes } }).Buffer;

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

const meetingPages = (page: Page) =>
  page.evaluate(async () => {
    const core = window.drusiteMemoryCore!;
    const settings = (await core.handle({ type: "settings" })) as { settings: { meetingsParent: string | null } };
    const listed = (await core.handle({ type: "listPages" })) as { pages: { parent: string | null }[] };
    return listed.pages.filter((p) => p.parent !== null && p.parent === settings.settings.meetingsParent).length;
  });

test("a meeting recorded natively, through a call, is transcribed into its page", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const sheet = await startSheet(page);
  // Desktops can record the computer's sound too.
  const both = sheet.getByRole("switch");
  await expect(sheet).toContainText("Record the computer's sound");
  await both.click();
  await expect(both).toHaveAttribute("aria-checked", "true");
  await sheet.getByRole("button", { name: "Start transcribing" }).click();

  // The controls in the tab bar: the dot, the time, Pause, Stop. Notes are shown to write in.
  const bar = page.locator(".meeting-controls");
  const live = page.getByRole("status", { name: "Recording" });
  await expect(live).toBeVisible();
  await expect(live.locator(".meeting-time")).not.toHaveText("00:00");
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  await expect(tabs.getByRole("tab", { name: "Notes" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".editor .is-empty-current")).toHaveCount(0);
  const calls = () => page.evaluate(() => window.drusiteFake!.calls);
  const start = (await calls()).find((c) => c.type === "start")!;
  expect(start.computerSound).toBe(true);
  // The page is noted beside the recording once it's made, for an unfinished one to go back to.
  await expect.poll(async () => (await calls()).some((c) => c.type === "note" && JSON.parse(c.meta!).page)).toBe(true);
  await expect(page.getByRole("list", { name: "Properties" }).getByText("Recording", { exact: true })).toBeVisible();

  // Paused and resumed.
  await bar.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("status", { name: "Recording paused" })).toContainText("Paused");
  const held = await page.locator(".meeting-time").textContent();
  await page.waitForTimeout(900);
  await expect(page.locator(".meeting-time")).toHaveText(held!);
  await bar.getByRole("button", { name: "Resume" }).click();
  await expect(live).not.toContainText("Paused");

  // A phone call: iOS pauses it, and the bar says why.
  await page.evaluate(() => {
    window.drusiteFake!.status = { ...window.drusiteFake!.status, paused: true, interrupted: true };
  });
  await expect(page.locator(".meeting-live")).toContainText("Paused for a call");
  await bar.getByRole("button", { name: "Resume" }).click();
  await expect(page.locator(".meeting-live")).not.toContainText("Paused for a call");

  await bar.getByRole("button", { name: "Stop" }).click();
  // The file goes to the core by its path; the in-memory core "transcribes" it, into this page.
  await expect(tabs.getByRole("tab", { name: "Transcript" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(1);
  await expect(page.locator(".editor")).toContainText("Speaker 1: Shall we start?");
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue(/^Meeting, /);
  expect(await page.evaluate(() => window.drusiteMemoryCore!.recordingFiles.size)).toBe(0);
  expect(await meetingPages(page)).toBe(1);
  // Another recording goes under the first, and the button says so.
  await expect(bar.getByRole("button", { name: "Resume transcribing" })).toBeVisible();
});

test("a recorded meeting is summarized on the first click", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const sheet = await startSheet(page);
  await sheet.getByRole("button", { name: "Start transcribing" }).click();
  const bar = page.locator(".meeting-controls");
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await bar.getByRole("button", { name: "Stop" }).click();
  await expect(page.locator(".editor")).toContainText("Speaker 1: Shall we start?");
  const props = page.getByRole("list", { name: "Properties" });
  await expect(props.getByText("Transcribed", { exact: true })).toBeVisible();
  await page.getByRole("tablist", { name: "Meeting notes" }).getByRole("tab", { name: "Summary" }).click();

  // Counts what's asked of the core.
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    const handle = core.handle.bind(core);
    const w = window as unknown as { summaries: number };
    w.summaries = 0;
    core.handle = (command) => {
      if (command.type === "summarizeMeeting") w.summaries += 1;
      return handle(command);
    };
  });
  // One click: the bar says it's summarizing at once, well before the server's own word about it
  // syncs back (the in-memory core holds that back, as a real server's takes a moment), and
  // Summarize isn't there to press again.
  await bar.getByRole("button", { name: "Summarize", exact: true }).click();
  await expect(bar.getByRole("status")).toContainText("Summarizing…", { timeout: 1000 });
  await expect(bar.getByRole("button", { name: "Summarize", exact: true })).toBeHidden({ timeout: 1000 });
  await expect(props.getByText("Summarizing", { exact: true })).toBeVisible({ timeout: 1000 });
  await expect(page.locator(".editor")).toContainText("Summarized by memory");
  await expect(props.getByText("Done", { exact: true })).toBeVisible();
  await expect(bar.getByRole("status")).toBeHidden();
  expect(await page.evaluate(() => (window as unknown as { summaries: number }).summaries)).toBe(1);
});

test("a calendar meeting records into itself, from its button and from ⋯", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const id = await page.evaluate(async () => {
    const r = (await window.drusiteMemoryCore!.handle({
      type: "openEventNote",
      event: {
        id: "cal:standup",
        title: "Team standup",
        start: "2026-12-08T09:00",
        end: "2026-12-08T09:15",
        attendees: ["Ada", "bo@example.org"],
        people: [
          { name: "Ada", email: "ada@example.org" },
          { name: null, email: "bo@example.org" },
        ],
        meetingUrl: null,
        link: "https://calendar.example.org/e/1",
      },
    })) as { page: { id: string } };
    return r.page.id;
  });
  await page.getByRole("navigation", { name: "Pages" }).getByText("Meetings").click();
  await page.locator(".database").getByRole("button", { name: "Open" }).first().click({ force: true });
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Team standup");
  // Its attendees, as people; the popover lists them with their emails.
  const props = page.getByRole("list", { name: "Properties" });
  await props.getByRole("button", { name: /^Attendees:/ }).click();
  const who = page.getByRole("dialog", { name: "Edit Attendees" });
  await expect(who.getByRole("listitem")).toHaveCount(2);
  await expect(who).toContainText("ada@example.org");
  await page.keyboard.press("Escape");

  // Start transcribing: consent first, then it records into this page.
  const bar = page.locator(".meeting-controls");
  await bar.getByRole("button", { name: "Start transcribing" }).click();
  const consent = page.getByRole("dialog", { name: "Before you record" });
  await consent.getByRole("button", { name: "Start recording" }).click();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await bar.getByRole("button", { name: "Stop" }).click();
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(1);
  expect(await meetingPages(page)).toBe(1);

  // The page's ⋯ says Start transcribing here, and records into this page too.
  await page.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Start transcribing" }).click();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await bar.getByRole("button", { name: "Stop" }).click();
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(2);
  expect(await meetingPages(page)).toBe(1);
  expect(await page.evaluate(() => location.href)).toBeTruthy();
  void id;
});

test("a recording can be uploaded into a meeting", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => window.drusiteMemoryCore!.handle({ type: "startMeeting", title: "Planning", at: "2026-12-08T10:00" }));
  await page.getByRole("navigation", { name: "Pages" }).getByText("Meetings").click();
  await page.locator(".database").getByRole("button", { name: "Open" }).first().click({ force: true });
  await page.getByRole("button", { name: "Transcription settings" }).click();
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("dialog", { name: "Transcription settings" }).getByRole("button", { name: "Upload a recording…" }).click();
  await (await chooser).setFiles({ name: "planning.m4a", mimeType: "audio/mp4", buffer: NodeBuffer.from("not really audio, but the memory core takes it") });
  await expect(page.locator(".editor audio.attachment-audio")).toHaveCount(1);
  await expect(page.locator(".editor")).toContainText("Speaker 1: Shall we start?");
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Planning");
  expect(await meetingPages(page)).toBe(1);
});

test("a recording stopped from the notification is finished", async ({ page }) => {
  await fakeRecorder(page);
  await openApp(page);
  const sheet = await startSheet(page);
  await sheet.getByRole("button", { name: "Start transcribing" }).click();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  // Android's notification: Stop, outside the app.
  await page.evaluate(() => {
    window.drusiteFake!.status = { ...window.drusiteFake!.status, stopped: true };
  });
  await expect(page.getByRole("status", { name: "Recording" })).toBeHidden();
  await expect(page.locator(".editor")).toContainText("Speaker 1: Shall we start?");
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
  // Its page was never made: a new meeting takes it.
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Meeting, 28 Nov 2026, 14:05");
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
