// SPDX-License-Identifier: AGPL-3.0-or-later

// AI in Settings and the model menu in Ask, on the in-memory core: providers in the account and
// on this device, their models, defaults per feature, and choosing a model per chat. Nothing here
// reaches a real provider; the in-memory core lists the same made-up models for any provider.

import { expect, test } from "@playwright/test";

import { choose, openApp, openSettings } from "./helpers";

test("a provider is added with its models, and Ask can switch to them", async ({ page }) => {
  await openApp(page);
  const sheet = await openSettings(page, "AI");
  await expect(sheet.getByRole("heading", { name: "AI", exact: true })).toBeVisible();

  // The server's own models are listed as the server's.
  const server = sheet.getByRole("group", { name: "Your server" });
  await expect(server).toContainText("This server");
  await expect(server).toContainText("Set in the server's config");
  await expect(sheet.getByTestId("ai-server-models-ask")).toHaveText("Memory, Memory transcription");

  // A mistyped address is caught as it's typed, with the fix one click away.
  await sheet.getByRole("button", { name: "Add a provider…" }).click();
  const form = sheet.getByRole("form", { name: "Add a provider" });
  await expect(form.getByLabel("In your account: every device, key kept on your server")).toBeChecked();
  await form.getByLabel("Name").fill("My gateway");
  await form.getByLabel("Address", { exact: true }).fill("https//ai.example.com/v1");
  await expect(form).toContainText("The address is missing a colon after https. Did you mean https://ai.example.com/v1?");
  await expect(form.getByRole("button", { name: "Save" })).toBeDisabled();
  await form.getByRole("button", { name: "Use https://ai.example.com/v1" }).click();
  await expect(form.getByLabel("Address", { exact: true })).toHaveValue("https://ai.example.com/v1");
  await form.getByLabel("API key (if it needs one)").fill("sk-gate-4321");
  await form.getByRole("button", { name: "Save" }).click();
  await expect(form).toHaveCount(0);

  // Saved: its key shown only by its end, its models listed, the useful ones shown in Ask.
  const list = sheet.getByRole("list", { name: "AI providers" });
  await expect(list).toContainText("My gateway");
  await expect(list).toContainText("Account");
  await expect(list).toContainText("Key ending 4321");
  await expect(list).not.toContainText("sk-gate");
  await expect(sheet.getByRole("list", { name: "Test connection: My gateway" })).toContainText("It offers 5 models");
  const models = sheet.getByRole("list", { name: "Models of My gateway" });
  await expect(models.getByRole("checkbox", { name: /Large model/ })).toBeChecked();
  await expect(models.getByRole("checkbox", { name: /whisper-1/ })).toBeChecked();
  await expect(models.getByRole("checkbox", { name: /text-embedding-small/ })).not.toBeChecked();
  // One more, by hand.
  await sheet.getByRole("button", { name: "Add a model by ID" }).click();
  const add = sheet.getByRole("form", { name: "Add a model by ID" });
  await add.getByLabel("Model ID").fill("hand-made-1");
  await add.getByRole("button", { name: "Add" }).click();
  await expect(models.getByRole("checkbox", { name: /hand-made-1/ })).toBeChecked();
  await expect(models).toContainText("added by hand");
  await expect(list).toContainText("4 models shown");

  // Defaults per feature, from every model there is.
  await sheet.getByRole("button", { name: "Chat: Memory" }).click();
  const menu = page.getByRole("listbox", { name: "Chat" });
  await expect(menu.getByRole("group", { name: "This server, Server" })).toBeVisible();
  await expect(menu.getByRole("group", { name: "My gateway, Account" })).toContainText("Large model");
  await menu.getByRole("option", { name: "Large model" }).click();
  await expect(sheet.getByRole("button", { name: "Chat: Large model" })).toBeVisible();
  await expect(sheet.getByRole("button", { name: "Transcription: Memory transcription" })).toBeVisible();

  // Ask starts with the default, and switches per chat.
  await sheet.getByRole("button", { name: "Close" }).click();
  await page.keyboard.press("ControlOrMeta+j");
  const panel = page.getByRole("region", { name: "Ask your notes" });
  await panel.getByRole("button", { name: "Model: Large model" }).click();
  await page.getByRole("listbox", { name: "Model" }).getByRole("option", { name: "Small model" }).click();
  await panel.getByLabel("Question").fill("anything?");
  await panel.getByLabel("Question").press("Enter");
  await expect(panel.locator(".ask-answer-model")).toHaveText("Small model");
  await expect(panel.getByRole("button", { name: "Model: Small model" })).toBeVisible();

  // The model goes away: the next answer says so, and uses the default.
  const again = await openSettings(page, "AI");
  await again.getByRole("button", { name: "4 models shown" }).click();
  await again.getByRole("list", { name: "Models of My gateway" }).getByRole("checkbox", { name: /Small model/ }).uncheck();
  await again.getByRole("button", { name: "Close" }).click();
  await panel.getByLabel("Question").fill("and now?");
  await panel.getByLabel("Question").press("Enter");
  await expect(panel.locator(".ask-notice")).toHaveText("Small model isn't available any more, so this answer uses Large model.");
  await expect(panel.locator(".ask-answer-model").last()).toHaveText("Large model");
});

test("a provider can stay on this device, and features fall back to the server", async ({ page }) => {
  await openApp(page);
  const sheet = await openSettings(page, "AI");
  await sheet.getByRole("button", { name: "Add a provider…" }).click();
  const form = sheet.getByRole("form", { name: "Add a provider" });
  await form.getByLabel("On this device only").check();
  await choose(page, form.getByLabel("Provider"), "Anthropic");
  await expect(form.getByLabel("Address (optional)")).toHaveAttribute("placeholder", "https://api.anthropic.com/v1");
  await form.getByLabel("API key", { exact: true }).fill("sk-ant-9876");
  await form.getByRole("button", { name: "Save" }).click();
  const list = sheet.getByRole("list", { name: "AI providers" });
  await expect(list).toContainText("Anthropic");
  await expect(list).toContainText("This device");
  // A plain-http address over the internet is warned about, not refused.
  await list.locator("li", { hasText: "Anthropic" }).getByRole("button", { name: "Edit" }).click();
  const change = sheet.getByRole("form", { name: "Change provider" });
  await expect(change.getByLabel("API key", { exact: true })).toHaveAttribute("placeholder", "Saved (…9876); type to replace");
  await change.getByLabel("Address (optional)").fill("http://api.example.com/v1");
  await expect(change).toContainText("Your key will be sent unencrypted.");
  await change.getByRole("button", { name: "Cancel" }).click();
  // Removed, it's gone, and the defaults are the server's.
  await list.locator("li", { hasText: "Anthropic" }).getByRole("button", { name: "Remove" }).click();
  await expect(sheet.getByRole("list", { name: "AI providers" })).toHaveCount(0);
  await expect(sheet.getByRole("button", { name: "Chat: Memory" })).toBeVisible();
  await expect(sheet.getByTestId("ai-server-embeddings")).toHaveText("Off: this server has no embedding model, so search matches words only.");
});

test("on a phone, a provider is a card with its buttons under its details", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openApp(page);
  await page.getByRole("button", { name: "Pages", exact: true }).last().click();
  const sheet = await openSettings(page, "AI");
  await sheet.getByRole("button", { name: "Add a provider…" }).click();
  const form = sheet.getByRole("form", { name: "Add a provider" });
  await form.getByLabel("On this device only").check();
  await form.getByLabel("Name").fill("Test server");
  // A phone's keyboard doesn't capitalise the address ("Http://…").
  await expect(form.getByLabel("Address", { exact: true })).toHaveAttribute("autocapitalize", "off");
  await form.getByLabel("Address", { exact: true }).fill("http://127.0.0.1:8765/v1");
  await form.getByRole("button", { name: "Save" }).click();
  // A card: its name, what and where, then its buttons under all of that, none cut off.
  const card = sheet.getByRole("list", { name: "AI providers" }).locator("li", { hasText: "Test server" });
  const summary = await card.locator(".ai-card-summary").boundingBox();
  const buttons = await card.locator(".ai-card-actions").boundingBox();
  const box = await card.boundingBox();
  expect(summary!.width).toBeGreaterThan(200);
  expect(buttons!.y).toBeGreaterThanOrEqual(summary!.y + summary!.height);
  for (const b of await card.locator(".ai-card-actions .btn").all()) {
    const r = (await b.boundingBox())!;
    expect(r.x + r.width).toBeLessThanOrEqual(box!.x + box!.width);
  }
});
