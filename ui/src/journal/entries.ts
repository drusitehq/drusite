// SPDX-License-Identifier: AGPL-3.0-or-later

// Journal entries among the pages: which day one is for, and the others of that day.

import type { PageInfo } from "../core/types";

/** The day a page is the entry for (YYYY-MM-DD), or null for any other page. */
export function entryDay(p: PageInfo): string | null {
  const date = p.kind === "journal" && !p.template ? p.properties.find((x) => x.name === "Date")?.value : undefined;
  return date?.type === "date" ? date.value : null;
}

/** The other entries for the day `page` is the entry for. */
export function sameDay(page: PageInfo, pages: PageInfo[]): PageInfo[] {
  const day = entryDay(page);
  return day === null ? [] : pages.filter((p) => p.id !== page.id && entryDay(p) === day);
}
