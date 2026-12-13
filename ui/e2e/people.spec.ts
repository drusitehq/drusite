// SPDX-License-Identifier: AGPL-3.0-or-later

// A people property offers the people who can open its database, as Notion's does: the
// workspace's members, or only those a private database is shared with (guests too), from the
// test core's server; nobody made up. Signed out, or offline before the list was fetched, it
// offers you and the people already in the database, and takes a typed email.

import { type Page, expect, test } from "@playwright/test";

import { openApp, wasm } from "./helpers";

const WS = "00000000-0000-7000-a000-000000000001";

async function signIn(page: Page): Promise<void> {
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "you@example.test",
      phase: "online",
      message: null,
      serverVersion: null,
    }),
  );
}

/** A task board with one card, opened on the card's page. */
async function boardWithCard(page: Page, title: string): Promise<void> {
  await page.getByRole("button", { name: "New task board" }).click();
  await expect(page.getByRole("tab", { name: "Board" })).toHaveAttribute("aria-selected", "true");
  await addCard(page, title);
}

async function addCard(page: Page, title: string): Promise<void> {
  const col = page.locator(".board-col", { has: page.locator(".board-col-head", { hasText: "Not started" }) });
  await col.getByRole("button", { name: "New", exact: true }).click();
  await expect(page.getByLabel("Page title")).toBeFocused();
  await page.keyboard.type(title);
}

function picker(page: Page) {
  return page.getByRole("dialog", { name: "Edit Assignee" });
}

async function openPicker(page: Page) {
  await page.getByRole("list", { name: "Properties" }).getByRole("button", { name: /^Assignee:/ }).click();
  await expect(picker(page)).toBeVisible();
}

/** The names offered, in order. */
function offered(page: Page) {
  return picker(page).getByRole("listbox").getByRole("option").locator(".people-name");
}

async function databaseId(page: Page): Promise<string> {
  return page.evaluate(async () => {
    const r = await window.drusiteMemoryCore!.handle({ type: "listPages" });
    return r.type === "pages" ? r.pages.find((p) => p.kind === "database")!.id : "";
  });
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await openApp(page);
});

test("signed in, the workspace's members are listed at once, you first, and only they can be picked", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate((ws) => {
    const server = window.drusiteMemoryCore!.server;
    server.addMember(ws, "sam@example.test", "editor");
    server.addMember(ws, "vi@example.test", "viewer");
  }, WS);
  await boardWithCard(page, "Mulch the roses");
  await openPicker(page);
  // Everyone, before anything is typed; viewers too.
  await expect(offered(page)).toHaveText([/^You \(you\)/, /^sam/, /^vi/]);
  await expect(picker(page)).toContainText("People with access");

  // Typing filters, by name or email.
  await picker(page).getByRole("combobox").fill("SAM@");
  await expect(offered(page)).toHaveText([/^sam/]);
  await page.keyboard.press("Enter");
  await expect(picker(page).getByRole("listitem")).toHaveText([/sam/]);
  // Picked, so no longer offered.
  await expect(offered(page)).toHaveText([/^You/, /^vi/]);

  // A name nobody has: nothing to add, and Enter adds nothing.
  await picker(page).getByRole("combobox").fill("Zed");
  await expect(picker(page)).toContainText("No one with access matches “Zed”.");
  await page.keyboard.press("Enter");
  await picker(page).getByRole("combobox").fill("zed@example.org");
  await expect(offered(page)).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(picker(page).getByRole("listitem")).toHaveCount(1);

  // A click picks too.
  await picker(page).getByRole("combobox").fill("");
  await offered(page).filter({ hasText: "You" }).click();
  await expect(picker(page).getByRole("listitem")).toHaveCount(2);
  await page.keyboard.press("Escape");
  await expect(page.locator(".row-props")).toContainText("sam");
  // The core holds them by email.
  const held = () =>
    page.evaluate(async () => {
      const core = window.drusiteMemoryCore!;
      const r = await core.handle({ type: "listPages" });
      const db = r.type === "pages" ? r.pages.find((p) => p.kind === "database")!.id : "";
      const v = await core.handle({ type: "queryView", database: db, view: null, clock: { now: "2026-12-10T12:00", utcOffset: 0 } });
      if (v.type !== "view") return [];
      const cells = v.result.groups.flatMap((g) => g.rows).flatMap((x) => x.cells);
      return cells.flatMap((c) => (c.value?.type === "people" ? c.value.value.map((p) => p.id) : []));
    });
  await expect.poll(held).toEqual(["sam@example.test", "you@example.test"]);
});

test("a table's people cell offers the same list", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate((ws) => window.drusiteMemoryCore!.server.addMember(ws, "sam@example.test", "editor"), WS);
  await boardWithCard(page, "Net the currants");
  await page.locator(".breadcrumb .crumb").first().click();
  await page.getByRole("tab", { name: "All tasks" }).click();
  await page.locator(".database").getByRole("button", { name: /^Assignee:/ }).click();
  await expect(offered(page)).toHaveText([/^You \(you\)/, /^sam/]);
  await offered(page).filter({ hasText: "sam" }).click();
  await page.keyboard.press("Escape");
  await expect(page.locator(".database").getByRole("button", { name: /^Assignee:/ })).toContainText("sam");
});

test("a private database offers only the people it's shared with, guests marked", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate((ws) => window.drusiteMemoryCore!.server.addMember(ws, "sam@example.test", "editor"), WS);
  await boardWithCard(page, "Prune the pear");
  const db = await databaseId(page);
  await page.evaluate(
    ([ws, db]) => {
      const server = window.drusiteMemoryCore!.server;
      server.call(ws!, "POST", `ws/pages/${db}/move`, { to: "private" });
      server.call(ws!, "POST", "ws/invites", { emails: ["kai@other.test"], role: "viewer", page: db });
    },
    [WS, db],
  );
  await openPicker(page);
  // Sam is a member, but not of this database.
  await expect(offered(page)).toHaveText([/^You \(you\)/, /^kai · Guest/]);
});

test("offline, the list fetched before still shows", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate((ws) => window.drusiteMemoryCore!.server.addMember(ws, "sam@example.test", "editor"), WS);
  await boardWithCard(page, "Feed the hens");
  await openPicker(page);
  await expect(offered(page)).toHaveText([/^You/, /^sam/]);
  await page.keyboard.press("Escape");

  // The server can't be reached now.
  await page.evaluate(() => {
    const core = window.drusiteMemoryCore!;
    core.server.call = () => {
      throw { code: "network", message: "Can't reach the server." };
    };
    core.setAccount({ server: "https://notes.example.test/", email: "you@example.test", phase: "offline", message: null, serverVersion: null });
  });
  await openPicker(page);
  await expect(offered(page)).toHaveText([/^You/, /^sam/]);
  await picker(page).getByRole("combobox").fill("someone@example.org");
  await expect(offered(page)).toHaveCount(0);
});

test("signed out, it offers the people already in the database and takes an email", async ({ page }) => {
  await boardWithCard(page, "Turn the compost");
  await openPicker(page);
  await expect(offered(page)).toHaveCount(0);
  await expect(picker(page)).toContainText("No one yet. Type an email to add someone.");
  await expect(picker(page).getByRole("combobox")).toHaveAttribute("placeholder", "Search, or type an email…");

  // A name isn't a person; an email is.
  await picker(page).getByRole("combobox").fill("Ada");
  await expect(picker(page)).toContainText("No one matches. Type an email to add someone.");
  await page.keyboard.press("Enter");
  await expect(picker(page).getByRole("listitem")).toHaveCount(0);
  await picker(page).getByRole("combobox").fill("Ada <ada@example.org>");
  await expect(offered(page)).toHaveText([/Add ada@example.org/]);
  await page.keyboard.press("Enter");
  await expect(picker(page).getByRole("listitem")).toHaveText([/Ada\s*ada@example.org/]);
  await page.keyboard.press("Escape");

  // Another card: Ada is offered, being in the database.
  await page.locator(".breadcrumb .crumb").first().click();
  await addCard(page, "Rake the leaves");
  await openPicker(page);
  await expect(offered(page)).toHaveText([/^Ada/]);
});

test("on a phone, the picker is a sheet with rows a thumb can hit", async ({ page }) => {
  test.skip(wasm(), "it signs in to the in-memory core's server");
  await signIn(page);
  await page.evaluate((ws) => window.drusiteMemoryCore!.server.addMember(ws, "sam@example.test", "editor"), WS);
  await boardWithCard(page, "Sweep the path");
  await page.setViewportSize({ width: 390, height: 844 });
  await openPicker(page);
  await expect(picker(page)).toHaveClass(/db-sheet/);
  await expect(offered(page)).toHaveText([/^You/, /^sam/]);
  for (const row of await picker(page).getByRole("option").all()) expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(44);
  expect(await picker(page).getByRole("combobox").evaluate((el) => getComputedStyle(el).fontSize)).toBe("16px");
});
