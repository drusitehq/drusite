// SPDX-License-Identifier: AGPL-3.0-or-later

// Connected calendars' events, as the server fetches them for this device
// (crates/drusite-server/src/calendars): the next two weeks, asked for again every five minutes,
// when the window comes back, and after a calendar is connected or hidden. Nothing is kept once
// the app closes; the server keeps no events either.

import type { CoreClient } from "../../core/client";
import type { CalendarEvent as NoteEvent } from "../../core/types";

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

/** The local day an event starts on, at midnight. */
export function startDay(e: CalEvent): Date {
  if (e.allDay) {
    const [y, m, d] = e.start.split("-").map(Number);
    return new Date(y!, m! - 1, d!);
  }
  const s = new Date(e.start);
  return new Date(s.getFullYear(), s.getMonth(), s.getDate());
}

/** When an event is, as the sidebar says it: "Today 3:30 PM", "Tomorrow", "Wed 6:00 PM", "Dec 9". */
export function when(e: CalEvent, now = new Date()): string {
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const day = startDay(e);
  const days = Math.round((day.getTime() - today.getTime()) / 86_400_000);
  const name =
    days <= 0 ? "Today" : days === 1 ? "Tomorrow" : days < 7 ? day.toLocaleDateString(undefined, { weekday: "short" }) : day.toLocaleDateString(undefined, { month: "short", day: "numeric" });
  if (e.allDay) return name;
  return `${name} ${time(e.start)}`;
}

export function time(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
}

/** An event as the core makes its meeting notes from it: times on this device's clock. */
export function forNote(e: CalEvent): NoteEvent {
  // `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM` on this device's clock.
  const two = (n: number) => String(n).padStart(2, "0");
  const local = (iso: string, allDay: boolean) => {
    if (allDay) return iso.slice(0, 10);
    const d = new Date(iso);
    return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
  };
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
  if (e.allDay) {
    const [y, m, d] = e.end.split("-").map(Number);
    return new Date(y!, m! - 1, d!) <= now;
  }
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
      const now = new Date();
      const from = new Date(now.getFullYear(), now.getMonth(), now.getDate());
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
