// SPDX-License-Identifier: AGPL-3.0-or-later
//
// After `vite build --mode web`: writes brotli and gzip copies of the web app's files beside
// them (drusite-server sends them to browsers that take them), and checks the download budget:
// what a first visit fetches, brotli-compressed, for the core's WebAssembly and for the app's
// JavaScript. Fails past either.
//
//   node scripts/compress.mjs [dist-web]

import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { brotliCompressSync, constants, gzipSync } from "node:zlib";

/** Bytes, brotli-compressed: set from the first build, about a quarter above it. */
const BUDGET = {
  wasm: 2_150_000,
  /** Raised from 187 000 for opening links in a page (editor/links.ts), about 1.5 kB. */
  js: 190_000,
  /** The canvas (lib/canvas/), loaded only when a canvas or a canvas block first shows. */
  canvas: 45_000,
  /** End-to-end encryption's screens (lib/security/), loaded once signed in or when Security opens. */
  security: 14_000,
  /** Settings → Agents → Tokens (lib/security/AgentTokens.svelte), loaded only when Agents opens. */
  agents: 4_000,
};

/** The chunks that are the canvas's, by the module each is named after. */
const CANVAS = /^(CanvasPage|CanvasBlock|Board|Preview|shapes|geometry|draw|export|doc\.svelte)-[\w-]+\.js$/;

const root = process.argv[2] ?? new URL("../dist-web", import.meta.url).pathname;
const files = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });

/** The encryption screens' chunk, and the stubs that load each screen from it. */
const SECURITY = /^(security|Security|Approvals|NewWorkspace|SafetyCodes|ServerAi|AgentDevices|Conversion|DeleteAccount|sealedAsk|flow)-[\w-]+\.js$/;

/** The agent tokens' screen, a chunk of its own. */
const AGENTS = /^AgentTokens-[\w-]+\.js$/;

const sizes = { wasm: 0, js: 0, canvas: 0, security: 0, agents: 0 };
for (const path of files(root)) {
  if (/\.(br|gz)$/.test(path)) continue;
  if (!/\.(js|css|wasm|html|svg|json)$/.test(path)) continue;
  const body = readFileSync(path);
  const br = brotliCompressSync(body, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_SIZE_HINT]: body.length } });
  writeFileSync(`${path}.br`, br);
  writeFileSync(`${path}.gz`, gzipSync(body, { level: 9 }));
  if (path.endsWith(".wasm")) sizes.wasm += br.length;
  else if (CANVAS.test(path.split("/").pop())) sizes.canvas += br.length;
  else if (SECURITY.test(path.split("/").pop())) sizes.security += br.length;
  else if (AGENTS.test(path.split("/").pop())) sizes.agents += br.length;
  else if (path.endsWith(".js")) sizes.js += br.length;
}

let over = false;
for (const [kind, size] of Object.entries(sizes)) {
  const limit = BUDGET[kind];
  const ok = size <= limit;
  over ||= !ok;
  console.log(`${ok ? "ok  " : "OVER"} ${kind.padEnd(8)} ${(size / 1024).toFixed(0).padStart(6)} KiB brotli (budget ${(limit / 1024).toFixed(0)} KiB)`);
}
if (over) {
  console.error("The web app's download is over budget (ui/scripts/compress.mjs).");
  process.exit(1);
}
