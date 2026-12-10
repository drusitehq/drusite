// SPDX-License-Identifier: AGPL-3.0-or-later

// Days as the journal sees them: `YYYY-MM-DD` strings in the person's own time zone. The core
// never guesses a time zone; the UI says which day it is.
//
// A day is a calendar date, not an instant: the Dates below are only holders for counting days
// (the device's local midnight), and nothing here moves with the time zone but `today`.

import { today as todayInZone } from "../core/time";
import { locale } from "../lib/i18n/i18n";

const pad = (n: number, width = 2) => String(n).padStart(width, "0");

/** The calendar date a holder from `dateOf` (or `new Date(y, m, d)`) stands for. */
export function dayOf(date: Date): string {
  return `${pad(date.getFullYear(), 4)}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** Which day it is now, in the app's time zone (Settings → Language & region). */
export function today(): string {
  return todayInZone();
}

/** The local midnight starting `day`: a holder for counting days and naming them. */
export function dateOf(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y!, m! - 1, d!);
}

export function addDays(day: string, n: number): string {
  const d = dateOf(day);
  d.setDate(d.getDate() + n);
  return dayOf(d);
}

export const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
export const MONTHS = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

/** A month's name (0 January) in the app's language, e.g. "November", or "Nov" when `short`. */
export function monthName(month: number, short = false): string {
  return new Date(2000, month, 1).toLocaleDateString(locale(), { month: short ? "short" : "long" });
}

/** A month of a year (`month` 0 January) in the app's language, e.g. "November 2026". */
export function monthOfYear(year: number, month: number): string {
  return new Date(year, month, 1).toLocaleDateString(locale(), { month: "long", year: "numeric" });
}

/** A weekday's name (0 Sunday) in the app's language, e.g. "Monday", or "Mon" when `short`. */
export function weekdayName(weekday: number, short = false): string {
  // 2 January 2000 was a Sunday.
  return new Date(2000, 0, 2 + weekday).toLocaleDateString(locale(), { weekday: short ? "short" : "long" });
}

/** The title the core gives a new entry, e.g. "Thursday, 26 November 2026". */
export function dayTitle(day: string): string {
  const d = dateOf(day);
  return `${WEEKDAYS[d.getDay()]}, ${d.getDate()} ${MONTHS[d.getMonth()]} ${d.getFullYear()}`;
}

/**
 * The weeks of a month as rows of seven days, starting on `weekStart` (0 Sunday, 1 Monday), with
 * `null` for the days before the 1st and after the last.
 */
export function monthGrid(year: number, month: number, weekStart: number): (string | null)[][] {
  const first = new Date(year, month, 1);
  const days = new Date(year, month + 1, 0).getDate();
  const lead = (first.getDay() - weekStart + 7) % 7;
  const cells: (string | null)[] = Array.from({ length: lead }, () => null);
  for (let d = 1; d <= days; d++) cells.push(dayOf(new Date(year, month, d)));
  while (cells.length % 7 !== 0) cells.push(null);
  const weeks: (string | null)[][] = [];
  for (let i = 0; i < cells.length; i += 7) weeks.push(cells.slice(i, i + 7));
  return weeks;
}
