// SPDX-License-Identifier: AGPL-3.0-or-later

// Settings → Security against the in-memory core: setting up, the recovery key shown once and
// checked, a new recovery key, and the word check. (The cryptography and the server are tested
// for real in crates/drusite-server/tests/e2ee.rs.)

import { flushSync, mount, unmount } from "svelte";
import { beforeEach, expect, it } from "vitest";

import { CoreClient } from "../../core/client";
import { MemoryCore } from "../../core/memory";
import { TEST_WORDS } from "../../core/memory-e2ee";
import type { AccountStatus } from "../../core/types";
import Security from "./Security.svelte";

beforeEach(() => localStorage.clear());

const settle = () => new Promise((r) => setTimeout(r, 0)).then(() => flushSync());
async function until(check: () => boolean, what: string) {
  for (let i = 0; i < 200; i++) {
    if (check()) return;
    await settle();
  }
  throw new Error(`timed out waiting for ${what}`);
}

const online: AccountStatus = {
  server: "https://notes.example.com",
  email: "sam@example.com",
  phase: "online",
  message: null,
  serverVersion: "1.0.0",
};

function open(account: AccountStatus = online) {
  const memory = new MemoryCore();
  memory.setAccount(account);
  const client = new CoreClient(memory.transport);
  const target = document.createElement("div");
  document.body.append(target);
  const view = mount(Security, { target, props: { client, account } });
  const text = () => target.textContent ?? "";
  const button = (label: string) =>
    [...target.querySelectorAll("button")].find((b) => b.textContent?.trim() === label) as HTMLButtonElement | undefined;
  const type = (sel: string, value: string) => {
    const el = target.querySelector<HTMLInputElement | HTMLTextAreaElement>(sel)!;
    el.value = value;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    flushSync();
  };
  return { memory, target, text, button, type, close: () => unmount(view) };
}

it("asks you to sign in first", () => {
  const s = open({ ...online, server: null, phase: "signedOut" });
  expect(s.text()).toContain("needs a Drusite server");
  s.close();
});

it("sets up, shows the words once, and checks three of them", async () => {
  const s = open();
  await until(() => !!s.button("Set up encryption"), "the setup button");
  s.button("Set up encryption")!.click();
  await until(() => !!s.target.querySelector("[data-testid=recovery-words]"), "the words");
  const shown = [...s.target.querySelectorAll(".recovery-words li")].map((li) => li.textContent?.replace(/^\d+/, ""));
  expect(shown).toEqual(TEST_WORDS);

  s.button("I've saved it")!.click();
  flushSync();
  const check = s.button("Check")!;
  expect(check.disabled).toBe(true);
  s.type("#recovery-check-3", TEST_WORDS[2]!);
  s.type("#recovery-check-11", TEST_WORDS[10]!.toUpperCase());
  s.type("#recovery-check-20", "wrong");
  expect(check.disabled).toBe(true);
  s.type("#recovery-check-20", ` ${TEST_WORDS[19]} `);
  expect(check.disabled).toBe(false);
  check.click();
  await until(() => s.text().includes("Devices with your keys"), "the keys");
  expect(s.text()).toContain("This test (this device)");
  expect(s.text()).toContain("Opens your encrypted workspaces if every device is lost.");
  expect(s.target.querySelector(".safety-code")?.textContent).toMatch(/^(\d{5} ){5}\d{5}$/);
  s.close();
});

it("says the recovery key wasn't checked when it's skipped, until a new one is", async () => {
  const s = open();
  await until(() => !!s.button("Set up encryption"), "the setup button");
  s.button("Set up encryption")!.click();
  await until(() => !!s.button("I've saved it"), "the words");
  s.button("I've saved it")!.click();
  flushSync();
  s.button("Skip")!.click();
  await until(() => s.text().includes("Recovery key not checked"), "the warning");

  s.button("Make a new recovery key")!.click();
  flushSync();
  s.button("Make a new one")!.click();
  await until(() => !!s.target.querySelector("[data-testid=recovery-words]"), "the new words");
  const first = s.target.querySelector(".recovery-words li")?.textContent?.replace(/^\d+/, "");
  expect(first).toBe(TEST_WORDS[23]);
  s.close();
});
