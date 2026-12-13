// SPDX-License-Identifier: AGPL-3.0-or-later

// What Home keeps on this device: the pages opened and edited lately, and which of its sections
// show, in what order (DESIGN.md §7.17).

import type { PageId } from "../../core/types";
import { formatDate } from "../../core/time";
import { plural, t } from "../i18n/i18n";

const RECENT = "drusite.recent";
/** When each page in `RECENT` was opened (Unix ms), by its ID. */
const RECENT_AT = "drusite.recent.at";
/** The pages edited on this device, the latest first, with when. */
const EDITED = "drusite.edited";
const LAYOUT = "drusite.home";
/** Enough for a full row of cards after pages that have gone are skipped. */
const KEEP = 24;

export const SECTIONS = ["edited", "viewed", "create", "upcoming", "pages"] as const;
export type SectionId = (typeof SECTIONS)[number];
export type Layout = { order: SectionId[]; hidden: SectionId[] };

function read(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}

/** The pages opened on this device, the latest first. */
export function recent(): PageId[] {
  const ids = read(RECENT);
  return Array.isArray(ids) ? ids.filter((id): id is PageId => typeof id === "string") : [];
}

/** When each page was last opened on this device (Unix ms), where it's known. */
export function visitedAt(): Record<string, number> {
  const at = read(RECENT_AT);
  return at && typeof at === "object" ? (at as Record<string, number>) : {};
}

/** `id` was opened: it goes to the front. */
export function visited(id: PageId) {
  const ids = [id, ...recent().filter((p) => p !== id)].slice(0, KEEP);
  localStorage.setItem(RECENT, JSON.stringify(ids));
  const at = visitedAt();
  localStorage.setItem(RECENT_AT, JSON.stringify(Object.fromEntries([...ids.map((p) => [p, at[p]]), [id, Date.now()]].filter(([, ms]) => ms))));
}

export type Edit = { id: PageId; at: number };

/** The pages edited on this device, the latest first. */
export function recentlyEdited(): Edit[] {
  const list = read(EDITED);
  return Array.isArray(list) ? list.filter((e): e is Edit => typeof e?.id === "string" && typeof e?.at === "number") : [];
}

/** `id` was changed here (its text, title, icon, a value): it goes to the front. Typing tells it
 *  at every pause, so a page already in front is written again only every half minute. */
export function edited(id: PageId) {
  const list = recentlyEdited();
  const now = Date.now();
  if (list[0]?.id === id && now - list[0].at < 30_000) return;
  localStorage.setItem(EDITED, JSON.stringify([{ id, at: now }, ...list.filter((e) => e.id !== id)].slice(0, KEEP)));
}

/** How long ago `ms` was, short: "just now", "5 min ago", "2 h ago", or the day. */
export function ago(ms: number, now = Date.now()): string {
  const minutes = Math.round((now - ms) / 60_000);
  if (minutes < 1) return t("just now");
  if (minutes < 60) return plural(minutes, "{n} min ago", "{n} min ago");
  const hours = Math.round(minutes / 60);
  if (hours < 24) return plural(hours, "{n} h ago", "{n} h ago");
  return formatDate(ms, { month: "short", day: "numeric" });
}

/** Home's sections: every known one once, a saved order first, sections new since then after it. */
export function layout(): Layout {
  const saved = read(LAYOUT) as Partial<Record<keyof Layout, unknown>> | null;
  // "recent" was one section before it became Recently edited and Recently viewed: both take its place.
  const split = (v: unknown): unknown => (Array.isArray(v) ? v.flatMap((s) => (s === "recent" ? ["edited", "viewed"] : [s])) : v);
  const known = (v: unknown): SectionId[] => {
    const list = split(v);
    return Array.isArray(list) ? list.filter((s, i): s is SectionId => SECTIONS.includes(s) && list.indexOf(s) === i) : [];
  };
  const order = known(saved?.order);
  return { order: [...order, ...SECTIONS.filter((s) => !order.includes(s))], hidden: known(saved?.hidden) };
}

export function saveLayout(l: Layout | null) {
  if (l) localStorage.setItem(LAYOUT, JSON.stringify(l));
  else localStorage.removeItem(LAYOUT);
}

/** The greeting for the hour of the day, 0 to 23. */
export function partOfDay(hour: number): "morning" | "afternoon" | "evening" {
  return hour >= 5 && hour < 12 ? "morning" : hour >= 12 && hour < 18 ? "afternoon" : "evening";
}

/** What New page makes. */
export type NewKind = "page" | "database" | "tasks" | "canvas";
