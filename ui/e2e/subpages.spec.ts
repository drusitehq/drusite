// SPDX-License-Identifier: AGPL-3.0-or-later

// Pages in pages: a subpage or a full-page database made inside a page is in the sidebar under
// it; made from the slash menu it leaves an `@` mention of itself where "/page" was typed, and
// made from the sidebar it adds nothing to the parent's text; a line
// linking to a page (Link to page) is a link, and deleting it leaves the page; inline databases
// have the toolbar and open as a full page; `@` and `[[` mention pages, and the mention follows
// renames, opens the page and shows a preview; a link to one block previews its page from that
// block, and following it shows the block, which no other page then looks for; a page lists its
// backlinks; and a block turns into a page, leaving a mention of it.

import { type Locator, type Page, expect, test } from "@playwright/test";

import { expectTree, leaf, lineKey, makePage, openApp } from "./helpers";

/** The sidebar row of the page titled `title`. */
const row = (page: Page, title: string) =>
  page.locator(".tree-row").filter({ has: page.locator(".tree-title", { hasText: new RegExp(`^${title}$`) }) });

/** The page blocks the open page shows, by their titles. */
const pageBlocks = (page: Page) => page.locator(".editor .page-block-link .page-block-title");

async function titled(page: Page, title: string): Promise<void> {
  const input = page.getByLabel("Page title");
  await input.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type(title);
  await expect(input).toHaveValue(title);
}

async function slash(page: Page, query: string, choice: string): Promise<void> {
  await page.keyboard.type(`/${query}`);
  const menu = page.getByRole("listbox", { name: "Blocks" });
  await menu.getByRole("option", { name: choice, exact: true }).click();
  await expect(menu).toBeHidden();
}

test.beforeEach(async ({ page }) => {
  await openApp(page);
  await titled(page, "AI OS");
  await page.locator(".editor").click();
});

test("a subpage made from the slash menu leaves a mention; from the sidebar, nothing", async ({ page }) => {
  await page.keyboard.type("Notes ");
  await slash(page, "page", "Page");
  // The new page opens, ready for its title, under its parent.
  await expect(page.getByLabel("Page title")).toHaveValue("");
  await page.getByLabel("Page title").click();
  await page.keyboard.type("Testing 2");
  await row(page, "AI OS").locator(".tree-title").click();
  // Where "/page" was typed, a mention of it, which follows its title; no page line.
  await expect(pageBlocks(page)).toHaveCount(0);
  const mention = page.locator(".editor a.mention");
  await expect(mention).toHaveText("Testing 2");
  await expect(page.locator(".editor .block").first()).toHaveText(/^Notes Testing 2\s*$/);
  await mention.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Testing 2");
  await row(page, "AI OS").locator(".tree-title").click();

  // From the sidebar: in the sidebar, and nothing in the text.
  await row(page, "AI OS").hover();
  await makePage(page, row(page, "AI OS").getByRole("button", { name: "Add a page inside" }));
  await page.keyboard.type("New page");
  await expectTree(page, [{ title: "AI OS", children: [leaf("Testing 2"), leaf("New page")] }]);
  await row(page, "AI OS").locator(".tree-title").click();
  await expect(pageBlocks(page)).toHaveCount(0);
  await expect(mention).toHaveCount(1);
});

test("a line linking to a page is a link: deleting it leaves the page, and undo brings it back", async ({ page }) => {
  await row(page, "AI OS").hover();
  await makePage(page, row(page, "AI OS").getByRole("button", { name: "Add a page inside" }));
  await page.keyboard.type("Child");
  await row(page, "AI OS").locator(".tree-title").click();
  await page.locator(".editor").click();
  await slash(page, "link", "Link to page");
  await page.keyboard.type("chi");
  await page.getByRole("listbox", { name: "Mention" }).getByRole("option", { name: /Child/ }).click();
  await expect(pageBlocks(page)).toHaveText(["Child"]);

  // Renamed, the line says so; clicked, it opens the page.
  await row(page, "Child").locator(".tree-title").click();
  await titled(page, "Renamed");
  await row(page, "AI OS").locator(".tree-title").click();
  await expect(pageBlocks(page)).toHaveText(["Renamed"]);

  // On a line after it, Backspace marks it rather than deleting it at once.
  await page.locator(".page-tail").click();
  await page.keyboard.type("x");
  await lineKey(page, "start");
  await page.keyboard.press("Backspace");
  await expect(page.locator(".editor .block-page.page-block-armed")).toBeVisible();
  // A second press deletes the line, and only the line: the page stays where it is.
  await page.keyboard.press("Backspace");
  await expect(pageBlocks(page)).toHaveCount(0);
  await expectTree(page, [{ title: "AI OS", children: [leaf("Renamed")] }]);
  await page.keyboard.press("ControlOrMeta+z");
  await expect(pageBlocks(page)).toHaveText(["Renamed"]);
  await page.locator(".page-block-link", { hasText: "Renamed" }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Renamed");
});

test("inline and full-page databases, and a link to a page", async ({ page }) => {
  await slash(page, "database", "Database");
  const inline = page.locator(".block-database");
  await expect(inline.locator(".db-inline-title")).toHaveText("Database");
  // Its own toolbar: search, filter, sort, settings, open as a full page, New.
  for (const name of ["Search", "Filter", "Sort", "View settings", "Open as full page"]) {
    await expect(inline.getByRole("button", { name, exact: true })).toBeVisible();
  }
  // New opens the row, as a page.
  await inline.locator(".db-new").click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type("Water the plants");
  await row(page, "AI OS").locator(".tree-title").click();
  await expect(inline.getByText("Water the plants")).toBeVisible();
  await inline.getByRole("button", { name: "Search", exact: true }).click();
  await page.keyboard.type("zzz");
  await expect(inline.getByText("Water the plants")).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(inline.getByText("Water the plants")).toBeVisible();

  // A full-page database is in the sidebar, with a mention of it here.
  await page.locator(".page-tail").click();
  await slash(page, "full", "Full-page database");
  await expect(page.getByLabel("Page title")).toHaveValue("");
  await titled(page, "Test");
  await row(page, "AI OS").locator(".tree-title").click();
  await expect(pageBlocks(page)).toHaveCount(0);
  await expect(page.locator(".editor a.mention")).toHaveText("Test");
  // Both are AI OS's subpages in the sidebar (a database's rows are in its views, not there).
  await expect(page.locator("nav.tree li li > .tree-row .tree-title")).toHaveText(["Database", "Test"]);

  // The inline database opens as a full page too.
  await page.locator(".block-database").getByRole("button", { name: "Open as full page" }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("Database");

  // Link to page: any page, by name.
  await row(page, "AI OS").locator(".tree-title").click();
  await page.locator(".page-tail").click();
  await page.keyboard.press("Enter");
  await slash(page, "link", "Link to page");
  await page.keyboard.type("tes");
  await page.getByRole("listbox", { name: "Mention" }).getByRole("option", { name: /Test/ }).click();
  await expect(pageBlocks(page)).toHaveText(["Test"]);
});

test("@ and [[ mention a page that follows renames, opens it, previews it and backlinks to it", async ({ page }) => {
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.keyboard.type("Home Lab");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Rack and cables.");
  await row(page, "AI OS").locator(".tree-title").click();
  await page.locator(".editor").click();
  await page.keyboard.type("This is in the page @home");
  const menu = page.getByRole("listbox", { name: "Mention" });
  await expect(menu.getByRole("option").first()).toContainText("Home Lab");
  await page.keyboard.press("Enter");
  const mention = page.locator(".editor a.mention");
  await expect(mention).toHaveText("Home Lab");
  // `[[` makes the same, and the brackets go.
  await page.keyboard.type("and [[home");
  await page.keyboard.press("Enter");
  await expect(mention).toHaveCount(2);
  await expect(page.locator(".editor .block").first()).toHaveText("This is in the page Home Lab and Home Lab ");

  // Hovering shows the page's first lines.
  await mention.first().hover();
  const preview = page.locator(".page-preview");
  await expect(preview).toBeVisible();
  await expect(preview).toContainText("Home Lab");
  await expect(preview).toContainText("Rack and cables.");

  // Renamed: every mention says the new name.
  await row(page, "Home Lab").locator(".tree-title").click();
  // The page knows who links to it.
  await page.getByRole("button", { name: "1 backlink" }).click();
  await expect(page.getByRole("list", { name: "Pages that link here" })).toContainText("AI OS");
  await titled(page, "The Lab");
  await page.getByRole("list", { name: "Pages that link here" }).getByRole("button", { name: /AI OS/ }).click();
  await expect(page.getByLabel("Page title")).toHaveValue("AI OS");
  await expect(mention).toHaveText(["The Lab", "The Lab"]);

  // A click opens the page.
  await mention.first().click();
  await expect(page.getByLabel("Page title")).toHaveValue("The Lab");
});

/**
 * Makes "Friday" with two lines, copies a link to its second (caught on its way to the
 * clipboard: WebKit doesn't let a test read it) and pastes it on its own into AI OS. The link.
 */
async function linkToBlock(page: Page): Promise<{ link: string; anchor: Locator }> {
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.keyboard.type("Friday");
  await page.keyboard.press("Enter");
  await page.keyboard.type("What happened");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Only 10 days left");
  await page.evaluate(() => {
    const w = window as { copied?: string[] };
    w.copied = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: (text: string) => (w.copied!.push(text), Promise.resolve()) },
    });
  });
  const copied = () => page.evaluate(() => (window as { copied?: string[] }).copied!.at(-1));
  await expect
    .poll(async () => {
      await page.keyboard.press("ControlOrMeta+Shift+L");
      return (await copied()) ?? "";
    })
    .toMatch(/^drusite:page\/[^#]+#.+$/);
  const link = (await copied())!;

  await row(page, "AI OS").locator(".tree-title").click();
  await page.locator(".editor").click();
  await page.evaluate((text) => {
    const data = new DataTransfer();
    data.setData("text/plain", text);
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: data });
    document.querySelector(".editor")!.dispatchEvent(paste);
  }, link);
  const anchor = page.locator(".editor a").filter({ hasText: "Friday › Only 10 days left" });
  await expect(anchor).toHaveAttribute("href", link);
  return { link, anchor };
}

test("a link to a block previews its page from that block", async ({ page }) => {
  const { anchor } = await linkToBlock(page);
  // Hovering it shows the page, not "deleted", and the lines from the linked block on.
  await anchor.hover();
  const preview = page.locator(".page-preview");
  await expect(preview).toBeVisible();
  await expect(preview.locator(".page-preview-title")).toHaveText("Friday");
  await expect(preview).toContainText("Only 10 days left");
  await expect(preview).not.toContainText("What happened");
  await expect(preview).not.toContainText("deleted");
});

test("following a link to a block shows the block, and only that page looks for it", async ({ page }) => {
  const { anchor } = await linkToBlock(page);
  // Every notice the app shows, as it shows it (each lasts only a few seconds).
  await page.evaluate(() => {
    const w = window as { notices?: string[] };
    w.notices = [];
    window.addEventListener("drusite:notice", (e) => w.notices!.push(String((e as CustomEvent).detail)));
  });
  const notices = () => page.evaluate(() => (window as { notices?: string[] }).notices!.filter((n) => /no longer exists/.test(n)).length);
  const linked = page.locator(".editor [data-block-id]", { hasText: "Only 10 days left" });
  /** Opens a page from the sidebar and waits for its text to be drawn. */
  const openRow = async (title: string) => {
    await row(page, title).locator(".tree-title").click();
    await expect(page.getByLabel("Page title")).toHaveValue(title);
    await expect(page.locator(".editor .block").first()).toBeVisible();
  };

  // The cursor goes to the linked block.
  const cursorIn = () => page.evaluate(() => window.getSelection()?.anchorNode?.parentElement?.closest(".block")?.textContent ?? "");
  await anchor.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Friday");
  await expect.poll(cursorIn).toBe("Only 10 days left");
  // Pages opened after it don't look for its block, so none says it's gone.
  await openRow("AI OS");
  await page.getByRole("button", { name: "Today", exact: true }).click();
  await expect(page.getByLabel("Page title")).not.toHaveValue("AI OS");
  await expect(page.locator(".editor").first()).toBeVisible();
  await openRow("Friday");
  await openRow("AI OS");
  await page.waitForTimeout(300);
  expect(await notices()).toBe(0);

  // A block that's really gone still opens its page and says so.
  await openRow("Friday");
  await linked.click();
  await lineKey(page, "end");
  for (let i = 0; i < "Only 10 days left".length + 1; i++) await page.keyboard.press("Backspace");
  await expect(linked).toHaveCount(0);
  await openRow("AI OS");
  // Its preview is the page's top, and says the block is gone.
  await anchor.hover();
  const preview = page.locator(".page-preview");
  await expect(preview).toContainText("What happened");
  await expect(preview).toContainText("This block no longer exists.");
  await page.mouse.move(0, 0);
  await anchor.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Friday");
  await expect.poll(notices).toBe(1);
});

test("a link or a mention of a page in the Trash, or deleted, says so and opens nothing", async ({ page }) => {
  const { anchor } = await linkToBlock(page);
  await page.keyboard.type(" and @frid");
  await page.keyboard.press("Enter");
  const mention = page.locator(".editor a.mention");
  await expect(mention).toHaveText("Friday");
  await page.evaluate(() => {
    const w = window as { notices?: string[] };
    w.notices = [];
    window.addEventListener("drusite:notice", (e) => w.notices!.push(String((e as CustomEvent).detail)));
  });
  /** The notices since the last call. */
  const notices = () => page.evaluate(() => (window as { notices?: string[] }).notices!.splice(0));
  const title = page.getByLabel("Page title");

  await row(page, "Friday").hover();
  await row(page, "Friday").getByRole("button", { name: "Page options" }).click();
  await page.getByRole("menuitem", { name: "Move to Trash" }).click();
  await expect(row(page, "Friday")).toHaveCount(0);
  await expect(title).toHaveValue("AI OS");
  // Each click on its own: two quick ones in a row are the editor's double-click, which selects.
  const click = async (link: Locator) => {
    await page.waitForTimeout(600);
    await link.click();
  };
  for (const link of [anchor, mention]) {
    await click(link);
    await expect.poll(notices).toEqual(["This page is in the Trash."]);
    await expect(title).toHaveValue("AI OS");
  }

  // Deleted for good (the Trash's Delete forever).
  await page.evaluate(async () => {
    const core = (window.drusiteMemoryCore ?? window.drusiteWebCore)!;
    const res = (await core.handle({ type: "trash" })) as { pages: { id: string }[] };
    for (const p of res.pages) await core.handle({ type: "deleteForever", page: p.id as never });
  });
  await expect(mention).toHaveText("Deleted page");
  for (const link of [anchor, mention]) {
    await click(link);
    await expect.poll(notices).toEqual(["This page was deleted."]);
    await expect(title).toHaveValue("AI OS");
  }
});

test("a block turns into a page holding what was nested under it", async ({ page }) => {
  await page.keyboard.type("Groceries");
  await page.keyboard.press("Enter");
  await page.keyboard.type("- Milk");
  await page.keyboard.press("Tab");
  await lineKey(page, "start");
  await page.locator(".editor .block").first().click();
  await lineKey(page, "end");
  await page.keyboard.type(" /turn");
  await page.getByRole("listbox", { name: "Blocks" }).getByRole("option", { name: "Turn into page" }).click();
  // What's left is a mention of the new page.
  const mention = page.locator(".editor a.mention");
  await expect(mention).toHaveText("Groceries");
  await expect(pageBlocks(page)).toHaveCount(0);
  await mention.click();
  await expect(page.getByLabel("Page title")).toHaveValue("Groceries");
  await expectTree(page, [{ title: "AI OS", children: [leaf("Groceries")] }]);
  await expect(page.locator(".editor .block").first()).toHaveText("Milk");
});

test.describe("on a phone", () => {
  test.use({ hasTouch: true, isMobile: true, viewport: { width: 400, height: 800 } });

  test("a tap on a mention opens the page", async ({ page, browserName }) => {
    // Touch points are Chromium's to send (its DevTools protocol).
    test.skip(browserName !== "chromium", "touch input comes from Chromium's DevTools protocol");
    await page.evaluate(() => (window.drusiteMemoryCore ?? window.drusiteWebCore)!.handle({ type: "createPage", parent: null, title: "Target", placed: false }));
    await page.locator(".editor").tap();
    await page.keyboard.type("See @tar");
    await page.getByRole("listbox", { name: "Mention" }).getByRole("option", { name: /Target/ }).tap();
    await page.locator(".editor a.mention").tap();
    await expect(page.getByLabel("Page title")).toHaveValue("Target");
  });
});
