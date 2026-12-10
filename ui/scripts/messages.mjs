// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Collects the app's words for translators: every `t("…")` and `plural(n, "…", "…")` in src/,
// written to src/lib/i18n/messages.json as the English text (the key), the files it's in, and a
// plural's English `one` form. A key's placeholders ({name}) must be kept in every translation.
// `npm test` checks the file is current (src/lib/i18n/i18n.test.ts), so run this after changing
// any text:
//
//   node scripts/messages.mjs

import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

import { collect } from "../src/lib/i18n/collect.ts";

const SRC = fileURLToPath(new URL("../src", import.meta.url));
const OUT = join(SRC, "lib/i18n/messages.json");

function files(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    return e.isDirectory() ? files(p) : [p];
  });
}

const all = collect(files(SRC).map((p) => [relative(SRC, p), readFileSync(p, "utf8")]));
writeFileSync(OUT, `${JSON.stringify(all, null, 1)}\n`);
console.log(`${Object.keys(all).length} messages in ${relative(process.cwd(), OUT)}`);
