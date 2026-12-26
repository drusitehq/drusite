// SPDX-License-Identifier: AGPL-3.0-or-later

// Settings → Agents → Tokens, against the in-memory core's stand-in for the server: a token is
// created and shown once with each part copyable on its own (the token, the server's address, and
// MCP configuration for any client), listed as a short card, its permissions edited in a dialog,
// rotated (a new secret for the same entry), and revoked. The dialogs keep the focus, close on
// Escape, and fit a phone's width. The server's own checks (the old secret refused at once) are in
// crates/drusite-server/tests/mcp.rs and e2ee.rs.

import { type Locator, type Page, expect, test } from "@playwright/test";

import { openApp, openSettings } from "./helpers";

declare global {
  interface Window {
    /** What the page put on the clipboard, newest last. */
    copied?: string[];
  }
}

const URL = "https://notes.example.test/mcp";

/** Records what's copied, the same in every browser (WebKit doesn't let a test read it back). */
async function catchCopies(page: Page) {
  await page.addInitScript(() => {
    window.copied = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: (text: string) => (window.copied!.push(text), Promise.resolve()) },
    });
  });
}

const lastCopy = (page: Page) => page.evaluate(() => window.copied!.at(-1));

async function signedInAgents(page: Page) {
  await catchCopies(page);
  await openApp(page);
  await page.evaluate(() =>
    window.drusiteMemoryCore!.setAccount({
      server: "https://notes.example.test/",
      email: "ada@example.test",
      phase: "online",
      message: null,
      serverVersion: "1.2.1",
    }),
  );
  // On a phone the sidebar, with the account menu, is behind the Pages tab.
  if ((page.viewportSize()?.width ?? 1280) < 700) await page.getByRole("button", { name: "Pages", exact: true }).last().click();
  return openSettings(page, "Agents");
}

async function createToken(page: Page, sheet: Locator, name: string): Promise<Locator> {
  await sheet.getByRole("button", { name: "Create token" }).click();
  const form = page.getByRole("dialog", { name: "Create token" });
  await form.getByLabel("Name").fill(name);
  await form.getByLabel("Read and edit, up to your own role").check();
  await form.getByLabel("Edit journal entries").check();
  await form.getByRole("button", { name: "Create token" }).click();
  await expect(form).toHaveCount(0);
  return page.getByRole("dialog", { name: "Token created" });
}

test("a token is created and shown once, each part with its own Copy", async ({ page }) => {
  const sheet = await signedInAgents(page);
  await expect(sheet.getByTestId("server-mcp")).toHaveText(URL);
  await expect(sheet.getByText("No tokens yet.")).toBeVisible();

  const reveal = await createToken(page, sheet, "Hermes");
  await expect(reveal.getByText("Copy this token now.")).toBeVisible();
  await expect(reveal.getByText("shown only once", { exact: false })).toBeVisible();
  await expect(reveal.getByTestId("token-summary")).toHaveText(/^Hermes · .+ · Read and edit \(\+ journal\) · Expires \w+/);

  const token = (await reveal.getByTestId("token-value").textContent())!;
  expect(token).toMatch(/^dra_[\w-]{43}$/);
  await reveal.getByRole("button", { name: "Copy token" }).click();
  expect(await lastCopy(page)).toBe(token);
  await expect(reveal.getByTestId("copy-token")).toHaveText("Copied");

  await expect(reveal.getByTestId("url-value")).toHaveText(URL);
  await reveal.getByRole("button", { name: "Copy address" }).click();
  expect(await lastCopy(page)).toBe(URL);

  // The standard MCP JSON comes first, and is what's copied by default.
  await expect(reveal.getByRole("tab", { name: "MCP JSON" })).toHaveAttribute("aria-selected", "true");
  await reveal.getByRole("button", { name: "Copy JSON" }).click();
  expect(JSON.parse((await lastCopy(page))!)).toEqual({
    mcpServers: { drusite: { type: "streamable-http", url: URL, headers: { Authorization: `Bearer ${token}` } } },
  });
  await reveal.getByRole("tab", { name: "Claude Code" }).click();
  await reveal.getByRole("button", { name: "Copy command" }).click();
  expect(await lastCopy(page)).toBe(`claude mcp add --transport http drusite "${URL}" --header "Authorization: Bearer ${token}"`);
  // Arrow keys move between the formats.
  await reveal.getByRole("tab", { name: "Claude Code" }).press("ArrowRight");
  await expect(reveal.getByRole("tab", { name: "YAML" })).toBeFocused();
  await reveal.getByRole("button", { name: "Copy YAML" }).click();
  expect(await lastCopy(page)).toBe(`mcp_servers:\n  drusite:\n    url: "${URL}"\n    headers:\n      Authorization: "Bearer ${token}"`);

  await reveal.getByRole("button", { name: "Done" }).click();
  await expect(reveal).toHaveCount(0);

  // Listed as a short card: never the token again, only its last 4 characters.
  const card = sheet.getByTestId("server-agent");
  await expect(card).toHaveCount(1);
  await expect(card).toContainText("Hermes");
  await expect(card.getByText("Active")).toBeVisible();
  await expect(card.getByTestId("token-line")).toContainText(`Read and edit (+ journal) · `);
  await expect(card.getByTestId("token-line")).toContainText(`••••${token.slice(-4)}`);
  await expect(card).toContainText("Never used");
  await expect(card).not.toContainText(token);
  // The permissions aren't spread out on the card: they're in Edit permissions.
  await expect(card.getByRole("radio")).toHaveCount(0);
  await expect(card.getByRole("checkbox")).toHaveCount(0);
});

test("a token devices give no new keys to says so, until it's rotated", async ({ page }) => {
  const sheet = await signedInAgents(page);
  const reveal = await createToken(page, sheet, "Old bot");
  await reveal.getByRole("button", { name: "Done" }).click();
  await expect(sheet.getByTestId("token-old")).toHaveCount(0);
  await page.evaluate(() => (window.drusiteMemoryCore!.server.agentTokens[0]!.unsigned = true));
  // Another made: the list is read again.
  await (await createToken(page, sheet, "New bot")).getByRole("button", { name: "Done" }).click();
  await expect(sheet.getByTestId("token-old")).toHaveCount(1);
  const old = sheet.getByTestId("server-agent").filter({ hasText: "Old bot" });
  await expect(old.getByTestId("token-old")).toContainText("Rotate it to keep it working.");
  await old.getByRole("button", { name: "Rotate" }).click();
  await page.getByRole("dialog", { name: /Rotate the token/ }).getByRole("button", { name: "Rotate token" }).click();
  await page.getByRole("dialog", { name: "New token for Old bot" }).getByRole("button", { name: "Done" }).click();
  await expect(sheet.getByTestId("token-old")).toHaveCount(0);
});

test("a token's permissions are edited, it's rotated, then revoked", async ({ page }) => {
  const sheet = await signedInAgents(page);
  const reveal = await createToken(page, sheet, "Research bot");
  const first = (await reveal.getByTestId("token-value").textContent())!;
  await reveal.getByRole("button", { name: "Done" }).click();
  const card = sheet.getByTestId("server-agent");

  await card.getByRole("button", { name: "Edit permissions" }).click();
  const edit = page.getByRole("dialog", { name: "Edit permissions" });
  await expect(edit.getByLabel("Edit journal entries")).toBeChecked();
  await edit.getByLabel("Read only").check();
  await expect(edit.getByLabel("Edit journal entries")).toHaveCount(0);
  await edit.getByRole("button", { name: "Save" }).click();
  await expect(edit).toHaveCount(0);
  await expect(card.getByTestId("token-line")).toHaveText(/^Read only · /);

  const before = await page.evaluate(() => window.drusiteMemoryCore!.server.agentTokens.map((t) => t.id));
  await card.getByRole("button", { name: "Rotate" }).click();
  const confirm = page.getByRole("dialog", { name: "Rotate the token for Research bot?" });
  await expect(confirm).toContainText("The old one stops working at once");
  await confirm.getByRole("button", { name: "Rotate token" }).click();
  const fresh = page.getByRole("dialog", { name: "New token for Research bot" });
  const second = (await fresh.getByTestId("token-value").textContent())!;
  expect(second).toMatch(/^dra_[\w-]{43}$/);
  expect(second).not.toBe(first);
  await expect(fresh.getByTestId("token-summary")).toContainText("Research bot · ");
  await expect(fresh.getByTestId("token-summary")).toContainText("Read only");
  await fresh.getByRole("button", { name: "Copy token" }).click();
  expect(await lastCopy(page)).toBe(second);
  await fresh.getByRole("button", { name: "Done" }).click();

  // The same entry, with its name and permissions, and only the new secret works.
  const after = await page.evaluate(() => {
    const s = window.drusiteMemoryCore!.server;
    return s.agentTokens.map((t) => ({ id: t.id, name: t.name, write: t.access.write, hash: s.tokenHashes.get(t.id) }));
  });
  expect(after).toHaveLength(1);
  expect(after[0]!.id).not.toBe(before[0]);
  expect(after[0]).toMatchObject({ name: "Research bot", write: false, hash: `hash-of-${second}` });
  await expect(card).toHaveCount(1);
  await expect(card.getByTestId("token-line")).toContainText(`••••${second.slice(-4)}`);

  await card.getByRole("button", { name: "Revoke" }).click();
  await page.getByRole("dialog", { name: "Revoke Research bot?" }).getByRole("button", { name: "Revoke" }).click();
  await expect(card).toHaveCount(0);
  await expect(sheet.getByText("No tokens yet.")).toBeVisible();
});

test("the reveal keeps the focus, closes on Escape, and fits a phone", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 740 });
  const sheet = await signedInAgents(page);
  const reveal = await createToken(page, sheet, "A name long enough to wrap onto a second line on a phone");

  // Nothing runs off the side: the dialog, its fields and its buttons all fit.
  const box = await reveal.evaluate((d) => {
    const r = d.getBoundingClientRect();
    const out = [...d.querySelectorAll<HTMLElement>("button, code, pre, p")].filter((el) => {
      // A code block's long line scrolls inside its own box, as code does.
      if (el.parentElement?.closest("pre")) return false;
      const b = el.getBoundingClientRect();
      return b.width > 0 && (b.left < r.left - 0.5 || b.right > r.right + 0.5);
    });
    return { left: r.left, right: r.right, scroll: d.scrollWidth - d.clientWidth, out: out.map((el) => el.outerHTML.slice(0, 80)) };
  });
  expect(box.left).toBeGreaterThanOrEqual(0);
  expect(box.right).toBeLessThanOrEqual(360);
  expect(box.scroll).toBeLessThanOrEqual(0);
  expect(box.out).toEqual([]);
  await expect(reveal.getByRole("button", { name: "Done" })).toBeInViewport();

  // Tab goes round inside the dialog, never to the page behind.
  for (let i = 0; i < 14; i++) {
    await page.keyboard.press("Tab");
    expect(await reveal.evaluate((d) => d.contains(document.activeElement))).toBe(true);
  }
  await page.keyboard.press("Shift+Tab");
  expect(await reveal.evaluate((d) => d.contains(document.activeElement))).toBe(true);

  await page.keyboard.press("Escape");
  await expect(reveal).toHaveCount(0);
  // Escape closed only the reveal: Settings is still open, with the new card.
  await expect(sheet.getByTestId("server-agent")).toHaveCount(1);
});

test("agents are only tokens and this computer: no agent devices", async ({ page }) => {
  const sheet = await signedInAgents(page);
  await expect(sheet.getByRole("heading", { name: "Tokens" })).toBeVisible();
  await expect(sheet.getByText(/agent device/i)).toHaveCount(0);
  await expect(sheet.getByRole("button", { name: /agent device/i })).toHaveCount(0);
});
