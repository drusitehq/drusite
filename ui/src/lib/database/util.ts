// SPDX-License-Identifier: AGPL-3.0-or-later

// Shared pieces of the database views: property kinds' names and icons, empty values, and
// reading what a person typed into a cell.

import type {
  Cell,
  Color,
  Layout,
  NumberFormat,
  PropertyDef,
  PropertyKind,
  RollupFunction,
  RowView,
  Schema,
  SelectOption,
  Value,
} from "../../core/types";
import { today } from "../../core/time";
import type { IconName } from "../icons/icons";

export type KindName = PropertyKind["type"];

/** Where a kind is listed in the type list: by what fills it in, roughly. */
export type KindGroup = "basic" | "advanced" | "auto";

/** The kinds a person can pick when adding a property, in Notion's order, in their groups. */
export const KINDS: { type: KindName; label: string; icon: IconName; group: KindGroup }[] = [
  { type: "text", label: "Text", icon: "type", group: "basic" },
  { type: "number", label: "Number", icon: "hash", group: "basic" },
  { type: "select", label: "Select", icon: "circle-dot", group: "basic" },
  { type: "multiSelect", label: "Multi-select", icon: "tags", group: "basic" },
  { type: "status", label: "Status", icon: "circle-check-big", group: "basic" },
  { type: "date", label: "Date", icon: "calendar", group: "basic" },
  { type: "people", label: "Person", icon: "users", group: "basic" },
  { type: "files", label: "Files & media", icon: "paperclip", group: "basic" },
  { type: "checkbox", label: "Checkbox", icon: "square-check", group: "basic" },
  { type: "url", label: "URL", icon: "link", group: "basic" },
  { type: "email", label: "Email", icon: "at-sign", group: "basic" },
  { type: "phone", label: "Phone", icon: "phone", group: "basic" },
  // Worked out, or linked to another database.
  { type: "formula", label: "Formula", icon: "sigma", group: "advanced" },
  { type: "relation", label: "Relation", icon: "arrow-up-right", group: "advanced" },
  { type: "rollup", label: "Rollup", icon: "chart-column", group: "advanced" },
  // Filled in by Drusite.
  { type: "createdTime", label: "Created time", icon: "clock", group: "auto" },
  { type: "createdBy", label: "Created by", icon: "user", group: "auto" },
  { type: "editedTime", label: "Last edited time", icon: "clock", group: "auto" },
  { type: "editedBy", label: "Last edited by", icon: "user", group: "auto" },
  { type: "uniqueId", label: "ID", icon: "fingerprint", group: "auto" },
];

/** The kinds as the type list shows them (`PickList`), under their groups' names. */
export const KIND_LIST = (
  [
    ["basic", "Basic"],
    ["advanced", "Advanced"],
    ["auto", "Automatic"],
  ] as const
).map(([group, label]) => ({
  label,
  options: KINDS.filter((k) => k.group === group).map((k) => ({ value: k.type, label: k.label, icon: k.icon })),
}));

export function kindIcon(kind: PropertyKind): IconName {
  if (kind.type === "title") return "type";
  if (kind.type === "number" && kind.format === "duration") return "clock";
  return KINDS.find((k) => k.type === kind.type)?.icon ?? "type";
}

export function kindLabel(kind: PropertyKind): string {
  if (kind.type === "title") return "Title";
  return KINDS.find((k) => k.type === kind.type)?.label ?? kind.type;
}

/** A fresh kind of `type`, with the settings Notion starts it with. */
export function newKind(type: KindName, schema: Schema): PropertyKind {
  switch (type) {
    case "number":
      return { type, format: "number" };
    case "relation":
      return { type, database: schema.database, twin: null, mirror: false, single: false };
    case "rollup": {
      const rel = schema.properties.find((p) => p.kind.type === "relation");
      return { type, relation: rel?.id ?? "", target: "title", function: "count_all" };
    }
    case "formula":
      return { type, expression: "" };
    case "uniqueId":
      return { type, prefix: null };
    default:
      return { type } as PropertyKind;
  }
}

export const LAYOUTS: { layout: Layout; label: string; icon: IconName }[] = [
  { layout: "table", label: "Table", icon: "table" },
  { layout: "board", label: "Board", icon: "square-kanban" },
  { layout: "calendar", label: "Calendar", icon: "calendar" },
  { layout: "list", label: "List", icon: "list" },
  { layout: "gallery", label: "Gallery", icon: "layout-grid" },
];

export const COLORS: Color[] = ["default", "gray", "brown", "orange", "yellow", "green", "blue", "purple", "pink", "red"];

export const NUMBER_FORMATS: { value: NumberFormat; label: string }[] = [
  { value: "number", label: "Number" },
  { value: "number_with_commas", label: "Number with commas" },
  { value: "percent", label: "Percent" },
  { value: "duration", label: "Duration" },
  { value: "dollar", label: "US dollar" },
  { value: "euro", label: "Euro" },
  { value: "pound", label: "Pound" },
  { value: "yen", label: "Yen" },
  { value: "rupee", label: "Rupee" },
  { value: "won", label: "Won" },
  { value: "yuan", label: "Yuan" },
  { value: "canadian_dollar", label: "Canadian dollar" },
  { value: "australian_dollar", label: "Australian dollar" },
  { value: "franc", label: "Swiss franc" },
  { value: "real", label: "Real" },
  { value: "krona", label: "Krona" },
];

export const ROLLUPS: { value: RollupFunction; label: string }[] = [
  { value: "show_original", label: "Show original" },
  { value: "show_unique", label: "Show unique values" },
  { value: "count_all", label: "Count all" },
  { value: "count_values", label: "Count values" },
  { value: "count_unique_values", label: "Count unique values" },
  { value: "count_empty", label: "Count empty" },
  { value: "count_not_empty", label: "Count not empty" },
  { value: "percent_empty", label: "Percent empty" },
  { value: "percent_not_empty", label: "Percent not empty" },
  { value: "sum", label: "Sum" },
  { value: "average", label: "Average" },
  { value: "median", label: "Median" },
  { value: "min", label: "Min" },
  { value: "max", label: "Max" },
  { value: "range", label: "Range" },
  { value: "earliest_date", label: "Earliest date" },
  { value: "latest_date", label: "Latest date" },
  { value: "date_range", label: "Date range" },
  { value: "checked", label: "Checked" },
  { value: "unchecked", label: "Unchecked" },
  { value: "percent_checked", label: "Percent checked" },
  { value: "percent_unchecked", label: "Percent unchecked" },
];

/** A short random ID, as the core makes them. */
export function shortId(): string {
  const a = "abcdefghijklmnopqrstuvwxyz0123456789";
  const bytes = crypto.getRandomValues(new Uint8Array(8));
  return Array.from(bytes, (b) => a[b % a.length]).join("");
}

export function cellOf(row: RowView, prop: string): Cell | undefined {
  return row.cells.find((c) => c.property === prop);
}

export function option(p: PropertyDef, id: string): SelectOption | undefined {
  return p.options.find((o) => o.id === id);
}

/** Whether a cell can be edited (rather than being computed). */
export function editable(p: PropertyDef): boolean {
  switch (p.kind.type) {
    case "formula":
    case "rollup":
    case "createdTime":
    case "createdBy":
    case "editedTime":
    case "editedBy":
    case "uniqueId":
      return false;
    default:
      return true;
  }
}

/** A number of seconds in words, as the core shows a duration: `45 s`, `42 min`, `1 h 05 min`. */
export function durationWords(seconds: number): string {
  const s = Math.round(Math.max(0, seconds));
  if (s < 60) return `${s} s`;
  const m = Math.floor((s + 30) / 60);
  if (s < 3600) return `${m} min`;
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
}

/** Seconds from a typed duration: `42 min`, `1 h 5 min`, `1:05:00`, `42:10`, or minutes alone. */
export function parseDuration(text: string): number | null {
  const t = text.trim().toLowerCase();
  if (/^\d+(:\d{1,2}){1,2}$/.test(t)) {
    const parts = t.split(":").map(Number);
    return parts.reduce((total, n) => total * 60 + n, 0);
  }
  if (/^\d+(\.\d+)?$/.test(t)) return Math.round(Number(t) * 60);
  const unit: Record<string, number> = { h: 3600, hr: 3600, hrs: 3600, hour: 3600, hours: 3600, m: 60, min: 60, mins: 60, minute: 60, minutes: 60, s: 1, sec: 1, secs: 1, second: 1, seconds: 1 };
  let total = 0;
  let any = false;
  for (const [, n, u] of t.matchAll(/(\d+(?:\.\d+)?)\s*([a-z]+)/g)) {
    const k = unit[u!];
    if (!k) return null;
    total += Number(n) * k;
    any = true;
  }
  return any ? Math.round(total) : null;
}

/** Reads a typed value for a simple property; null means "clear it". */
export function parseTyped(kind: PropertyKind, text: string): Value | null {
  const t = text.trim();
  if (t === "") return null;
  switch (kind.type) {
    case "text":
      return { type: "text", value: text };
    case "number": {
      if (kind.format === "duration") {
        const seconds = parseDuration(t);
        return seconds === null ? null : { type: "number", value: seconds };
      }
      const n = Number(t.replace(/[,$€£¥%\s]/g, ""));
      if (!Number.isFinite(n)) return null;
      return { type: "number", value: kind.format === "percent" && t.endsWith("%") ? n / 100 : n };
    }
    case "url":
      return { type: "url", value: t };
    case "email":
      return { type: "email", value: t };
    case "phone":
      return { type: "phone", value: t };
    default:
      return null;
  }
}

/** The text a simple cell edits as. */
export function editText(cell: Cell | undefined, kind?: PropertyKind): string {
  const v = cell?.value;
  if (!v) return "";
  if (v.type === "number" && kind?.type === "number" && kind.format === "duration") return durationWords(v.value);
  switch (v.type) {
    case "text":
    case "url":
    case "email":
    case "phone":
      return v.value;
    case "number":
      return String(v.value);
    default:
      return cell?.text ?? "";
  }
}

/** Today as YYYY-MM-DD, the person's own day, in the app's time zone. */
export function todayIso(): string {
  return today();
}

export const PHONE = () => window.matchMedia?.("(max-width: 700px)").matches ?? false;
