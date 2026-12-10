// SPDX-License-Identifier: AGPL-3.0-or-later

// The time zone the app tells time in. It follows the device's, and keeps following it when the
// device moves, unless Settings → Language & region pins one. The choice is this device's, as the
// theme is (theme.ts): `localStorage["drusite.timeZone"]` holds an IANA name, or nothing for
// automatic.
//
// Only instants are shifted: an event's start, a version's time, "now". A calendar date
// (`YYYY-MM-DD`: a database date, a journal day) and a date-time typed without a zone are what was
// written, and are shown as written.
//
// While automatic, every helper does exactly what the platform does on its own (the Date's local
// getters, Intl with no `timeZone`), so nothing differs from before there was a choice.

import { createSubscriber } from "svelte/reactivity";
import { locale } from "../lib/i18n/i18n";

const KEY = "drusite.timeZone";

/** An instant: a Date, milliseconds since 1970, or an RFC 3339 string. */
export type When = Date | number | string;

/** The device's own zone, as the system says it now. */
export function deviceZone(): string {
  try {
    return new Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** Whether this engine knows `name` as a time zone. */
export function knownZone(name: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: name });
    return true;
  } catch {
    return false;
  }
}

function stored(): string | null {
  try {
    const v = localStorage.getItem(KEY);
    return v && knownZone(v) ? v : null;
  } catch {
    // No storage here (a worker), or it's blocked: follow the device.
    return null;
  }
}

// Plain TypeScript, not a `.svelte.ts` module with runes: the browser tests import the journal's
// dates (which use this) into Node. Svelte still sees it: whatever reads the zone inside a
// component or `$derived` subscribes, and runs again when it changes.
const zone: { chosen: string | null; device: string } = { chosen: stored(), device: deviceZone() };
const listeners = new Set<() => void>();
const track = createSubscriber((update) => {
  listeners.add(update);
  return () => listeners.delete(update);
});

function change(next: Partial<typeof zone>) {
  if ((next.chosen === undefined || next.chosen === zone.chosen) && (next.device === undefined || next.device === zone.device)) return;
  Object.assign(zone, next);
  for (const update of listeners) update();
}

/** The zone picked in Settings, or null while following the device. */
export function chosenZone(): string | null {
  track();
  return zone.chosen;
}

/** The zone in use. Read in a component, it updates when either changes. */
export function timeZone(): string {
  track();
  return zone.chosen ?? zone.device;
}

/** Pins a zone, or follows the device again with null. */
export function setTimeZone(name: string | null) {
  if (name !== null && !knownZone(name)) return;
  try {
    if (name === null) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, name);
  } catch {
    // Kept for this session only.
  }
  change({ chosen: name, device: deviceZone() });
}

/**
 * Notices the device moving to another zone (there's no event for it: looked at when the window
 * comes back, and every minute), and a choice made in another window.
 */
export function watchTimeZone(): () => void {
  const look = () => change({ device: deviceZone() });
  const storage = (e: StorageEvent) => {
    if (e.key === KEY || e.key === null) change({ chosen: stored() });
  };
  const timer = setInterval(look, 60_000);
  document.addEventListener("visibilitychange", look);
  window.addEventListener("focus", look);
  window.addEventListener("storage", storage);
  return () => {
    clearInterval(timer);
    document.removeEventListener("visibilitychange", look);
    window.removeEventListener("focus", look);
    window.removeEventListener("storage", storage);
  };
}

/**
 * The `timeZone` to tell time in: the one given, the chosen one, or undefined while following the
 * device, which leaves it to the platform. Tracked, so a component re-renders when either moves.
 */
function using(tz: string | undefined): string | undefined {
  if (tz !== undefined) return tz;
  track();
  return zone.chosen ?? undefined;
}

const ms = (at: When): number => (at instanceof Date ? at.getTime() : typeof at === "number" ? at : new Date(at).getTime());
const pad = (n: number, width = 2) => String(n).padStart(width, "0");

/** A moment as a clock on the wall reads it. `month` is 1–12; `weekday` 0 (Sunday) to 6. */
export type Wall = { year: number; month: number; day: number; hour: number; minute: number; second: number; weekday: number };

const WEEKDAY: Record<string, number> = { Sun: 0, Mon: 1, Tue: 2, Wed: 3, Thu: 4, Fri: 5, Sat: 6 };
const readers = new Map<string, Intl.DateTimeFormat>();

function reader(tz: string): Intl.DateTimeFormat {
  let f = readers.get(tz);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone: tz,
      hourCycle: "h23",
      weekday: "short",
      year: "numeric",
      month: "numeric",
      day: "numeric",
      hour: "numeric",
      minute: "numeric",
      second: "numeric",
    });
    readers.set(tz, f);
  }
  return f;
}

/** What the zone's clock reads at `at`. */
export function wallClock(at: When, tz?: string): Wall {
  const t = ms(at);
  const z = using(tz);
  if (z === undefined) {
    const d = new Date(t);
    return {
      year: d.getFullYear(),
      month: d.getMonth() + 1,
      day: d.getDate(),
      hour: d.getHours(),
      minute: d.getMinutes(),
      second: d.getSeconds(),
      weekday: d.getDay(),
    };
  }
  const p: Record<string, string> = {};
  for (const { type, value } of reader(z).formatToParts(new Date(t))) p[type] = value;
  return {
    year: Number(p.year),
    month: Number(p.month),
    day: Number(p.day),
    // Some engines say 24 for midnight, even in h23.
    hour: Number(p.hour) % 24,
    minute: Number(p.minute),
    second: Number(p.second),
    weekday: WEEKDAY[p.weekday ?? "Sun"] ?? 0,
  };
}

/** Minutes the zone is ahead of UTC at `at` (330 in India, −300 in Chicago in summer). */
export function utcOffset(at: When, tz?: string): number {
  const t = ms(at);
  const z = using(tz);
  if (z === undefined) return -new Date(t).getTimezoneOffset();
  const w = wallClock(t, z);
  const asUtc = Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute, w.second);
  return Math.round((asUtc - Math.floor(t / 1000) * 1000) / 60_000);
}

/**
 * The instant the zone's clock reads the given time. As a Date does: a time skipped when the
 * clocks go forward is taken on the old offset (02:30 becomes 03:30), and one that happens twice
 * when they go back is the first.
 */
export function instantAt(year: number, month: number, day: number, hour = 0, minute = 0, second = 0, tz?: string): number {
  const z = using(tz);
  if (z === undefined) return new Date(year, month - 1, day, hour, minute, second).getTime();
  const asUtc = Date.UTC(year, month - 1, day, hour, minute, second);
  const a = asUtc - utcOffset(asUtc, z) * 60_000;
  const b = asUtc - utcOffset(a, z) * 60_000;
  const reads = (t: number) => {
    const w = wallClock(t, z);
    return Date.UTC(w.year, w.month - 1, w.day, w.hour, w.minute, w.second) === asUtc;
  };
  // The offsets just before and after, for a time near a change.
  const early = asUtc - utcOffset(asUtc - 86_400_000, z) * 60_000;
  const late = asUtc - utcOffset(asUtc + 86_400_000, z) * 60_000;
  const fits = [a, b, early, late].filter(reads);
  if (fits.length) return Math.min(...fits);
  // Skipped: on the offset from before the change, which lands after it.
  return Math.max(early, late);
}

/** The day `at` falls on, `YYYY-MM-DD`, on the zone's clock. */
export function dayAt(at: When, tz?: string): string {
  const w = wallClock(at, tz);
  return `${pad(w.year, 4)}-${pad(w.month)}-${pad(w.day)}`;
}

/** Today, `YYYY-MM-DD`, in the zone. */
export function today(tz?: string): string {
  return dayAt(Date.now(), tz);
}

/** `at` as `YYYY-MM-DDTHH:MM` on the zone's clock: how the core is told a time. */
export function clockAt(at: When, tz?: string): string {
  const w = wallClock(at, tz);
  return `${pad(w.year, 4)}-${pad(w.month)}-${pad(w.day)}T${pad(w.hour)}:${pad(w.minute)}`;
}

/** The instant `day` (`YYYY-MM-DD`) starts in the zone. */
export function startOfDay(day: string, tz?: string): number {
  const [y, m, d] = day.split("-").map(Number);
  return instantAt(y!, m!, d!, 0, 0, 0, tz);
}

/** Days from one `YYYY-MM-DD` to another: calendar days, whatever the clocks did between. */
export function daysBetween(from: string, to: string): number {
  const utc = (day: string) => {
    const [y, m, d] = day.split("-").map(Number);
    return Date.UTC(y!, m! - 1, d!);
  };
  return Math.round((utc(to) - utc(from)) / 86_400_000);
}

/** `toLocaleDateString` in the zone. */
export function formatDate(at: When, options?: Intl.DateTimeFormatOptions, tz?: string): string {
  return new Date(ms(at)).toLocaleDateString(locale(), { ...options, timeZone: using(tz) });
}

/** `toLocaleTimeString` in the zone. */
export function formatTime(at: When, options?: Intl.DateTimeFormatOptions, tz?: string): string {
  return new Date(ms(at)).toLocaleTimeString(locale(), { ...options, timeZone: using(tz) });
}

/** `toLocaleString` in the zone. */
export function formatDateTime(at: When, options?: Intl.DateTimeFormatOptions, tz?: string): string {
  return new Date(ms(at)).toLocaleString(locale(), { ...options, timeZone: using(tz) });
}

// ---- The list of zones, for the picker ----

/** A few zones, for an engine that can't list its own. */
const FALLBACK = [
  "Pacific/Honolulu",
  "America/Anchorage",
  "America/Los_Angeles",
  "America/Denver",
  "America/Phoenix",
  "America/Chicago",
  "America/Mexico_City",
  "America/New_York",
  "America/Toronto",
  "America/Bogota",
  "America/Halifax",
  "America/Sao_Paulo",
  "America/Argentina/Buenos_Aires",
  "Atlantic/Azores",
  "Europe/London",
  "Europe/Dublin",
  "Europe/Lisbon",
  "Africa/Lagos",
  "Europe/Paris",
  "Europe/Berlin",
  "Europe/Madrid",
  "Europe/Rome",
  "Europe/Amsterdam",
  "Europe/Stockholm",
  "Europe/Warsaw",
  "Africa/Cairo",
  "Africa/Johannesburg",
  "Europe/Athens",
  "Europe/Helsinki",
  "Europe/Istanbul",
  "Europe/Moscow",
  "Africa/Nairobi",
  "Asia/Riyadh",
  "Asia/Tehran",
  "Asia/Dubai",
  "Asia/Karachi",
  "Asia/Kolkata",
  "Asia/Kathmandu",
  "Asia/Dhaka",
  "Asia/Bangkok",
  "Asia/Jakarta",
  "Asia/Shanghai",
  "Asia/Hong_Kong",
  "Asia/Singapore",
  "Asia/Taipei",
  "Australia/Perth",
  "Asia/Seoul",
  "Asia/Tokyo",
  "Australia/Adelaide",
  "Australia/Brisbane",
  "Australia/Sydney",
  "Pacific/Noumea",
  "Pacific/Auckland",
];

/**
 * Old names some engines still list (and give as the device's zone) for places since renamed:
 * the picker shows the name people know now. Both name the same zone.
 */
const RENAMED: Record<string, string> = {
  "Africa/Asmera": "Africa/Asmara",
  "America/Buenos_Aires": "America/Argentina/Buenos_Aires",
  "America/Catamarca": "America/Argentina/Catamarca",
  "America/Cordoba": "America/Argentina/Cordoba",
  "America/Godthab": "America/Nuuk",
  "America/Indianapolis": "America/Indiana/Indianapolis",
  "America/Jujuy": "America/Argentina/Jujuy",
  "America/Louisville": "America/Kentucky/Louisville",
  "America/Mendoza": "America/Argentina/Mendoza",
  "Asia/Calcutta": "Asia/Kolkata",
  "Asia/Katmandu": "Asia/Kathmandu",
  "Asia/Rangoon": "Asia/Yangon",
  "Asia/Saigon": "Asia/Ho_Chi_Minh",
  "Atlantic/Faeroe": "Atlantic/Faroe",
  "Etc/UTC": "UTC",
  "Europe/Kiev": "Europe/Kyiv",
  "Pacific/Enderbury": "Pacific/Kanton",
  "Pacific/Ponape": "Pacific/Pohnpei",
  "Pacific/Truk": "Pacific/Chuuk",
};
const OLD_NAMES = new Map(Object.entries(RENAMED).map(([old, now]) => [now, old]));

/** A zone's current name ("Asia/Calcutta" → "Asia/Kolkata"), where this engine knows it. */
export function zoneName(name: string): string {
  const now = RENAMED[name];
  return now && knownZone(now) ? now : name;
}

/** Every zone this engine knows, by current names, and UTC; or a short list where it can't say. */
export function allZones(): string[] {
  const list = (Intl as { supportedValuesOf?: (key: string) => string[] }).supportedValuesOf;
  let zones: string[] = [];
  try {
    zones = list?.("timeZone") ?? [];
  } catch {
    // An engine without it.
  }
  if (zones.length === 0) zones = FALLBACK;
  // Not the "Etc/GMT-5" kind some engines list: their signs run backwards (that one is UTC+5),
  // and UTC covers what they're for.
  const places = zones.filter((z) => !z.startsWith("Etc/")).map(zoneName);
  return [...new Set([...places, "UTC"])].filter(knownZone);
}

/** "+05:30", "−06:00", "+00:00": an offset in minutes as the picker shows it. */
export function offsetText(minutes: number): string {
  const sign = minutes < 0 ? "−" : "+";
  const m = Math.abs(minutes);
  return `${sign}${pad(Math.floor(m / 60))}:${pad(m % 60)}`;
}

/** A zone as the picker names it, and the words a search finds it by. */
export type ZoneOption = { value: string; label: string; keywords: string; offset: number };

/** "Asia/Kolkata" → "Asia — Kolkata"; "America/Argentina/Buenos_Aires" → "America — Buenos Aires, Argentina". */
function place(name: string): string {
  const parts = name.split("/").map((p) => p.replace(/_/g, " "));
  if (parts.length === 1) return parts[0]!;
  const [region, ...rest] = parts;
  return `${region === "Indian" ? "Indian Ocean" : region} — ${rest.reverse().join(", ")}`;
}

/** "GMT+5:30", "GMT-6", "GMT": the short way of writing an offset, for searching. */
function gmt(minutes: number): string {
  if (minutes === 0) return "GMT";
  const m = Math.abs(minutes);
  return `GMT${minutes < 0 ? "-" : "+"}${Math.floor(m / 60)}${m % 60 ? `:${pad(m % 60)}` : ""}`;
}

/**
 * The zones for the picker, as "(UTC+05:30) Asia — Kolkata", west to east and by name within an
 * offset (the offset now, daylight saving included). `extra` (the device's, the chosen one) is
 * added when the engine's list leaves it out. Values are current names: look a zone up by
 * `zoneName`.
 */
export function zoneOptions(extra: (string | null)[] = [], at: When = Date.now()): ZoneOption[] {
  const names = new Set(allZones());
  for (const z of extra) if (z && knownZone(z)) names.add(zoneName(z));
  const out: ZoneOption[] = [];
  for (const name of names) {
    const offset = utcOffset(at, name);
    const label = `(UTC${offsetText(offset)}) ${place(name)}`;
    let long = "";
    let own = "";
    try {
      long = new Intl.DateTimeFormat("en-US", { timeZone: name, timeZoneName: "long" }).formatToParts(new Date(ms(at))).find((p) => p.type === "timeZoneName")?.value ?? "";
      // In the app's language too, so a zone can be searched for by the name it has there.
      const lang = locale();
      if (lang) own = new Intl.DateTimeFormat(lang, { timeZone: name, timeZoneName: "long" }).formatToParts(new Date(ms(at))).find((p) => p.type === "timeZoneName")?.value ?? "";
    } catch {
      // No names: the place is enough.
    }
    const keywords = [name, OLD_NAMES.get(name) ?? "", long, own, `UTC${offsetText(offset).replace("−", "-")}`, gmt(offset)].join(" ");
    out.push({ value: name, label, keywords, offset });
  }
  return out.sort((a, b) => a.offset - b.offset || a.label.localeCompare(b.label));
}
