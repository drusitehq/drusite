// SPDX-License-Identifier: AGPL-3.0-or-later

// The pieces of Node that vite.config.ts and the browser tests use (the UI's types leave Node's
// out: its code runs in a browser).

declare module "node:fs" {
  export function readFileSync(path: URL, encoding: "utf8"): string;
}

/** Node's Buffer, which Playwright takes files as (`e2e/meetings.spec.ts`). */
declare const Buffer: { from(bytes: Uint8Array): Uint8Array };
