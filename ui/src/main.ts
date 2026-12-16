// SPDX-License-Identifier: AGPL-3.0-or-later

import { mount } from "svelte";

import "prosemirror-view/style/prosemirror.css";

import "./styles/index.css";
import { CoreClient, type Transport } from "./core/client";
import { applyTheme, watchSystemTheme } from "./core/theme";
import { applyRemembered as applyFonts } from "./core/fonts";
import { watchSystemInsets } from "./core/insets";
import { early } from "./lib/i18n/i18n";
import { loadLanguage } from "./lib/i18n/load";
import { watchTimeZone } from "./core/time";
import { hintEverywhere } from "./lib/ui/hint";
import { AFTER_MOUNT_MS, splashDone } from "./splash/splash";

// Before the first paint, so a dark-mode user never sees a white flash, and text starts in the
// fonts this device last knew the account to have.
applyTheme();
watchSystemTheme();
applyFonts();
// And clear of the system's bars from the first frame (Android passes them in: core/insets.ts).
watchSystemInsets();
// Times follow the device's zone as it moves, unless one was chosen (core/time).
watchTimeZone();
// Every button that's only an icon says what it does under the pointer, as in Notion.
hintEverywhere();

/**
 * The transport for wherever the UI is running: Tauri's IPC in the app; in a browser, the core as
 * WebAssembly (the web build, `vite build --mode web`), or the in-memory core for the UI's own
 * tests and `npm run dev`.
 */
async function transport(): Promise<Transport> {
  if ("__TAURI_INTERNALS__" in window) return (await import("./core/tauri")).tauriTransport;
  if (import.meta.env.MODE === "web" || import.meta.env.VITE_DRUSITE_CORE === "wasm") {
    const { webCore } = await import("./core/web/transport");
    const core = webCore();
    if (import.meta.env.PROD && "serviceWorker" in navigator) void navigator.serviceWorker.register("/sw.js");
    await core.ready;
    // The browser tests (`e2e/`) compare what the page shows with what the core holds.
    if (import.meta.env.VITE_DRUSITE_TEST) {
      const { testCore } = await import("./core/web/testing");
      const t = testCore(core.transport, core.wasmMemory);
      (window as { drusiteWebCore?: unknown }).drusiteWebCore = t.core;
      return t.transport;
    }
    return core.transport;
  }
  const { MemoryCore } = await import("./core/memory");
  // The UI's tests may start a new store on an empty page instead of the Welcome page.
  const core = new MemoryCore((window as { drusiteFirstStart?: import("./core/memory").FirstStart }).drusiteFirstStart);
  // The browser tests (`e2e/`) compare what the page shows with what the core holds, and can
  // stand in for the apps' native recorder. They run on a production build with
  // VITE_DRUSITE_TEST set (playwright.config.ts), as the apps do.
  if (import.meta.env.DEV || import.meta.env.VITE_DRUSITE_TEST) {
    const w = window as { drusiteMemoryCore?: unknown; drusiteFakeRecorder?: Transport["recorder"] };
    w.drusiteMemoryCore = core;
    if (w.drusiteFakeRecorder) return { ...core.transport, recorder: w.drusiteFakeRecorder };
  }
  return core.transport;
}

const target = document.getElementById("app");
if (target) {
  // The language's words before anything is drawn (lib/i18n): `t` is synchronous. The app's code
  // has run by now (it's one chunk, which this file imports), so nothing may be translated as a
  // module loads: a constant's labels are made when they're used (`early` lists any that aren't,
  // and the browser tests check it's empty).
  const [t] = await Promise.all([transport(), loadLanguage()]);
  if (import.meta.env.DEV || import.meta.env.VITE_DRUSITE_TEST) (window as { drusiteEarlyWords?: Set<string> }).drusiteEarlyWords = early;
  const { default: App } = await import("./App.svelte");
  const client = new CoreClient(t);
  mount(App, { target, props: { client } });
  // The app takes the splash away once its first screen is up (App.svelte); this is in case it
  // never says so.
  setTimeout(splashDone, AFTER_MOUNT_MS);
}
