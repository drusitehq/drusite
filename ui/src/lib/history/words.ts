// SPDX-License-Identifier: AGPL-3.0-or-later

// How history reads: times ("19 Sep at 12:02", "Today at 09:14") and who made a version.

import type { HistoryVersion } from "../../core/types";

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** A version's time, from Unix seconds. */
export function versionTime(seconds: number, now = new Date()): string {
  if (!seconds) return "an unknown time";
  const d = new Date(seconds * 1000);
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  const day = (x: Date) => `${x.getFullYear()}-${x.getMonth()}-${x.getDate()}`;
  if (day(d) === day(now)) return `Today at ${time}`;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (day(d) === day(yesterday)) return `Yesterday at ${time}`;
  const year = d.getFullYear() === now.getFullYear() ? "" : ` ${d.getFullYear()}`;
  return `${d.getDate()} ${MONTHS[d.getMonth()]}${year} at ${time}`;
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
