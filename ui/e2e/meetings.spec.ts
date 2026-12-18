// SPDX-License-Identifier: AGPL-3.0-or-later

// Meeting notes on the in-memory core: starting a meeting (consent first, then the models and
// where things go), a recording uploaded and transcribed into the page's Transcript tab, notes
// written, a summary asked for and written again, and the row's title, duration and status. The
// in-memory core "transcribes" and "summarizes" with made-up words; nothing is reached.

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

test("an uploaded recording is transcribed, and summarized only when asked", async ({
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
    sheet.getByRole("button", { name: "Summarize with: Memory" }),
  ).toBeVisible();
  await expect(sheet).toContainText(
    "The audio is saved with the meeting's page. It's sent to This server (your server) to transcribe, and a summary is written by This server (your server) when you ask for one.",
  );
  const chooser = page.waitForEvent("filechooser");
  await sheet.getByRole("button", { name: "Upload a recording" }).click();
  await (
    await chooser
  ).setFiles({ name: "standup.wav", mimeType: "audio/wav", buffer: wav(2) });

  // The meeting's page: transcribed, its recording and lines in the Transcript tab, no summary.
  const title = page.getByRole("textbox", { name: "Page title" });
  await expect(title).toHaveValue(/^Meeting, /);
  const props = page.getByRole("list", { name: "Properties" });
  await expect(props.getByText("Transcribed", { exact: true })).toBeVisible();
  await expect(props.getByText("1 min", { exact: true })).toBeVisible();
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  const editor = page.locator(".editor");
  await tabs.getByRole("tab", { name: "Transcript" }).click();
  await expect(editor.locator("audio.attachment-audio")).toHaveCount(1);
  await expect(editor.getByText("Speaker 1: Shall we start?")).toBeVisible();
  await expect(editor.getByText("Transcribed by memory-whisper")).toBeVisible();

  // Notes, written while it ran, go into the summary.
  await tabs.getByRole("tab", { name: "Notes" }).click();
  await expect(page.locator('.meeting-empty[data-meeting-hint="notes"]')).toBeVisible();
  await editor.locator('.meeting-empty[data-meeting-hint="notes"]').click();
  await page.keyboard.type("Ask about the budget");

  // The Summary tab: empty, with its hint and Summarize.
  await tabs.getByRole("tab", { name: "Summary" }).click();
  await expect(page.locator('.meeting-empty[data-meeting-hint="summary"]')).toBeVisible();
  const summarize = page.getByRole("button", { name: "Summarize", exact: true });
  await summarize.click();
  await expect(editor.getByText("Sam: send the draft by Friday")).toBeVisible();
  await expect(editor.getByText("starting from your notes: Ask about the budget")).toBeVisible();
  await expect(editor.getByText("Summarized by memory")).toBeVisible();
  await expect(title).toHaveValue("Budget review");
  await expect(props.getByText("Done", { exact: true })).toBeVisible();
  // The transcript stayed as it was.
  await tabs.getByRole("tab", { name: "Transcript" }).click();
  await expect(editor.getByText("Speaker 1: Shall we start?")).toHaveCount(1);

  // Regenerate asks first: a new summary replaces edits to this one.
  await tabs.getByRole("tab", { name: "Summary" }).click();
  await page.getByRole("button", { name: "Regenerate", exact: true }).click();
  const replace = page.getByRole("dialog", { name: "Write the summary again" });
  await expect(replace).toContainText("replaces this one");
  await replace.getByRole("button", { name: "Regenerate" }).click();
  await expect(editor.getByText("Sam: send the draft by Friday")).toHaveCount(1);

  // Arrow keys move between tabs.
  await tabs.getByRole("tab", { name: "Summary" }).press("ArrowRight");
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

test("Summarize waits for something to summarize", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.handle({ type: "startMeeting", title: "Planning", at: "2026-12-08T10:00" }),
  );
  await page.getByRole("navigation", { name: "Pages" }).getByText("Meetings").click();
  await page.locator(".database").getByRole("button", { name: "Open" }).first().click({ force: true });
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  await tabs.getByRole("tab", { name: "Summary" }).click();
  const summarize = page.getByRole("button", { name: "Summarize", exact: true });
  await expect(summarize).toHaveAttribute("aria-disabled", "true");
  await summarize.hover();
  await expect(page.getByRole("tooltip")).toHaveText("Transcribe a recording or write notes first");
  // A press does nothing (it isn't disabled outright, so its hint can say why).
  await summarize.click({ force: true });
  await page.waitForTimeout(600);
  await expect(page.locator(".editor")).not.toContainText("Summarized by");
});

test("a summary that can't start says why, and the meeting is as it was", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.handle({ type: "startMeeting", title: "Planning", at: "2026-12-08T10:00" }),
  );
  await page.getByRole("navigation", { name: "Pages" }).getByText("Meetings").click();
  await page.locator(".database").getByRole("button", { name: "Open" }).first().click({ force: true });
  const tabs = page.getByRole("tablist", { name: "Meeting notes" });
  await tabs.getByRole("tab", { name: "Notes" }).click();
  await page.locator('.editor .meeting-empty[data-meeting-hint="notes"]').click();
  await page.keyboard.type("Ask about the budget");
  await tabs.getByRole("tab", { name: "Summary" }).click();
  // The server turns it away.
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    const handle = core.handle.bind(core);
    core.handle = (command) => {
      if (command.type === "summarizeMeeting") return Promise.reject({ code: "invalid", message: "Memory isn't available any more." });
      return handle(command);
    };
  });
  const bar = page.locator(".meeting-controls");
  await bar.getByRole("button", { name: "Summarize", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Memory isn't available any more.");
  await expect(bar.getByRole("button", { name: "Summarize", exact: true })).toBeEnabled();
  await expect(bar.getByRole("status")).toBeHidden();
  await expect(page.getByRole("list", { name: "Properties" }).getByText("Summarizing", { exact: true })).toBeHidden();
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

test("the meetings database lights the row it was opened from, and only that one", async ({ page }) => {
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.handle({ type: "startMeeting", title: "Planning", at: "2026-12-08T10:00" }),
  );
  const sidebar = page.getByRole("complementary", { name: "Sidebar" });
  const lit = sidebar.locator(".nav-row.current, .tree-row.current");
  const meetingsRow = sidebar.locator(".nav-row", { hasText: "Meetings" });
  const tree = page.getByRole("navigation", { name: "Pages" }).getByRole("treeitem", { name: "Meetings" });

  // From the Meetings row above, that row is lit and not its row in the tree.
  await meetingsRow.click();
  await expect(page.locator(".database")).toContainText("Planning");
  await expect(meetingsRow).toHaveClass(/current/);
  await expect(meetingsRow).toHaveAttribute("aria-current", "page");
  await expect(lit).toHaveCount(1);

  // From its row in the tree, even while it is open, that row is lit and not the one above.
  await tree.click();
  await expect(tree).toHaveAttribute("aria-selected", "true");
  await expect(meetingsRow).not.toHaveClass(/current/);
  await expect(lit).toHaveCount(1);

  // And back again with the Meetings row above.
  await meetingsRow.click();
  await expect(meetingsRow).toHaveClass(/current/);
  await expect(tree).toHaveAttribute("aria-selected", "false");
  await expect(lit).toHaveCount(1);

  // Away and back through the tree: still its row in the tree.
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await expect(lit).not.toContainText("Meetings");
  await tree.click();
  await expect(page.locator(".database")).toContainText("Planning");
  await expect(tree).toHaveAttribute("aria-selected", "true");
  await expect(lit).toHaveCount(1);

  // A meeting in it is another page: neither Meetings row is lit.
  await page.locator(".database").getByRole("button", { name: "Open" }).first().click({ force: true });
  await expect(page.getByLabel("Page title")).toHaveValue("Planning");
  await expect(meetingsRow).not.toHaveClass(/current/);
});
