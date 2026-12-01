// SPDX-License-Identifier: AGPL-3.0-or-later

// Calendars on the in-memory core's stand-in server: connecting CalDAV (a wrong password says
// what to do), a Nextcloud through its login flow and Google through the browser; the sidebar's
// Upcoming events; an event opening its meeting notes, the same page the second time; all of
// them on their own screen; hiding a calendar and disconnecting one.

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

async function signedIn(page: Page) {
  await page.addInitScript(() => {
    (window as { opened?: string[] }).opened = [];
    window.open = ((url: string) => {
      (window as unknown as { opened: string[] }).opened.push(url);
      return null;
    }) as typeof window.open;
  });
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "ada@example.test",
      phase: "online",
      message: null,
      serverVersion: "1.3.0",
    }),
  );
}

test("calendars connect, their events open meeting notes, and they can be hidden", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signedIn(page);
  // Nothing connected: no Upcoming events in the sidebar.
  await expect(page.getByRole("list", { name: "Upcoming events" })).toHaveCount(0);

  const sheet = await openSettings(page, "Calendars");
  await expect(sheet.getByRole("button", { name: "Outlook and Microsoft 365" })).toBeDisabled();
  await expect(sheet).toContainText("Microsoft calendars need your server's admin to register an app first");

  // CalDAV: the wrong password says what to do.
  await sheet.getByRole("button", { name: "Other CalDAV" }).click();
  const form = sheet.getByRole("form", { name: "Connect a CalDAV account" });
  await form.getByLabel("Server address").fill("https://cloud.example.test");
  await form.getByLabel("User name").fill("ada");
  await form.getByLabel("Password").fill("wrong");
  await form.getByRole("button", { name: "Connect" }).click();
  await expect(form.getByRole("alert")).toContainText("use an app password");
  await form.getByLabel("Password").fill("app-password");
  await form.getByRole("button", { name: "Connect" }).click();
  await expect(form).toHaveCount(0);
  const cards = sheet.getByRole("list", { name: "Calendar connections" });
  await expect(cards.getByTestId("calendar-account")).toHaveCount(1);
  await expect(cards).toContainText("ada on cloud.example.test");

  // Nextcloud: its login page opens in the browser, and the card shows up once signed in.
  await sheet.getByRole("button", { name: "Nextcloud" }).click();
  await sheet.getByLabel("Your Nextcloud's address").fill("https://cloud.example.test");
  await sheet.getByRole("button", { name: "Sign in" }).click();
  await expect(sheet.getByRole("status")).toContainText("Sign in to Nextcloud in your browser");
  await expect.poll(() => page.evaluate(() => (window as unknown as { opened: string[] }).opened.at(-1))).toContain("/index.php/login/v2/flow");
  await expect(cards.getByTestId("calendar-account")).toHaveCount(2, { timeout: 15_000 });
  await expect(sheet.getByRole("status")).toHaveCount(0);

  // Google, through the browser too.
  await sheet.getByRole("button", { name: "Google Calendar" }).click();
  await expect(sheet.getByRole("status")).toContainText("Sign in to Google");
  await expect(cards.getByTestId("calendar-account")).toHaveCount(3, { timeout: 15_000 });
  await expect(cards).toContainText("ada@example.test");
  await page.keyboard.press("Escape");

  // The sidebar's next events, each with when it is.
  const upcoming = page.getByRole("list", { name: "Upcoming events" });
  await expect(upcoming.getByRole("button")).toHaveCount(3);
  await expect(upcoming.getByRole("button").first()).toContainText(/Design review\s*Today/);
  await expect(upcoming).toContainText("Tomorrow");

  // An event opens its meeting notes, made the first time, with its attendees and event.
  await upcoming.getByRole("button", { name: /^Omnidian, Inc\./ }).first().click();
  await expect(page.getByLabel("Page title")).toHaveValue("Omnidian, Inc.");
  await expect(page.locator(".breadcrumb")).toContainText("Meetings");
  await expect(page.locator(".page")).toContainText("pranava@example.test");
  await expect(page.locator(".page")).toContainText("Event");
  const first = page.url();
  const rows = () =>
    page.evaluate(async () => {
      const got = (await window.drusiteMemoryCore!.handle({ type: "listPages" })) as { pages: { title: string }[] };
      return got.pages.filter((p) => p.title === "Omnidian, Inc.").length;
    });
  expect(await rows()).toBe(1);
  await upcoming.getByRole("button", { name: /^Omnidian, Inc\./ }).first().click();
  expect(await rows()).toBe(1);
  expect(page.url()).toBe(first);

  // All of them, by day, with Join for a video call.
  await page.getByRole("button", { name: "View all" }).click();
  await expect(page.getByRole("heading", { name: "Upcoming events" })).toBeVisible();
  await expect(page.locator(".breadcrumb")).toContainText("Upcoming events");
  await expect(page.getByRole("region", { name: /^Today/ })).toContainText("Design review");
  await expect(page.getByRole("button", { name: "Join" }).first()).toBeVisible();

  // Hiding a calendar hides its events.
  const again = await openSettings(page, "Calendars");
  const work = again.getByRole("list", { name: "Calendars of ada on cloud.example.test" }).first();
  await work.getByRole("switch").first().click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("region", { name: /^Today/ })).toContainText("Design review");
  // Disconnecting the rest leaves nothing; the sidebar's section goes.
  const last = await openSettings(page, "Calendars");
  for (let n = 3; n > 0; n--) {
    await last.getByRole("button", { name: "Disconnect" }).first().click();
    await expect(last.getByTestId("calendar-account")).toHaveCount(n - 1);
  }
  await page.keyboard.press("Escape");
  await expect(page.getByRole("list", { name: "Upcoming events" })).toHaveCount(0);
});
