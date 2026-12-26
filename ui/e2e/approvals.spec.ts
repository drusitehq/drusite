// SPDX-License-Identifier: AGPL-3.0-or-later

// Requests from new devices for the encryption keys (lib/security/requests.svelte.ts), against
// the in-memory core's stand-in for the server and the other devices: a request stays listed
// until it's approved, rejected, cancelled or runs out, whatever happened to its popup; Not now
// only hides the popup; one another device is checking says so and can be checked here instead.
// The cryptography is crates/drusite-server/tests/e2ee.rs's.

import { type Page, expect, test } from "@playwright/test";

import { openApp, openSettings, wasm } from "./helpers";

async function signedInWithKeys(page: Page) {
  await openApp(page);
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.e2ee.hold();
    core.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" });
  });
}

const ask = (page: Page, name: string, platform: string) =>
  page.evaluate(([n, p]) => window.drusiteMemoryCore!.e2ee.ask(n!, p!), [name, platform]);

const state = (page: Page, id: string) =>
  page.evaluate((i) => {
    const r = window.drusiteMemoryCore!.e2ee.requests.find((x) => x.id === i)!;
    return { state: r.state, reason: r.reason };
  }, id);

test("a request stays until it's approved: Not now only hides the popup", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signedInWithKeys(page);
  const id = await ask(page, "Pixel 9", "android");

  // The popup says which device, what it runs and when it asked; nothing is taken up yet.
  const dialog = page.getByRole("dialog", { name: "A new device wants your keys" });
  await expect(dialog).toBeVisible({ timeout: 15_000 });
  await expect(dialog).toContainText("Pixel 9");
  await expect(dialog).toContainText("Android · asked 1 minute ago");
  await expect(dialog).toContainText("Not now keeps it in Settings → Security");
  expect(await state(page, id)).toEqual({ state: "waiting", reason: null });

  // Not now: the popup goes, the request doesn't.
  await dialog.getByRole("button", { name: "Not now" }).click();
  await expect(dialog).toHaveCount(0);
  expect(await state(page, id)).toEqual({ state: "waiting", reason: null });
  const row = page.getByTestId("approvals-row");
  await expect(row).toHaveText("A device is asking for your keys");
  // It doesn't pop up again by itself.
  await page.waitForTimeout(11_000);
  await expect(dialog).toHaveCount(0);

  // The sidebar's row leads to the list in Security, and Review compares the codes.
  await row.click();
  const list = page.getByTestId("approval-requests");
  await expect(list).toContainText("Pixel 9 (Android)");
  await list.getByRole("button", { name: "Review" }).click();
  await expect(dialog).toContainText("Approve only if Pixel 9 shows this code:");
  await expect(dialog.getByLabel("Code")).toHaveText("482 913");
  await dialog.getByRole("button", { name: "The codes match: approve" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Approved Pixel 9 (Android)" })).toBeVisible();
  expect((await state(page, id)).state).toBe("approved");
  await expect(list).toContainText("No device is asking for your keys");
  await expect(row).toHaveCount(0);
});

test("a request another device is checking can be checked here instead, or rejected", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signedInWithKeys(page);
  // Asked and taken up at once (a look in between would pop it up first).
  const id = await page.evaluate(() => {
    const e2ee = window.drusiteMemoryCore!.e2ee;
    const i = e2ee.ask("Ada's iPad", "ipados");
    e2ee.takeUp(i, "MacBook");
    return i;
  });

  const dialog = page.getByRole("dialog", { name: "A new device wants your keys" });
  const sheet = await openSettings(page, "Security");
  const list = sheet.getByTestId("approval-requests");
  await expect(list).toContainText("Being checked on MacBook.", { timeout: 15_000 });
  await list.getByRole("button", { name: "Review" }).click();
  await expect(dialog.getByTestId("approval-elsewhere")).toContainText("Being checked on MacBook");
  await dialog.getByRole("button", { name: "Check it here instead" }).click();
  await expect(dialog.getByLabel("Code")).toHaveText("482 913");
  expect(await state(page, id)).toEqual({ state: "revealed", reason: null });
  await dialog.getByRole("button", { name: "Reject", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(await state(page, id)).toEqual({ state: "denied", reason: "rejected" });
  await expect(list).toContainText("No device is asking for your keys");
});

test("a request cancelled on the asking device goes from the popup and the list", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signedInWithKeys(page);
  const id = await ask(page, "Work laptop", "windows");
  const dialog = page.getByRole("dialog", { name: "A new device wants your keys" });
  await expect(dialog).toContainText("Work laptop", { timeout: 15_000 });
  await page.evaluate((i) => window.drusiteMemoryCore!.e2ee.cancel(i), id);
  await expect(dialog).toHaveCount(0, { timeout: 15_000 });
  await expect(page.getByTestId("approvals-row")).toHaveCount(0);
});

test("the device asking keeps waiting anywhere, and its bar fits a phone", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await page.setViewportSize({ width: 390, height: 844 });
  await openApp(page);
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.e2ee.keysElsewhere();
    core.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" });
  });
  // On a phone the account menu is in the drawer: Security opens as an icon picker's Manage does.
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "security" })));
  const sheet = page.getByRole("dialog", { name: "Settings" });
  await sheet.getByRole("button", { name: "Approve from another device" }).click();
  await expect(sheet.getByTestId("asking")).toContainText("You can leave this screen");
  // Settings shows it; the bar would only repeat it there.
  const bar = page.getByTestId("asking-bar");
  await expect(bar).toBeHidden();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("button", { name: "All settings" }).click();
  await settings.getByRole("button", { name: "Close" }).first().click();
  await expect(settings).toHaveCount(0);
  await expect(bar).toBeVisible({ timeout: 15_000 });
  await expect(bar).toContainText("Waiting for another device to approve this one");
  // Across the phone, its words in full lines, not one to a line.
  const text = page.getByTestId("asking-text");
  expect((await bar.boundingBox())!.width).toBeGreaterThan(330);
  expect((await text.boundingBox())!.width).toBeGreaterThan(250);
  expect((await text.boundingBox())!.height).toBeLessThan(90);

  // Another device takes it up: the code to compare, still on one or two lines.
  await page.evaluate(() => window.drusiteMemoryCore!.e2ee.answerOwn("MacBook"));
  await expect(bar).toContainText("305 118", { timeout: 15_000 });
  expect((await text.boundingBox())!.width).toBeGreaterThan(250);
  expect((await text.boundingBox())!.height).toBeLessThan(70);
  // Whether the codes match is asked here too, with both answers in reach.
  const box = (await bar.boundingBox())!;
  for (const name of ["They're different", "The codes match"]) {
    const answer = (await bar.getByRole("button", { name }).boundingBox())!;
    expect(answer.x).toBeGreaterThanOrEqual(box.x);
    expect(answer.x + answer.width).toBeLessThanOrEqual(box.x + box.width);
  }
  // Turned down: said in full lines too.
  await page.evaluate(() => {
    const own = window.drusiteMemoryCore!.e2ee.own!;
    Object.assign(own, { state: "denied", reason: "rejected", approverName: "MacBook" });
  });
  const outcome = page.getByTestId("asking-outcome");
  await expect(outcome).toContainText("Rejected on MacBook. Ask again if that was a mistake.", { timeout: 15_000 });
  expect((await outcome.boundingBox())!.width).toBeGreaterThan(330);
  expect((await outcome.boundingBox())!.height).toBeLessThan(110);
  await outcome.getByRole("button", { name: "Close" }).click();
  await expect(outcome).toHaveCount(0);
});

/** A device without the keys that asked for them, with the code on its screen. */
async function comparing(page: Page) {
  await openApp(page);
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.e2ee.keysElsewhere();
    core.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" });
  });
  const sheet = await openSettings(page, "Security");
  await sheet.getByRole("button", { name: "Approve from another device" }).click();
  const asking = sheet.getByTestId("asking");
  await expect(asking).toContainText("Waiting for another device");
  await page.evaluate(() => window.drusiteMemoryCore!.e2ee.answerOwn("MacBook"));
  await expect(asking.getByLabel("Code")).toHaveText("305 118", { timeout: 15_000 });
  return { sheet, asking };
}

test("a device takes the keys only once its person says the codes match there too", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  const { sheet, asking } = await comparing(page);
  // Approved, says the server: not enough by itself.
  await page.evaluate(() => window.drusiteMemoryCore!.e2ee.approveOwn());
  await page.waitForTimeout(3000);
  await expect(asking.getByLabel("Code")).toHaveText("305 118");
  await expect(sheet.getByText("Devices with your keys")).toHaveCount(0);
  await asking.getByRole("button", { name: "The codes match" }).click();
  await expect(sheet.getByText("Devices with your keys")).toBeVisible({ timeout: 15_000 });
  await expect(page.getByTestId("asking-outcome")).toContainText("Approved on MacBook");
  // Read, it goes by itself.
  await expect(page.getByTestId("asking-outcome")).toHaveCount(0, { timeout: 15_000 });
});

test("codes said to match first, then approved", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  const { sheet, asking } = await comparing(page);
  await asking.getByRole("button", { name: "The codes match" }).click();
  await expect(asking).toContainText("This device takes your keys once you approve it there.");
  await expect(asking.getByRole("button", { name: "They're different" })).toHaveCount(0);
  await page.evaluate(() => window.drusiteMemoryCore!.e2ee.approveOwn());
  await expect(sheet.getByText("Devices with your keys")).toBeVisible({ timeout: 15_000 });
});

test("codes that differ end the request, and nothing is taken", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  const { sheet, asking } = await comparing(page);
  await asking.getByRole("button", { name: "They're different" }).click();
  await expect(asking).toHaveCount(0);
  await expect(page.getByTestId("asking-outcome")).toContainText("The codes didn't match, so the request ended.");
  expect(await page.evaluate(() => window.drusiteMemoryCore!.e2ee.own!.state)).toBe("denied");
  await expect(sheet.getByRole("button", { name: "Approve from another device" })).toBeVisible();
});

test("an approval that doesn't say whose keys they are isn't taken, and says what to do", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  const { sheet, asking } = await comparing(page);
  await asking.getByRole("button", { name: "The codes match" }).click();
  await page.evaluate(() => {
    const e2ee = window.drusiteMemoryCore!.e2ee;
    e2ee.unsigned = true;
    e2ee.approveOwn();
  });
  await expect(page.getByTestId("asking-outcome")).toContainText("Update Drusite on your other device and on your server", { timeout: 15_000 });
  await expect(sheet.getByRole("button", { name: "Approve from another device" })).toBeVisible();
  await expect(sheet.getByText("Devices with your keys")).toHaveCount(0);
});

test("a device that restarts while asking picks its request up again, and hears it ran out", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await openApp(page);
  // As after a restart: the core waits with its keys, and the server has its request.
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.e2ee.keysElsewhere();
    const now = Date.now();
    core.e2ee.own = {
      id: "00000000-0000-7000-8000-000000000998", state: "waiting", device: "00000000-0000-7000-8000-000000000002", deviceName: "This test",
      platform: "web", createdAt: new Date(now - 120_000).toISOString(), expiresAt: new Date(now + 60_000).toISOString(),
      approverNonce: null, newNonce: null, approverCertificate: null, approver: null, approverName: null, reason: null, mine: true,
    };
    core.setAccount({ server: "https://notes.example.test/", email: "ada@example.test", phase: "online", message: null, serverVersion: "1.7.0" });
  });
  const bar = page.getByTestId("asking-bar");
  await expect(bar).toContainText("Waiting for another device to approve this one", { timeout: 15_000 });
  // It runs out.
  await page.evaluate(() => Object.assign(window.drusiteMemoryCore!.e2ee.own!, { state: "expired" }));
  await expect(page.getByTestId("asking-outcome")).toContainText("Your request ran out before another device approved it.", { timeout: 15_000 });
  await expect(bar).toHaveCount(0);
});
