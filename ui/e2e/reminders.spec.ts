// SPDX-License-Identifier: AGPL-3.0-or-later

// Meeting reminders in the browser (lib/notify/): a few minutes before a calendar event, a card
// with its title, time and call, as Notion's. Snooze brings it back five minutes later; Join and
// transcribe opens the call, the event's meeting notes, and starts transcribing into them. The
// apps show the same through the system (crates/drusite-app/src/shell.rs). The clock is
// Playwright's: today at 23:25, five minutes before the stand-in server's "Design review".

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

async function signedInWithCalendar(page: Page) {
  const now = new Date();
  now.setHours(23, 25, 0, 0);
  await page.clock.install({ time: now });
  await page.addInitScript(() => {
    (window as { opened?: string[] }).opened = [];
    window.open = ((url: string) => {
      (window as unknown as { opened: string[] }).opened.push(url);
      return null;
    }) as typeof window.open;
    // Agreed once before, so Join and transcribe starts recording straight away.
    localStorage.setItem("drusite.meetings.consent", "1");
    // The apps' recorder, standing in (e2e/recorder.spec.ts has the whole of it).
    let recording = false;
    (window as unknown as { drusiteFakeRecorder: unknown }).drusiteFakeRecorder = {
      abilities: async () => ({ computerSound: false }),
      start: async () => ((recording = true), { id: "r1", device: "Test microphone", computerSound: false, problem: null }),
      note: async () => {},
      status: async () => ({ recording, seconds: 1, level: 0.3, paused: false, device: "Test microphone" }),
      pause: async () => {},
      resume: async () => {},
      stop: async () => ((recording = false), { id: "r1", path: "/r1.ogg", seconds: 1, mime: "audio/ogg" }),
      discard: async () => void (recording = false),
      unfinished: async () => [],
      delete: async () => {},
    };
  });
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" }),
  );
  const sheet = await openSettings(page, "Calendars");
  await sheet.getByRole("button", { name: "Other CalDAV" }).click();
  const form = sheet.getByRole("form", { name: "Connect a CalDAV account" });
  await form.getByLabel("Server address").fill("https://cloud.example.test");
  await form.getByLabel("User name").fill("ada");
  await form.getByLabel("Password").fill("app-password");
  await form.getByRole("button", { name: "Connect" }).click();
  await expect(form).toHaveCount(0);
  await sheet.getByRole("button", { name: "Close" }).click();
  await expect(page.getByRole("list", { name: "Upcoming events" })).toContainText("Design review");
}

test("a reminder comes before a meeting: snooze, then Join and transcribe", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signedInWithCalendar(page);
  const card = page.getByTestId("meeting-card");
  await expect(card).toHaveCount(0);

  // Two minutes before (the default), the card.
  await page.clock.runFor(3 * 60_000);
  await expect(card).toBeVisible();
  await expect(card).toContainText("Design review");
  await expect(card).toContainText("In 2 min");
  await expect(card).toContainText("Google Meet");

  // Snooze: gone, and back five minutes later.
  await card.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Snooze 5 minutes" }).click();
  await expect(card).toHaveCount(0);
  await page.clock.runFor(5 * 60_000);
  await expect(card).toBeVisible();
  await expect(card).toContainText("Now");

  // Join and transcribe: the call opens, and the event's meeting notes record.
  await card.getByRole("button", { name: "Join and transcribe" }).click();
  await expect(card).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { opened: string[] }).opened)).toContain("https://meet.google.com/abc-defg-hij");
  await expect(page.getByRole("textbox", { name: "Page title" })).toHaveValue("Design review");
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
});

test("Settings → Notifications: reminders can be turned off, and say what the browser can't do", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  test.setTimeout(60_000);
  await signedInWithCalendar(page);
  const sheet = await openSettings(page, "Notifications");
  await expect(sheet.getByTestId("notify-limits")).toContainText("A browser notifies only while a Drusite tab is open");
  await sheet.getByRole("switch", { name: "Remind me before meetings" }).click();
  await sheet.getByRole("button", { name: "Close" }).click();
  await page.clock.fastForward(4 * 60_000);
  await expect(page.getByTestId("meeting-card")).toHaveCount(0);
});
