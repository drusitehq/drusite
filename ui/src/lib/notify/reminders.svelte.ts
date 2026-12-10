// SPDX-License-Identifier: AGPL-3.0-or-later

// Meeting reminders, as Notion's "Join and transcribe": a few minutes before each event of the
// connected calendars (lib/calendar/feed.svelte.ts), the event's title, time and call, with Join
// and transcribe (open the call, the event's meeting notes, and start transcribing into them),
// Transcribe only, Join only, and Snooze. The platform shows them (lib/notify/shell.ts, and the
// apps' crates/drusite-app/src/shell.rs): phones schedule them with the system ahead of time, so
// they come with the app closed and no push service.

import type { ShellReminder } from "../../core/client";
import { type CalEvent, time } from "../calendar/feed.svelte";
import { t } from "../i18n/i18n";

const KEYS = { on: "drusite.notify.meetings", lead: "drusite.notify.lead" };

function stored(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** This device's choices: kept on the device, as a phone and a laptop often want different ones. */
export const reminderPrefs = $state({
  on: stored(KEYS.on) !== "0",
  /** Minutes before the start. */
  lead: Number(stored(KEYS.lead) ?? "2"),
});

export function setReminderPrefs(p: { on?: boolean; lead?: number }): void {
  if (p.on !== undefined) reminderPrefs.on = p.on;
  if (p.lead !== undefined) reminderPrefs.lead = p.lead;
  try {
    localStorage.setItem(KEYS.on, reminderPrefs.on ? "1" : "0");
    localStorage.setItem(KEYS.lead, String(reminderPrefs.lead));
  } catch {
    // Private browsing: for as long as the page is open.
  }
}

export const LEADS = [0, 1, 2, 5, 10, 15];

/** The video service a call link is on, for its icon and name. */
export function provider(url: string | null): "zoom" | "meet" | "teams" | "webex" | "" {
  if (!url) return "";
  let host: string;
  try {
    host = new URL(url).hostname.toLowerCase();
  } catch {
    return "";
  }
  if (host === "zoom.us" || host.endsWith(".zoom.us") || host.endsWith(".zoom.com")) return "zoom";
  if (host === "meet.google.com") return "meet";
  if (host === "teams.microsoft.com" || host === "teams.live.com") return "teams";
  if (host.endsWith(".webex.com")) return "webex";
  return "";
}

export const PROVIDER_NAMES = { zoom: "Zoom", meet: "Google Meet", teams: "Microsoft Teams", webex: "Webex", "": "" } as const;

/** "10:00 → 10:30 AM · Zoom": the start's AM or PM left out when the end's is the same. */
export function span(e: CalEvent): string {
  const p = PROVIDER_NAMES[provider(e.meetingUrl)];
  const start = time(e.start);
  const end = time(e.end);
  const half = (s: string) => / ?([AP]M)$/i.exec(s)?.[1];
  const from = half(start) && half(start) === half(end) ? start.replace(/ ?[AP]M$/i, "") : start;
  return `${from} → ${end}${p ? ` · ${p}` : e.meetingUrl ? ` · ${t("Video call")}` : ""}`;
}

/** How many reminders a platform is given at once: iOS keeps at most 64 waiting. */
const AT_MOST = 40;

/** The reminders for `events`: timed events still to start, soonest first. One that's already
 *  due comes now; the platform shows each event's reminder once (by its ID and start), however
 *  often the list is given again. */
export function remindersFor(events: CalEvent[], prefs: { on: boolean; lead: number }, now = Date.now()): ShellReminder[] {
  if (!prefs.on) return [];
  return events
    .filter((e) => !e.allDay && new Date(e.start).getTime() > now - 60_000)
    .sort((a, b) => a.start.localeCompare(b.start))
    .slice(0, AT_MOST)
    .map((e) => {
      const start = new Date(e.start).getTime();
      return {
        id: e.id,
        title: e.title || t("Meeting"),
        body: span(e),
        at: Math.max(start - prefs.lead * 60_000, now),
        start,
        provider: provider(e.meetingUrl),
        link: !!e.meetingUrl,
        data: JSON.stringify(e),
      };
    });
}
