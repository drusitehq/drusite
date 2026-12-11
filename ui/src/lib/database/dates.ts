// SPDX-License-Identifier: AGPL-3.0-or-later

// A date property's value as it's held: `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` with a time, in the
// person's own time (no zone), with an optional end. How one shows (as the Rust core's
// `show_date` shows it), and the date editor's form: its start and end, kept in order.

import type { DateValue } from "../../core/types";
import { MONTHS } from "../../journal/dates";
import { language, locale } from "../i18n/i18n";

const pad = (n: number, width = 2) => String(n).padStart(width, "0");

const dayPart = (s: string) => s.slice(0, 10);
/** The `HH:MM` of a moment, or "" for a day. */
const timePart = (s: string) => (s.length > 10 ? s.slice(11, 16) : "");

/** A day and time as a `Date` whose UTC fields are those numbers, to format in UTC. */
function utc(y: number, m: number, d: number, h = 0, min = 0): Date {
  const at = new Date(0);
  at.setUTCFullYear(y, m - 1, d);
  at.setUTCHours(h, min);
  return at;
}

/** `13:05` as a clock shows it: `1:05 PM` (in another language, as that language writes it). */
export function clock(hhmm: string): string {
  const [h = 0, m = 0] = hhmm.split(":").map(Number);
  if (language() !== "en") return utc(1970, 1, 1, h, m).toLocaleTimeString(locale(), { hour: "numeric", minute: "2-digit", timeZone: "UTC" });
  const h12 = h % 12 === 0 ? 12 : h % 12;
  return `${h12}:${pad(m)} ${h < 12 ? "AM" : "PM"}`;
}

/** One moment: `December 9, 2026`, or `December 9, 2026 10:30 AM`. English writes it as the
 *  core does; another language as it writes a long date. */
export function showMoment(s: string): string {
  const [y = 0, m = 1, d = 1] = dayPart(s).split("-").map(Number);
  const day = language() === "en" ? `${MONTHS[m - 1] ?? ""} ${d}, ${y}` : utc(y, m, d).toLocaleDateString(locale(), { dateStyle: "long", timeZone: "UTC" });
  const t = timePart(s);
  return t ? `${day} ${clock(t)}` : day;
}

/** A date as a cell shows it: one moment, or a range with ` → ` between its ends. A range
 *  within one day names the day once: `December 9, 2026 10:30 AM → 11:05 AM`. */
export function showDate(v: DateValue): string {
  const { start, end } = v;
  if (!end || end === start) return showMoment(start);
  if (dayPart(end) === dayPart(start) && timePart(start) && timePart(end)) return `${showMoment(start)} → ${clock(timePart(end))}`;
  return `${showMoment(start)} → ${showMoment(end)}`;
}

/** What a calendar's card says of `v` on `day`, when it has a time: `10:30–11:05 AM` on a
 *  day it starts and ends, the start alone on the first of several days, `→ 11:05 AM` on the
 *  last; nothing on a day between, or for a date without a time. */
export function cardTime(v: DateValue, day: string): string | null {
  const from = timePart(v.start);
  if (!from) return null;
  const until = v.end && v.end !== v.start ? timePart(v.end) : "";
  const startsHere = dayPart(v.start) === day;
  const endsHere = !!v.end && dayPart(v.end) === day;
  if (startsHere && endsHere && until) {
    const a = clock(from);
    const b = clock(until);
    // The start's AM or PM is left out when the end's is the same, as the meeting reminders do.
    if (language() !== "en") return `${a} → ${b}`;
    return `${a.slice(-2) === b.slice(-2) ? a.slice(0, -3) : a} → ${b}`;
  }
  if (startsHere) return clock(from);
  if (endsHere && until) return `→ ${clock(until)}`;
  return null;
}

// ---- Minutes, counted from 1970-01-01 00:00 with no time zone ----

const DAY = 1440;

/** `day` at `time` (`HH:MM`, or midnight when ""), in minutes. */
export function toMinutes(day: string, time = ""): number {
  const [y = 1970, m = 1, d = 1] = day.split("-").map(Number);
  const [h = 0, min = 0] = time ? time.split(":").map(Number) : [];
  // setUTCFullYear, since Date.UTC reads a year under 100 as 19xx.
  const at = new Date(0);
  at.setUTCFullYear(y, m - 1, d);
  return Math.round(at.getTime() / 60_000) + h * 60 + min;
}

/** Minutes back to a day and a time. */
export function fromMinutes(n: number): { day: string; time: string } {
  const at = new Date(Math.floor(n / DAY) * DAY * 60_000);
  const inDay = n - Math.floor(n / DAY) * DAY;
  return {
    day: `${pad(at.getUTCFullYear(), 4)}-${pad(at.getUTCMonth() + 1)}-${pad(at.getUTCDate())}`,
    time: `${pad(Math.floor(inDay / 60))}:${pad(inDay % 60)}`,
  };
}

const isDay = (s: string) => /^\d{4}-\d{2}-\d{2}$/.test(s);
const isTime = (s: string) => /^\d{2}:\d{2}$/.test(s);

// ---- The date editor's form ----

/** What the date editor holds while it's open. Times are kept while "Include time" is off, so
 *  turning it back on brings them back; they're only saved while it's on. */
export interface DateForm {
  startDay: string;
  startTime: string;
  endDay: string;
  endTime: string;
  withEnd: boolean;
  withTime: boolean;
}

/** The time a date gets when "Include time" is turned on and it had none. */
export const FIRST_TIME = "09:00";
/** How long a new range with a time runs, in minutes. */
export const LENGTH = 60;

/** The end a new range gets: an hour after the start with a time, or the start's day. */
function newEnd(f: DateForm): { endDay: string; endTime: string } {
  if (!f.withTime || !isTime(f.startTime)) return { endDay: f.startDay, endTime: f.endTime };
  const e = fromMinutes(toMinutes(f.startDay, f.startTime) + LENGTH);
  return { endDay: e.day, endTime: e.time };
}

/** The form for a value (or for none). A range with a time whose end has none (written that
 *  way by an agent, or before the end had a time) ends at the start's time on its last day, or
 *  an hour after the start on the same day. */
export function formOf(v: DateValue | null): DateForm {
  const f: DateForm = {
    startDay: v ? dayPart(v.start) : "",
    startTime: v ? timePart(v.start) : "",
    endDay: v?.end ? dayPart(v.end) : "",
    endTime: v?.end ? timePart(v.end) : "",
    withEnd: !!v?.end,
    withTime: !!v && timePart(v.start) !== "",
  };
  if (f.withTime && f.withEnd && !f.endTime) {
    if (f.endDay === f.startDay) Object.assign(f, newEnd(f));
    else f.endTime = f.startTime;
  }
  return f;
}

/** The start moved: the end moves with it, so the range keeps its length. Only whole values
 *  count; while a field is half typed, nothing else changes. */
export function moveStart(f: DateForm, to: { startDay?: string; startTime?: string }): DateForm {
  const next = { ...f, ...to };
  const timed = f.withTime && isTime(f.startTime) && isTime(next.startTime) && isTime(f.endTime);
  if (!f.withEnd || !isDay(f.startDay) || !isDay(next.startDay) || !isDay(f.endDay)) return next;
  const by = timed ? toMinutes(next.startDay, next.startTime) - toMinutes(f.startDay, f.startTime) : toMinutes(next.startDay) - toMinutes(f.startDay);
  if (by === 0) return next;
  const e = fromMinutes(toMinutes(f.endDay, timed ? f.endTime : "") + by);
  return { ...next, endDay: e.day, endTime: timed ? e.time : f.endTime };
}

/** "End date" turned on or off. Turned on, the end starts where a new one would: an hour after
 *  the start with a time, the start's day without, unless the one it had still fits. */
export function setWithEnd(f: DateForm, on: boolean): DateForm {
  const next = { ...f, withEnd: on };
  if (!on || !isDay(f.startDay)) return next;
  if (!isDay(f.endDay) || (f.withTime && !isTime(f.endTime)) || endsBeforeStart(next)) return { ...next, ...newEnd(f) };
  return next;
}

/** "Include time" turned on or off. Turned on, a date without a time gets 9:00 AM, and its end
 *  an hour later (or the same time, on a later day). */
export function setWithTime(f: DateForm, on: boolean): DateForm {
  const next = { ...f, withTime: on };
  if (!on) return next;
  if (!isTime(next.startTime)) next.startTime = FIRST_TIME;
  if (next.withEnd && isDay(next.endDay) && !isTime(next.endTime)) {
    if (next.endDay === next.startDay) Object.assign(next, newEnd(next));
    else next.endTime = next.startTime;
  }
  return next;
}

/** Whether the end comes before the start: such a range isn't saved. */
export function endsBeforeStart(f: DateForm): boolean {
  if (!f.withEnd || !isDay(f.startDay) || !isDay(f.endDay)) return false;
  if (f.endDay !== f.startDay) return f.endDay < f.startDay;
  return f.withTime && isTime(f.startTime) && isTime(f.endTime) && f.endTime < f.startTime;
}

/** The value the form says, or null for none (no start day). Times go on both ends or neither. */
export function valueOf(f: DateForm): DateValue | null {
  if (!isDay(f.startDay)) return null;
  const timed = f.withTime && isTime(f.startTime);
  const start = timed ? `${f.startDay}T${f.startTime}` : f.startDay;
  if (!f.withEnd || !isDay(f.endDay)) return { start, end: null };
  const end = timed ? `${f.endDay}T${isTime(f.endTime) ? f.endTime : f.startTime}` : f.endDay;
  return { start, end };
}

// ---- The date editor's calendar ----

/** Which end a click on the calendar sets next: with an end date, the start and then the end, as
 *  in Notion. */
export type Picking = "start" | "end";

/** A day clicked on the calendar. Without an end, it's the date (its time kept). With one, the
 *  first click is the start (the end moving after it if it was before) and the second the end;
 *  an end clicked before the start makes the two swap, so the range is always in order. */
export function pickDay(f: DateForm, day: string, picking: Picking): { form: DateForm; next: Picking } {
  if (!f.withEnd) return { form: { ...f, startDay: day }, next: "start" };
  if (picking === "start" || !isDay(f.startDay)) {
    let next: DateForm = { ...f, startDay: day };
    if (!isDay(next.endDay) || next.endDay < day) next = { ...next, endDay: day };
    if (endsBeforeStart(next)) next = { ...next, ...newEnd(next) };
    return { form: next, next: "end" };
  }
  if (day < f.startDay) return { form: { ...f, startDay: day, endDay: f.startDay }, next: "start" };
  let next: DateForm = { ...f, endDay: day };
  if (endsBeforeStart(next)) next = { ...next, ...newEnd(next) };
  return { form: next, next: "start" };
}

/** The weeks a month's calendar shows (`YYYY-MM`), Monday first: every day of the month, and
 *  the days of the months either side that fill its first and last weeks. */
export function monthWeeks(month: string): string[][] {
  const [y = 1970, m = 1] = month.split("-").map(Number);
  const first = utc(y, m, 1);
  const lead = (first.getUTCDay() + 6) % 7;
  const start = toMinutes(`${pad(y, 4)}-${pad(m)}-01`) - lead * DAY;
  const weeks: string[][] = [];
  for (let w = 0; w < 6; w++) {
    const week = Array.from({ length: 7 }, (_, d) => fromMinutes(start + (w * 7 + d) * DAY).day);
    if (w > 0 && !week.some((d) => d.startsWith(month))) break;
    weeks.push(week);
  }
  return weeks;
}

/** The month `by` months from `month` (`YYYY-MM`). */
export function addMonths(month: string, by: number): string {
  const [y = 1970, m = 1] = month.split("-").map(Number);
  const n = y * 12 + (m - 1) + by;
  return `${pad(Math.floor(n / 12), 4)}-${pad((n % 12) + 1)}`;
}
