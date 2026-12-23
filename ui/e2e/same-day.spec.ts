// SPDX-License-Identifier: AGPL-3.0-or-later

// A day of the journal that another device wrote in too: an entry that arrives while the day is open
// and empty, two entries for one day made one, and a page that comes back because it was written in
// while another device deleted it.

import { type Page, expect, test } from "@playwright/test";

import { today } from "../src/journal/dates";
import { openApp } from "./helpers";

/** Makes the entry for `date` in the core, as another device's would come in, and writes in it. */
function write(page: Page, date: string, text: string): Promise<string> {
  return page.evaluate(
    async ([date, text]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const r = await core.handle({ type: "openJournalDay", date: date! });
      if (r.type !== "journalDay") throw new Error(r.type);
      const opened = await core.handle({ type: "openPage", page: r.page.id });
      if (opened.type !== "opened") throw new Error(opened.type);
      await core.handle({ type: "edit", page: r.page.id, edits: [{ type: "insertText", block: opened.view.blocks[0]!.id, pos: 0, text: text! }] });
      await core.handle({ type: "closePage", page: r.page.id });
      return r.page.id;
    },
    [date, text] as const,
  );
}

/** Gives an entry another day. */
function move(page: Page, entry: string, date: string): Promise<void> {
  return page.evaluate(
    async ([entry, date]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      await core.handle({ type: "setProperty", page: entry!, name: "Date", value: { type: "date", value: date! } });
    },
    [entry, date] as const,
  );
}

const openToday = (page: Page) => page.getByRole("button", { name: "Today", exact: true }).click();

test("a day open and empty shows the entry another device made for it", async ({ page }) => {
  await openApp(page);
  // Written in under another day, so it comes in as today's with its text, as it does from sync.
  const entry = await write(page, "2026-01-02", "Rain all morning.");
  await openToday(page);
  await expect(page.locator(".page.journal-page")).toBeVisible();
  await expect(page.locator(".editor .block").first()).toHaveText("");
  await move(page, entry, today());
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  // And it's the entry that's written in now.
  await page.locator(".editor .block").first().click();
  await page.keyboard.press("End");
  await page.keyboard.type(" Sun later.");
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning. Sun later.");
});

test("two entries for one day are brought together", async ({ page }) => {
  await openApp(page);
  const first = await write(page, today(), "Rain all morning.");
  const second = await write(page, "2026-01-02", "Dinner with Sam.");
  await openToday(page);
  const strip = page.locator(".same-day");
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  await expect(strip).toHaveCount(0);
  await move(page, second, today());
  await expect(strip).toContainText("There's another entry for this day.");
  await strip.getByRole("button", { name: "Open it" }).click();
  await expect(page.locator(".editor .block").first()).toHaveText(/Dinner with Sam\.|Rain all morning\./);
  await strip.getByRole("button", { name: "Bring them together" }).click();
  await expect(strip).toHaveCount(0);
  await expect(page.getByText("They're one entry now.")).toBeVisible();
  const blocks = page.locator(".editor .block");
  await expect(blocks).toHaveCount(2);
  expect((await blocks.allTextContents()).map((t) => t.trim()).sort()).toEqual(["Dinner with Sam.", "Rain all morning."]);
  // The other one is in the trash, and Today shows this one.
  const trashed = await page.evaluate(async () => {
    const r = await (window.drusiteMemoryCore ?? window.drusiteWebCore)!.handle({ type: "trash" });
    return r.type === "trash" ? r.pages.map((p) => p.id) : [];
  });
  expect([first, second]).toContain(trashed[0]);
  expect(trashed).toHaveLength(1);
});

test("a page deleted elsewhere while it was written in says it's back", async ({ page }) => {
  await openApp(page);
  test.skip(!(await page.evaluate(() => !!window.drusiteMemoryCore)), "the event is made up here");
  const kept = (pages: { id: string; title: string }[]) =>
    page.evaluate((pages) => (window.drusiteMemoryCore as unknown as { emit(e: unknown): void }).emit({ type: "pagesKept", pages }), pages);
  const id = await write(page, today(), "Rain all morning.");
  await kept([{ id, title: "Garden plan" }]);
  const toast = page.locator(".toast", { hasText: "Garden plan" });
  await expect(toast).toContainText("“Garden plan” was deleted on another device while you were writing in it here, so it's back.");
  await toast.getByRole("button", { name: "Open it" }).click();
  await expect(page.locator(".editor .block").first()).toHaveText("Rain all morning.");
  await expect(toast).toHaveCount(0);
  await kept([
    { id, title: "Garden plan" },
    { id: "00000000-0000-7000-8000-000000000001", title: "Recipes" },
  ]);
  const both = page.locator(".toast", { hasText: "2 pages were deleted" });
  await expect(both).toBeVisible();
  await both.getByRole("button", { name: "OK" }).click();
  await expect(both).toHaveCount(0);
});

/** Makes an entry for `date` with these lines ("# " a heading, "- " a to-do). */
function fill(page: Page, date: string, lines: string[]): Promise<string> {
  return page.evaluate(
    async ([date, lines]) => {
      const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
      const r = await core.handle({ type: "openJournalDay", date });
      if (r.type !== "journalDay") throw new Error(r.type);
      const id = r.page.id;
      for (const [i, line] of lines.entries()) {
        const opened = await core.handle({ type: "openPage", page: id });
        if (opened.type !== "opened") throw new Error(opened.type);
        const last = opened.view.blocks.at(-1)!.id;
        const kind = line.startsWith("# ") ? ({ type: "heading", level: "h2" } as const) : line.startsWith("- ") ? ({ type: "todo", checked: false } as const) : ({ type: "paragraph" } as const);
        let block = last;
        if (i === 0) await core.handle({ type: "edit", page: id, edits: [{ type: "setKind", block, kind }] });
        else {
          const made = await core.handle({ type: "edit", page: id, edits: [{ type: "insertBlock", after: last, kind }] });
          if (made.type !== "edited") throw new Error(made.type);
          block = made.outcome.created[0]!;
        }
        await core.handle({ type: "edit", page: id, edits: [{ type: "insertText", block, pos: 0, text: line.replace(/^[#-] /, "") }] });
        await core.handle({ type: "closePage", page: id });
      }
      return id;
    },
    [date, lines] as const,
  );
}

/** Two entries for today, from two versions of a template, and Today open. */
async function twoEntries(page: Page) {
  await openApp(page);
  await fill(page, today(), ["# Morning", "Slept: 7 hours", "Energy: 4", "# To do", "- Ship it", "- Buy leeks"]);
  const second = await fill(page, "2026-01-02", ["# Morning", "Slept: 6.5 hours", "Energy: 3", "# To do", "- Ship it", "- Fix the tap", "# Grateful for", "the sun"]);
  await openToday(page);
  await expect(page.locator(".editor .block").first()).toHaveText("Morning");
  await move(page, second, today());
  await expect(page.locator(".same-day")).toContainText("There's another entry for this day.");
}

const lines = async (page: Page) => (await page.locator(".editor .block").allTextContents()).map((t) => t.trim());

test("a day's two entries side by side, and one of them kept", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Compare" }).click();
  const dialog = page.getByRole("dialog");
  const rows = dialog.getByRole("row");
  await expect(rows).toHaveCount(10);
  // The same on both isn't marked; what differs is, and only that.
  await expect(rows.nth(1).locator("mark")).toHaveCount(0);
  await expect(rows.nth(1).getByText("Morning")).toHaveCount(2);
  await expect(rows.nth(3)).toContainText("Energy:");
  expect((await rows.nth(3).locator("mark").allTextContents()).map((t) => t.trim()).sort()).toEqual(["3", "4"]);
  await expect(rows.nth(7).getByRole("cell").filter({ hasText: "Fix the tap" })).toHaveCount(1);
  // Keeping one moves the other to the trash, with Undo.
  await dialog.getByRole("row").first().getByRole("button", { name: "Keep this" }).first().click();
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".same-day")).toHaveCount(0);
  await expect(page.locator(".toast", { hasText: "trash" })).toBeVisible();
});

test("two entries brought together leave only what differs to choose", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Bring them together" }).click();
  const note = page.locator(".clashes-note");
  await expect(note).toContainText("2 lines have more than one version.");
  // The headings are there once.
  const all = await lines(page);
  expect(all.filter((t) => t === "Morning")).toHaveLength(1);
  expect(all.filter((t) => t === "Ship it")).toHaveLength(1);
  expect(all.filter((t) => t.startsWith("Energy"))).toHaveLength(2);
  // What only one has is under its own heading.
  expect(all.indexOf("Buy leeks")).toBeLessThan(all.indexOf("Grateful for"));
  expect(all.indexOf("Fix the tap")).toBeLessThan(all.indexOf("Grateful for"));

  await note.getByRole("button", { name: "Review" }).click();
  const dialog = page.getByRole("dialog", { name: "More than one version" });
  const slept = dialog.locator(".clash").nth(0);
  const energy = dialog.locator(".clash").nth(1);
  await expect(slept).toContainText("Morning");
  await expect(dialog).toContainText("2 lines left");
  // One chosen, taken back, and chosen again.
  const three = energy.locator(".clash-answer", { hasText: "Energy: 3" });
  await three.getByRole("button", { name: "Keep this" }).click();
  await expect(three).toContainText("Kept");
  await expect(dialog).toContainText("1 line left");
  await energy.getByRole("button", { name: "Undo" }).click();
  await expect(dialog).toContainText("2 lines left");
  await energy.locator(".clash-answer", { hasText: "Energy: 3" }).getByRole("button", { name: "Keep this" }).click();
  await expect(energy.locator(".clash-answer.kept")).toHaveCount(1);
  // Both of the other.
  await slept.getByRole("button", { name: "Keep both" }).click();
  await expect(slept.locator(".clash-answer.kept")).toHaveCount(2);
  await expect(dialog).toContainText("That was all of them.");
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(note).toHaveCount(0);
  const after = await lines(page);
  expect(after.filter((t) => t.startsWith("Energy"))).toEqual(["Energy: 3"]);
  expect(after.filter((t) => t.startsWith("Slept"))).toHaveLength(2);
});

test("a line deleted on the page settles it", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Bring them together" }).click();
  const note = page.locator(".clashes-note");
  await expect(note).toContainText("2 lines have more than one version.");
  await page.locator(".editor .block", { hasText: "Energy: 3" }).click();
  await page.keyboard.press("End");
  for (let i = 0; i < 10; i += 1) await page.keyboard.press("Backspace");
  await expect(note).toContainText("A line has more than one version.");
});

test("the note follows what's done in the text, however long that takes to arrive", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Bring them together" }).click();
  const note = page.locator(".clashes-note");
  await expect(note).toContainText("2 lines have more than one version.");
  // A busy device: an edit is a second and a half on its way.
  await page.evaluate(() => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const handle = core.handle.bind(core);
    core.handle = async (command) => {
      if (command.type === "edit") await new Promise((r) => setTimeout(r, 1500));
      return handle(command);
    };
  });
  // Made the same as the other, it's no question any more.
  const line = page.locator(".editor .block", { hasText: "Energy: 3" });
  await line.click();
  await page.keyboard.press("End");
  await page.keyboard.press("Backspace");
  await page.keyboard.type("4");
  await expect(note).toContainText("A line has more than one version.", { timeout: 10_000 });
  // Taken back, it's one again.
  await expect(async () => {
    await page.keyboard.press("ControlOrMeta+z");
    await expect(line).toBeVisible({ timeout: 200 });
  }).toPass();
  await expect(note).toContainText("2 lines have more than one version.", { timeout: 10_000 });
});

/** Settles the clash with this answer in the core, as it comes in from another device. */
function settleElsewhere(page: Page, text: string): Promise<void> {
  return page.evaluate(async (text) => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const pages = await core.handle({ type: "listPages" });
    if (pages.type !== "pages") throw new Error(pages.type);
    for (const p of pages.pages.filter((p) => p.kind === "journal")) {
      const r = await core.handle({ type: "pageClashes", page: p.id });
      if (r.type !== "clashes") throw new Error(r.type);
      for (const c of r.clashes) {
        const a = c.answers.find((a) => a.spans.map((s) => s.text).join("") === text);
        if (a) return void (await core.handle({ type: "settleClash", page: p.id, clash: c.id, keep: a.id }));
      }
    }
    throw new Error("no such answer");
  }, text);
}

test("the review shows what another device chose, also over a choice made here", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Bring them together" }).click();
  await page.locator(".clashes-note").getByRole("button", { name: "Review" }).click();
  const dialog = page.getByRole("dialog", { name: "More than one version" });
  const energy = dialog.locator(".clash").nth(1);
  await expect(energy).toBeVisible();
  await settleElsewhere(page, "Energy: 3");
  await expect(energy.locator(".clash-answer.kept")).toHaveText(/Energy: 3/);
  await expect(energy).toContainText("Settled on the page or on another device.");
  await expect(energy.getByRole("button", { name: "Undo" })).toHaveCount(0);
  await expect(dialog).toContainText("1 line left");
});

test("the open entry, folded into the day's other one on another device, makes way for that one", async ({ page }) => {
  await twoEntries(page);
  // The one that goes: not the one Today shows.
  await page.locator(".same-day").getByRole("button", { name: "Open it" }).click();
  await expect(page.locator(".editor .block", { hasText: "Fix the tap" })).toBeVisible();
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const r = await core.handle({ type: "listPages" });
    if (r.type !== "pages") throw new Error(r.type);
    const [into, from] = r.pages.filter((p) => p.kind === "journal").map((p) => p.id);
    const shown = document.querySelector(".editor .block")!.getAttribute("data-block-id")!;
    const opened = await core.handle({ type: "openPage", page: into! });
    if (opened.type !== "opened") throw new Error(opened.type);
    await core.handle({ type: "closePage", page: into! });
    // Whichever of the two is open goes.
    const here = opened.view.blocks.some((b) => b.id === shown);
    await core.handle({ type: "joinJournalEntries", into: here ? from! : into!, from: here ? into! : from! });
  });
  await expect(page.locator(".clashes-note")).toContainText("2 lines have more than one version.");
  await expect(page.locator(".page.journal-page")).toBeVisible();
  await expect(page.locator(".same-day", { hasText: "another entry" })).toHaveCount(0);
});

test("the cursor stays in its line when a change comes in from another device", async ({ page }) => {
  await twoEntries(page);
  await page.locator(".same-day").getByRole("button", { name: "Bring them together" }).click();
  await expect(page.locator(".clashes-note")).toContainText("2 lines have more than one version.");
  // In the middle of a word, with a line above it going.
  const line = page.locator(".editor .block", { hasText: "Energy: 4" });
  await line.click();
  await page.keyboard.press("End");
  await page.keyboard.type(" at noon");
  for (let i = 0; i < 2; i += 1) await page.keyboard.press("ArrowLeft");
  // Browsers report where an arrow key went a moment later.
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await settleElsewhere(page, "Slept: 7 hours");
  await expect(page.locator(".editor .block", { hasText: "Slept: 6.5 hours" })).toHaveCount(0);
  await page.keyboard.type("--");
  await expect(line).toHaveText("Energy: 4 at no--on");
  await expect(page.locator(".editor .block").last()).toHaveText("the sun");
  // What was typed before it came can still be undone, and only that.
  await expect(async () => {
    await page.keyboard.press("ControlOrMeta+z");
    await expect(line).toHaveText("Energy: 4", { timeout: 200 });
  }).toPass();
  await expect(page.locator(".editor .block", { hasText: "Slept" })).toHaveCount(1);
});
