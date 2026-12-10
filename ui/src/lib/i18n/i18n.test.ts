// SPDX-License-Identifier: AGPL-3.0-or-later

// The language machinery, and the catalogs: messages.json is the app's words as the code has
// them now (scripts/messages.mjs), every language Drusite offers has a catalog with all of them,
// and every translation keeps its sentence's placeholders.

import { describe, expect, it } from "vitest";

import { type Message, collect } from "./collect";
import { LANGUAGES, type Catalog, locale, matchLanguage, plural, t, useLanguage } from "./i18n";
import messagesJson from "./messages.json";

const messages = messagesJson as Record<string, Message>;
const catalogs = import.meta.glob<Catalog>("./locales/*.json", { eager: true, import: "default" });
const sources = import.meta.glob<string>(["/src/**/*.svelte", "/src/**/*.ts"], { eager: true, query: "?raw", import: "default" });
const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

describe("t and plural", () => {
  it("are English, and the key, without a catalog", () => {
    useLanguage("en");
    expect(t("Moved “{title}” to the trash", { title: "Plans" })).toBe("Moved “Plans” to the trash");
    expect(plural(1, "{n} page", "{n} pages")).toBe("1 page");
    expect(plural(2000, "{n} page", "{n} pages")).toBe("2,000 pages");
    expect(locale()).toMatch(/^en/);
  });

  it("use a language's words and plural forms, and English for a word it lacks", () => {
    useLanguage("hi", { "Moved “{title}” to the trash": "“{title}” ट्रैश में गया", "{n} pages": { one: "{n} पेज", other: "{n} पेज" } });
    expect(t("Moved “{title}” to the trash", { title: "योजना" })).toBe("“योजना” ट्रैश में गया");
    expect(t("New page")).toBe("New page");
    expect(plural(3, "{n} page", "{n} pages")).toBe("3 पेज");
    expect(locale()).toBe("hi");
    useLanguage("en");
  });
});

describe("locales (BCP 47)", () => {
  it("every language's code is a canonical tag", () => {
    for (const { code } of LANGUAGES) expect(Intl.getCanonicalLocales(code)).toEqual([code]);
  });

  it("a device's language finds Drusite's by language and script, its own region first", () => {
    expect(matchLanguage("ko-KR")).toBe("ko");
    expect(matchLanguage("ko")).toBe("ko");
    expect(matchLanguage("pt-BR")).toBe("pt-BR");
    expect(matchLanguage("pt-PT")).toBe("pt-BR");
    expect(matchLanguage("zh-CN")).toBe("zh-Hans");
    expect(matchLanguage("zh-Hans-SG")).toBe("zh-Hans");
    expect(matchLanguage("zh-TW")).toBeNull();
    expect(matchLanguage("zh-Hant")).toBeNull();
    expect(matchLanguage("en-GB")).toBe("en");
    expect(matchLanguage("hi-IN")).toBe("hi");
    expect(matchLanguage("not a tag")).toBeNull();
  });

  it("dates and numbers follow the device's region for the app's language", () => {
    const languages = Object.getOwnPropertyDescriptor(Navigator.prototype, "languages")!;
    Object.defineProperty(navigator, "languages", { configurable: true, get: () => ["pt-PT", "en-GB"] });
    try {
      useLanguage("pt-BR");
      expect(locale()).toBe("pt-PT");
      useLanguage("ko");
      expect(locale()).toBe("ko");
      useLanguage("en");
      expect(locale()).toBe("en-GB");
    } finally {
      Object.defineProperty(navigator, "languages", languages);
      delete (navigator as { languages?: unknown }).languages;
      useLanguage("en");
    }
  });

  it("every plural has exactly its language's CLDR categories", () => {
    for (const [file, catalog] of Object.entries(catalogs)) {
      const code = file.replace(/^.*\/|\.json$/g, "");
      const categories = new Intl.PluralRules(code).resolvedOptions().pluralCategories.slice().sort();
      for (const [key, value] of Object.entries(catalog))
        if (typeof value === "object") expect(Object.keys(value).sort(), `${code}: ${key}`).toEqual(categories);
    }
  });
});

describe("no em or en dashes in anything the app shows (DESIGN.md §10)", () => {
  const dash = /[\u2013\u2014]/;
  it("in English, the code's text and its comments aside", () => {
    const shown: string[] = [];
    for (const [path, text] of Object.entries(sources)) {
      if (/\.test\.ts$|\/i18n\//.test(path)) continue;
      // Comments may say what they like; a regex splitting on dashes isn't text.
      const code = text
        .replace(/\/\*[\s\S]*?\*\//g, "")
        .replace(/<!--[\s\S]*?-->/g, "")
        .split("\n")
        .map((line) => line.replace(/(^|\s)\/\/.*$/, ""))
        .filter((line) => dash.test(line) && !/split\(\/\[/.test(line));
      for (const line of code) shown.push(`${path}: ${line.trim()}`);
    }
    expect(shown).toEqual([]);
  });

  it("in every catalog", () => {
    const found: string[] = [];
    for (const [file, catalog] of Object.entries(catalogs))
      for (const [key, value] of Object.entries(catalog))
        for (const form of typeof value === "string" ? [value] : Object.values(value)) if (dash.test(form!)) found.push(`${file}: ${key} → ${form}`);
    expect(found).toEqual([]);
  });
});

describe("the catalogs", () => {
  it("messages.json is current: run `node scripts/messages.mjs` after changing text", () => {
    const found = collect(Object.entries(sources).map(([path, text]) => [path.replace(/^\/src\//, ""), text]));
    expect(found).toEqual(messages);
  });

  const files = Object.keys(catalogs).map((p) => p.replace("./locales/", ""));
  it("every language offered has a catalog, and every catalog is offered", () => {
    const offered = LANGUAGES.map((l) => l.code).filter((c) => c !== "en").sort();
    expect(files.map((f) => f.replace(".json", "")).sort()).toEqual(offered);
  });

  for (const file of files) {
    it(`${file} has every message, keeps its placeholders, and nothing else`, () => {
      const catalog = catalogs[`./locales/${file}`]!;
      const missing = Object.keys(messages).filter((k) => !(k in catalog));
      const extra = Object.keys(catalog).filter((k) => !(k in messages));
      expect({ missing, extra }).toEqual({ missing: [], extra: [] });
      for (const [key, value] of Object.entries(catalog)) {
        const forms = typeof value === "string" ? [value] : Object.values(value);
        expect(forms.length, key).toBeGreaterThan(0);
        for (const form of forms) {
          expect(form?.trim(), key).toBeTruthy();
          // A plural's forms may leave out {n} (Japanese "ページ") but never add or lose others.
          const want = placeholders(key).filter((p) => !(messages[key]?.one !== undefined && p === "n"));
          const got = placeholders(form!).filter((p) => !(messages[key]?.one !== undefined && p === "n"));
          expect(got, `${key} → ${form}`).toEqual(want);
        }
      }
    });
  }
});
