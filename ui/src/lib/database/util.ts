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
import { isWebLink } from "../../editor/links";
import { t } from "../i18n/i18n";
import type { IconName } from "../icons/icons";

export type KindName = PropertyKind["type"];

/** Where a kind is listed in the type list: by what fills it in, roughly. */
export type KindGroup = "basic" | "advanced" | "auto";

/** The kinds a person can pick when adding a property, in Notion's order, in their groups. */
export const KINDS: { type: KindName; label: string; icon: IconName; group: KindGroup }[] = [
  // Lines, as Notion's: the title keeps "type" (kindIcon), so the two aren't the same glyph.
  { type: "text", get label() { return t("Text"); }, icon: "text", group: "basic" },
  { type: "number", get label() { return t("Number"); }, icon: "hash", group: "basic" },
  { type: "select", get label() { return t("Select"); }, icon: "circle-dot", group: "basic" },
  { type: "multiSelect", get label() { return t("Multi-select"); }, icon: "tags", group: "basic" },
  { type: "status", get label() { return t("Status"); }, icon: "circle-check-big", group: "basic" },
  { type: "date", get label() { return t("Date"); }, icon: "calendar", group: "basic" },
  { type: "people", get label() { return t("Person"); }, icon: "users", group: "basic" },
  { type: "files", get label() { return t("Files & media"); }, icon: "paperclip", group: "basic" },
  { type: "checkbox", get label() { return t("Checkbox"); }, icon: "square-check", group: "basic" },
  { type: "url", get label() { return t("URL"); }, icon: "link", group: "basic" },
  { type: "email", get label() { return t("Email"); }, icon: "at-sign", group: "basic" },
  { type: "phone", get label() { return t("Phone"); }, icon: "phone", group: "basic" },
  // Worked out, or linked to another database.
  { type: "formula", get label() { return t("Formula"); }, icon: "sigma", group: "advanced" },
  { type: "relation", get label() { return t("Relation"); }, icon: "arrow-up-right", group: "advanced" },
  { type: "rollup", get label() { return t("Rollup"); }, icon: "chart-column", group: "advanced" },
  // Filled in by Drusite.
  { type: "createdTime", get label() { return t("Created time"); }, icon: "clock", group: "auto" },
  { type: "createdBy", get label() { return t("Created by"); }, icon: "user", group: "auto" },
  { type: "editedTime", get label() { return t("Last edited time"); }, icon: "clock", group: "auto" },
  { type: "editedBy", get label() { return t("Last edited by"); }, icon: "user", group: "auto" },
  { type: "uniqueId", get label() { return t("ID"); }, icon: "fingerprint", group: "auto" },
];

/** The kinds as the type list shows them (`PickList`), under their groups' names. */
export const kindList = () =>
  (
    [
      ["basic", t("Basic")],
      ["advanced", t("Advanced")],
      ["auto", t("Automatic")],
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
  if (kind.type === "title") return t("Title");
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

/** A colour's name, for its swatch. */
export function colorName(c: Color): string {
  return {
    default: t("Default"),
    gray: t("Gray"),
    brown: t("Brown"),
    orange: t("Orange"),
    yellow: t("Yellow"),
    green: t("Green"),
    blue: t("Blue"),
    purple: t("Purple"),
    pink: t("Pink"),
    red: t("Red"),
  }[c];
}

/** What a currency format puts before its number, as the core's `NumberFormat::symbol`. */
const SYMBOLS: Partial<Record<NumberFormat, string>> = {
  dollar: "$",
  canadian_dollar: "CA$",
  australian_dollar: "A$",
  euro: "€",
  pound: "£",
  yen: "¥",
  ruble: "₽",
  rupee: "₹",
  won: "₩",
  yuan: "CN¥",
  real: "R$",
  lira: "₺",
  franc: "CHF",
  hong_kong_dollar: "HK$",
  new_zealand_dollar: "NZ$",
  krona: "kr",
  norwegian_krone: "kr",
  mexican_peso: "MX$",
  rand: "R",
  new_taiwan_dollar: "NT$",
  danish_krone: "kr",
  zloty: "zł",
  baht: "฿",
  forint: "Ft",
  koruna: "Kč",
  shekel: "₪",
  chilean_peso: "CLP$",
  philippine_peso: "₱",
  dirham: "AED",
  colombian_peso: "COP$",
  riyal: "SAR",
  ringgit: "RM",
  leu: "lei",
  argentine_peso: "ARS$",
  uruguayan_peso: "UYU$",
  singapore_dollar: "S$",
};

/** A format as the "Show as" list offers it: a currency says its symbol after its name, and is
 *  found by its code too. The first of a group names the group. */
export interface NumberFormatOption {
  value: NumberFormat;
  label: string;
  hint?: string;
  keywords?: string;
  group?: string;
}

const format = (value: NumberFormat, label: () => string, code = "", group?: () => string): NumberFormatOption => ({
  value,
  get label() {
    return label();
  },
  hint: SYMBOLS[value],
  keywords: code ? `${code} ${SYMBOLS[value] ?? ""}` : undefined,
  get group() {
    return group?.();
  },
});

/** Every format the core has (`NumberFormat::ALL`): the plain ones, then the currencies, the
 *  most used first and the rest by name. */
export const NUMBER_FORMATS: NumberFormatOption[] = [
  format("number", () => t("Number"), "", () => t("Numbers")),
  format("number_with_commas", () => t("Number with commas")),
  format("percent", () => t("Percent")),
  format("duration", () => t("Duration")),
  format("dollar", () => t("US dollar"), "USD", () => t("Currencies")),
  format("euro", () => t("Euro"), "EUR"),
  format("pound", () => t("Pound"), "GBP"),
  format("yen", () => t("Yen"), "JPY"),
  format("rupee", () => t("Rupee"), "INR"),
  format("yuan", () => t("Yuan"), "CNY RMB"),
  format("argentine_peso", () => t("Argentine peso"), "ARS"),
  format("australian_dollar", () => t("Australian dollar"), "AUD"),
  format("baht", () => t("Baht"), "THB"),
  format("canadian_dollar", () => t("Canadian dollar"), "CAD"),
  format("chilean_peso", () => t("Chilean peso"), "CLP"),
  format("colombian_peso", () => t("Colombian peso"), "COP"),
  format("danish_krone", () => t("Danish krone"), "DKK"),
  format("dirham", () => t("Dirham"), "AED"),
  format("forint", () => t("Forint"), "HUF"),
  format("hong_kong_dollar", () => t("Hong Kong dollar"), "HKD"),
  format("koruna", () => t("Koruna"), "CZK"),
  format("krona", () => t("Krona"), "SEK"),
  format("leu", () => t("Leu"), "RON"),
  format("lira", () => t("Lira"), "TRY"),
  format("mexican_peso", () => t("Mexican peso"), "MXN"),
  format("new_taiwan_dollar", () => t("New Taiwan dollar"), "TWD"),
  format("new_zealand_dollar", () => t("New Zealand dollar"), "NZD"),
  format("norwegian_krone", () => t("Norwegian krone"), "NOK"),
  format("philippine_peso", () => t("Philippine peso"), "PHP"),
  format("rand", () => t("Rand"), "ZAR"),
  format("real", () => t("Real"), "BRL"),
  format("ringgit", () => t("Ringgit"), "MYR"),
  format("riyal", () => t("Riyal"), "SAR"),
  format("ruble", () => t("Ruble"), "RUB"),
  format("shekel", () => t("Shekel"), "ILS"),
  format("singapore_dollar", () => t("Singapore dollar"), "SGD"),
  format("franc", () => t("Swiss franc"), "CHF"),
  format("uruguayan_peso", () => t("Uruguayan peso"), "UYU"),
  format("won", () => t("Won"), "KRW"),
  format("zloty", () => t("Zloty"), "PLN"),
];

/** What a rollup's function works on: any value, numbers, dates or checkboxes. */
type RollupOver = "any" | "number" | "date" | "checkbox";

export const ROLLUPS: { value: RollupFunction; label: string; over?: RollupOver }[] = [
  { value: "show_original", get label() { return t("Show original"); } },
  { value: "show_unique", get label() { return t("Show unique values"); } },
  { value: "count_all", get label() { return t("Count all"); } },
  { value: "count_values", get label() { return t("Count values"); } },
  { value: "count_unique_values", get label() { return t("Count unique values"); } },
  { value: "count_empty", get label() { return t("Count empty"); } },
  { value: "count_not_empty", get label() { return t("Count not empty"); } },
  { value: "percent_empty", get label() { return t("Percent empty"); } },
  { value: "percent_not_empty", get label() { return t("Percent not empty"); } },
  { value: "sum", get label() { return t("Sum"); }, over: "number" },
  { value: "average", get label() { return t("Average"); }, over: "number" },
  { value: "median", get label() { return t("Median"); }, over: "number" },
  { value: "min", get label() { return t("Min"); }, over: "number" },
  { value: "max", get label() { return t("Max"); }, over: "number" },
  { value: "range", get label() { return t("Range"); }, over: "number" },
  { value: "earliest_date", get label() { return t("Earliest date"); }, over: "date" },
  { value: "latest_date", get label() { return t("Latest date"); }, over: "date" },
  { value: "date_range", get label() { return t("Date range"); }, over: "date" },
  { value: "checked", get label() { return t("Checked"); }, over: "checkbox" },
  { value: "unchecked", get label() { return t("Unchecked"); }, over: "checkbox" },
  { value: "percent_checked", get label() { return t("Percent checked"); }, over: "checkbox" },
  { value: "percent_unchecked", get label() { return t("Percent unchecked"); }, over: "checkbox" },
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

/** A typed number: its sign, digits grouped by commas or not, and a decimal part. */
const NUMBER = /^[-+]?(?:\d{1,3}(?:,\d{3})+|\d+)?(?:\.\d+)?(?:e[-+]?\d+)?$/i;
/** As much of Europe writes one: `1.234,56`, or `12,5`. */
const COMMA_DECIMAL = /^[-+]?(?:\d{1,3}(?:\.\d{3})+|\d+),\d+$/;

/** The number typed, or null when it isn't one. The format's own symbol, a `%` and spaces are
 *  left out; `1,234.5` and `1.234,5` both read as they're meant. */
export function parseNumber(text: string, format: NumberFormat = "number"): number | null {
  let s = text.trim().replace(/−/g, "-");
  // A negative amount in brackets, as accounts write it.
  const bracketed = /^\((.*)\)$/.exec(s);
  if (bracketed) s = `-${bracketed[1]!}`;
  const symbol = SYMBOLS[format];
  if (symbol) s = s.split(symbol).join("");
  // Any currency sign: a column of dollars still takes "€5" as 5.
  s = s.replace(/[\s%\p{Sc}]/gu, "");
  if (!/\d/.test(s)) return null;
  // Commas in threes group thousands (`1,500`); any other comma is a decimal one (`1,5`).
  if (NUMBER.test(s)) s = s.replace(/,/g, "");
  else if (COMMA_DECIMAL.test(s)) s = s.replace(/\./g, "").replace(",", ".");
  else return null;
  const n = Number(s);
  return Number.isFinite(n) ? n : null;
}

/** One part of an IPv4 address: 0 to 255. */
const OCTET = "(?:25[0-5]|2[0-4]\\d|1?\\d?\\d)";
/** A host typed without `https://`: a name with a dot in it, `localhost`, an IP address
 *  (`192.168.1.1`, `[::1]`), or a single name with a port after it (`nas:8080`), which is how a
 *  machine on the same network is written. Then a port, and a path, query or fragment. A name
 *  doesn't end in a number, so `3.14` and `1.2.34` stay what they are. */
const BARE_HOST = new RegExp(
  `^(?:localhost|${OCTET}(?:\\.${OCTET}){3}|\\[[0-9a-f:.]+\\]|(?:[^\\s/:@.\\[\\]]+\\.)+(?!\\d+(?:[:/?#]|$))[^\\s/:@.\\[\\]]{2,}|[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?=:\\d))(?::\\d{1,5})?(?:[/?#]\\S*)?$`,
  "i",
);

/** A web address as it's kept: what was typed when it's one already, `https://` put before a
 *  bare host (`example.com/page`, `192.168.1.1`, `nas:8080`), or null when it's neither. */
export function webAddress(text: string): string | null {
  const s = text.trim();
  if (isWebLink(s)) return s;
  // Something with a scheme of its own that Drusite doesn't open; `nas:8080` is a host and a
  // port, not a scheme.
  if (hasScheme(s)) return null;
  return BARE_HOST.test(s) && isWebLink(`https://${s}`) ? `https://${s}` : null;
}

const hasScheme = (s: string) => /^[a-z][a-z0-9+.-]*:/i.test(s) && !/^[^\s/:]+:\d+(?:[/?#]|$)/.test(s);

/** Schemes that run something where they're followed, and a web address Drusite itself refuses
 *  (one with a password in it): never kept in a URL cell, even as text. */
const NEVER_KEPT = /^(?:javascript|data|vbscript|blob|https?):/i;

/** An address of another kind (`obsidian://open?vault=…`, `ftp://files.example`, `slack://…`):
 *  not one Drusite opens, but an address all the same, which a URL cell keeps as it was typed
 *  and shows as text. */
export function otherAddress(text: string): string | null {
  const s = text.trim();
  if (!hasScheme(s) || NEVER_KEPT.test(s) || /\s/.test(s) || !/^[a-z][a-z0-9+.-]*:\/*[^/]/i.test(s)) return null;
  return s;
}

/** Whether `text` reads as an email address: something, `@`, and a host with a dot. */
export const isEmail = (text: string) => /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>.]+$/.test(text.trim());

/** What a phone number dials: its digits, with `+`, `*` and `#`; null when it has no digit. */
export function phoneLink(text: string): string | null {
  const digits = text.replace(/[^\d+*#]/g, "");
  return /\d/.test(digits) ? `tel:${digits}` : null;
}

/** What was typed into a cell: the value to keep (null clears the cell), or why it can't be
 *  kept. The two are told apart, so something unreadable is said, not saved as nothing. */
export type Typed = { value: Value | null; error?: undefined } | { error: string };

/** Reads a typed value for a simple property. */
export function parseTyped(kind: PropertyKind, text: string): Typed {
  const s = text.trim();
  if (s === "") return { value: null };
  switch (kind.type) {
    case "text":
      return { value: { type: "text", value: text } };
    case "number": {
      if (kind.format === "duration") {
        const seconds = parseDuration(s);
        return seconds === null ? { error: t("Type a length of time, like 45 min or 1:30:00.") } : { value: { type: "number", value: seconds } };
      }
      const n = parseNumber(s, kind.format);
      if (n === null) return { error: t("That isn't a number.") };
      // A percentage is typed as it shows: 30 is 30%, kept as 0.3.
      return { value: { type: "number", value: kind.format === "percent" ? percentOf(n) : n } };
    }
    case "url": {
      // An address Drusite opens is kept ready to open; one of another kind is kept as typed.
      const url = webAddress(s) ?? otherAddress(s);
      return url ? { value: { type: "url", value: url } } : { error: t("Type a web address, like example.com.") };
    }
    case "email":
      return isEmail(s) ? { value: { type: "email", value: s } } : { error: t("Type an email address, like name@example.com.") };
    case "phone":
      return { value: { type: "phone", value: s } };
    default:
      return { value: null };
  }
}

/** `n` percent as the number kept (30 → 0.3), without the stray digits dividing leaves. */
const percentOf = (n: number) => Number((n / 100).toPrecision(15));

/** The text a simple cell edits as. */
export function editText(cell: Cell | undefined, kind?: PropertyKind): string {
  const v = cell?.value;
  if (!v) return "";
  if (v.type === "number" && kind?.type === "number" && kind.format === "duration") return durationWords(v.value);
  // A percentage edits as it shows (0.25 as 25%), so what's typed over it means the same.
  if (v.type === "number" && kind?.type === "number" && kind.format === "percent") return `${Number((v.value * 100).toPrecision(12))}%`;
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

/** Whether a cell has something to show (`CellValue` draws it): a value that still means
 *  something, a worked-out one, or an error. An option since deleted, or a list of nothing,
 *  doesn't count, so the row's page says "Empty" rather than leaving a blank line. */
export function hasValue(p: PropertyDef, cell: Cell | undefined): boolean {
  if (!cell) return false;
  if (cell.error) return true;
  const v = cell.value;
  if (!v) return cell.pages.length > 0 || (!!cell.computed && cell.computed.type !== "empty") || cell.text.trim() !== "";
  switch (v.type) {
    case "select":
    case "status":
      return !!option(p, v.value);
    case "multiSelect":
      return v.value.some((id) => !!option(p, id));
    case "people":
    case "files":
      return v.value.length > 0;
    case "relation":
      return cell.pages.length > 0;
    case "text":
    case "url":
    case "email":
    case "phone":
      return v.value.trim() !== "";
    default:
      return true;
  }
}

/** The rollup functions that make sense over a property of `kind`: sums over numbers, earliest
 *  and latest over dates, checked over checkboxes. A formula or a rollup can give anything, so
 *  it's offered them all; the one chosen (`keep`) always stays listed. */
export function rollupsFor(kind: PropertyKind | undefined, keep?: RollupFunction) {
  const is: Record<RollupOver, boolean> = {
    any: true,
    number: !kind || kind.type === "number" || kind.type === "formula" || kind.type === "rollup",
    date: !kind || kind.type === "date" || kind.type === "createdTime" || kind.type === "editedTime" || kind.type === "formula" || kind.type === "rollup",
    checkbox: !kind || kind.type === "checkbox" || kind.type === "formula" || kind.type === "rollup",
  };
  return ROLLUPS.filter((r) => r.value === keep || is[r.over ?? "any"]);
}

/** Three options a new status starts with, as the core gives one made without any. */
export function statusDefaults(): SelectOption[] {
  return [
    { id: shortId(), name: t("Not started"), color: "default", group: "toDo", position: 0 },
    { id: shortId(), name: t("In progress"), color: "blue", group: "inProgress", position: 1 },
    { id: shortId(), name: t("Done"), color: "green", group: "complete", position: 2 },
  ];
}

/** Today as YYYY-MM-DD, the person's own day, in the app's time zone. */
export function todayIso(): string {
  return today();
}

/**
 * For a popover opened from `anchor` (a cell's editor, a property's form): the keyboard goes back
 * to `anchor` when a key closed it (Enter, Escape, a button pressed with Space), so the person
 * goes on from the cell they were on rather than from the top of the page. A click that closed it
 * leaves the focus where the click put it. `watch` in the component's `onMount` (it answers how
 * to stop), `back` once it has closed.
 */
export function keyboardReturn(anchor: HTMLElement): { watch: () => () => void; back: () => void } {
  let keyed = false;
  const key = () => (keyed = true);
  const pointer = () => (keyed = false);
  return {
    watch() {
      window.addEventListener("keydown", key, true);
      window.addEventListener("pointerdown", pointer, true);
      return () => {
        window.removeEventListener("keydown", key, true);
        window.removeEventListener("pointerdown", pointer, true);
      };
    },
    back() {
      if (keyed && anchor.isConnected) anchor.focus({ preventScroll: true });
    },
  };
}

export const PHONE = () => window.matchMedia?.("(max-width: 700px)").matches ?? false;
