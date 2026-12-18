// SPDX-License-Identifier: AGPL-3.0-or-later

// The finish Notion has, held to: hints on empty blocks where the text starts, cells selected as
// cells, a table's header and width switches, the workspace's icon library, and a callout's icon.
// Measured in a real browser engine (WebKit is the Mac app's), with the mouse and the keyboard.

import { type Locator, type Page, expect, test } from "@playwright/test";

import type { BlockKind } from "../src/core/types";
import { expectBlocks, lineKey, makePage, openApp } from "./helpers";

const C = "\u001f";
const R = "\u001e";
const table = (rows: string[][]) => rows.map((r) => r.join(C)).join(R);
declare const process: { platform: string };

const fixture = (name: string) => new URL(`fixtures/${name}`, import.meta.url).pathname;

async function slash(page: Page, what: string, label: string) {
  await page.keyboard.type(`/${what}`);
  await expect(page.locator(".slash-menu [data-index]").first()).toContainText(label);
  await page.keyboard.press("Enter");
}

/** A block's hint, and where its text starts. */
async function hintAndCaret(page: Page, block: Locator) {
  return block.evaluate((el) => {
    const text = el.querySelector<HTMLElement>(":scope > .block-text") ?? el;
    const hint = getComputedStyle(text, "::before");
    const probe = document.createElement("span");
    probe.textContent = "​";
    text.prepend(probe);
    const start = probe.getBoundingClientRect();
    probe.remove();
    // The hint is a zero-height float on the element that holds the text: it starts where the
    // text (and the caret) does, which the probe measures.
    return { content: hint.content, float: hint.float, height: hint.height, start: { left: start.left, top: start.top, bottom: start.bottom } };
  });
}

test("hints on empty blocks start where the text does, on the caret's line, as Notion's", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("Intro");
  await page.keyboard.press("Enter");
  // A callout: "Press / to insert blocks" after the icon, never over it.
  await slash(page, "callout", "Callout");
  const callout = page.locator(".editor .block-callout");
  let at = await hintAndCaret(page, callout);
  expect(at.content).toBe('"Press / to insert blocks"');
  expect(at.float).toBe("left");
  expect(at.height).toBe("0px");
  const icon = await callout.locator(".callout-icon").boundingBox();
  expect(at.start.left).toBeGreaterThan(icon!.x + icon!.width);
  // The hint's line is the icon's: their middles within a few pixels.
  expect(Math.abs((at.start.top + at.start.bottom) / 2 - (icon!.y + icon!.height / 2))).toBeLessThan(4);

  // Leaving it: a callout's hint is only for the block being typed in.
  await page.locator(".editor > .block").first().click();
  await expect.poll(() => callout.evaluate((el) => getComputedStyle(el.querySelector(".block-text")!, "::before").content)).toBe("none");
  await callout.locator(".block-text").click();
  await page.keyboard.type("Note");
  await page.keyboard.press("Enter");

  // Lists, to-dos, toggles, quotes and headings name themselves, at the caret.
  for (const [what, label, hint] of [
    ["bulleted", "Bulleted list", '"List"'],
    ["todo", "To-do list", '"To-do"'],
    ["toggle", "Toggle", '"Toggle"'],
    ["quote", "Quote", '"Empty quote"'],
    ["h2", "Heading 2", '"Heading 2"'],
  ] as const) {
    await slash(page, what, label);
    const block = page.locator(".editor > .block").last();
    at = await hintAndCaret(page, block);
    expect(at.content, what).toBe(hint);
    expect(at.float, what).toBe("left");
    // Typed in, then a new line: a list's next item, ended by Enter on it.
    await page.keyboard.type("x");
    await page.keyboard.press("Enter");
    if (what === "bulleted" || what === "todo") await page.keyboard.press("Enter");
  }
  // And without the caret in them, as Notion's do: an empty heading still says what it is.
  await slash(page, "h3", "Heading 3");
  const heading = page.locator(".editor > h3").last();
  await page.locator(".editor > .block").first().click();
  await expect.poll(() => heading.evaluate((el) => getComputedStyle(el, "::before").content)).toBe('"Heading 3"');
  await heading.click();

  // A nested list item's hint follows its indent.
  await slash(page, "bulleted", "Bulleted list");
  await page.keyboard.press("Tab");
  const nested = page.locator(".editor > .block-bulleted[data-indent='1']").last();
  const n = await hintAndCaret(page, nested);
  const marker = await nested.evaluate((el) => el.getBoundingClientRect().left + parseFloat(getComputedStyle(el).paddingLeft));
  expect(Math.abs(n.start.left - marker)).toBeLessThan(2);

  // Code takes no hint.
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await slash(page, "code", "Code");
  await expect(page.locator(".editor pre.is-empty-current")).toHaveCount(0);
});

test("cells are selected as cells: drag, Shift-click, Shift-arrows; cleared, typed over, copied", async ({ page }) => {
  await openApp(page);
  await slash(page, "table", "Table");
  for (const t of ["a", "b", "c", "1", "2", "3", "4", "5", "6"]) {
    await page.keyboard.type(t);
    await page.keyboard.press("Tab");
  }
  const grid = page.locator(".editor .block-table");
  const cell = (r: number, c: number) => grid.locator("tbody > tr").nth(r).locator("td").nth(c);
  const selected = grid.locator("td.cell-selected");
  const outline = grid.locator(".tbl-selection");

  // A drag from one cell into another selects the rectangle, outlined on the cells' edges.
  const from = (await cell(0, 0).boundingBox())!;
  const to = (await cell(1, 1).boundingBox())!;
  await page.mouse.move(from.x + 10, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(to.x + 20, to.y + to.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect(selected).toHaveCount(4);
  await expect(outline).toBeVisible();
  const box = (await outline.boundingBox())!;
  expect(Math.abs(box.x - from.x)).toBeLessThan(2);
  expect(Math.abs(box.y - from.y)).toBeLessThan(2);
  expect(Math.abs(box.x + box.width - (to.x + to.width))).toBeLessThan(2);
  expect(Math.abs(box.y + box.height - (to.y + to.height))).toBeLessThan(2);
  // The grid shows through the tint: a selected cell's lines are drawn darker than the table's.
  const line = (r: number, c: number) => cell(r, c).evaluate((el) => getComputedStyle(el).borderRightColor);
  expect(await line(0, 0)).not.toBe(await line(2, 2));

  // Backspace empties them and keeps them selected; typing replaces them with the text.
  await page.keyboard.press("Backspace");
  await expect(selected).toHaveCount(4);
  await page.keyboard.type("z");
  await expect(selected).toHaveCount(0);
  await expectBlocks(page, [
    {
      kind: { type: "table", headerRow: true, headerColumn: false },
      text: table([
        ["z", "", "c"],
        ["", "", "3"],
        ["4", "5", "6"],
        ["", "", ""],
      ]),
    },
    { kind: { type: "paragraph" }, text: "" },
  ]);

  // Shift-click from the cursor's cell selects to the cell clicked.
  await cell(1, 2).click();
  await cell(2, 1).click({ modifiers: ["Shift"] });
  await expect(selected).toHaveCount(4);
  // Shift and an arrow grow it; Escape goes back to typing in the cell it reached.
  await page.keyboard.press("Shift+ArrowLeft");
  await expect(selected).toHaveCount(6);
  await page.keyboard.press("Escape");
  await expect(selected).toHaveCount(0);

  // From text: Shift-→ at a cell's end takes in the next cell, as cells.
  await cell(2, 0).click();
  await page.keyboard.press("End");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Shift+ArrowRight");
  await expect(selected).toHaveCount(3);

  // Copied and pasted into another cell, the cells fill from there.
  const mod = process.platform === "darwin" ? "Meta" : "Control";
  await page.keyboard.press(`${mod}+c`);
  await cell(3, 0).click();
  await page.keyboard.press(`${mod}+v`);
  await expectBlocks(page, [
    {
      kind: { type: "table", headerRow: true, headerColumn: false },
      text: table([
        ["z", "", "c"],
        ["", "", "3"],
        ["4", "5", "6"],
        ["4", "5", "6"],
      ]),
    },
    { kind: { type: "paragraph" }, text: "" },
  ]);

  // A row's handle selects the row.
  await cell(1, 1).hover();
  await grid.locator(".tbl-row-handle").click();
  await expect(selected).toHaveCount(3);
  await expect(cell(1, 0)).toHaveClass(/cell-selected/);
  await page.keyboard.press("Escape");
});


test("the table's ⋯ menu switches the header row and column, and fits it to the page", async ({ page }) => {
  await openApp(page);
  await slash(page, "table", "Table");
  await page.keyboard.type("Name");
  const grid = page.locator(".editor .block-table");
  const cell = (r: number, c: number) => grid.locator("tbody > tr").nth(r).locator("td").nth(c);
  await grid.hover();
  const handle = grid.getByRole("button", { name: "Table options" });
  await expect(handle).toBeVisible();
  await handle.click();
  const menu = page.getByRole("menu", { name: "Table" });
  const headerRow = menu.getByRole("menuitemcheckbox", { name: "Header row" });
  const headerColumn = menu.getByRole("menuitemcheckbox", { name: "Header column" });
  const fit = menu.getByRole("menuitemcheckbox", { name: "Fit to width" });
  await expect(headerRow).toHaveAttribute("aria-checked", "true");
  await expect(headerColumn).toHaveAttribute("aria-checked", "false");
  await headerColumn.click();
  await expect(headerColumn).toHaveAttribute("aria-checked", "true");
  await fit.click();
  await page.keyboard.press("Escape");
  await expectBlocks(page, [{ kind: { type: "table", headerRow: true, headerColumn: true, fitWidth: true }, text: table([["Name", "", ""], ["", "", ""], ["", "", ""]]) }, { kind: { type: "paragraph" }, text: "" }]);

  // The whole first column is tinted, the corner too, as the header row is.
  const bg = (r: number, c: number) => cell(r, c).evaluate((el) => getComputedStyle(el).backgroundColor);
  const tint = await bg(0, 1);
  // (Polled: cells fade between colours.)
  for (const [r, c] of [[0, 0], [1, 0], [2, 0]] as const) await expect.poll(() => bg(r, c)).toBe(tint);
  expect(await bg(1, 1)).not.toBe(tint);
  // Fit to width: from the text's left edge to its right, as the title spans.
  const column = (await page.locator(".page-title").boundingBox())!;
  const fitted = (await grid.locator("table").boundingBox())!;
  expect(Math.abs(fitted.x - column.x)).toBeLessThan(2);
  expect(Math.abs(fitted.x + fitted.width - (column.x + column.width))).toBeLessThan(2);

  // By keyboard: Alt+F10 to the row's handle, → to the column's, → to the table's.
  await cell(1, 1).click();
  await page.keyboard.press("Alt+F10");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(handle).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
});

test("an uploaded icon is saved to the workspace's library, picked on another page, renamed and removed", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Feeds");
  await page.locator("article.page").hover();
  await page.getByRole("button", { name: "Add icon" }).click();
  await page.getByRole("button", { name: "Change icon" }).click();
  const picker = page.getByRole("dialog", { name: "Page icon" });
  await picker.getByRole("tab", { name: "Upload" }).click();
  const chooser = page.waitForEvent("filechooser");
  await picker.getByRole("button", { name: "Upload a picture" }).click();
  await (await chooser).setFiles(fixture("beach.png"));
  // Shown on light and dark before it's used, with a name made from the file's.
  await expect(picker.getByAltText("On a light background")).toBeVisible();
  await expect(picker.getByAltText("On a dark background")).toBeVisible();
  await expect(picker.getByRole("checkbox", { name: "Add to workspace icon library" })).toBeChecked();
  const name = picker.getByRole("textbox");
  await expect(name).toHaveValue("beach");
  await name.fill("Sea View");
  await picker.getByRole("button", { name: "Save" }).click();
  await expect(picker).toHaveCount(0);
  await expect(page.locator(".tree-row.current .tree-page-icon img")).toHaveAttribute("src", /^blob:/);

  // Another page finds it by name in the Emoji tab.
  await makePage(page, page.getByRole("button", { name: "Add a page", exact: true }));
  await page.locator("article.page").hover();
  await page.getByRole("button", { name: "Add icon" }).click();
  await page.getByRole("button", { name: "Change icon" }).click();
  const second = page.getByRole("dialog", { name: "Page icon" });
  await expect(second.getByRole("group", { name: "Workspace icons" })).toBeVisible();
  await page.keyboard.type("sea");
  await second.getByRole("button", { name: ":sea_view:" }).click();
  await expect(page.locator(".tree-row.current .tree-page-icon img")).toHaveAttribute("src", /^blob:/);

  // A name already taken is refused, in words, without using the picture.
  await page.getByRole("button", { name: "Change icon" }).click();
  await second.getByRole("tab", { name: "Upload" }).click();
  const again = page.waitForEvent("filechooser");
  await second.getByRole("button", { name: "Upload a picture" }).click();
  await (await again).setFiles(fixture("beach.png"));
  await second.getByRole("textbox").fill("sea_view");
  await second.getByRole("button", { name: "Save" }).click();
  await expect(second.getByRole("alert")).toContainText("has an icon called :sea_view: already");
  await second.getByRole("button", { name: "Back" }).click();

  // Settings › Icons: renamed, then removed; the pages keep their icon.
  await second.getByRole("tab", { name: "Emoji" }).click();
  await second.getByRole("button", { name: "Manage" }).click();
  const settings = page.getByRole("dialog", { name: "Settings" });
  await settings.getByRole("button", { name: "Rename :sea_view:" }).click();
  await settings.getByRole("textbox", { name: "Name of :sea_view:" }).fill("coast");
  await page.keyboard.press("Enter");
  await expect(settings.getByText(":coast:")).toBeVisible();
  await settings.getByRole("button", { name: "Remove :coast:" }).click();
  await expect(settings.getByText("No icons yet")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".tree-row.current .tree-page-icon img")).toHaveAttribute("src", /^blob:/);
});

test("a callout's icon opens the icon picker, as Notion's", async ({ page }) => {
  await openApp(page);
  await slash(page, "callout", "Callout");
  // The page's only block, and still it says what / does (on a phone, a new page is often just this).
  await expect
    .poll(() => page.locator(".editor .block-callout .block-text").evaluate((el) => getComputedStyle(el, "::before").content))
    .toBe('"Press / to insert blocks"');
  await page.keyboard.type("Bring a jacket");
  const icon = page.getByRole("button", { name: "Change callout icon" });
  await expect(icon).toHaveText("💡");
  await icon.click();
  const picker = page.getByRole("dialog", { name: "Callout icon" });
  // A callout always has an icon: there's nothing to remove.
  await expect(picker.getByRole("button", { name: "Remove" })).toHaveCount(0);
  await expect(picker.getByLabel("Search emoji")).toBeFocused();
  await page.keyboard.type("umbrella");
  await picker.getByRole("button", { name: "umbrella", exact: true }).click();
  await expect(picker).toHaveCount(0);
  await expect(icon).toHaveText("☂️");
  await expectBlocks(page, [{ kind: { type: "callout", icon: "☂️" } satisfies BlockKind, text: "Bring a jacket" }]);
});

test("text lines up as in Notion: title, body, lists, nested blocks, boxes and properties", async ({ page }) => {
  await openApp(page);
  await page.getByLabel("Page title").fill("Lined up");
  const editor = page.locator(".editor");
  await editor.click();
  await page.keyboard.type("Body");
  await page.keyboard.press("Enter");
  for (const [what, label] of [
    ["todo", "To-do list"],
    ["toggle", "Toggle"],
    ["bulleted", "Bulleted list"],
  ] as const) {
    await slash(page, what, label);
    await page.keyboard.type(what);
    await page.keyboard.press("Enter");
    if (what !== "toggle") await page.keyboard.press("Enter");
    // A line nested under it.
    await page.keyboard.type("nested");
    await page.keyboard.press("Tab");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Shift+Tab");
  }
  await slash(page, "callout", "Callout");
  await page.keyboard.type("Boxed");
  const lefts = await page.evaluate(() => {
    const textLeft = (el: Element) => {
      const tw = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      for (let n = tw.nextNode(); n; n = tw.nextNode()) {
        if (!n.textContent!.trim() || n.parentElement!.closest(".callout-icon, .toggle-arrow")) continue;
        const r = document.createRange();
        r.setStart(n, 0);
        r.setEnd(n, 1);
        return r.getClientRects()[0]!.left;
      }
      return NaN;
    };
    const blocks = [...document.querySelectorAll(".editor > .block")];
    const find = (t: string) => blocks.find((b) => b.textContent === t)!;
    return {
      title: document.querySelector(".page-title")!.getBoundingClientRect().left,
      body: textLeft(find("Body")),
      todo: textLeft(find("todo")),
      toggle: textLeft(find("toggle")),
      bullet: textLeft(find("bulleted")),
      nested: blocks.filter((b) => b.textContent === "nested").map(textLeft),
      callout: document.querySelector(".editor .block-callout")!.getBoundingClientRect().left,
      addProperty: document.querySelector(".property-add svg")!.getBoundingClientRect().left,
      // The sidebar: a page's title where Search's label starts.
      search: textLeft([...document.querySelectorAll(".nav-row")].find((r) => r.textContent!.includes("Search"))!),
      pageTitle: textLeft(document.querySelector(".tree-row.current .tree-title")!),
    };
  });
  // The body, a callout's box and "Add a property" start where the title does.
  for (const x of [lefts.body, lefts.callout, lefts.addProperty]) expect(Math.abs(x - lefts.title)).toBeLessThan(1.5);
  expect(Math.abs(lefts.pageTitle - lefts.search)).toBeLessThan(1.5);
  // A list's, to-do's and toggle's text starts where the text nested under it does.
  expect(lefts.nested).toHaveLength(3);
  for (const [i, x] of [lefts.todo, lefts.toggle, lefts.bullet].entries()) expect(Math.abs(x - lefts.nested[i]!)).toBeLessThan(1.5);
});

test("the caret is the text's height on every line of a block, as in Notion", async ({ page, browserName }) => {
  await openApp(page);
  await page.keyboard.type("1. First line");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type("second line");
  await page.keyboard.press("ArrowLeft");
  const caret = page.locator(".drawn-caret");
  // Chromium draws it the text's height on every line itself.
  if (browserName !== "webkit") return expect(caret).toHaveCount(0);

  // WebKit would draw it on a later line from the line above's text, a third too tall: the editor
  // draws it instead, the text's height, and WebKit's own is hidden while it shows.
  const text = () =>
    page.evaluate(() => {
      const r = getSelection()!.getRangeAt(0).getBoundingClientRect();
      return { left: r.left, top: r.top, height: r.height };
    });
  const expectOn = async (at: { left: number; top: number; height: number }) => {
    await expect(caret).toBeVisible();
    const box = (await caret.boundingBox())!;
    expect(Math.abs(box.x - at.left)).toBeLessThanOrEqual(1);
    expect(Math.abs(box.y - at.top)).toBeLessThanOrEqual(1);
    expect(box.height).toBe(Math.floor(at.height));
    expect(await page.locator(".editor").evaluate((e) => getComputedStyle(e).caretColor)).toBe("rgba(0, 0, 0, 0)");
  };
  const second = await text();
  await expectOn(second);
  await page.keyboard.press("ArrowUp");
  const first = await text();
  await expectOn(first);
  expect(second.top - first.top).toBeGreaterThan(20);
  // Right after the break, it's on the new line.
  await lineKey(page, "end");
  await page.keyboard.press("ArrowRight");
  await expectOn({ ...(await text()), top: second.top });

  // At a wrapped line's edge only WebKit knows which line the caret is on: its own shows there.
  await lineKey(page, "end");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect(page.locator(".editor .block").last()).toHaveAttribute("data-kind", '{"type":"paragraph"}');
  await page.keyboard.type("word ".repeat(40));
  const lines = await page.locator(".editor .block").last().evaluate((el) => Math.round(el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight)));
  expect(lines).toBeGreaterThan(1);
  await lineKey(page, "start");
  await expect(caret).toBeHidden();
  expect(await page.locator(".editor").evaluate((e) => getComputedStyle(e).caretColor)).not.toBe("rgba(0, 0, 0, 0)");
  await page.keyboard.press("ArrowRight");
  await expect(caret).toBeVisible();

  // Out of the editor, it goes.
  await page.locator(".page-title").click();
  await expect(caret).toBeHidden();
});

test("what's nested under a callout is in its box, its text where the callout's is, lists counted from 1", async ({ page }) => {
  await openApp(page);
  await slash(page, "warning", "Warning");
  await page.keyboard.type("Careful");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await page.keyboard.type("Scaling to 0 alone doesn't fix it.");
  await page.keyboard.press("Enter");
  await page.keyboard.type("1. Pause Argo CD.");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Scale it to 0.");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.type("After");
  const blocks = page.locator(".editor > .block");
  await expect(blocks).toHaveCount(5);
  const [callout, para, one, two, after] = [blocks.nth(0), blocks.nth(1), blocks.nth(2), blocks.nth(3), blocks.nth(4)];
  await expect(callout).toHaveClass(/opens-box/);
  for (const b of [para, one, two]) {
    await expect(b).toHaveClass(/in-callout/);
    await expect(b).toHaveAttribute("data-callout", "warning");
  }
  await expect(two).toHaveClass(/last-in-callout/);
  await expect(after).not.toHaveClass(/in-callout/);
  // Numbered 1 and 2, not a and b.
  await expect(one).toHaveAttribute("data-number", "1.");
  await expect(two).toHaveAttribute("data-number", "2.");
  // On the callout's background, its text lined up with the callout's.
  const bg = (l: Locator) => l.evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(await bg(para)).toBe(await bg(callout));
  expect(await bg(after)).not.toBe(await bg(callout));
  const left = (l: Locator) =>
    l.evaluate((el) => {
      const text = document.createTreeWalker(el.querySelector(".block-text") ?? el, NodeFilter.SHOW_TEXT).nextNode()!;
      const range = document.createRange();
      range.setStart(text, 0);
      range.setEnd(text, 1);
      return range.getBoundingClientRect().left;
    });
  expect(Math.abs((await left(para)) - (await left(callout)))).toBeLessThan(1);
  // The box is one: no gap between the callout and what's in it, and its right edges meet.
  const box = (l: Locator) => l.evaluate((el) => el.getBoundingClientRect().toJSON() as DOMRect);
  const [c, p] = [await box(callout), await box(para)];
  expect(Math.abs(c.right - p.right)).toBeLessThan(1);
  // At most the 1px between blocks, which the box's shadow covers (Firefox rounds it to 1.00002).
  expect(p.top - c.bottom).toBeLessThan(1.5);
  await page.locator(".editor").screenshot({ path: "test-results/callout-box.png" });
});

test("what's nested under a quote is inside its bar, its text where the quote's is", async ({ page }) => {
  await openApp(page);
  await page.keyboard.type("> First paragraph.");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await page.keyboard.type("Second paragraph.");
  await page.keyboard.press("Enter");
  await page.keyboard.type("- a point");
  const blocks = page.locator(".editor > .block");
  await expect(blocks).toHaveCount(3);
  const [quote, para, point] = [blocks.nth(0), blocks.nth(1), blocks.nth(2)];
  await expect(quote).toHaveClass(/opens-box/);
  await expect(para).toHaveClass(/in-quote/);
  await expect(point).toHaveClass(/last-in-quote/);
  const box = (l: Locator) => l.evaluate((el) => el.getBoundingClientRect().toJSON() as DOMRect);
  const textLeft = (l: Locator) =>
    l.evaluate((el) => {
      const text = document.createTreeWalker(el, NodeFilter.SHOW_TEXT).nextNode()!;
      const range = document.createRange();
      range.setStart(text, 0);
      range.setEnd(text, 1);
      return range.getBoundingClientRect().left;
    });
  // The bar runs on: each nested block starts at the quote's edge, with no gap between them.
  const [q, p, b] = [await box(quote), await box(para), await box(point)];
  expect(Math.abs(p.left - q.left)).toBeLessThan(1);
  expect(Math.abs(b.left - q.left)).toBeLessThan(1);
  expect(p.top - q.bottom).toBeLessThanOrEqual(0.5);
  expect(b.top - p.bottom).toBeLessThanOrEqual(0.5);
  for (const l of [para, point]) expect(await l.evaluate((el) => getComputedStyle(el).boxShadow)).toContain("inset");
  // The second paragraph's text lines up with the first's.
  expect(Math.abs((await textLeft(para)) - (await textLeft(quote)))).toBeLessThan(1);
});

test("a callout whose text is empty keeps its box, and a kind of one shows its title over what's in it", async ({ page }) => {
  await openApp(page);
  for (const [kind, label] of [["callout", "Callout"], ["tip", "Tip"]] as const) {
    await slash(page, kind, label);
    await page.keyboard.type("x");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Tab");
    await page.keyboard.type("- inside");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Shift+Tab");
    await page.keyboard.press("Enter");
  }
  await page.keyboard.type("After");
  const plain = page.locator(".editor .block-callout:not(.callout-tip)");
  const tip = page.locator(".editor .block-callout.callout-tip");
  for (const c of [plain, tip]) {
    await c.locator(".block-text").click();
    await page.keyboard.press("End");
    await page.keyboard.press("Backspace");
  }
  await page.locator(".editor .block").filter({ hasText: "After" }).click();
  // The plain one is still a box, not drawn as a kind of callout.
  await expect(plain).toHaveClass(/opens-box/);
  expect(await plain.evaluate((el) => getComputedStyle(el).backgroundColor)).not.toBe("rgba(0, 0, 0, 0)");
  expect(await plain.evaluate((el) => getComputedStyle(el).display)).toBe("flex");
  // The tip's empty line is collapsed until the caret comes up into it.
  const height = () => tip.locator(".block-text").evaluate((el) => el.getBoundingClientRect().height);
  expect(await height()).toBe(0);
  await page.locator(".editor .block.in-callout").filter({ hasText: "inside" }).last().click();
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowUp");
  await expect(tip).toHaveClass(/is-empty-current/);
  expect(await height()).toBeGreaterThan(10);
  await page.keyboard.type("Now it has text");
  await expect(tip.locator(".block-text")).toHaveText("Now it has text");
});
