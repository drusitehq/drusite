// SPDX-License-Identifier: AGPL-3.0-or-later

// What the editor knows of the workspace's pages, for naming them where a page shows another:
// a mention (`@Page`), a block linking to a page, a link's preview. Titles change (here, on
// another device), and every mention and page block follows: they read the name from here, and
// redraw when it changes. The app keeps it up to date (`setPages`, `setTrashed`).

import type { PageId, PageInfo } from "../core/types";
import { t } from "../lib/i18n/i18n";

let pages = new Map<string, PageInfo>();
let trashed = new Map<string, string>();
const watchers = new Set<() => void>();

function changed(): void {
  for (const w of watchers) w();
}

/** The pages there are (the trash left out), as the core lists them. */
export function setPages(list: readonly PageInfo[]): void {
  pages = new Map(list.map((p) => [p.id, p]));
  changed();
}

/** The pages in the trash. */
export function setTrashed(list: readonly { id: PageId; title: string }[]): void {
  trashed = new Map(list.map((p) => [p.id, p.title]));
  changed();
}

/** Calls `fn` whenever a page's name or whereabouts may have changed. */
export function watchPages(fn: () => void): () => void {
  watchers.add(fn);
  return () => watchers.delete(fn);
}

export function pageInfo(id: string): PageInfo | null {
  return pages.get(id) ?? null;
}

export function allPages(): PageInfo[] {
  return [...pages.values()];
}

/** Whether a page is here, in the trash, or gone (deleted, or never on this device). */
export function pageState(id: string): "here" | "trash" | "gone" {
  if (pages.has(id)) return "here";
  return trashed.has(id) ? "trash" : "gone";
}

/** A page's title for showing: "Untitled" for none, "Deleted page" for one that's gone. */
export function nameOf(id: string): string {
  const title = pages.get(id)?.title ?? trashed.get(id);
  if (title === undefined) return t("Deleted page");
  return title.trim() || t("Untitled");
}

/** A page's ancestors' titles, outermost first, for telling pages of the same name apart. */
export function pathOf(id: string): string[] {
  const out: string[] = [];
  let at = pages.get(id)?.parent ?? null;
  for (let n = 0; at !== null && n < 50; n++) {
    const p = pages.get(at);
    if (!p) break;
    out.unshift(p.title.trim() || t("Untitled"));
    at = p.parent;
  }
  return out;
}
