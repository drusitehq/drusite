// SPDX-License-Identifier: AGPL-3.0-or-later

// Fetches the language's catalog before the app first draws (main.ts). Apart from `i18n.ts`, so
// code that runs outside Vite (the browser tests' helpers) can use `t` without the bundler's
// `import.meta.glob`.

import { type Catalog, chosenLanguage, systemLanguage, useLanguage } from "./i18n";

const catalogs = import.meta.glob<Catalog>("./locales/*.json", { import: "default" });

/** Loads this device's language; a catalog that can't be loaded leaves the app in English. */
export async function loadLanguage(code: string = chosenLanguage() ?? systemLanguage()): Promise<void> {
  const load = code === "en" ? undefined : catalogs[`./locales/${code}.json`];
  if (!load) return useLanguage("en");
  try {
    useLanguage(code, await load());
  } catch {
    useLanguage("en");
  }
}
