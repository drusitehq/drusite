// SPDX-License-Identifier: AGPL-3.0-or-later

// Databases in the memory core (the browser tests' stand-in for the Rust core). It keeps
// schemas, views and values, and answers views as the Rust core does: the same filters, sorts
// and groups, for every property a row stores a value for and for when and by whom a row was
// made and edited. Formulas and rollups aren't computed here (their cells are empty): the Rust
// core's tests cover those.

import type {
  Cell,
  Clock,
  Color,
  DateUnit,
  DateValue,
  Filter,
  FilterCondition,
  FilterOp,
  FormulaValue,
  NumberFormat,
  PageId,
  Person,
  PropertyDef,
  RelativeDay,
  RowGroup,
  RowView,
  Schema,
  SelectOption,
  Template,
  Value,
  View,
  ViewAdjust,
  ViewResult,
} from "./types";
import { MONTHS } from "../journal/dates";
import { showDate } from "../lib/database/dates";

/** A duration in words, as the core shows it (lib/database/util.ts has the same). */
function durationWords(seconds: number): string {
  const s = Math.round(Math.max(0, seconds));
  if (s < 60) return `${s} s`;
  const m = Math.floor((s + 30) / 60);
  if (s < 3600) return `${m} min`;
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
}

/** The symbol before the number, for each currency (the core's `NumberFormat::symbol`). */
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
  franc: "CHF ",
  hong_kong_dollar: "HK$",
  new_zealand_dollar: "NZ$",
  krona: "kr ",
  norwegian_krone: "kr ",
  mexican_peso: "MX$",
  rand: "R ",
  new_taiwan_dollar: "NT$",
  danish_krone: "kr ",
  zloty: "zł ",
  baht: "฿",
  forint: "Ft ",
  koruna: "Kč ",
  shekel: "₪",
  chilean_peso: "CLP$",
  philippine_peso: "₱",
  dirham: "AED ",
  colombian_peso: "COP$",
  riyal: "SAR ",
  ringgit: "RM ",
  leu: "lei ",
  argentine_peso: "ARS$",
  uruguayan_peso: "UYU$",
  singapore_dollar: "S$",
};

/** `n` (not negative) to two decimal places, an exact half going to the even digit as the core
 *  rounds it: 0.125 is `0.12`, where `toFixed` alone says `0.13`. */
function twoPlaces(n: number): string {
  // Only a whole number of eighths can sit exactly between two hundredths, and three places hold
  // it. Any other number written with a last 5 (2.675, 0.005) is really a little under or over
  // the half, and `toFixed` rounds what it really is, as the core does.
  const three = n.toFixed(3);
  if (!Number.isInteger(n * 8) || !three.endsWith("5")) return n.toFixed(2);
  const down = three.slice(0, -1);
  return Number(down.at(-1)) % 2 === 0 ? down : (Number(down) + 0.01).toFixed(2);
}

/** `n` with commas between thousands, and two decimal places when `money`. */
function thousands(n: number, money: boolean): string {
  const [whole = "", part] = (money ? twoPlaces(Math.abs(n)) : String(Math.abs(n))).split(".");
  let grouped = "";
  for (const [i, c] of [...whole].entries()) grouped += i > 0 && (whole.length - i) % 3 === 0 ? `,${c}` : c;
  return `${n < 0 ? "-" : ""}${grouped}${part === undefined ? "" : `.${part}`}`;
}

/** A number as a cell of its format shows it (the core's `NumberFormat::show`). */
function showFormat(n: number, format: NumberFormat): string {
  switch (format) {
    case "number":
      return String(n);
    case "number_with_commas":
      return thousands(n, false);
    case "percent": {
      // To ten places, a half away from zero, so 0.07 is 7% and not 7.000000000000001%.
      const shifted = n * 100 * 1e10;
      return `${String((Math.sign(shifted) * Math.round(Math.abs(shifted))) / 1e10)}%`;
    }
    case "duration":
      return durationWords(n);
    default:
      return `${n < 0 ? "-" : ""}${SYMBOLS[format] ?? ""}${thousands(Math.abs(n), true)}`;
  }
}

/** The meetings database's Status choices, with the core's fixed IDs. */
export const MEETING_STATUS: Omit<SelectOption, "position">[] = [
  { id: "not-started", name: "Not started", color: "default", group: "toDo" },
  { id: "failed", name: "Failed", color: "orange", group: "toDo" },
  { id: "recording", name: "Recording", color: "red", group: "inProgress" },
  { id: "transcribing", name: "Transcribing", color: "blue", group: "inProgress" },
  { id: "summarizing", name: "Summarizing", color: "purple", group: "inProgress" },
  { id: "transcribed", name: "Transcribed", color: "gray", group: "complete" },
  { id: "done", name: "Done", color: "green", group: "complete" },
];

/** The Status choice for what a meeting is doing, in words (as the core's `status_of`). */
export function meetingStatusOf(words: string | null): string {
  const w = (words ?? "").trim().toLowerCase();
  if (!w || w === "stopped") return "not-started";
  if (w.startsWith("failed")) return "failed";
  if (w.startsWith("recording")) return "recording";
  if (w.startsWith("summaris") || w.startsWith("summariz")) return "summarizing";
  if (w.startsWith("transcribed")) return "transcribed";
  if (w === "done") return "done";
  return "transcribing";
}

let seq = 0;
export function shortId(): string {
  seq += 1;
  return `m${seq.toString(36).padStart(7, "0")}`;
}

export interface DbHost {
  title(id: PageId): string;
  rows(db: PageId): PageId[];
  /** Its rows, those in the trash too. */
  allRows(db: PageId): PageId[];
  /** Whether a view lists the row: a template in the journal's database is no entry. */
  inViews(row: PageId): boolean;
  /** Who is signed in, as rows record who made and edited them; nobody when signed out. */
  me(): Person | null;
  /** The day weeks start on, from the settings: 0 Sunday to 6 Saturday. */
  weekStart(): number;
}

/** When and by whom a row was made and last edited (times in Unix milliseconds). */
interface RowHistory {
  created: number;
  createdBy: Person | null;
  /** Null until the row is first edited: till then it was last edited when it was made. */
  edited: number | null;
  editedBy: Person | null;
}

/** How long after an edit the same person's further edits of a row aren't recorded again (the
 *  core's `touch_row`). */
const EDIT_QUIET_MS = 60_000;

/** A property's options in their order: by position, then ID, as the core loads them. */
const inPlace = (options: PropertyDef["options"]) => [...options].sort((a, b) => a.position - b.position || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

interface MemDb {
  properties: PropertyDef[];
  views: View[];
  inline: boolean;
}

function option(name: string, color: Color, group: SelectOption["group"], position: number): SelectOption {
  return { id: shortId(), name, color, group, position };
}

function view(name: string, layout: View["layout"], position: number, properties: string[]): View {
  return {
    id: shortId(),
    name,
    layout,
    position,
    filter: null,
    sorts: [],
    group: null,
    properties: properties.map((id) => ({ id, width: null })),
    dateProperty: null,
    cover: { type: "none" },
    wrap: false,
  };
}

export class MemDatabases {
  private readonly dbs = new Map<PageId, MemDb>();
  private readonly values = new Map<PageId, Map<string, Value>>();
  private readonly histories = new Map<PageId, RowHistory>();
  /** The last time handed out: each is later than the one before, so rows made in the same
   *  millisecond still have an order (the core's row IDs give it one). */
  private lastTime = 0;

  constructor(private readonly host: DbHost) {}

  isDatabase(id: PageId): boolean {
    return this.dbs.has(id);
  }

  create(id: PageId, inline: boolean, template: Template): void {
    const title: PropertyDef = { id: "title", name: "Name", kind: { type: "title" }, options: [], position: 0, description: null };
    const db: MemDb = { properties: [title], views: [view("Table", "table", 0, ["title"])], inline };
    if (template === "tasks") {
      title.name = "Task";
      const status: PropertyDef = {
        id: shortId(),
        name: "Status",
        kind: { type: "status" },
        options: [
          option("Not started", "default", "toDo", 0),
          option("In progress", "blue", "inProgress", 1),
          option("Done", "green", "complete", 2),
        ],
        position: 1,
        description: null,
      };
      const due: PropertyDef = { id: shortId(), name: "Due", kind: { type: "date" }, options: [], position: 2, description: null };
      const priority: PropertyDef = {
        id: shortId(),
        name: "Priority",
        kind: { type: "select" },
        options: [option("High", "red", null, 0), option("Medium", "yellow", null, 1), option("Low", "gray", null, 2)],
        position: 3,
        description: null,
      };
      const assignee: PropertyDef = { id: shortId(), name: "Assignee", kind: { type: "people" }, options: [], position: 4, description: null };
      db.properties.push(status, due, priority, assignee);
      const board = view("Board", "board", 0, ["title", due.id, priority.id, assignee.id]);
      board.group = { property: status.id, hidden: [""], hideEmpty: false, dateUnit: null };
      const table = view("All tasks", "table", 1, ["title", status.id, due.id, priority.id, assignee.id]);
      const calendar = view("Calendar", "calendar", 2, ["title"]);
      calendar.dateProperty = due.id;
      db.views = [board, table, calendar];
    }
    if (template === "journal") {
      // As the core: Date and Mood with fixed IDs, a calendar, and a table newest first.
      db.properties.push(
        { id: "date", name: "Date", kind: { type: "date" }, options: [], position: 1, description: null },
        { id: "mood", name: "Mood", kind: { type: "number", format: "number" }, options: [], position: 2, description: null },
      );
      const table = view("All entries", "table", 1, ["title", "date", "mood"]);
      table.sorts = [{ property: "date", descending: true }];
      const calendar = view("Calendar", "calendar", 0, ["title"]);
      calendar.dateProperty = "date";
      db.views = [calendar, table];
    }
    if (template === "meetings") {
      // As the core: Date, Attendees, Duration, Status and Event with fixed IDs.
      db.properties.push(
        { id: "date", name: "Date", kind: { type: "date" }, options: [], position: 1, description: null },
        { id: "attendees", name: "Attendees", kind: { type: "people" }, options: [], position: 2, description: null },
        { id: "duration", name: "Duration", kind: { type: "number", format: "duration" }, options: [], position: 3, description: null },
        { id: "status", name: "Status", kind: { type: "status" }, options: MEETING_STATUS.map((o, i) => ({ ...o, position: i })), position: 4, description: null },
        { id: "event", name: "Event", kind: { type: "url" }, options: [], position: 5, description: null },
      );
      const table = view("All meetings", "table", 0, ["title", "date", "attendees", "duration", "status"]);
      table.sorts = [{ property: "date", descending: true }];
      const calendar = view("Calendar", "calendar", 1, ["title"]);
      calendar.dateProperty = "date";
      db.views = [table, calendar];
    }
    this.dbs.set(id, db);
  }

  schema(id: PageId): Schema {
    const db = this.dbs.get(id);
    if (!db) throw { code: "invalid", message: "that page isn't a database" };
    return {
      database: id,
      title: this.host.title(id),
      properties: [...db.properties].sort((a, b) => (a.id === "title" ? -1 : b.id === "title" ? 1 : a.position - b.position)),
      views: [...db.views].sort((a, b) => a.position - b.position),
      inline: db.inline,
    };
  }

  putProperty(id: PageId, p: PropertyDef): Schema {
    const db = this.dbs.get(id)!;
    // Whatever order the options were sent in, their positions say where each goes.
    p.options = inPlace(p.options);
    const i = db.properties.findIndex((x) => x.id === p.id);
    if (i >= 0) db.properties[i] = p;
    else {
      if (p.kind.type === "status" && p.options.length === 0)
        p.options = [option("Not started", "default", "toDo", 0), option("In progress", "blue", "inProgress", 1), option("Done", "green", "complete", 2)];
      db.properties.push(p);
      for (const v of db.views) v.properties.push({ id: p.id, width: null });
    }
    // Rows already there get their numbers, as in Notion.
    if (p.kind.type === "uniqueId") this.numberRows(id, p.id);
    return this.schema(id);
  }

  /** The number a row holds for a unique-ID property, if it holds one. */
  private uniqueIdOf(row: PageId, prop: string): number | null {
    const v = this.values.get(row)?.get(prop);
    return v?.type === "uniqueId" ? v.value : null;
  }

  /** The number a new row gets: one past the highest any row holds, the trash's included. */
  private nextUniqueId(db: PageId, prop: string): number {
    return Math.max(0, ...this.host.allRows(db).map((r) => this.uniqueIdOf(r, prop) ?? 0)) + 1;
  }

  /**
   * As the core (`drusite_crdt`'s `database`): rows with no number for a unique-ID property get
   * one, oldest first, after the highest given; rows with one keep it; the trash's rows count.
   * The memory core's IDs count up, so their order is the order rows were made. Answers how
   * many it numbered.
   */
  numberRows(db: PageId, prop: string): number {
    let next = this.nextUniqueId(db, prop);
    const missing = this.host
      .allRows(db)
      .filter((r) => this.uniqueIdOf(r, prop) === null)
      .sort();
    for (const r of missing) this.setCell(r, prop, { type: "uniqueId", value: next++ });
    return missing.length;
  }

  /** Numbers the rows of `db` that have none, for each of its unique-ID properties. */
  numberAllRows(db: PageId): number {
    const props = this.dbs.get(db)?.properties.filter((p) => p.kind.type === "uniqueId") ?? [];
    return props.reduce((n, p) => n + this.numberRows(db, p.id), 0);
  }

  deleteProperty(id: PageId, prop: string): Schema {
    const db = this.dbs.get(id)!;
    db.properties = db.properties.filter((p) => p.id !== prop);
    return this.schema(id);
  }

  putView(id: PageId, v: View): Schema {
    const db = this.dbs.get(id)!;
    const i = db.views.findIndex((x) => x.id === v.id);
    if (i >= 0) db.views[i] = v;
    else db.views.push(v);
    return this.schema(id);
  }

  deleteView(id: PageId, v: string): Schema {
    const db = this.dbs.get(id)!;
    if (db.views.length > 1) db.views = db.views.filter((x) => x.id !== v);
    return this.schema(id);
  }

  /** A row's values, by property. */
  rowValues(row: PageId): [string, Value][] {
    return [...(this.values.get(row) ?? new Map<string, Value>())];
  }

  /** A row's value for a property, if it has one. */
  value(row: PageId, prop: string): Value | undefined {
    return this.values.get(row)?.get(prop);
  }

  /** A row's stored values, by property. */
  valuesOf(row: PageId): [string, Value][] {
    return [...(this.values.get(row) ?? new Map<string, Value>())];
  }

  setCell(row: PageId, prop: string, value: Value | null): void {
    const m = this.values.get(row) ?? new Map<string, Value>();
    if (value === null) m.delete(prop);
    else m.set(prop, value);
    this.values.set(row, m);
    this.touch(row);
  }

  private nextTime(): number {
    this.lastTime = Math.max(Date.now(), this.lastTime + 1);
    return this.lastTime;
  }

  /** A row's history; one first seen here (made before it was a row) counts as made now. */
  private history(row: PageId): RowHistory {
    let h = this.histories.get(row);
    if (!h) {
      const now = this.nextTime();
      h = { created: now, createdBy: this.host.me(), edited: null, editedBy: null };
      this.histories.set(row, h);
    }
    return h;
  }

  /** Records that a row was edited now, by whoever is signed in. As the core's `touch_row`, an
   *  edit soon after the last one recorded, by the same person, isn't recorded again: the time a
   *  row holds is when its latest run of edits began. */
  touch(row: PageId): void {
    const h = this.history(row);
    const me = this.host.me();
    const now = this.nextTime();
    const sameBy = me ? h.editedBy?.id === me.id : h.editedBy === null;
    if (h.edited !== null && now - h.edited < EDIT_QUIET_MS && sameBy) return;
    h.edited = now;
    if (me) {
      h.editedBy = me;
      h.createdBy ??= me;
    }
  }

  rowCreated(db: PageId, row: PageId): void {
    this.history(row);
    for (const p of this.dbs.get(db)?.properties ?? [])
      if (p.kind.type === "uniqueId") this.setCell(row, p.id, { type: "uniqueId", value: this.nextUniqueId(db, p.id) });
    const status = this.dbs.get(db)?.properties.find((p) => p.kind.type === "status");
    const first = status?.options.find((o) => o.group === "toDo") ?? status?.options[0];
    if (status && first && !this.values.get(row)?.has(status.id)) this.setCell(row, status.id, { type: "status", value: first.id });
  }

  private text(p: PropertyDef, v: Value | undefined, row: PageId): string {
    if (p.kind.type === "title") return this.host.title(row);
    if (!v) return "";
    const opt = (id: string) => p.options.find((o) => o.id === id)?.name ?? "";
    switch (v.type) {
      case "text":
      case "url":
      case "email":
      case "phone":
        return v.value;
      case "number":
        if (v.value === null) return "";
        return showFormat(v.value, p.kind.type === "number" ? p.kind.format : "number");
      case "select":
      case "status":
        return opt(v.value);
      case "multiSelect":
        return v.value.map(opt).join(", ");
      case "date":
        return showDate(v.value);
      case "checkbox":
        return v.value ? "Yes" : "";
      case "people":
        return v.value.map((x) => x.name).join(", ");
      case "files":
        return v.value.map((x) => x.name).join(", ");
      case "relation":
        return v.value.map((r) => this.host.title(r)).join(", ");
      case "uniqueId":
        return p.kind.type === "uniqueId" && p.kind.prefix ? `${p.kind.prefix}-${v.value}` : String(v.value);
    }
  }

  /** A row's cells. `utcOffset` (minutes ahead of UTC) places its created and edited times in
   *  the person's own time. */
  row(db: PageId, row: PageId, utcOffset = 0): RowView {
    const m = this.values.get(row);
    const cells: Cell[] = this.schema(db).properties.map((p) => {
      const value = p.kind.type === "title" ? { type: "text" as const, value: this.host.title(row) } : (m?.get(p.id) ?? null);
      const computed = this.computed(p, row, utcOffset);
      return {
        property: p.id,
        value: computed ? null : value,
        computed,
        pages: value?.type === "relation" ? value.value.map((id) => ({ id, title: this.host.title(id) })) : [],
        text: computed ? show(computed) : this.text(p, value ?? undefined, row),
        error: null,
      };
    });
    return { id: row, title: this.host.title(row), cells };
  }

  /** What a row's history makes of a created or edited property; null for any other. */
  private computed(p: PropertyDef, row: PageId, utcOffset: number): FormulaValue | null {
    const local = (ms: number): FormulaValue => {
      const at = new Date(ms + utcOffset * 60_000);
      const start = `${pad(at.getUTCFullYear(), 4)}-${pad(at.getUTCMonth() + 1)}-${pad(at.getUTCDate())}T${pad(at.getUTCHours())}:${pad(at.getUTCMinutes())}`;
      return { type: "date", value: { start, end: null } };
    };
    const person = (who: Person | null): FormulaValue => (who ? { type: "person", value: who } : NOTHING);
    switch (p.kind.type) {
      case "createdTime":
        return local(this.history(row).created);
      case "editedTime":
        return local(this.history(row).edited ?? this.history(row).created);
      case "createdBy":
        return person(this.history(row).createdBy);
      case "editedBy":
        return person(this.history(row).editedBy);
      default:
        return null;
    }
  }

  /** A cell as the engine reads it (the core's `formula_value` gives the same). */
  private held(def: PropertyDef, row: RowView): Held {
    const c = row.cells.find((x) => x.property === def.id);
    const stored = c?.value ?? null;
    const shown = c?.text ?? "";
    const name = (id: string) => def.options.find((o) => o.id === id)?.name ?? "";
    const text = (s: string): F => (s === "" ? NOTHING : { type: "text", value: s });
    let fv: F = NOTHING;
    switch (def.kind.type) {
      case "formula":
      case "rollup":
      case "createdTime":
      case "editedTime":
      case "createdBy":
      case "editedBy":
        fv = c?.computed ?? NOTHING;
        break;
      case "checkbox":
        fv = { type: "bool", value: stored?.type === "checkbox" && stored.value };
        break;
      case "multiSelect":
      case "relation":
      case "people":
      case "files":
        if (stored?.type === "multiSelect") fv = { type: "list", value: stored.value.map((id) => ({ type: "text", value: name(id) })) };
        else if (stored?.type === "relation") fv = { type: "list", value: (c?.pages ?? []).map((page) => ({ type: "page", value: page })) };
        else if (stored?.type === "people") fv = { type: "list", value: stored.value.map((person) => ({ type: "person", value: person })) };
        else if (stored?.type === "files") fv = { type: "list", value: stored.value.map((f) => ({ type: "text", value: f.name })) };
        else fv = { type: "list", value: [] };
        break;
      default:
        if (!stored) break;
        if (stored.type === "text" || stored.type === "url" || stored.type === "email" || stored.type === "phone") fv = text(stored.value);
        else if (stored.type === "number") fv = stored.value === null ? NOTHING : { type: "number", value: stored.value };
        else if (stored.type === "select" || stored.type === "status") fv = { type: "text", value: name(stored.value) };
        else if (stored.type === "date") fv = { type: "date", value: stored.value };
        else if (stored.type === "checkbox") fv = { type: "bool", value: stored.value };
        else if (stored.type === "uniqueId") fv = { type: "number", value: stored.value };
    }
    return { def, stored, fv, shown };
  }

  /**
   * What a filter says of a row: whether it passes, or nothing when no condition in it has an
   * opinion. A condition has none while it's unfinished (no value chosen yet) or when its
   * property is gone, and one with no opinion is left out of the `and` or `or` around it.
   */
  private verdict(f: Filter, row: RowView, schema: Schema, days: Days): boolean | null {
    if (f.type === "and") {
      let out: boolean | null = null;
      for (const x of f.filters) {
        const v = this.verdict(x, row, schema, days);
        if (v === false) return false;
        if (v === true) out = true;
      }
      return out;
    }
    if (f.type === "or") {
      let out: boolean | null = null;
      for (const x of f.filters) {
        const v = this.verdict(x, row, schema, days);
        if (v === true) return true;
        if (v === false) out = false;
      }
      return out;
    }
    const def = schema.properties.find((p) => p.id === f.property);
    if (!def || unfinished(f)) return null;
    // "Me" on a person property is whoever is looking; with nobody signed in it names no one.
    const me = this.host.me();
    const mine = me && f.value?.type === "id" && f.value.value === "me" && ["people", "createdBy", "editedBy"].includes(def.kind.type);
    return condition(mine ? { ...f, value: { type: "id", value: me.id } } : f, this.held(def, row), days);
  }

  /** The order key of a cell for sorting: options sort by their place, others by value. */
  private sortKey(def: PropertyDef, row: RowView): Key {
    const h = this.held(def, row);
    const place = (id: string) => def.options.findIndex((o) => o.id === id);
    if (h.stored?.type === "select" || h.stored?.type === "status") return place(h.stored.value) < 0 ? NO_KEY : { rank: 1, value: place(h.stored.value) };
    // Each of a row's options in turn, by its place.
    if (h.stored?.type === "multiSelect")
      return listKey(
        h.stored.value
          .map(place)
          .filter((i) => i >= 0)
          .map((i) => ({ rank: 1, value: i })),
      );
    // To the millisecond: a cell shows the minute, but rows made within one still have an order.
    if (def.kind.type === "createdTime") return { rank: 1, value: this.history(row.id).created };
    // To the minute a cell shows, which is all an edited time is good for: an edit soon after
    // another isn't recorded (see `touch`), so the milliseconds say when a run of edits began,
    // not which row was edited last.
    if (def.kind.type === "editedTime") {
      const h = this.history(row.id);
      return { rank: 1, value: Math.floor((h.edited ?? h.created) / 60_000) };
    }
    return keyOf(h.fv);
  }

  /** The groups a row falls in: one, or one per item of a multi-valued property; none when it
   *  has no value. */
  private slots(def: PropertyDef, row: RowView, unit: DateUnit, weekStart: number): Slot[] {
    const h = this.held(def, row);
    const v = h.stored;
    const option = (id: string, value: Value): Slot => ({ key: id, label: "", value, order: NO_KEY });
    if (v?.type === "select" || v?.type === "status") return [option(v.value, v)];
    if (v?.type === "multiSelect") return v.value.map((id) => option(id, { type: "multiSelect", value: [id] }));
    if (v?.type === "checkbox") return [checked(v.value, true)];
    if (!v && def.kind.type === "checkbox") return [checked(false, true)];
    if (v?.type === "people") return v.value.map((p) => ({ key: personKey(p), label: p.name, value: { type: "people", value: [p] }, order: textKey(p.name) }));
    if (v?.type === "relation")
      return v.value.map((id) => {
        const title = this.host.title(id);
        return { key: id, label: title, value: { type: "relation", value: [id] }, order: textKey(title) };
      });
    // A row made in the group, or dropped on it, gets the group's first day.
    if (v?.type === "date") return [dateSlot(dayOf(v.value.start), unit, weekStart, true)];
    if (v && !valueEmpty(v)) {
      if (v.type === "number" && v.value === null) return [];
      const text = h.shown;
      // A row's ID is its own, and a title is no value a group gives: neither is handed on.
      if (v.type === "uniqueId") return [{ key: text, label: text, value: null, order: { rank: 1, value: v.value } }];
      if (v.type === "number") return [{ key: text, label: text, value: v, order: numberKey(v.value) }];
      return [{ key: text, label: text, value: def.kind.type === "title" ? null : v, order: textKey(text) }];
    }
    if (v || isStored(def)) return [];
    const out: Slot[] = [];
    computedSlots(h.fv, h.shown, unit, weekStart, out);
    return out;
  }

  private group(rows: RowView[], g: View["group"] & object, def: PropertyDef, weekStart: number): RowGroup[] {
    // Each group with what it's ordered by.
    const groups: { group: RowGroup; order: Key }[] = [];
    // A person's group is keyed by their ID in lower case, and a view saved before that may
    // have hidden the group under the ID as it was written.
    const people = ["people", "createdBy", "editedBy"].includes(def.kind.type);
    const hidden = (key: string) => g.hidden.some((h) => h === key || (people && sameId(h, key)));
    const add = (slot: Slot, color: Color) => {
      if (groups.some((x) => x.group.key === slot.key)) return;
      groups.push({ group: { key: slot.key, label: slot.label, color, value: slot.value, rows: [], hidden: hidden(slot.key) }, order: slot.order });
    };
    const none = (): Slot => ({ key: "", label: `No ${def.name}`, value: null, order: NO_KEY });
    // The groups a property's options make come first, in the options' order.
    if (hasOptions(def)) {
      add(none(), "default");
      for (const o of def.options) {
        const value: Value =
          def.kind.type === "status" ? { type: "status", value: o.id } : def.kind.type === "multiSelect" ? { type: "multiSelect", value: [o.id] } : { type: "select", value: o.id };
        add({ key: o.id, label: o.name, value, order: NO_KEY }, o.color);
      }
    } else if (def.kind.type === "checkbox") {
      add(checked(true, true), "default");
      add(checked(false, true), "default");
    } else add(none(), "default");
    const fixed = hasOptions(def) || def.kind.type === "checkbox";
    for (const r of rows) {
      let slots = this.slots(def, r, g.dateUnit ?? "month", weekStart);
      // A row whose option is gone has no group of its own to go to: it goes with the rows
      // that have none.
      if (fixed) slots = slots.filter((s) => groups.some((x) => x.group.key === s.key));
      if (slots.length === 0) slots = [none()];
      const seen = new Set<string>();
      for (const slot of slots) {
        if (seen.has(slot.key)) continue;
        seen.add(slot.key);
        add(slot, "default");
        groups.find((x) => x.group.key === slot.key)?.group.rows.push(r);
      }
    }
    let out = g.hideEmpty ? groups.filter((x) => x.group.rows.length > 0) : groups;
    // By what a person reads (a name, a number, a day), not by the key; the group without a
    // value last.
    if (!fixed)
      out = [...out].sort((a, b) => {
        if (a.group.key === "" || b.group.key === "") return a.group.key === b.group.key ? 0 : a.group.key === "" ? 1 : -1;
        return compareKeys(a.order, b.order) || order(a.group.key, b.group.key);
      });
    return out.map((x) => x.group);
  }

  query(db: PageId, viewId: string | null, clock?: Clock, adjust?: ViewAdjust | null): ViewResult {
    const schema = this.schema(db);
    const saved = schema.views.find((x) => x.id === viewId) ?? schema.views[0]!;
    // As the core: a filter and sorts for this answer only, the saved view left as it is.
    const v = adjust ? { ...saved, filter: adjust.filter, sorts: adjust.sorts } : saved;
    const weekStart = this.host.weekStart();
    const now = new Date();
    const days: Days = { today: clock ? dayOf(clock.now) : `${pad(now.getFullYear(), 4)}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`, weekStart };
    const all = this.host
      .rows(db)
      .filter((r) => this.host.inViews(r))
      .map((r) => this.row(db, r, clock?.utcOffset ?? 0));
    // A filter with no opinion passes every row.
    let rows = v.filter ? all.filter((r) => this.verdict(v.filter!, r, schema, days) ?? true) : all;
    if (v.sorts.length) {
      const keys = new Map(
        rows.map((r) => [
          r.id,
          v.sorts.map((s) => {
            const def = schema.properties.find((x) => x.id === s.property);
            return def ? this.sortKey(def, r) : NO_KEY;
          }),
        ]),
      );
      // Stable: rows that tie keep the order they had.
      rows = [...rows].sort((a, b) => {
        for (const [i, s] of v.sorts.entries()) {
          const x = keys.get(a.id)?.[i] ?? NO_KEY;
          const y = keys.get(b.id)?.[i] ?? NO_KEY;
          // Empty values go last, whichever way the sort runs.
          if (x.rank === 0 || y.rank === 0) {
            if (x.rank === y.rank) continue;
            return x.rank === 0 ? 1 : -1;
          }
          const o = compareKeys(x, y);
          if (o !== 0) return s.descending ? -o : o;
        }
        return 0;
      });
    }
    // A board with no grouping groups by its first status property, or else its first select.
    const grouping =
      v.group ??
      (v.layout === "board"
        ? [schema.properties.find((p) => p.kind.type === "status"), schema.properties.find((p) => p.kind.type === "select")]
            .filter((p) => p !== undefined)
            .map((p) => ({ property: p.id, hidden: [], hideEmpty: false, dateUnit: null }))[0]
        : undefined) ??
      null;
    const def = grouping ? schema.properties.find((p) => p.id === grouping.property) : undefined;
    const groups: RowGroup[] = grouping && def ? this.group(rows, grouping, def, weekStart) : [{ key: "", label: "", color: "default", value: null, rows, hidden: false }];
    return { schema, view: v, groups, shown: rows.length, total: all.length };
  }
}

// ---- The view engine: what a view's filter, sorts and groups make of the rows ----
//
// The same rules as the Rust core's (`crates/drusite-db/src/compute.rs`), function for function,
// and held to the same answers by the cases both run (`crates/drusite-db/tests/view-cases.json`).

type F = FormulaValue;

const NOTHING: F = { type: "empty" };

/** The days a view's date conditions count from. */
interface Days {
  today: string;
  /** 0 Sunday to 6 Saturday. */
  weekStart: number;
}

/** A cell as the engine reads it: its property, what's stored, the value as a formula sees it
 *  (with names for IDs), and what it shows. */
interface Held {
  def: PropertyDef;
  stored: Value | null;
  fv: F;
  shown: string;
}

const pad = (n: number, width = 2) => String(n).padStart(width, "0");
const dayOf = (s: string) => s.slice(0, 10);

/** A day as a count of days, and back. */
function dayNumber(day: string): number {
  const [y = 1970, m = 1, d = 1] = day.split("-").map(Number);
  // setUTCFullYear, since Date.UTC reads a year under 100 as 19xx.
  const at = new Date(0);
  at.setUTCFullYear(y, m - 1, d);
  return Math.round(at.getTime() / 86_400_000);
}

function dayAt(n: number): string {
  const at = new Date(n * 86_400_000);
  return `${pad(at.getUTCFullYear(), 4)}-${pad(at.getUTCMonth() + 1)}-${pad(at.getUTCDate())}`;
}

/** A day written `YYYY-MM-DD`, if `s` is one. */
function parseDay(s: string): string | null {
  return /^\d{4}-\d{2}-\d{2}$/.test(s) && dayAt(dayNumber(s)) === s ? s : null;
}

const shift = (day: string, days: number) => dayAt(dayNumber(day) + days);

/** The same day a number of months on (or back), or the month's last day when it has no such
 *  day: a month after 31 January is the end of February. */
function shiftMonths(day: string, months: number): string {
  const [y = 1970, m = 1, d = 1] = day.split("-").map(Number);
  const at = y * 12 + (m - 1) + months;
  const year = Math.floor(at / 12);
  const month = at - year * 12 + 1;
  for (let last = d; last >= 28; last--) {
    const made = parseDay(`${pad(year, 4)}-${pad(month)}-${pad(last)}`);
    if (made) return made;
  }
  return `${pad(year, 4)}-${pad(month)}-${pad(d)}`;
}

/** The first day of the week `day` is in. */
function weekOf(day: string, weekStart: number): string {
  const weekday = new Date(dayNumber(day) * 86_400_000).getUTCDay();
  return shift(day, -((weekday + 7 - (weekStart % 7)) % 7));
}

function relativeDay(r: RelativeDay, days: Days): string {
  switch (r) {
    case "today":
      return days.today;
    case "tomorrow":
      return shift(days.today, 1);
    case "yesterday":
      return shift(days.today, -1);
    case "oneWeekAgo":
      return shift(days.today, -7);
    case "oneWeekFromNow":
      return shift(days.today, 7);
    case "oneMonthAgo":
      return shiftMonths(days.today, -1);
    case "oneMonthFromNow":
      return shiftMonths(days.today, 1);
  }
}

/** The days an operator such as "past month" or "this week" spans, both ends counted in. */
function windowOf(op: FilterOp, days: Days): [string, string] | null {
  const today = days.today;
  switch (op) {
    case "pastWeek":
      return [shift(today, -7), today];
    case "pastMonth":
      return [shiftMonths(today, -1), today];
    case "pastYear":
      return [shiftMonths(today, -12), today];
    case "nextWeek":
      return [today, shift(today, 7)];
    case "nextMonth":
      return [today, shiftMonths(today, 1)];
    case "nextYear":
      return [today, shiftMonths(today, 12)];
    case "thisWeek": {
      const first = weekOf(today, days.weekStart);
      return [first, shift(first, 6)];
    }
    case "thisMonth": {
      const first = `${today.slice(0, 7)}-01`;
      return [first, shift(shiftMonths(first, 1), -1)];
    }
    case "thisYear": {
      const first = `${today.slice(0, 4)}-01-01`;
      return [first, shift(shiftMonths(first, 12), -1)];
    }
    default:
      return null;
  }
}

const TAKES_NONE: FilterOp[] = ["isEmpty", "isNotEmpty", "pastWeek", "pastMonth", "pastYear", "nextWeek", "nextMonth", "nextYear", "thisWeek", "thisMonth", "thisYear"];
const DATE_OPS: FilterOp[] = ["before", "after", "onOrBefore", "onOrAfter", "pastWeek", "pastMonth", "pastYear", "nextWeek", "nextMonth", "nextYear", "thisWeek", "thisMonth", "thisYear"];

/** Whether a condition is still being filled in: its operator compares with a value and it has
 *  none yet (or a blank one). */
function unfinished(c: FilterCondition): boolean {
  if (TAKES_NONE.includes(c.op)) return false;
  if (c.value === null) return true;
  if (c.value.type === "text") return c.value.value.trim() === "";
  if (c.value.type === "id") return c.value.value === "";
  return false;
}

/** A number as a cell shows it: rounded to 12 decimal places (the core's `show_number`). */
function showNumber(n: number): string {
  return Number.isFinite(n) ? String(Number(n.toFixed(12))) : "";
}

function show(v: F): string {
  switch (v.type) {
    case "empty":
      return "";
    case "number":
      return showNumber(v.value);
    case "text":
      return v.value;
    case "bool":
      return String(v.value);
    case "date":
      return showDate(v.value);
    case "person":
      return v.value.name;
    case "page":
      return v.value.title;
    case "list":
      return v.value.map(show).join(", ");
  }
}

const itemsOf = (v: F): F[] => (v.type === "list" ? v.value : [v]);

/** A number as someone types one: digits, with an optional sign and decimals. */
function typedNumber(s: string): number | null {
  const t = s.trim();
  return /^-?[0-9]+(\.[0-9]+)?$/.test(t) ? Number(t) : null;
}

/** An ID with its ASCII letters in lower case: the only letters whose case an ID match ignores. */
const foldId = (s: string) => s.replace(/[A-Z]/g, (c) => c.toLowerCase());

/** Whether two IDs are the same but for the case of their ASCII letters. */
const sameId = (a: string, b: string) => foldId(a) === foldId(b);

/** The key of a person's group: their ID in lower case, since a filter takes `Ada@Example.com`
 *  and `ada@example.com` for one person and their rows belong in one group. The group's value
 *  stays the person as the first of those rows holds them. */
const personKey = (p: Person) => foldId(p.id);

/** Whether `p` is the person a filter names by `id`: their ID or their email, in any case. */
const isPerson = (p: Person, id: string) => sameId(p.id, id) || (p.email !== null && sameId(p.email, id));

const hasOptions = (p: PropertyDef) => p.kind.type === "select" || p.kind.type === "status" || p.kind.type === "multiSelect";

/** Whether a row stores a value for the property (rather than it being computed or the title). */
const isStored = (p: PropertyDef) => !["title", "createdTime", "createdBy", "editedTime", "editedBy", "rollup", "formula"].includes(p.kind.type);

/** Whether the cell has what a filter names by ID: an option (or, for a status, a whole group
 *  of them), a person, a row. Null when the cell holds nothing that goes by an ID. */
function hasId(h: Held, want: string): boolean | null {
  if (hasOptions(h.def)) {
    const s = h.stored;
    const ids = s?.type === "select" || s?.type === "status" ? [s.value] : s?.type === "multiSelect" ? s.value : [];
    return ids.includes(want) || h.def.options.some((o) => ids.includes(o.id) && o.group !== null && o.group === want);
  }
  const items = itemsOf(h.fv);
  const byId = ["people", "createdBy", "editedBy", "relation"].includes(h.def.kind.type) || items.some((i) => i.type === "person" || i.type === "page");
  if (!byId) return null;
  return items.some((i) => (i.type === "person" ? isPerson(i.value, want) : i.type === "page" ? sameId(i.value.id, want) : false));
}

/** A date condition. A row's date may be a range: "is" and the spans ("this week") hold when
 *  the range touches the day or span, "before" and "on or before" go by its start, "after" and
 *  "on or after" by its end. A row with no date fails them all but "is not". */
function dateCondition(c: FilterCondition, fv: F, days: Days): boolean {
  const ranges: [string, string][] = [];
  for (const i of itemsOf(fv)) {
    if (i.type !== "date") continue;
    const start = dayOf(i.value.start);
    const end = i.value.end ? dayOf(i.value.end) : start;
    ranges.push([start, end > start ? end : start]);
  }
  const any = (test: (s: string, e: string) => boolean) => ranges.some(([s, e]) => test(s, e));
  const span = windowOf(c.op, days);
  if (span) return any((s, e) => s <= span[1] && e >= span[0]);
  const v = c.value;
  // A day written out, as an agent may send one.
  const want = v?.type === "date" ? v.value : v?.type === "relative" ? relativeDay(v.value, days) : v?.type === "text" ? parseDay(v.value.trim()) : null;
  if (want === null) return false;
  switch (c.op) {
    case "equals":
      return any((s, e) => s <= want && want <= e);
    case "notEquals":
      return !any((s, e) => s <= want && want <= e);
    case "before":
      return any((s) => s < want);
    case "after":
      return any((_, e) => e > want);
    case "onOrBefore":
      return any((s) => s <= want);
    case "onOrAfter":
      return any((_, e) => e >= want);
    default:
      return false;
  }
}

/** A condition comparing with text, whatever case either is in. A cell with several items is
 *  each of its items as well as the whole it shows; a person is their name and their email; a
 *  number is what the cell shows and the bare number, and typed digits compare as a number. */
function textCondition(op: FilterOp, wanted: string, h: Held): boolean {
  const want = wanted.toLowerCase();
  const have = [h.shown.toLowerCase()];
  for (const i of itemsOf(h.fv)) {
    if (i.type === "person") {
      have.push(i.value.name.toLowerCase());
      if (i.value.email !== null) have.push(i.value.email.toLowerCase());
    } else have.push(show(i).toLowerCase());
  }
  let number: [number, number] | null = null;
  if (h.fv.type === "number") {
    const kind = h.def.kind;
    const prefix = kind.type === "uniqueId" && kind.prefix ? `${kind.prefix.toLowerCase()}-` : null;
    // "TASK-12" is 12.
    const typed = typedNumber(prefix !== null && want.trim().startsWith(prefix) ? want.trim().slice(prefix.length) : want);
    if (typed !== null) number = [h.fv.value, typed];
  }
  const equals = (number !== null && number[0] === number[1]) || have.includes(want);
  switch (op) {
    case "equals":
      return equals;
    case "notEquals":
      return !equals;
    case "contains":
      return have.some((x) => x.includes(want));
    case "notContains":
      return !have.some((x) => x.includes(want));
    case "startsWith":
      return have.some((x) => x.startsWith(want));
    case "endsWith":
      return have.some((x) => x.endsWith(want));
    case "greater":
      return number !== null && number[0] > number[1];
    case "less":
      return number !== null && number[0] < number[1];
    case "greaterOrEqual":
      return number !== null && number[0] >= number[1];
    case "lessOrEqual":
      return number !== null && number[0] <= number[1];
    default:
      return false;
  }
}

function valueEmpty(v: Value): boolean {
  switch (v.type) {
    case "text":
    case "url":
    case "email":
    case "phone":
    case "select":
    case "status":
      return v.value === "";
    case "multiSelect":
    case "files":
    case "people":
    case "relation":
      return v.value.length === 0;
    default:
      return false;
  }
}

/** Whether one finished condition holds. */
function condition(c: FilterCondition, h: Held, days: Days): boolean {
  const { fv } = h;
  // 0 and unchecked are values.
  const empty = h.stored ? valueEmpty(h.stored) : fv.type === "empty" || (fv.type === "text" && fv.value === "") || (fv.type === "list" && fv.value.length === 0);
  if (c.op === "isEmpty") return empty;
  if (c.op === "isNotEmpty") return !empty;
  const v = c.value;
  // By the operator and the value's type, not by what the cell happens to hold: "in the past
  // week" is a date condition on a row with no date too (and fails there).
  if (DATE_OPS.includes(c.op) || v?.type === "date" || v?.type === "relative") return dateCondition(c, fv, days);
  if (!v) return true;
  switch (v.type) {
    case "id": {
      // Options, people and rows, by ID.
      const has = hasId(h, v.value);
      if (has === null) return textCondition(c.op, v.value, h);
      if (c.op === "equals" || c.op === "contains") return has;
      if (c.op === "notEquals" || c.op === "notContains") return !has;
      return false;
    }
    case "number": {
      if (fv.type !== "number") return c.op === "notEquals";
      const have = fv.value;
      switch (c.op) {
        case "equals":
          return have === v.value;
        case "notEquals":
          return have !== v.value;
        case "greater":
          return have > v.value;
        case "less":
          return have < v.value;
        case "greaterOrEqual":
          return have >= v.value;
        case "lessOrEqual":
          return have <= v.value;
        default:
          return false;
      }
    }
    case "checkbox": {
      const have = fv.type === "bool" && fv.value;
      return c.op === "notEquals" ? have !== v.value : have === v.value;
    }
    case "text":
      return textCondition(c.op, v.value, h);
    default:
      return true;
  }
}

/** What a cell is ordered by, in a sort and among groups: nothing, a number, text (lower-cased),
 *  a checkbox, a date, or the items of a multi-valued cell in turn. One order for every pair. */
type Key = { rank: 0 } | { rank: 1; value: number } | { rank: 2; value: string } | { rank: 3; value: boolean } | { rank: 4; value: DateValue } | { rank: 5; value: Key[] };

const NO_KEY: Key = { rank: 0 };
const numberKey = (n: number): Key => (Number.isNaN(n) ? NO_KEY : { rank: 1, value: n });
const textKey = (s: string): Key => (s === "" ? NO_KEY : { rank: 2, value: s.toLowerCase() });

function listKey(items: Key[]): Key {
  const filled = items.filter((k) => k.rank !== 0);
  return filled.length ? { rank: 5, value: filled } : NO_KEY;
}

function keyOf(v: F): Key {
  switch (v.type) {
    case "empty":
      return NO_KEY;
    case "number":
      return numberKey(v.value);
    case "text":
      return textKey(v.value);
    // Unchecked is a value, before checked: the direction of the sort turns it round.
    case "bool":
      return { rank: 3, value: v.value };
    case "date":
      return { rank: 4, value: v.value };
    case "person":
      return textKey(v.value.name);
    case "page":
      return textKey(v.value.title);
    case "list":
      return listKey(v.value.map(keyOf));
  }
}

const order = <T,>(a: T, b: T) => (a < b ? -1 : a > b ? 1 : 0);

/** Text in the order a person expects: a run of digits counts as its number, so "Item 2" comes
 *  before "Item 10"; everything else by character (code point, as the core compares). */
function natural(x: string, y: string): number {
  const a = Array.from(x, (c) => c.codePointAt(0) ?? 0);
  const b = Array.from(y, (c) => c.codePointAt(0) ?? 0);
  const digit = (c: number | undefined) => c !== undefined && c >= 48 && c <= 57;
  // The digits from `at` on, without leading zeros, and where they end.
  const digits = (s: number[], at: number): [number, number] => {
    let end = at;
    while (digit(s[end])) end++;
    let start = at;
    while (start < end && s[start] === 48) start++;
    return [start, end];
  };
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (digit(a[i]) && digit(b[j])) {
      const [xs, xe] = digits(a, i);
      const [ys, ye] = digits(b, j);
      if (xe - xs !== ye - ys) return order(xe - xs, ye - ys);
      for (let k = 0; k < xe - xs; k++) if (a[xs + k] !== b[ys + k]) return order(a[xs + k] ?? 0, b[ys + k] ?? 0);
      i = xe;
      j = ye;
    } else {
      if (a[i] !== b[j]) return order(a[i] ?? 0, b[j] ?? 0);
      i++;
      j++;
    }
  }
  return order(a.length - i, b.length - j);
}

function compareKeys(a: Key, b: Key): number {
  if (a.rank === 1 && b.rank === 1) return order(a.value, b.value);
  if (a.rank === 2 && b.rank === 2) return natural(a.value, b.value);
  if (a.rank === 3 && b.rank === 3) return order(a.value, b.value);
  // By when it starts, then by when it ends (a day before a range from that day).
  if (a.rank === 4 && b.rank === 4) return order(a.value.start, b.value.start) || order(a.value.end ?? "", b.value.end ?? "");
  if (a.rank === 5 && b.rank === 5) {
    for (let i = 0; i < Math.min(a.value.length, b.value.length); i++) {
      const o = compareKeys(a.value[i] ?? NO_KEY, b.value[i] ?? NO_KEY);
      if (o !== 0) return o;
    }
    return order(a.value.length, b.value.length);
  }
  return order(a.rank, b.rank);
}

/** A group a row goes in: its key and label, the value a row put in it gets, and what orders
 *  it among the groups. */
interface Slot {
  key: string;
  label: string;
  value: Value | null;
  order: Key;
}

/** The group of a checkbox's (or a formula's) checked or unchecked rows, checked first. */
const checked = (on: boolean, stored: boolean): Slot => ({
  key: String(on),
  label: on ? "Checked" : "Unchecked",
  value: stored ? { type: "checkbox", value: on } : null,
  order: { rank: 1, value: on ? 0 : 1 },
});

/** A day as the core's cells show one, in English as the core writes its group labels. */
function longDay(day: string): string {
  const [y = 0, m = 1, d = 1] = day.split("-").map(Number);
  return `${MONTHS[m - 1] ?? ""} ${d}, ${y}`;
}

/** The group a date falls in by `unit`, oldest first among its groups. `stored` says a row can
 *  be given the date: the group's first day. */
function dateSlot(day: string, unit: DateUnit, weekStart: number, stored: boolean): Slot {
  const [y = 0, m = 1] = day.split("-").map(Number);
  let key = day;
  let label = longDay(day);
  let first = day;
  if (unit === "week") {
    first = weekOf(day, weekStart);
    key = first;
    label = `Week of ${longDay(first)}`;
  } else if (unit === "month") {
    key = day.slice(0, 7);
    label = `${MONTHS[m - 1] ?? ""} ${y}`;
    first = `${key}-01`;
  } else if (unit === "year") {
    key = String(y);
    label = key;
    first = `${day.slice(0, 4)}-01-01`;
  }
  const value: DateValue = { start: first, end: null };
  return { key, label, value: stored ? { type: "date", value } : null, order: { rank: 4, value } };
}

/** The groups a computed value falls in: by what the value is, so a created time groups as a
 *  date does. Nothing can be set on these, so no value. */
function computedSlots(v: F, shown: string, unit: DateUnit, weekStart: number, out: Slot[]): void {
  const slot = (key: string, label: string, order: Key) => out.push({ key, label, value: null, order });
  switch (v.type) {
    case "empty":
      return;
    case "text":
      if (v.value !== "") slot(v.value, v.value, textKey(v.value));
      return;
    // 0 and false are values: a count of none is not "no count".
    case "number":
      if (!Number.isNaN(v.value)) slot(shown, shown, { rank: 1, value: v.value });
      return;
    case "bool":
      out.push(checked(v.value, false));
      return;
    case "date":
      out.push(dateSlot(dayOf(v.value.start), unit, weekStart, false));
      return;
    case "person":
      slot(personKey(v.value), v.value.name, textKey(v.value.name));
      return;
    case "page":
      slot(v.value.id, v.value.title, textKey(v.value.title));
      return;
    case "list":
      for (const i of v.value) computedSlots(i, show(i), unit, weekStart, out);
  }
}
