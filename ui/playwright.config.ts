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
    baseURL: `http://localhost:${PORT}`,
    trace: "retain-on-failure",
  },
  projects: [
    { name: "webkit", use: { ...devices["Desktop Safari"] } },
    { name: "chromium", use: { ...devices["Desktop Chrome"] } },
  ],
  webServer: {
    command: process.env.DRUSITE_E2E_DEV
      ? `npx vite --port ${PORT} --strictPort`
      : `VITE_DRUSITE_TEST=1 npx vite build --outDir dist-e2e --emptyOutDir && npx vite preview --outDir dist-e2e --port ${PORT} --strictPort`,
    url: `http://localhost:${PORT}`,
    reuseExistingServer: false,
    timeout: 120_000,
  },
});
