// SPDX-License-Identifier: AGPL-3.0-or-later

// What Home keeps on this device: the pages opened lately, and which of its sections show, in
// what order (DESIGN.md §7.17).

import type { PageId } from "../../core/types";

const RECENT = "drusite.recent";
const LAYOUT = "drusite.home";
/** Enough for a full row of cards after pages that have gone are skipped. */
const KEEP = 24;

export const SECTIONS = ["recent", "create", "upcoming", "pages"] as const;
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

/** `id` was opened: it goes to the front. */
export function visited(id: PageId) {
  localStorage.setItem(RECENT, JSON.stringify([id, ...recent().filter((p) => p !== id)].slice(0, KEEP)));
}

/** Home's sections: every known one once, a saved order first, sections new since then after it. */
export function layout(): Layout {
  const saved = read(LAYOUT) as Partial<Record<keyof Layout, unknown>> | null;
  const known = (v: unknown): SectionId[] =>
    Array.isArray(v) ? v.filter((s, i): s is SectionId => SECTIONS.includes(s) && v.indexOf(s) === i) : [];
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
