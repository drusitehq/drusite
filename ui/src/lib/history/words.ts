// SPDX-License-Identifier: AGPL-3.0-or-later

// How history reads: times ("19 Sep at 12:02", "Today at 09:14") and who made a version.

import { dayAt, daysBetween, wallClock } from "../../core/time";
import type { HistoryVersion } from "../../core/types";

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** A version's time, from Unix seconds, on the app's clock (core/time). */
export function versionTime(seconds: number, now = new Date(), tz?: string): string {
  if (!seconds) return "an unknown time";
  const d = wallClock(seconds * 1000, tz);
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(d.hour)}:${pad(d.minute)}`;
  const days = daysBetween(dayAt(seconds * 1000, tz), dayAt(now, tz));
  if (days === 0) return `Today at ${time}`;
  if (days === 1) return `Yesterday at ${time}`;
  const year = d.year === wallClock(now, tz).year ? "" : ` ${d.year}`;
  return `${d.day} ${MONTHS[d.month - 1]}${year} at ${time}`;
}

/** Who made a version, and how: "Sam · MacBook, iPhone", "Imported from Notion by Sam". */
export function authorLine(v: HistoryVersion): string {
  if (v.kind.type === "earlier") return "No time or person was recorded";
  const a = v.author;
  const who = a ? (a.you ? (a.name === "You" ? "You" : `${a.name} (you)`) : a.name) : "Someone";
  const devices = v.devices.length > 0 ? ` · ${v.devices.join(", ")}` : "";
  switch (v.kind.type) {
    case "created":
      return `Created by ${who}${devices}`;
    case "import":
      return `Imported from ${v.kind.source === "notion" ? "Notion" : "Markdown"} by ${who}`;
    case "folder":
      return `${who} · via Markdown folder`;
    case "agent":
      return `${a?.agent ?? "An agent"} for ${who}`;
    case "meeting":
      return `Meeting notes for ${who}`;
    case "restore":
      return `${who} restored the version from ${versionTime(v.kind.from)}`;
    default:
      return `${who}${devices}`;
  }
}
