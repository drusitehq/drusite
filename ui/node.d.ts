// SPDX-License-Identifier: AGPL-3.0-or-later

// The pieces of Node that vite.config.ts and the browser tests' files use (the UI's types leave
// Node's out: its code runs in a browser).

declare module "node:fs" {
  export function readFileSync(path: URL, encoding: "utf8"): string;
  /** A file's bytes (a fixture to paste, say), as base64 for a page to take. */
  export function readFileSync(path: string | URL): { toString(encoding: "base64"): string };
}

declare module "node:url" {
  export function fileURLToPath(url: URL): string;
}
