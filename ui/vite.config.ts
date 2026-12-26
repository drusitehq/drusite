// SPDX-License-Identifier: AGPL-3.0-or-later

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { svelte } from "@sveltejs/vite-plugin-svelte";
import type { Plugin } from "vite";
import { defineConfig } from "vitest/config";

/** The app's version, from the workspace's Cargo.toml, for Settings to show. */
function appVersion(): string {
  const toml = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8");
  const found = /\[workspace\.package\][^[]*?\nversion\s*=\s*"([^"]+)"/.exec(toml);
  if (!found) throw new Error("no [workspace.package] version in Cargo.toml");
  return found[1]!;
}

/**
 * The web build's service worker, written last so it lists every file the build made: it keeps
 * them, so the app opens with no network. See src/core/web/sw.js for what it does with them.
 */
function serviceWorker(): Plugin {
  return {
    name: "drusite-service-worker",
    apply: "build",
    generateBundle(_options, bundle) {
      const files = Object.keys(bundle)
        .filter((f) => !f.endsWith(".map") && f !== "index.html")
        .map((f) => `/${f}`);
      const source = readFileSync(new URL("./src/core/web/sw.js", import.meta.url), "utf8");
      this.emitFile({
        type: "asset",
        fileName: "sw.js",
        source: source
          .replace("self.__FILES__", JSON.stringify(["/", ...files]))
          .replace("self.__VERSION__", JSON.stringify(`${appVersion()}-${hash(files.join(","))}`)),
      });
    },
  };
}

/** This folder, without a slash at its end. */
const HERE = fileURLToPath(new URL(".", import.meta.url)).replaceAll("\\", "/").replace(/\/$/, "");

function hash(text: string): string {
  let h = 0;
  for (let i = 0; i < text.length; i++) h = (Math.imul(31, h) + text.charCodeAt(i)) | 0;
  return (h >>> 0).toString(36);
}

export default defineConfig(({ mode }) => ({
  plugins: mode === "web" ? [svelte(), serviceWorker()] : [svelte()],
  define: { __APP_VERSION__: JSON.stringify(appVersion()) },
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    // The in-memory core reads the Welcome page from the real core's Markdown (src/core/memory-welcome.ts).
    fs: { allow: [".", "../crates/drusite-core/src"] },
  },
  // The web build's tests measure the tab's memory, which browsers allow only to cross-origin
  // isolated pages (e2e/web/memory.spec.ts).
  preview: {
    headers: { "Cross-Origin-Opener-Policy": "same-origin", "Cross-Origin-Embedder-Policy": "require-corp" },
  },
  // The web build is served by drusite-server at `/`, its files under `/app/` (see
  // crates/drusite-server/src/web.rs); the app's build goes inside the Tauri bundle.
  base: mode === "web" ? "/" : undefined,
  worker: { format: "es" },
  build: {
    target: "safari17",
    outDir: mode === "web" ? "dist-web" : "dist",
    assetsDir: mode === "web" ? "app" : "assets",
    emptyOutDir: true,
    // No inline scripts or styles: the app's CSP allows only files it ships.
    assetsInlineLimit: 0,
    rollupOptions: {
      // The apps also have the meeting reminder's floating panel (panel.html), a page of its own.
      input: mode === "web" ? undefined : { main: "index.html", panel: "panel.html" },
      output: {
        // The app is one chunk, as it was before anything loaded lazily: split up, the pieces
        // the canvas shares with it compress worse. The canvas (lib/canvas/) stays its own, as do
        // the encryption screens (lib/security/).
        manualChunks(path: string) {
          // From this folder on: wherever it's built (the server's image does it in /src), `/src/`
          // is the UI's own.
          const id = path.startsWith(HERE) ? path.slice(HERE.length) : path;
          // The entry stays the entry: it awaits the core's transport, whose chunk imports the
          // app chunk, which mustn't be what's waiting.
          if (id.endsWith("/src/main.ts")) return undefined;
          // The floating panel loads nothing of the app's.
          if (id.includes("/src/panel/")) return undefined;
          if (id.includes("/src/lib/canvas/") || id.includes("/src/core/web/") || id.includes("/src/core/memory")) return undefined;
          // Each language's words, a chunk of its own named after it, fetched only for that
          // language (lib/i18n/load.ts).
          if (id.includes("/src/lib/i18n/locales/")) return undefined;
          // Settings → Agents → Tokens: its own chunk, loaded only when Agents opens.
          if (id.endsWith("/src/lib/security/AgentTokens.svelte")) return undefined;
          // Settings → Appearance → Fonts: its own chunk, loaded only when Appearance opens.
          if (id.endsWith("/src/lib/Fonts.svelte")) return undefined;
          // The icon and cover pickers, with the emoji, and Settings → Icons (the workspace's icon
          // library): their own chunk, loaded when one opens.
          if (/\/src\/lib\/page\/(IconPicker\.svelte|CoverPicker\.svelte|emoji\.ts)$/.test(id)) return "pickers";
          if (/\/src\/lib\/workspaces\/Icons\.svelte$/.test(id)) return "pickers";
          // A meeting's controls and settings, and the New meeting sheet: loaded when a meeting
          // page opens or one is started.
          if (/\/src\/lib\/meeting\/(MeetingControls|MeetingSettings|MeetingStart)\.svelte$/.test(id)) return "meetings";
          // Choosing between a line's versions, and a day's two entries side by side: loaded when one
          // opens. The note on the page that opens them (Clashes.svelte) is the app's.
          if (/\/src\/lib\/clash\/(Review|Compare|Line)\.svelte$/.test(id) || id.endsWith("/src/lib/clash/words.ts")) return "clashes";
          // The Tags screen, and the list of all a page has: loaded the first time one opens. A
          // page's own chips, and the list its tags are picked from, load with it.
          if (/\/src\/lib\/tags\/(Tags|TagEdit|TagList)\.svelte$/.test(id)) return "tagtools";
          // A view's Filter, Sort and View settings popovers, with the filter's rules and day
          // picker (lib/database/view-tools.ts): loaded the first time one opens.
          if (/\/src\/lib\/database\/(view-tools\.ts|FilterPopover\.svelte|SortPopover\.svelte|ViewSettings\.svelte|FilterRule\.svelte|DayField\.svelte)$/.test(id)) return "viewtools";
          // Roles from groups: a workspace's Groups panel, and Settings → Server → Groups with
          // SCIM's tokens: loaded when one opens.
          if (/\/src\/lib\/workspaces\/(Groups|ServerGroups|ScimTokens|LocalGroups)\.svelte$/.test(id)) return "groups";
          // All upcoming events and Settings → Calendars: loaded when one opens.
          if (/\/src\/lib\/calendar\/(Agenda|Calendars)\.svelte$/.test(id)) return "calendars";
          // What runs while signed in: notifications, meeting reminders, the menu bar's list, and
          // Settings → Notifications. Loaded once you're signed in.
          if (id.includes("/src/lib/notify/")) return "notify";
          // End-to-end encryption's screens, and New workspace (which asks whether it's encrypted):
          // loaded once you're signed in, or when one opens.
          if (id.includes("/src/lib/security/") || id.endsWith("/src/lib/workspaces/NewWorkspace.svelte")) return "security";
          // Code blocks' highlighting: loaded when a page first shows a code block.
          if (id.includes("/node_modules/highlight.js/") || id.endsWith("/src/editor/highlight.ts")) return "highlight";
          // Typesetting formulas (KaTeX) and their editor: loaded when a page first shows a formula.
          if (id.includes("/node_modules/katex/") || id.endsWith("/src/lib/page/FormulaEditor.svelte")) return "math";
          if (id.includes("/node_modules/") || id.includes("/src/")) return "app";
          return undefined;
        },
      },
    },
  },
  // Svelte's browser build in tests too, so components can be mounted.
  resolve: mode === "test" ? { conditions: ["browser"] } : undefined,
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts"],
  },
}));
