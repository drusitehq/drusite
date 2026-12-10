// SPDX-License-Identifier: AGPL-3.0-or-later

// The journal in the sidebar: its entries by year, then month, from each entry's day. The groups
// are only how the sidebar shows the entries; they aren't pages, and nothing is stored for them.

import type { PageId, PageInfo } from "../core/types";
import { monthName } from "./dates";

export type MonthGroup = {
  /** `YYYY-MM`. */
  key: string;
  /** 1 to 12. */
  month: number;
  /** "November". */
  label: string;
  /** Newest first. */
  entries: PageId[];
};

export type YearGroup = {
  /** `YYYY`. */
  key: string;
  year: number;
  /** How many entries its months hold. */
  count: number;
  /** Newest first. */
  months: MonthGroup[];
};

export type JournalGroups = {
  /** Newest first; years and months without entries aren't there. */
  years: YearGroup[];
  /** The children that aren't dated entries (an entry without a day, a page put in the journal), in their order. */
  rest: PageId[];
};

const DAY = /^(\d{4})-(\d{2})-\d{2}$/;

/**
 * Groups `children` (the journal's, in their order) by the year and month of each entry's day.
 * Within a month the newest day comes first; entries for the same day keep the newest made first.
 */
export function groupJournal(children: PageId[], byId: ReadonlyMap<PageId, PageInfo>): JournalGroups {
  const dated: { id: PageId; day: string; at: number }[] = [];
  const rest: PageId[] = [];
  children.forEach((id, at) => {
    const page = byId.get(id);
    if (!page) return;
    if (page.kind === "journal" && page.day !== null && DAY.test(page.day)) dated.push({ id, day: page.day, at });
    else rest.push(id);
  });
  dated.sort((a, b) => (a.day === b.day ? b.at - a.at : a.day < b.day ? 1 : -1));

  const years: YearGroup[] = [];
  for (const { id, day } of dated) {
    const [, y, m] = DAY.exec(day)!;
    let year = years.at(-1);
    if (!year || year.key !== y) {
      year = { key: y!, year: Number(y), count: 0, months: [] };
      years.push(year);
    }
    const key = `${y}-${m}`;
    let month = year.months.at(-1);
    if (!month || month.key !== key) {
      month = { key, month: Number(m), label: Number(m) >= 1 && Number(m) <= 12 ? monthName(Number(m) - 1) : m!, entries: [] };
      year.months.push(month);
    }
    month.entries.push(id);
    year.count++;
  }
  return { years, rest };
}

/** The year and month groups `day` falls in: what opens with an entry, and what starts open for today. */
export function groupsOf(day: string): [year: string, month: string] | null {
  const m = DAY.exec(day);
  return m ? [m[1]!, `${m[1]}-${m[2]}`] : null;
}
