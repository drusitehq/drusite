// SPDX-License-Identifier: AGPL-3.0-or-later

// Browser tests: the UI in a real browser engine, on the in-memory core, driven by real mouse and
// keyboard input. WebKit is the engine the Mac app runs in; Chromium is the one on Windows.
//
// They run on a production build, as the apps ship: Svelte's development build differs in ways a
// person can see (a closing popover once removed the page's text in the apps, and only there).
// `DRUSITE_E2E_DEV=1` runs them on the dev server instead, for a quicker loop while writing one.

import { defineConfig, devices } from "@playwright/test";

// The UI's types leave out Node's (its code runs in a browser); this is the one Node global used here.
declare const process: { env: Record<string, string | undefined> };

// An address, not `localhost`: that name can resolve to IPv6 or IPv4, and the server listens on
// one. A WebKit run in CI once waited out a whole test on the page's first request, with no
// answer at all, while hundreds of others were answered in milliseconds. It has happened with the
// address too, so `loadApp` (e2e/helpers.ts) asks again when that request goes unanswered.
const PORT = 5199;
const ci = !!process.env.CI;

export default defineConfig({
  testDir: "e2e",
  // The browser version's own specs need the WebAssembly core (playwright.web.config.ts).
  testIgnore: ["web/**"],
  fullyParallel: true,
  forbidOnly: ci,
  retries: 0,
  reporter: ci ? [["list"], ["github"]] : "list",
  use: {
    baseURL: `http://127.0.0.1:${PORT}`,
    trace: "retain-on-failure",
  },
  projects: [
    { name: "webkit", use: { ...devices["Desktop Safari"] } },
    { name: "chromium", use: { ...devices["Desktop Chrome"] } },
  ],
  webServer: {
    command: process.env.DRUSITE_E2E_DEV
      ? `npx vite --host 127.0.0.1 --port ${PORT} --strictPort`
      : `VITE_DRUSITE_TEST=1 npx vite build --outDir dist-e2e --emptyOutDir && npx vite preview --outDir dist-e2e --host 127.0.0.1 --port ${PORT} --strictPort`,
    url: `http://127.0.0.1:${PORT}`,
    reuseExistingServer: false,
    timeout: 120_000,
  },
});
