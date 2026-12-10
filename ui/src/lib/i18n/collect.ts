// SPDX-License-Identifier: AGPL-3.0-or-later

// Finds the app's words in its source: every `t("…")` and `plural(n, "…", "…")`. Shared by
// scripts/messages.mjs, which writes them to messages.json for translators, and the test that
// checks messages.json is current.

/** A message: the files it's in, and for a plural, English's `one` form (the key is `other`). */
export interface Message {
  files: string[];
  one?: string;
}

/** A double-quoted JS string's text. */
const STR = String.raw`"((?:[^"\\]|\\.)*)"`;
const T = new RegExp(String.raw`(?<![\w.$])t\(\s*${STR}`, "g");
const PLURAL = new RegExp(String.raw`(?<![\w.$])plural\(\s*[^,]+,\s*${STR}\s*,\s*${STR}`, "g");

const unquote = (s: string): string => JSON.parse(`"${s}"`) as string;

/** Whether a source file is one to look in: the app's code, not its tests or this folder. */
export function searched(path: string): boolean {
  return /\.(svelte|ts)$/.test(path) && !/\.test\.ts$/.test(path) && !/(^|\/)(i18n|wasm)\//.test(path);
}

/** Every key in `sources` (path, text), sorted, with where it's used. */
export function collect(sources: [string, string][]): Record<string, Message> {
  const keys = new Map<string, Message>();
  const add = (key: string, file: string, one?: string) => {
    const k = keys.get(key) ?? { files: [] };
    if (!k.files.includes(file)) k.files.push(file);
    if (one !== undefined) k.one = one;
    keys.set(key, k);
  };
  for (const [file, text] of [...sources].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
    if (!searched(file)) continue;
    for (const m of text.matchAll(T)) add(unquote(m[1]!), file);
    for (const m of text.matchAll(PLURAL)) add(unquote(m[2]!), file, unquote(m[1]!));
  }
  return Object.fromEntries([...keys].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
}
