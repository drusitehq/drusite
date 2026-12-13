// SPDX-License-Identifier: AGPL-3.0-or-later

// The filter block: a block whose kind holds a page query, shown as the live list of pages it
// matches, with a small form to change the query. Its text (only possible through a concurrent
// edit) is kept but not shown, as a divider's is.

import type { Node } from "prosemirror-model";
import type { EditorView, NodeView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { Comparison, Condition, PageId, PageInfo, PageQuery, PropertyValue } from "../core/types";
import { moodOf } from "../journal/mood";
import { DEFAULT_QUERY, parseQuery } from "../journal/query";
import { plural, t } from "../lib/i18n/i18n";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { attrsOf } from "./convert";

/** What a filter block needs from the app: the core, and a way to open a page. */
export interface QueryHost {
  client: CoreClient;
  open: (id: PageId) => void;
  /** Opens a page at one of its blocks (a link to a block). */
  openBlock?: (page: PageId, block: string) => void;
  pages: () => PageInfo[];
  /** Moves a page to the trash, with the app's Undo. */
  remove?: (pages: PageId | PageId[]) => void | Promise<void>;
  /** Says what went wrong, as the app does for a page's own controls. */
  error?: (e: unknown) => void;
}

let host: QueryHost | null = null;

export function setQueryHost(h: QueryHost | null): void {
  host = h;
}

/** The app's side of the widgets in pages: the core, and opening a page. */
export function queryHost(): QueryHost | null {
  return host;
}

export function defaultQueryJson(): string {
  return JSON.stringify(DEFAULT_QUERY);
}

/** The comparisons, with their words: made when shown, once the language is in (lib/i18n). */
const comparisons = (): [Comparison, string][] => [
  ["equals", t("is")],
  ["notEquals", t("is not")],
  ["contains", t("contains")],
  ["greater", ">"],
  ["greaterOrEqual", "≥"],
  ["less", "<"],
  ["lessOrEqual", "≤"],
  ["exists", t("is set")],
  ["missing", t("is not set")],
];

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Record<string, string | number | boolean | null> = {},
  ...kids: (string | globalThis.Node)[]
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  Object.assign(e, props);
  e.append(...kids);
  return e;
}

function describe(q: PageQuery): string {
  const parts: string[] = [q.kind === "journal" ? t("Journal entries") : q.kind === "page" ? t("Pages") : t("All pages")];
  for (const c of q.conditions) parts.push(condition(c));
  if (q.sort) parts.push(q.sort.descending ? t("by {property} (newest first)", { property: q.sort.by }) : t("by {property}", { property: q.sort.by }));
  if (q.limit != null) parts.push(plural(q.limit, "first {n}", "first {n}"));
  return parts.join(" · ");
}

/** A condition as the summary reads it: "Mood ≥ 4". */
function condition(c: Condition): string {
  const v = c.value ? (c.value.type === "checkbox" ? (c.value.value ? t("yes") : t("no")) : showValue(c.value)) : "";
  const p = { property: c.property, value: v };
  switch (c.comparison) {
    case "equals":
      return t("{property} is {value}", p).trim();
    case "notEquals":
      return t("{property} is not {value}", p).trim();
    case "contains":
      return t("{property} contains {value}", p).trim();
    case "greater":
      return t("{property} > {value}", p).trim();
    case "greaterOrEqual":
      return t("{property} ≥ {value}", p).trim();
    case "less":
      return t("{property} < {value}", p).trim();
    case "lessOrEqual":
      return t("{property} ≤ {value}", p).trim();
    case "exists":
      return t("{property} is set", p);
    case "missing":
      return t("{property} is not set", p);
    default:
      return `${c.property} ${c.comparison as string}${v ? ` ${v}` : ""}`;
  }
}

function showValue(v: PropertyValue): string {
  return v.type === "checkbox" ? (v.value ? "yes" : "no") : String(v.value ?? "");
}

/** Reads a typed value: a number, a YYYY-MM-DD day, yes/no, or text. */
function readValue(raw: string): PropertyValue {
  const t = raw.trim();
  if (/^\d{4}-\d{2}-\d{2}$/.test(t)) return { type: "date", value: t };
  if (t !== "" && Number.isFinite(Number(t))) return { type: "number", value: Number(t) };
  if (/^(yes|true)$/i.test(t)) return { type: "checkbox", value: true };
  if (/^(no|false)$/i.test(t)) return { type: "checkbox", value: false };
  return { type: "text", value: raw };
}

/** A Lucide icon inside a <span>, for the plain-DOM widget. */
function icon(name: IconName, size = 16): HTMLSpanElement {
  const span = el("span", { className: "query-icon" });
  span.innerHTML = iconSvg(name, size);
  return span;
}

export function queryView(node: Node, view: EditorView, getPos: () => number | undefined, setAttrs: (n: Node) => void): NodeView {
  const dom = document.createElement("div");
  setAttrs(node);
  const contentDOM = el("div", { className: "block-text query-text" });
  const summaryText = el("span", { className: "query-summary-text" });
  const summary = el("span", { className: "query-summary" }, icon("list-filter"), summaryText);
  const edit = el("button", { className: "btn small ghost query-edit", type: "button", textContent: t("Edit filter") });
  const form = el("div", { className: "query-form", hidden: true });
  const list = el("ul", { className: "query-results" });
  const widget = el("div", { className: "query-widget", contentEditable: "false" }, el("div", { className: "query-head" }, summary, edit), form, list);
  dom.append(widget, contentDOM);

  let query = parseQuery(attrsOf(node).kind.type === "query" ? (attrsOf(node).kind as { query: string }).query : "");
  let seq = 0;

  const save = (q: PageQuery) => {
    const pos = getPos();
    if (pos === undefined) return;
    view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", { type: "query", query: JSON.stringify(q) }));
  };

  async function refresh() {
    summaryText.textContent = describe(query);
    if (!host) return;
    const mine = ++seq;
    let pages: PageInfo[];
    try {
      pages = await host.client.queryPages(query);
    } catch {
      return;
    }
    if (mine !== seq) return;
    list.replaceChildren(
      ...(pages.length === 0
        ? [el("li", { className: "query-empty", textContent: t("No pages match.") })]
        : pages.map((p) => {
            const mood = moodOf(p);
            const b = el("button", { type: "button" }, icon(p.kind === "journal" ? "calendar-days" : "file"), p.title || t("Untitled"));
            if (mood) {
              const m = icon(mood.icon);
              m.className = "query-mood";
              m.title = mood.label;
              m.setAttribute("role", "img");
              m.setAttribute("aria-label", mood.label);
              b.append(m);
            }
            b.addEventListener("click", () => host?.open(p.id));
            return el("li", {}, b);
          })),
    );
  }

  function renderForm() {
    const kind = el("select", { className: "select-native", ariaLabel: t("Which pages") });
    for (const [v, label] of [["", t("All pages")], ["journal", t("Journal entries")], ["page", t("Other pages")]]) {
      kind.append(el("option", { value: v!, textContent: label!, selected: (query.kind ?? "") === v }));
    }
    kind.addEventListener("change", () => save({ ...query, kind: kind.value === "" ? null : (kind.value as PageQuery["kind"]) }));

    const rows = query.conditions.map((c, i) => {
      const prop = el("input", { className: "input", value: c.property, placeholder: t("Property"), ariaLabel: t("Property") });
      const cmp = el("select", { className: "select-native", ariaLabel: t("Comparison") });
      for (const [k, label] of comparisons()) cmp.append(el("option", { value: k, textContent: label, selected: k === c.comparison }));
      const val = el("input", { className: "input", value: c.value ? showValue(c.value) : "", placeholder: t("Value"), ariaLabel: t("Value") });
      const remove = el("button", { className: "icon-btn", type: "button", ariaLabel: t("Remove condition"), title: t("Remove condition") }, icon("x", 14));
      const update = () => {
        const next: Condition = {
          property: prop.value.trim(),
          comparison: cmp.value as Comparison,
          value: cmp.value === "exists" || cmp.value === "missing" ? null : readValue(val.value),
        };
        save({ ...query, conditions: query.conditions.map((x, j) => (j === i ? next : x)) });
      };
      prop.addEventListener("change", update);
      cmp.addEventListener("change", update);
      val.addEventListener("change", update);
      remove.addEventListener("click", () => save({ ...query, conditions: query.conditions.filter((_, j) => j !== i) }));
      return el("div", { className: "query-row" }, prop, cmp, val, remove);
    });
    const add = el("button", { className: "btn small ghost", type: "button" }, icon("plus", 14), t("Add a condition"));
    add.addEventListener("click", () => save({ ...query, conditions: [...query.conditions, { property: "Mood", comparison: "greaterOrEqual", value: { type: "number", value: 4 } }] }));

    const sortBy = el("input", { className: "input", value: query.sort?.by ?? "", placeholder: t("Sort by (a property, or title)"), ariaLabel: t("Sort by") });
    const desc = el("input", { className: "checkbox", type: "checkbox", checked: query.sort?.descending ?? false, ariaLabel: t("Descending") });
    const limit = el("input", { className: "input", type: "number", min: "1", value: query.limit == null ? "" : String(query.limit), placeholder: t("No limit"), ariaLabel: t("Limit") });
    const sortChange = () =>
      save({ ...query, sort: sortBy.value.trim() === "" ? null : { by: sortBy.value.trim(), descending: desc.checked } });
    sortBy.addEventListener("change", sortChange);
    desc.addEventListener("change", sortChange);
    limit.addEventListener("change", () => {
      const n = Number(limit.value);
      save({ ...query, limit: limit.value === "" || !Number.isFinite(n) || n < 1 ? null : Math.floor(n) });
    });

    form.replaceChildren(
      el("div", { className: "query-row" }, kind),
      ...rows,
      el("div", { className: "query-row" }, add),
      el("div", { className: "query-row" }, sortBy, el("label", {}, desc, ` ${t("Descending")}`), limit),
    );
  }

  edit.addEventListener("click", () => {
    form.hidden = !form.hidden;
    edit.textContent = form.hidden ? t("Edit filter") : t("Done");
    if (!form.hidden) renderForm();
  });

  const stop = host?.client.subscribe((e) => {
    if (e.type === "pagesChanged") void refresh();
  });
  void refresh();

  return {
    dom,
    contentDOM,
    update(next) {
      const k = attrsOf(next).kind;
      if (k.type !== "query") return false;
      node = next;
      setAttrs(next);
      const q = parseQuery(k.query);
      if (JSON.stringify(q) !== JSON.stringify(query)) {
        query = q;
        if (!form.hidden) renderForm();
        void refresh();
      }
      return true;
    },
    stopEvent: (e) => widget.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => widget.contains(m.target as globalThis.Node),
    destroy: () => stop?.(),
  };
}
