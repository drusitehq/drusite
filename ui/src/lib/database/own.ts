// SPDX-License-Identifier: AGPL-3.0-or-later

// A page's own properties, as the database's cells and editors know them: a column (its kind and
// options) and the page's cell in it. The core keeps the plain sorts (text, a number, a checkbox,
// a day) as they always were, and everything else as a database's kind and value.

import type { Cell, PageId, Property, PropertyDef, PropertyKind, PropertyValue, RowView, Schema, SelectOption, Value } from "../../core/types";
import { t } from "../i18n/i18n";
import { showDate } from "./dates";
import { KINDS, type KindName, newKind } from "./util";

/** The kinds a page can have: not those that mean nothing without a database. */
export const pageKinds = () => KINDS.filter((k) => k.group !== "advanced" && k.type !== "uniqueId");

/** Them as the type list shows them, under their groups' names. */
export const pageKindList = () =>
  (
    [
      ["basic", t("Basic")],
      ["auto", t("Automatic")],
    ] as const
  ).map(([group, label]) => ({
    label,
    options: pageKinds().filter((k) => k.group === group).map((k) => ({ value: k.type, label: k.label, icon: k.icon })),
  }));

/** What makes two names one property, for the options they share (as the core's). */
export const propertyKey = (name: string) => name.trim().toLowerCase().normalize("NFC");

const NO_SCHEMA = {} as Schema;
export const kindFor = (type: KindName): PropertyKind => newKind(type, NO_SCHEMA);

export function kindOf(v: PropertyValue): PropertyKind {
  if (v.type === "typed") return v.value.kind;
  return v.type === "number" ? { type: "number", format: "number" } : { type: v.type };
}

export const hasOptions = (kind: PropertyKind) => kind.type === "select" || kind.type === "multiSelect" || kind.type === "status";
/** Filled in by Drusite: when the page was made and edited, and by whom. */
export const isAutomatic = (kind: PropertyKind) => kind.type === "createdTime" || kind.type === "createdBy" || kind.type === "editedTime" || kind.type === "editedBy";

/** A page's property of `kind` holding `value`, or nothing (`null`). */
export function ownValue(kind: PropertyKind, value: Value | null, options: SelectOption[] = []): PropertyValue {
  if (kind.type === "text") return { type: "text", value: value?.type === "text" ? value.value : "" };
  if (kind.type === "checkbox") return { type: "checkbox", value: value?.type === "checkbox" && value.value };
  if (kind.type === "number" && kind.format === "number" && value?.type === "number") return { type: "number", value: value.value };
  if (value?.type === "date" && !value.value.end && value.value.start.length === 10) return { type: "date", value: value.value.start };
  const ids = value?.type === "multiSelect" ? value.value : value?.type === "select" || value?.type === "status" ? [value.value] : [];
  return { type: "typed", value: { kind, value, options: options.filter((o) => ids.includes(o.id)) } };
}

/** The options to keep when `next` was made from those `seen` (by ID), and there are `now`: what
 *  wasn't seen stays. Taking an option off takes it off every page, so one that was made meanwhile
 *  (on another device, or before the list was read) is never lost to a list that didn't have it. */
export function keepUnseen(next: SelectOption[], seen: ReadonlySet<string>, now: SelectOption[]): SelectOption[] {
  const known = new Set(now.map((o) => o.id));
  // A new one whose name is there already is that one.
  const named = next.map((o) => (known.has(o.id) ? o : { ...o, id: now.find((n) => !next.some((x) => x.id === n.id) && propertyKey(n.name) === propertyKey(o.name))?.id ?? "" }));
  const unseen = now.filter((o) => !seen.has(o.id) && !named.some((x) => x.id === o.id));
  return [...named, ...unseen].map((o, i) => ({ ...o, name: o.name.trim(), position: i }));
}

/** The value as a cell holds one; none for what Drusite fills in. */
function held(v: PropertyValue): Value | null {
  if (v.type === "date") return { type: "date", value: { start: v.value, end: null } };
  if (v.type === "typed") return isAutomatic(v.value.kind) ? null : v.value.value;
  if (v.type === "number") return v.value === null ? null : { type: "number", value: v.value };
  return v;
}

/** A moment (Unix milliseconds) by this device's clock, as a date's `start` is written. */
function here(ms: number): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** It in words, as its row reads; empty when there's nothing in it. */
export function ownText(v: PropertyValue): string {
  switch (v.type) {
    case "text":
      return v.value;
    case "number":
      return v.value === null ? "" : String(v.value);
    case "checkbox":
      return v.value ? t("Yes") : t("No");
    case "date":
      return showDate({ start: v.value, end: null });
    case "typed": {
      const { kind, value, options } = v.value;
      if (!value) return "";
      const name = (id: string) => options.find((o) => o.id === id)?.name ?? "";
      switch (value.type) {
        case "number":
          return kind.type === "number" ? String(value.value) : showDate({ start: here(value.value), end: null });
        case "select":
        case "status":
          return name(value.value);
        case "multiSelect":
          return value.value.map(name).join(", ");
        case "date":
          return showDate(value.value);
        case "people":
        case "files":
          return value.value.map((x) => x.name).join(", ");
        case "text":
        case "url":
        case "email":
        case "phone":
          return value.value;
        default:
          return "";
      }
    }
  }
}

/** A page's property as a column and the page's cell in it. `all` are the options there are to
 *  choose from, once they're known; till then, the ones chosen. */
export function asCell(p: Property, all: SelectOption[] | null = null): { def: PropertyDef; cell: Cell } {
  const kind = kindOf(p.value);
  const chosen = p.value.type === "typed" ? p.value.value.options : [];
  const options = all ? [...all, ...chosen.filter((o) => !all.some((x) => x.id === o.id))] : chosen;
  const auto = p.value.type === "typed" && isAutomatic(kind) ? p.value.value.value : null;
  const computed: Cell["computed"] = auto?.type === "number" ? { type: "date", value: { start: here(auto.value), end: null } } : auto?.type === "people" && auto.value[0] ? { type: "person", value: auto.value[0] } : null;
  return {
    def: { id: p.name, name: p.name, kind, options, position: 0, description: null },
    cell: { property: p.name, value: held(p.value), computed, pages: [], text: ownText(p.value), error: null },
  };
}

/** The database and row a cell's editor asks for, of a page with just this property. */
export function asRow(page: { id: PageId; title: string }, def: PropertyDef, cell: Cell): { schema: Schema; row: RowView } {
  return {
    schema: { database: page.id, title: "", properties: [def], views: [], inline: false },
    row: { id: page.id, title: page.title, cells: [cell] } as RowView,
  };
}
