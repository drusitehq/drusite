// SPDX-License-Identifier: AGPL-3.0-or-later

// A view's filter as its controls show it: a list of rules joined by "and" or "or", each rule
// with the conditions and the value its property's type takes (a person for a person, a day for
// a date, a choice for a select). What a rule says in a few words (its pill), and what a row
// made in the view gets so the filter keeps it.
//
// A date "between" two days is held as a group of two conditions (on or after the first, on or
// before the second), which every version of the core already understands.

import type { Filter, FilterCondition, FilterOp, FilterValue, Person, PropertyDef, RelativeDay, Value } from "../../core/types";
import { locale, t } from "../i18n/i18n";

/** How a property is filtered: by what its values are, whatever its type is called. */
export type FilterKind = "text" | "number" | "checkbox" | "option" | "options" | "person" | "people" | "relation" | "date" | "files";

/** What a worked-out property (a formula, a rollup) gives, when a row says. */
export type Computed = "number" | "date" | "checkbox" | "text";

export function filterKind(p: PropertyDef | undefined, computed?: Computed): FilterKind {
  switch (p?.kind.type) {
    case "number":
    case "uniqueId":
      return "number";
    case "checkbox":
      return "checkbox";
    case "select":
    case "status":
      return "option";
    case "multiSelect":
      return "options";
    case "people":
      return "people";
    case "createdBy":
    case "editedBy":
      return "person";
    case "relation":
      return "relation";
    case "date":
    case "createdTime":
    case "editedTime":
      return "date";
    case "files":
      return "files";
    case "formula":
    case "rollup":
      return computed ?? "text";
    default:
      return "text";
  }
}

/** A condition as the controls name it: the core's, and two of their own. `between` is a pair
 *  of conditions; `within` is the nine "past week … next year" operators behind one name, with
 *  the span as its value. */
export type RuleOp = FilterOp | "between" | "within";

/** The spans "is within" offers, each an operator of the core's. */
export const SPANS: FilterOp[] = ["pastWeek", "pastMonth", "pastYear", "thisWeek", "thisMonth", "thisYear", "nextWeek", "nextMonth", "nextYear"];

export function spanLabel(op: FilterOp): string {
  switch (op) {
    case "pastWeek":
      return t("The past week");
    case "pastMonth":
      return t("The past month");
    case "pastYear":
      return t("The past year");
    case "thisWeek":
      return t("This week");
    case "thisMonth":
      return t("This month");
    case "thisYear":
      return t("This year");
    case "nextWeek":
      return t("The next week");
    case "nextMonth":
      return t("The next month");
    default:
      return t("The next year");
  }
}

export const RELATIVE_DAYS: RelativeDay[] = ["today", "tomorrow", "yesterday", "oneWeekAgo", "oneWeekFromNow", "oneMonthAgo", "oneMonthFromNow"];

export function relativeLabel(r: RelativeDay): string {
  switch (r) {
    case "today":
      return t("Today");
    case "tomorrow":
      return t("Tomorrow");
    case "yesterday":
      return t("Yesterday");
    case "oneWeekAgo":
      return t("One week ago");
    case "oneWeekFromNow":
      return t("One week from now");
    case "oneMonthAgo":
      return t("One month ago");
    default:
      return t("One month from now");
  }
}

const EMPTY: { value: RuleOp; label: () => string }[] = [
  { value: "isEmpty", label: () => t("Is empty") },
  { value: "isNotEmpty", label: () => t("Is not empty") },
];

/** The conditions a kind takes, in Notion's order; the first is what a new rule starts with. */
export function opsFor(kind: FilterKind): { value: RuleOp; label: string }[] {
  const list = ((): { value: RuleOp; label: () => string }[] => {
    switch (kind) {
      case "number":
        return [
          { value: "equals", label: () => "=" },
          { value: "notEquals", label: () => "≠" },
          { value: "greater", label: () => ">" },
          { value: "less", label: () => "<" },
          { value: "greaterOrEqual", label: () => "≥" },
          { value: "lessOrEqual", label: () => "≤" },
          ...EMPTY,
        ];
      case "checkbox":
        return [
          { value: "equals", label: () => t("Is") },
          { value: "notEquals", label: () => t("Is not") },
        ];
      case "option":
      case "person":
        return [{ value: "equals", label: () => t("Is") }, { value: "notEquals", label: () => t("Is not") }, ...EMPTY];
      case "options":
      case "people":
      case "relation":
        return [{ value: "contains", label: () => t("Contains") }, { value: "notContains", label: () => t("Does not contain") }, ...EMPTY];
      case "date":
        return [
          { value: "equals", label: () => t("Is") },
          { value: "before", label: () => t("Is before") },
          { value: "after", label: () => t("Is after") },
          { value: "onOrBefore", label: () => t("Is on or before") },
          { value: "onOrAfter", label: () => t("Is on or after") },
          { value: "between", label: () => t("Is between") },
          { value: "within", label: () => t("Is within") },
          ...EMPTY,
        ];
      case "files":
        return EMPTY;
      default:
        return [
          { value: "contains", label: () => t("Contains") },
          { value: "notContains", label: () => t("Does not contain") },
          { value: "equals", label: () => t("Is") },
          { value: "notEquals", label: () => t("Is not") },
          { value: "startsWith", label: () => t("Starts with") },
          { value: "endsWith", label: () => t("Ends with") },
          ...EMPTY,
        ];
    }
  })();
  return list.map((o) => ({ value: o.value, label: o.label() }));
}

/** Whether a condition compares with nothing. */
export const takesNoValue = (op: RuleOp) => op === "isEmpty" || op === "isNotEmpty";

// ---- Rules ----

/** A day a date rule compares with: a fixed one, or one counted from today. */
export type DayValue = { type: "date"; value: string } | { type: "relative"; value: RelativeDay };

export type Rule =
  | { type: "condition"; property: string; op: FilterOp; value: FilterValue | null }
  /** A date from one day to another, both counted in. */
  | { type: "between"; property: string; from: DayValue | null; to: DayValue | null }
  /** A group this list can't take apart (from Notion, or an agent): kept as it is. */
  | { type: "group"; filter: Filter };

export interface Rules {
  join: "and" | "or";
  rules: Rule[];
}

const isDay = (v: FilterValue | null): v is DayValue => v?.type === "date" || v?.type === "relative";

function ruleOf(f: Filter): Rule {
  if (f.type === "condition") return { type: "condition", property: f.property, op: f.op, value: f.value };
  if (f.type === "and" && f.filters.length === 2) {
    const [a, b] = f.filters as [Filter, Filter];
    if (
      a.type === "condition" &&
      b.type === "condition" &&
      a.property === b.property &&
      a.op === "onOrAfter" &&
      b.op === "onOrBefore" &&
      (a.value === null || isDay(a.value)) &&
      (b.value === null || isDay(b.value))
    )
      return { type: "between", property: a.property, from: a.value, to: b.value };
  }
  return { type: "group", filter: f };
}

/** A view's filter as a list of rules. */
export function rulesOf(filter: Filter | null): Rules {
  if (!filter) return { join: "and", rules: [] };
  if (filter.type === "condition") return { join: "and", rules: [ruleOf(filter)] };
  return { join: filter.type, rules: filter.filters.map(ruleOf) };
}

function filterOfRule(r: Rule): Filter {
  if (r.type === "condition") return { type: "condition", property: r.property, op: r.op, value: r.value };
  if (r.type === "group") return r.filter;
  return {
    type: "and",
    filters: [
      { type: "condition", property: r.property, op: "onOrAfter", value: r.from },
      { type: "condition", property: r.property, op: "onOrBefore", value: r.to },
    ],
  };
}

/** The filter a list of rules makes; none for no rules. */
export function filterOf(rules: Rules): Filter | null {
  if (rules.rules.length === 0) return null;
  return { type: rules.join, filters: rules.rules.map(filterOfRule) };
}

/** A rule's condition as its control names it. */
export function ruleOp(r: Rule): RuleOp {
  if (r.type === "between") return "between";
  if (r.type === "group") return "equals";
  return SPANS.includes(r.op) ? "within" : r.op;
}

/** The value a new condition on a kind starts with: nothing that filters until it's chosen. */
function firstValue(kind: FilterKind, op: RuleOp): FilterValue | null {
  if (takesNoValue(op)) return null;
  if (kind === "checkbox") return { type: "checkbox", value: true };
  if (kind === "text") return { type: "text", value: "" };
  return null;
}

/** A new rule on `property`, with its kind's first condition. */
export function newRule(property: PropertyDef, kind: FilterKind): Rule {
  const op = opsFor(kind)[0]!.value as FilterOp;
  return { type: "condition", property: property.id, op, value: firstValue(kind, op) };
}

/** `rule` with another condition, keeping its value where the new condition takes the same. */
export function withOp(rule: Rule, op: RuleOp, kind: FilterKind): Rule {
  if (rule.type === "group") return rule;
  const property = rule.property;
  if (op === "between") {
    const from = rule.type === "condition" && isDay(rule.value) ? rule.value : rule.type === "between" ? rule.from : null;
    return { type: "between", property, from, to: rule.type === "between" ? rule.to : null };
  }
  if (op === "within") return { type: "condition", property, op: rule.type === "condition" && SPANS.includes(rule.op) ? rule.op : "pastWeek", value: null };
  if (takesNoValue(op)) return { type: "condition", property, op, value: null };
  let value: FilterValue | null = rule.type === "condition" && !SPANS.includes(rule.op) ? rule.value : rule.type === "between" ? rule.from : null;
  if (kind === "date" && !isDay(value)) value = null;
  if (value === null) value = firstValue(kind, op);
  return { type: "condition", property, op, value };
}

/** Whether a rule filters yet: one waiting for its value lets every row through. */
export function complete(r: Rule): boolean {
  if (r.type === "group") return true;
  if (r.type === "between") return !!r.from && !!r.to;
  if (takesNoValue(r.op) || SPANS.includes(r.op)) return true;
  if (!r.value) return false;
  return r.value.type !== "text" || r.value.value.trim() !== "";
}

/** How many rules a filter has. */
export function ruleCount(filter: Filter | null): number {
  return rulesOf(filter).rules.length;
}

// ---- In words ----

export interface Naming {
  property(id: string): PropertyDef | undefined;
  /** A person by ID, as the workspace names them. */
  person(id: string): Person | undefined;
  /** Whoever is looking, when that's known. */
  me(): Person | undefined;
  /** A row's title. */
  page(id: string): string | undefined;
  kind(p: PropertyDef | undefined): FilterKind;
}

/** A day in a filter's controls, short so a rule's row holds it: `Dec 12, 2026`. */
export function dayLabel(v: DayValue | null): string {
  if (!v) return "";
  if (v.type === "relative") return relativeLabel(v.value);
  const [y = 1970, m = 1, d = 1] = v.value.split("-").map(Number);
  const at = new Date(0);
  at.setUTCFullYear(y, m - 1, d);
  return at.toLocaleDateString(locale(), { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" });
}

/** The person a filter names as "Me": whoever is looking, so one view of "my tasks" is each
 *  person's own. Held as this in place of a person's ID. */
export const ME = "me";

/** A status property's groups, which a filter can name whole. */
export const STATUS_GROUPS = ["toDo", "inProgress", "complete"] as const;
export function statusGroupLabel(g: string): string {
  return g === "toDo" ? t("To-do") : g === "inProgress" ? t("In progress") : t("Complete");
}

function valueLabel(r: Rule & { type: "condition" }, n: Naming): string {
  const v = r.value;
  if (!v) return "";
  const p = n.property(r.property);
  switch (v.type) {
    case "text":
      return v.value.trim();
    case "number":
      return String(v.value);
    case "checkbox":
      return v.value ? t("Checked") : t("Unchecked");
    case "date":
    case "relative":
      return dayLabel(v);
    case "id": {
      const kind = n.kind(p);
      if ((kind === "person" || kind === "people") && v.value === ME) return t("Me");
      if (kind === "person" || kind === "people") return n.person(v.value)?.name ?? v.value;
      if (kind === "relation") return n.page(v.value) || t("Untitled");
      const option = p?.options.find((o) => o.id === v.value);
      if (option) return option.name;
      return (STATUS_GROUPS as readonly string[]).includes(v.value) ? statusGroupLabel(v.value) : "";
    }
  }
}

/** What a rule says after its property's name on its pill: `Done`, `Is not Done`, `This week`,
 *  `Is empty`; nothing while it waits for a value. */
export function ruleSummary(r: Rule, n: Naming): string {
  if (r.type === "group") return t("Advanced");
  if (r.type === "between") return r.from && r.to ? `${dayLabel(r.from)} → ${dayLabel(r.to)}` : "";
  if (SPANS.includes(r.op)) return spanLabel(r.op);
  const kind = n.kind(n.property(r.property));
  const op = opsFor(kind).find((o) => o.value === r.op)?.label ?? "";
  if (takesNoValue(r.op)) return op;
  if (!complete(r)) return "";
  const value = valueLabel(r, n);
  if (kind === "number") return `${op} ${value}`;
  // The first condition of a kind is the plain one: the value alone says it.
  if (r.op === opsFor(kind)[0]?.value) return value;
  return `${op} ${value}`;
}

// ---- A new row in a filtered view ----

const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

/** The day a relative day is, counted from `today` (`YYYY-MM-DD`), as the core counts it. */
export function resolveDay(v: DayValue, today: string): string {
  if (v.type === "date") return v.value;
  const [y = 1970, m = 1, d = 1] = today.split("-").map(Number);
  // A month from now is the same day of the next month, or its last day when it has fewer.
  if (v.value === "oneMonthAgo" || v.value === "oneMonthFromNow") {
    const month = m - 1 + (v.value === "oneMonthAgo" ? -1 : 1);
    const last = new Date(y, month + 1, 0).getDate();
    return iso(new Date(y, month, Math.min(d, last)));
  }
  const by = { today: 0, tomorrow: 1, yesterday: -1, oneWeekAgo: -7, oneWeekFromNow: 7 }[v.value];
  return iso(new Date(y, m - 1, d + by));
}

/**
 * The values a row made in a filtered view starts with, so the view keeps showing it, as in
 * Notion: what each "is" or "contains" rule asks for, where that's one value the row can hold.
 * Only when every rule has to hold ("and"); with "or" any one would do, and none is chosen.
 */
export function valuesFor(filter: Filter | null, n: Naming, today: string): { property: string; value: Value }[] {
  const { join, rules } = rulesOf(filter);
  if (join !== "and" && rules.length > 1) return [];
  const out: { property: string; value: Value }[] = [];
  for (const r of rules) {
    if (r.type !== "condition" || !r.value || out.some((x) => x.property === r.property)) continue;
    const p = n.property(r.property);
    if (!p) continue;
    const v = r.value;
    const type = p.kind.type;
    const is = r.op === "equals";
    const has = r.op === "contains" || is;
    if (v.type === "id") {
      const option = p.options.find((o) => o.id === v.value);
      // A status's whole group: its first option.
      const inGroup = type === "status" ? p.options.find((o) => o.group === v.value) : undefined;
      if (type === "select" && is && option) out.push({ property: p.id, value: { type: "select", value: option.id } });
      else if (type === "status" && is && (option ?? inGroup)) out.push({ property: p.id, value: { type: "status", value: (option ?? inGroup)!.id } });
      else if (type === "multiSelect" && has && option) out.push({ property: p.id, value: { type: "multiSelect", value: [option.id] } });
      else if (type === "people" && has) {
        const person = v.value === ME ? n.me() : n.person(v.value);
        if (person) out.push({ property: p.id, value: { type: "people", value: [person] } });
      } else if (type === "relation" && has) out.push({ property: p.id, value: { type: "relation", value: [v.value as never] } });
    } else if (v.type === "checkbox" && type === "checkbox") {
      out.push({ property: p.id, value: { type: "checkbox", value: r.op === "notEquals" ? !v.value : v.value } });
    } else if ((v.type === "date" || v.type === "relative") && type === "date" && is) {
      out.push({ property: p.id, value: { type: "date", value: { start: resolveDay(v, today), end: null } } });
    } else if (v.type === "number" && type === "number" && is) {
      out.push({ property: p.id, value: { type: "number", value: v.value } });
    } else if (v.type === "text" && is && v.value.trim() && (type === "text" || type === "url" || type === "email" || type === "phone")) {
      out.push({ property: p.id, value: { type, value: v.value.trim() } as Value });
    }
  }
  return out;
}

// ---- What a rule's controls need to know ----

/** Someone a person filter offers. */
export interface FilterPerson {
  person: Person;
  you: boolean;
}

/** The database a filter is on, as its controls see it. */
export interface FilterContext extends Naming {
  properties: PropertyDef[];
  /** Everyone a person rule can name: who can open the database, and who its rows already name. */
  people: FilterPerson[];
  /** The rows of a database a relation links to. */
  rows(database: string): { id: string; title: string }[];
}
