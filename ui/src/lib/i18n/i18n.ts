// SPDX-License-Identifier: AGPL-3.0-or-later

// The app's language. Text in the code is English, and English is its own key, as gettext has
// it: `t("Add a property")`, `t("Moved “{title}” to the trash", { title })`. Another language is
// a catalog of those keys (`locales/<code>.json`), loaded on its own before the app first draws,
// so `t` is synchronous and a language costs nothing to someone who doesn't use it (`load.ts`). A key a
// catalog lacks shows in English.
//
// The language is this device's, like the theme: the system's by default (the first of the
// device's languages Drusite has), or one chosen in Settings → Language & region. Choosing one
// starts the app again in it, so every screen (the editor's own DOM included) is drawn anew.

/**
 * A language Drusite has: its code (a BCP 47 tag, as short as says which: `ko` is Korean as
 * written in South Korea, `pt-BR` Brazil's Portuguese, `zh-Hans` Chinese in simplified
 * characters), its name in English, and in itself.
 */
export interface Language {
  code: string;
  name: string;
  native: string;
}

/** English first, then India's languages (the 22 scheduled ones Drusite has), then others. */
export const LANGUAGES: readonly Language[] = [
  { code: "en", name: "English", native: "English" },
  { code: "hi", name: "Hindi", native: "हिन्दी" },
  { code: "bn", name: "Bengali", native: "বাংলা" },
  { code: "mr", name: "Marathi", native: "मराठी" },
  { code: "te", name: "Telugu", native: "తెలుగు" },
  { code: "ta", name: "Tamil", native: "தமிழ்" },
  { code: "gu", name: "Gujarati", native: "ગુજરાતી" },
  { code: "kn", name: "Kannada", native: "ಕನ್ನಡ" },
  { code: "ml", name: "Malayalam", native: "മലയാളം" },
  { code: "pa", name: "Punjabi", native: "ਪੰਜਾਬੀ" },
  { code: "or", name: "Odia", native: "ଓଡ଼ିଆ" },
  { code: "es", name: "Spanish", native: "Español" },
  { code: "fr", name: "French", native: "Français" },
  { code: "de", name: "German", native: "Deutsch" },
  { code: "pt-BR", name: "Portuguese (Brazil)", native: "Português do Brasil" },
  { code: "ja", name: "Japanese", native: "日本語" },
  { code: "ko", name: "Korean", native: "한국어" },
  { code: "zh-Hans", name: "Chinese (Simplified)", native: "简体中文" },
];

/** A translation that depends on a number: one form per plural category the language has. */
export type Plural = Partial<Record<Intl.LDMLPluralRule, string>>;
export type Catalog = Record<string, string | Plural>;

const KEY = "drusite.language";

let current = "en";
let loaded = false;
let messages: Catalog = {};

/**
 * Words asked for before any language was put in place, which in another language stay English:
 * the app's code runs before its words are loaded (main.ts), so `t` mustn't be called as a module
 * loads. A constant with words in it reads them when it's used: a getter (`get label() { return
 * t("Text"); }`) or a function. The browser tests check this is empty.
 */
export const early = new Set<string>();
let rules = new Intl.PluralRules("en");

/** The language chosen on this device, or `null` to follow the system's. */
export function chosenLanguage(): string | null {
  try {
    const v = localStorage.getItem(KEY);
    return v && LANGUAGES.some((l) => l.code === v) ? v : null;
  } catch {
    return null;
  }
}

/** The device's languages, most wanted first (BCP 47 tags). */
function deviceTags(): readonly string[] {
  if (typeof navigator === "undefined") return [];
  return navigator.languages?.length ? navigator.languages : navigator.language ? [navigator.language] : [];
}

/** `tag` with its likely script and region filled in (`zh-TW` is `zh-Hant-TW`), or `null` if it isn't one. */
function full(tag: string): Intl.Locale | null {
  try {
    return new Intl.Locale(tag).maximize();
  } catch {
    return null;
  }
}

/** Whether `a` and `b` are the same language in the same script: `pt-PT` and `pt-BR` are, `zh-TW` and `zh-Hans` aren't. */
function sameLanguage(a: Intl.Locale | null, b: Intl.Locale | null): boolean {
  return !!a && !!b && a.language === b.language && a.script === b.script;
}

/**
 * The language Drusite has for the device's `tag`: its own region's if there is one, else the
 * same language in the same script (a Portuguese device gets Brazil's, a Traditional Chinese one
 * none), else `null`.
 */
export function matchLanguage(tag: string): string | null {
  const want = full(tag);
  const offered = LANGUAGES.map((l) => ({ code: l.code, at: full(l.code) }));
  const same = offered.filter((o) => sameLanguage(o.at, want));
  return (same.find((o) => o.at!.region === want!.region) ?? same[0])?.code ?? null;
}

/** The first of the device's languages Drusite has, else English. */
export function systemLanguage(): string {
  for (const tag of deviceTags()) {
    const code = tag && matchLanguage(tag);
    if (code) return code;
  }
  return "en";
}

/** The language the app is in. */
export function language(): string {
  return current;
}

let formats: string | null = null;

/**
 * The locale to format dates and numbers in: the device's own tag for the app's language, so its
 * region's customs hold (British English writes 8 December and American December 8, Portugal's
 * Portuguese its own dates in a Brazilian app), else the app's language; never another language's
 * month names.
 */
export function locale(): string {
  if (formats === null) {
    const here = full(current);
    formats = deviceTags().find((tag) => sameLanguage(full(tag), here)) ?? current;
  }
  return formats;
}

/**
 * Puts the app in `code` with its catalog (`load.ts` fetches it, before the app first draws);
 * English needs none.
 */
export function useLanguage(code: string, catalog: Catalog = {}): void {
  current = code;
  loaded = true;
  formats = null;
  messages = catalog;
  rules = new Intl.PluralRules(code);
  if (typeof document !== "undefined") document.documentElement.lang = code;
}

/** Chooses a language (`null`: the system's) and starts the app again in it. */
export function setLanguage(code: string | null): void {
  try {
    if (code === null) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, code);
  } catch {
    return;
  }
  location.reload();
}

/** `{name}` in `text` filled in from `params`. */
function fill(text: string, params?: Record<string, string | number>): string {
  if (!params) return text;
  return text.replace(/\{(\w+)\}/g, (all, name: string) => (name in params ? String(params[name]) : all));
}

/** `text` (English, and the key) in the app's language, with its `{placeholders}` filled in. */
export function t(text: string, params?: Record<string, string | number>): string {
  if (!loaded) early.add(text);
  const found = messages[text];
  return fill(typeof found === "string" && found ? found : text, params);
}

/**
 * A sentence that depends on a number, `n`: English's `one` and `other` forms, the latter being
 * the key, `{n}` filled in with the number as the language writes it.
 */
export function plural(n: number, one: string, other: string, params?: Record<string, string | number>): string {
  if (!loaded) early.add(other);
  const found = messages[other];
  const all = { n: n.toLocaleString(locale()), ...params };
  if (found && typeof found === "object") {
    const form = found[rules.select(n)] ?? found.other;
    if (form) return fill(form, all);
  }
  if (typeof found === "string" && found) return fill(found, all);
  return fill(n === 1 ? one : other, all);
}
