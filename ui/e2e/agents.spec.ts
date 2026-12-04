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
  const changes = sheet.getByRole("list", { name: "What agents changed" });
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
});
