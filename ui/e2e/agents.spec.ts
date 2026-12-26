// SPDX-License-Identifier: AGPL-3.0-or-later

// Agents in Settings, on the in-memory core: connecting one on this computer shows its token
// once, it's listed with what it may do, and it can be disconnected. The form to connect one
// shows only after its button, as adding an AI provider does.

import { expect, test } from "@playwright/test";

import { openApp, openSettings } from "./helpers";

test("an agent on this computer is connected, listed and disconnected", async ({ page }) => {
  await openApp(page);
  const sheet = await openSettings(page, "Agents");
  await expect(sheet.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
  await expect(sheet.getByText("Nothing yet.")).toBeVisible();

  await sheet.getByLabel("Let agents on this computer connect").check();
  await expect(sheet.getByText("http://127.0.0.1:47321/mcp", { exact: false })).toBeVisible();
  await expect(sheet.getByText("No agents connected yet.")).toBeVisible();
  const form = sheet.getByRole("form", { name: "Connect an agent" });
  await expect(form).toHaveCount(0);

  // Cancel closes the form and connects nothing.
  await sheet.getByRole("button", { name: "Connect an agent…" }).click();
  await expect(form).toBeVisible();
  await form.getByRole("button", { name: "Cancel" }).click();
  await expect(form).toHaveCount(0);
  await expect(sheet.getByText("No agents connected yet.")).toBeVisible();

  await sheet.getByRole("button", { name: "Connect an agent…" }).click();
  await sheet.getByLabel("Name").fill("Claude Code");
  await sheet.getByLabel("Read, add and edit pages").check();
  await sheet.getByLabel("Edit journal entries too").check();
  await sheet.getByRole("button", { name: "Connect", exact: true }).click();

  // The same reveal as a server token's: the token, the address, and configuration for any client.
  const made = page.getByRole("dialog", { name: "Token created" });
  await expect(made.getByTestId("token-value")).toHaveText(/^drusite_local_/);
  await expect(made.getByTestId("url-value")).toHaveText("http://127.0.0.1:47321/mcp");
  await expect(made.getByTestId("token-summary")).toHaveText("Claude Code · This computer · Read and edit (+ journal)");
  await expect(made.getByTestId("config-value")).toContainText('"type": "streamable-http"');
  await made.getByRole("button", { name: "Done" }).click();
  await expect(made).toHaveCount(0);
  await expect(form).toHaveCount(0);
  await expect(sheet.getByRole("button", { name: "Connect an agent…" })).toBeVisible();

  const list = sheet.getByRole("list", { name: "Agents on this computer" });
  await expect(list).toContainText("Claude Code");
  await expect(list).toContainText("Read and edit (+ journal)");
  await list.getByRole("button", { name: "Disconnect" }).click();
  await expect(list).toHaveCount(0);
  await expect(sheet.getByText("No agents connected yet.")).toBeVisible();
});

test("what an agent does through the server shows while Agents is open", async ({ page }) => {
  await page.clock.install();
  await openApp(page);
  const sheet = await openSettings(page, "Agents");
  await expect(sheet.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
  const changes = sheet.getByRole("group", { name: "What agents changed" });
  await expect(changes).toHaveCount(0);

  // An agent's call through the server reaches this device with no event of its own.
  await page.evaluate(() => {
    window.drusiteMemoryCore!.serverAgentCalls.push({
      id: "call-1",
      source: "server",
      agent: "Build bot",
      tool: "create_page",
      summary: "Created “Release notes”",
      at: Date.now(),
      undoneAt: null,
      pages: [],
    });
  });
  await page.clock.runFor(16_000);
  await expect(changes).toContainText("Created “Release notes”");
  await expect(changes).toContainText("Build bot");

  // One that can't be undone says why beside it, not on the page behind Settings.
  await changes.getByRole("button", { name: "Undo" }).click();
  const why = changes.getByRole("alert");
  await expect(why).toHaveText("No such agent call.");
  await expect(why).toBeInViewport();
});

test("what agents changed is a page at a time, newest first, searched and filtered (DRU-23)", async ({ page }) => {
  // Midday on 18 December 2026, whatever time the tests run: the newest call, a minute ago, is
  // under Today. Just after midnight it would fall on the day before.
  await page.clock.setFixedTime(new Date(2026, 11, 18, 12));
  await openApp(page);
  // 45 calls over the past days, by two agents, some undone.
  await page.evaluate(() => {
    const now = Date.now();
    for (let i = 0; i < 45; i++) {
      const at = now - i * 3 * 3_600_000 - 60_000;
      window.drusiteMemoryCore!.serverAgentCalls.push({
        id: `call-${String(i).padStart(2, "0")}`,
        source: "server",
        agent: i % 3 === 0 ? "Hermes" : "Claude Code",
        tool: "append_to_page",
        summary: `Added a block to “${i % 5 === 0 ? "Oracle Cloud" : `Note ${i}`}”`,
        at,
        undoneAt: i % 4 === 1 ? at + 1_000 : null,
        pages: [],
      });
    }
  });
  const sheet = await openSettings(page, "Agents");
  const changes = sheet.getByRole("group", { name: "What agents changed" });
  const rows = changes.getByRole("listitem");
  const pager = sheet.getByRole("navigation", { name: "Pages" });
  await expect(rows).toHaveCount(20);
  await expect(rows.first()).toContainText("Added a block to “Oracle Cloud”");
  await expect(changes.getByRole("heading", { name: "Today" })).toBeVisible();
  await expect(pager.getByText("Page 1")).toBeVisible();
  await expect(pager.getByRole("button", { name: "Newer" })).toBeDisabled();

  // Older pages, to the last, then back: every call once, newest first.
  await pager.getByRole("button", { name: "Older" }).click();
  await expect(pager.getByText("Page 2")).toBeVisible();
  await expect(rows.nth(1)).toContainText("Note 21");
  await pager.getByRole("button", { name: "Older" }).click();
  await expect(rows).toHaveCount(5);
  await expect(pager.getByRole("button", { name: "Older" })).toBeDisabled();
  await pager.getByRole("button", { name: "Newer" }).click();
  await expect(pager.getByText("Page 2")).toBeVisible();

  // A search starts from the first page again, and finds a page by its title.
  await sheet.getByRole("searchbox", { name: "Search what agents changed" }).fill("oracle");
  await expect(rows).toHaveCount(9);
  await expect(pager).toHaveCount(0);

  // An agent, and only what can still be undone.
  await sheet.getByRole("button", { name: "Agent", exact: true }).click();
  await page.getByRole("option", { name: "Hermes", exact: true }).click();
  await expect(rows).toHaveCount(3);
  await sheet.getByRole("button", { name: "Status", exact: true }).click();
  await page.getByRole("option", { name: "Undone", exact: true }).click();
  await expect(sheet.getByText("No changes match.")).toBeVisible();
  await sheet.getByRole("button", { name: "Clear filters" }).click();
  await expect(rows).toHaveCount(20);
  await expect(sheet.getByRole("searchbox", { name: "Search what agents changed" })).toHaveValue("");
});
