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

/** A language Drusite has: its code (BCP 47), its name in English, and in itself. */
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
  { code: "pt", name: "Portuguese", native: "Português" },
  { code: "ja", name: "Japanese", native: "日本語" },
  { code: "zh", name: "Chinese (Simplified)", native: "简体中文" },
];

/** A translation that depends on a number: one form per plural category the language has. */
export type Plural = Partial<Record<Intl.LDMLPluralRule, string>>;
export type Catalog = Record<string, string | Plural>;

const KEY = "drusite.language";

let current = "en";
let messages: Catalog = {};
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

/** The first of the device's languages Drusite has, else English. */
export function systemLanguage(): string {
  const wanted = typeof navigator === "undefined" ? [] : (navigator.languages ?? [navigator.language]);
  for (const tag of wanted) {
    const code = tag?.toLowerCase().split(/[-_]/)[0];
    if (code && LANGUAGES.some((l) => l.code === code)) return code;
  }
  return "en";
}

/** The language the app is in. */
export function language(): string {
  return current;
}

/**
 * The locale to format dates and numbers in: the app's language; in English, the device's own
 * English (so British English writes 8 December and American December 8), never another
 * language's month names in an English app.
 */
export function locale(): string {
  if (current !== "en") return current;
  const wanted = typeof navigator === "undefined" ? [] : (navigator.languages ?? [navigator.language]);
  return wanted.find((tag) => /^en(-|$)/i.test(tag ?? "")) ?? "en";
}

/**
 * Puts the app in `code` with its catalog (`load.ts` fetches it, before the app first draws);
 * English needs none.
 */
export function useLanguage(code: string, catalog: Catalog = {}): void {
  current = code;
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
  const found = messages[text];
  return fill(typeof found === "string" && found ? found : text, params);
}

/**
 * A sentence that depends on a number, `n`: English's `one` and `other` forms, the latter being
 * the key, `{n}` filled in with the number as the language writes it.
 */
export function plural(n: number, one: string, other: string, params?: Record<string, string | number>): string {
  const found = messages[other];
  const all = { n: n.toLocaleString(current), ...params };
  if (found && typeof found === "object") {
    const form = found[rules.select(n)] ?? found.other;
    if (form) return fill(form, all);
  }
  if (typeof found === "string" && found) return fill(found, all);
  return fill(n === 1 ? one : other, all);
}
