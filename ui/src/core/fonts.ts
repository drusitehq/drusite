// SPDX-License-Identifier: AGPL-3.0-or-later

// Fonts: which font each area shows in (the interface, pages, code), and fonts a person installs. Both are
// the account's, kept on the server (`/api/v1/fonts`), so every device signed in to it shows the
// same. This device keeps what it last fetched (the choices in localStorage, font files in
// IndexedDB by their hash) so text draws in the right font before the server answers, and
// offline. Fonts are never fetched from anywhere but the person's own server.

import type { CoreClient as Client } from "./client";

/** A font built into Drusite, or `font:<family>` for one installed. */
export type FontChoice = string;

/**
 * Which font each area shows in. The interface is everything outside a page's content (the
 * sidebar, settings, menus, dialogs); pages are everything in one (its title, headings, text,
 * tables, a database's cells, canvas text) but code; code is inline code and code blocks.
 */
export type FontChoices = { interface: FontChoice; pages: FontChoice; code: FontChoice };

/** The choices as the server sends them: by area, and (from 1.3.3, or for its apps) `body`. */
type WireChoices = Partial<FontChoices> & { body?: FontChoice; heading?: FontChoice };

/** Choices from the server or this device's memory, whichever version wrote them. */
export function fromWire(c: WireChoices | null | undefined): FontChoices {
  return {
    interface: c?.interface ?? "default",
    // 1.3.3 kept body text's font: now the whole page's. Its headings' font has gone.
    pages: c?.pages ?? c?.body ?? "default",
    code: c?.code ?? "default",
  };
}

export type InstalledFont = {
  id: string;
  family: string;
  fileName: string;
  format: "woff2" | "woff" | "ttf" | "otf";
  weight: number;
  italic: boolean;
  size: number;
  hash: string;
  createdAt: string;
};

export type FontsOverview = {
  choices: FontChoices;
  fonts: InstalledFont[];
  limits: { maxBytes: number; maxFonts: number };
};

const EMOJI = `"Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji"`;
const SANS = `ui-sans-serif, -apple-system, BlinkMacSystemFont, "Segoe UI Variable Text", "Segoe UI", system-ui, Roboto, "Helvetica Neue", Arial, sans-serif, ${EMOJI}`;
const SYSTEM = `system-ui, sans-serif, ${EMOJI}`;
const SERIF = `ui-serif, "New York", "Iowan Old Style", Charter, "Sitka Text", Cambria, Georgia, "Noto Serif", "Times New Roman", serif, ${EMOJI}`;
const MONO = `ui-monospace, "SF Mono", SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace`;

/** The built-in choices, as Settings lists them. */
export const BUILT_IN: { value: FontChoice; label: string }[] = [
  { value: "default", label: "Default" },
  { value: "system", label: "System UI" },
  { value: "serif", label: "Serif" },
  { value: "mono", label: "Monospace" },
];

export const DEFAULT_CHOICES: FontChoices = { interface: "default", pages: "default", code: "default" };

const INSTALLED = "font:";

/** The family a choice of an installed font names, or null for a built-in one. */
export function installedFamily(choice: FontChoice): string | null {
  return choice.startsWith(INSTALLED) ? choice.slice(INSTALLED.length) : null;
}

export function choiceOf(family: string): FontChoice {
  return INSTALLED + family;
}

/** The name an installed family is registered under, apart from any font of the system's. */
export function cssFamily(family: string): string {
  return `Drusite ${family}`.replace(/["\\\n\r]/g, "");
}

/** The CSS font-family for a choice of what kind of text. */
export function stack(choice: FontChoice, kind: keyof FontChoices): string {
  const fallback = kind === "code" ? MONO : SANS;
  const family = installedFamily(choice);
  if (family !== null) return `"${cssFamily(family)}", ${fallback}`;
  switch (choice) {
    case "system":
      return SYSTEM;
    case "serif":
      return SERIF;
    case "mono":
      return MONO;
    default:
      return fallback;
  }
}

/** Puts the choices on <html>: `--font`, `--font-page` and `--font-mono` (tokens.css). */
export function applyChoices(choices: FontChoices) {
  const root = document.documentElement.style;
  const set = (name: string, kind: keyof FontChoices) => {
    if (choices[kind] === "default") root.removeProperty(name);
    else root.setProperty(name, stack(choices[kind], kind));
  };
  set("--font", "interface");
  set("--font-page", "pages");
  set("--font-mono", "code");
}

// ---- What this device keeps ----

const KEY = "drusite.fonts";

function remembered(): FontsOverview | null {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? "null") as (Omit<FontsOverview, "choices"> & { choices: WireChoices }) | null;
    return v && v.choices && Array.isArray(v.fonts) ? { ...v, choices: fromWire(v.choices) } : null;
  } catch {
    return null;
  }
}

function remember(v: FontsOverview | null) {
  try {
    if (v) localStorage.setItem(KEY, JSON.stringify(v));
    else localStorage.removeItem(KEY);
  } catch {
    // Private windows may refuse; the server still has it.
  }
}

const DB = "drusite-fonts";
const STORE = "files";

function openCache(): Promise<IDBDatabase | null> {
  return new Promise((resolve) => {
    try {
      const req = indexedDB.open(DB, 1);
      req.onupgradeneeded = () => req.result.createObjectStore(STORE);
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(null);
    } catch {
      resolve(null);
    }
  });
}

async function cached(hash: string): Promise<ArrayBuffer | null> {
  const db = await openCache();
  if (!db) return null;
  return new Promise((resolve) => {
    const req = db.transaction(STORE).objectStore(STORE).get(hash);
    req.onsuccess = () => resolve((req.result as ArrayBuffer | undefined) ?? null);
    req.onerror = () => resolve(null);
  });
}

async function keep(hash: string, bytes: ArrayBuffer) {
  const db = await openCache();
  db?.transaction(STORE, "readwrite").objectStore(STORE).put(bytes, hash);
}

/** Drops cached files no longer installed. */
async function prune(hashes: Set<string>) {
  const db = await openCache();
  if (!db) return;
  const store = db.transaction(STORE, "readwrite").objectStore(STORE);
  const req = store.getAllKeys();
  req.onsuccess = () => {
    for (const k of req.result) if (!hashes.has(String(k))) store.delete(k);
  };
}

function decode(b64: string): ArrayBuffer {
  const s = atob(b64);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out.buffer;
}

// ---- Loading installed fonts ----

const loaded = new Map<string, FontFace>();

/** Loads `font`'s file (cached, or from the server when there's a client) and registers it. */
async function load(font: InstalledFont, client: Client | null): Promise<boolean> {
  if (loaded.has(font.hash)) return true;
  let bytes = await cached(font.hash);
  if (!bytes && client) {
    const file = await client.api<{ hash: string; data: string }>("GET", `api/v1/fonts/${font.id}/file`);
    // Kept by the hash the server listed it under, so a changed file is a new entry.
    if (file.hash !== font.hash) throw new Error("the font changed while it was fetched");
    bytes = decode(file.data);
    await keep(font.hash, bytes);
  }
  if (!bytes || typeof FontFace === "undefined") return false;
  const face = new FontFace(cssFamily(font.family), bytes, {
    weight: String(font.weight),
    style: font.italic ? "italic" : "normal",
  });
  await face.load();
  document.fonts.add(face);
  loaded.set(font.hash, face);
  return true;
}

/** Unregisters fonts that are no longer installed. */
function unload(keepHashes: Set<string>) {
  for (const [hash, face] of loaded) {
    if (!keepHashes.has(hash)) {
      document.fonts.delete(face);
      loaded.delete(hash);
    }
  }
}

/** Loads the installed files the choices use; a file that can't be loaded falls back. */
async function loadChosen(v: FontsOverview, client: Client | null) {
  const families = new Set(
    [v.choices.interface, v.choices.pages, v.choices.code].map(installedFamily).filter((f): f is string => f !== null),
  );
  await Promise.all(
    v.fonts
      .filter((f) => families.has(f.family))
      .map((f) =>
        load(f, client).catch((e) => {
          console.warn(`drusite: font ${f.fileName}`, e);
          return false;
        }),
      ),
  );
}

/** At start, before the server answers: what this device last knew. */
export function applyRemembered() {
  const v = remembered();
  if (!v) return;
  applyChoices(v.choices);
  void loadChosen(v, null);
}

/** Puts `v` to use and keeps it for next time. */
export async function use(v: FontsOverview, client: Client | null) {
  remember(v);
  applyChoices(v.choices);
  const hashes = new Set(v.fonts.map((f) => f.hash));
  unload(hashes);
  void prune(hashes);
  await loadChosen(v, client);
}

/** The account's fonts from the server, put to use. */
export async function refresh(client: Client): Promise<FontsOverview> {
  const wire = await client.api<Omit<FontsOverview, "choices"> & { choices: WireChoices }>("GET", "api/v1/fonts");
  const v = { ...wire, choices: fromWire(wire.choices) };
  await use(v, client);
  return v;
}

/** Signed out: the account's fonts aren't this device's any more. */
export function forget() {
  // Nothing to undo on a device that never had the account's fonts (most starts signed out).
  if (!remembered() && loaded.size === 0) return;
  remember(null);
  applyChoices(DEFAULT_CHOICES);
  unload(new Set());
  void prune(new Set());
}

/**
 * Saves the choices. `body` and `heading` go too, for a server of 1.3.3, which knows only those
 * (and ignores the rest): there, the pages' font is the body text's.
 */
export async function setChoices(client: Client, choices: FontChoices): Promise<FontChoices> {
  const sent = { ...choices, body: choices.pages, heading: "default" };
  return fromWire(await client.api<WireChoices>("PUT", "api/v1/fonts/choices", sent));
}

/** The file's content in base64, for the server. */
async function base64(file: Blob): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

export const ACCEPT = ".woff2,.woff,.ttf,.otf";

export async function install(client: Client, file: File): Promise<InstalledFont> {
  return client.api<InstalledFont>("POST", "api/v1/fonts", { fileName: file.name, data: await base64(file) });
}

export async function remove(client: Client, id: string): Promise<void> {
  await client.api("DELETE", `api/v1/fonts/${id}`);
}
