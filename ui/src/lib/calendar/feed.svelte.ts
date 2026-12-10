// SPDX-License-Identifier: AGPL-3.0-or-later

// Connected calendars' events, as the server fetches them for this device
// (crates/drusite-server/src/calendars): the next two weeks, asked for again every five minutes,
// when the window comes back, and after a calendar is connected or hidden. Nothing is kept once
// the app closes; the server keeps no events either.

import type { CoreClient } from "../../core/client";
import { clockAt, dayAt, daysBetween, formatTime, startOfDay, today } from "../../core/time";
import type { CalendarEvent as NoteEvent } from "../../core/types";
import { dateOf } from "../../journal/dates";
import { locale, t } from "../i18n/i18n";

export type CalEvent = {
  id: string;
  title: string;
  /** RFC 3339, or YYYY-MM-DD for an all-day event (whose `end` is the day after its last). */
  start: string;
  end: string;
  allDay: boolean;
  location: string | null;
  attendees: { name: string | null; email: string | null }[];
  meetingUrl: string | null;
  link: string | null;
  calendar: string;
  calendarName: string;
  color: string | null;
};

export type CalProblem = { account: string; name: string; message: string; reconnect: boolean };

export type CalAccount = {
  id: string;
  kind: "google" | "microsoft" | "caldav" | "ics";
  name: string;
  url: string | null;
  problem: string | null;
  calendars: { id: string; name: string; color: string | null; shown: boolean }[];
};

export type CalOverview = { enabled: boolean; google: boolean; microsoft: boolean; accounts: CalAccount[] };

const DAYS = 14;
const EVERY = 5 * 60_000;

/**
 * The day an event starts on, `YYYY-MM-DD`: a timed event's on the app's clock (core/time), an
 * all-day event's as its calendar says, wherever you are.
 */
export function startDate(e: CalEvent): string {
  return e.allDay ? e.start.slice(0, 10) : dayAt(e.start);
}

/** When an event is, as the sidebar says it: "Today 3:30 PM", "Tomorrow", "Wed 6:00 PM", "Dec 9". */
export function when(e: CalEvent, now = new Date()): string {
  const start = startDate(e);
  const days = daysBetween(dayAt(now), start);
  // A holder for naming the date, not an instant: no zone to apply.
  const day = dateOf(start);
  const name =
    days <= 0 ? t("Today") : days === 1 ? t("Tomorrow") : days < 7 ? day.toLocaleDateString(locale(), { weekday: "short" }) : day.toLocaleDateString(locale(), { month: "short", day: "numeric" });
  if (e.allDay) return name;
  return t("{day} {time}", { day: name, time: time(e.start) });
}

export function time(iso: string): string {
  return formatTime(iso, { hour: "numeric", minute: "2-digit" });
}

/** An event as the core makes its meeting notes from it: times on the app's clock. */
export function forNote(e: CalEvent): NoteEvent {
  // `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` on the app's clock.
  const local = (iso: string, allDay: boolean) => (allDay ? iso.slice(0, 10) : clockAt(iso));
  return {
    id: e.id,
    title: e.title,
    start: local(e.start, e.allDay),
    end: e.allDay ? null : local(e.end, false),
    attendees: e.attendees.map((a) => a.name || a.email || "").filter(Boolean),
    people: e.attendees.filter((a) => a.name || a.email).map((a) => ({ name: a.name, email: a.email })),
    meetingUrl: e.meetingUrl,
    link: e.link,
  };
}

/** Whether an event is over. */
export function over(e: CalEvent, now = new Date()): boolean {
  // An all-day event ends as its last day does, here.
  if (e.allDay) return startOfDay(e.end.slice(0, 10)) <= now.getTime();
  return new Date(e.end) <= now;
}

class Feed {
  events = $state<CalEvent[]>([]);
  problems = $state<CalProblem[]>([]);
  /** Whether any calendar is connected: null until known. */
  connected = $state<boolean | null>(null);
  loading = $state(false);
  private client: CoreClient | null = null;
  private timer: ReturnType<typeof setInterval> | undefined;

  /** Starts asking, for a device signed in to a server; stops for one that isn't. */
  start(client: CoreClient | null) {
    clearInterval(this.timer);
    this.client = client;
    if (!client) {
      this.events = [];
      this.problems = [];
      this.connected = null;
      return;
    }
    void this.refresh();
    this.timer = setInterval(() => void this.refresh(), EVERY);
  }

  async refresh(fresh = false) {
    const c = this.client;
    if (!c || this.loading) return;
    this.loading = true;
    try {
      const overview = await c.api<CalOverview>("GET", "api/v1/calendars");
      this.connected = overview.accounts.some((a) => a.calendars.some((x) => x.shown));
      if (!this.connected) {
        this.events = [];
        this.problems = [];
        return;
      }
      // From the start of today in the app's time zone.
      const from = new Date(startOfDay(today()));
      const to = new Date(from.getTime() + DAYS * 86_400_000);
      const iso = (d: Date) => d.toISOString().replace(/\.\d{3}Z$/, "Z");
      const got = await c.api<{ events: CalEvent[]; problems: CalProblem[] }>(
        "GET",
        `api/v1/calendars/events?from=${iso(from)}&to=${iso(to)}${fresh ? "&fresh=true" : ""}`,
      );
      if (this.client !== c) return;
      this.events = got.events;
      this.problems = got.problems;
    } catch {
      // An older server, or offline: nothing to show, nothing to say.
      this.connected = this.connected ?? false;
    } finally {
      this.loading = false;
    }
  }
}

export const feed = new Feed();
