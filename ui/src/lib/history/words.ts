// SPDX-License-Identifier: AGPL-3.0-or-later

// How history reads: times ("19 Sep at 12:02", "Today at 09:14") and who made a version.

import { dayAt, daysBetween, wallClock } from "../../core/time";
import type { HistoryVersion } from "../../core/types";
import { t } from "../i18n/i18n";

/** The short months' names, made when shown, once the language is in (lib/i18n). */
const months = () => [
  t("Jan"),
  t("Feb"),
  t("Mar"),
  t("Apr"),
  t("May"),
  t("Jun"),
  t("Jul"),
  t("Aug"),
  t("Sep"),
  t("Oct"),
  t("Nov"),
  t("Dec"),
];

/** A day and a short month ("19 Sep"), with the year after when it's given: `month` is 1 to 12. */
export function dayMonth(day: number, month: number, year?: number): string {
  const parts = { day, month: months()[month - 1]!, year: year ?? "" };
  return year === undefined ? t("{day} {month}", parts) : t("{day} {month} {year}", parts);
}

/** A version's time, from Unix seconds, on the app's clock (core/time). */
export function versionTime(seconds: number, now = new Date(), tz?: string): string {
  if (!seconds) return t("an unknown time");
  const d = wallClock(seconds * 1000, tz);
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(d.hour)}:${pad(d.minute)}`;
  const days = daysBetween(dayAt(seconds * 1000, tz), dayAt(now, tz));
  if (days === 0) return t("Today at {time}", { time });
  if (days === 1) return t("Yesterday at {time}", { time });
  const date = dayMonth(d.day, d.month, d.year === wallClock(now, tz).year ? undefined : d.year);
  return t("{date} at {time}", { date, time });
}

/** Who made a version, and how: "Sam · MacBook, iPhone", "Imported from Notion by Sam". */
export function authorLine(v: HistoryVersion): string {
  if (v.kind.type === "earlier") return t("No time or person was recorded");
  const a = v.author;
  const who = a ? (a.you ? (a.name === "You" ? t("You") : t("{name} (you)", { name: a.name })) : a.name) : t("Someone");
  const devices = v.devices.length > 0 ? ` · ${v.devices.join(", ")}` : "";
  switch (v.kind.type) {
    case "created":
      return `${t("Created by {who}", { who })}${devices}`;
    case "import":
      return v.kind.source === "notion" ? t("Imported from Notion by {who}", { who }) : t("Imported from Markdown by {who}", { who });
    case "folder":
      return t("{who} · via Markdown folder", { who });
    case "agent":
      return t("{agent} for {who}", { agent: a?.agent ?? t("An agent"), who });
    case "meeting":
      return t("Meeting notes for {who}", { who });
    case "restore":
      return t("{who} restored the version from {time}", { who, time: versionTime(v.kind.from) });
    default:
      return `${who}${devices}`;
  }
}
