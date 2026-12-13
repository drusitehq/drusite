// SPDX-License-Identifier: AGPL-3.0-or-later

// The `@` menu, as in Notion: `@` at the start of a block or after a space, or `[[` anywhere (as
// in Obsidian), opens a list to pick from as you type:
//
// - People: the workspace's members, by their names (signed in to a server). A person is put in
//   as their name, linked to them (`drusite:person/<id>`).
// - Pages and databases, searched by title: a page goes in as a mention, a chip with the page's
//   icon and current title that follows renames and opens it. `@` and `[[` make the same
//   mention.
// - Dates: today, tomorrow and yesterday, written out as the journal titles days; linked to
//   that day's journal entry when there is one.
//
// The same list picks the page for the slash menu's "Link to page" (the block becomes a link to
// it) and "Linked view of database" (the block shows that database's views).

import { Plugin, PluginKey, type EditorState, TextSelection } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { PageId, PageInfo } from "../core/types";
import { addDays, dayTitle, today } from "../journal/dates";
import { t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { placeByLine, visibleBottom } from "../lib/ui/floating";
import { attrsOf } from "./convert";
import { allPages, nameOf, pathOf } from "./names";
import { insertMention, pageIconEl } from "./pages";
import { blockType, cellType, schema } from "./schema";
import { blockDepth } from "./tree";

/** What the list is picking for. */
export type PickMode = "mention" | "link" | "database";

interface PickState {
  /** Where what's replaced starts (the `@`, the `[[`, or the block's start), while open. */
  from: number | null;
  query: string;
  index: number;
  mode: PickMode;
  /** `@` opens people and dates too; `[[` pages only. */
  trigger: "@" | "[[" | null;
  /** Where Escape closed the list: it stays closed for that `@`. */
  dismissed: number | null;
}

const key = new PluginKey<PickState>("mention");
const CLOSED: PickState = { from: null, query: "", index: 0, mode: "mention", trigger: null, dismissed: null };

/** Set on a transaction (with the mode) to pick a page for the block the cursor is in. */
export const PICK_FOR_BLOCK = "drusite.pickForBlock";

interface Person {
  user: string;
  name: string;
  email: string;
}

export interface Item {
  kind: "page" | "person" | "date";
  label: string;
  /** A page's path, a person's email, a date's word. */
  hint: string;
  page?: PageId;
  person?: Person;
  day?: string;
}

/** The `@` or `[[` before the cursor, and what's typed after it. */
function trigger(state: EditorState): { from: number; query: string; trigger: "@" | "[[" } | null {
  const { $from, empty } = state.selection;
  // In a block's text, or a table's cell.
  if (!empty || ($from.parent.type !== blockType && $from.parent.type !== cellType)) return null;
  const kind = attrsOf($from.node(blockDepth($from))).kind.type;
  if (kind === "code" || kind === "page" || kind === "divider" || kind === "query" || kind === "attachment") return null;
  if ($from.marks().some((m) => m.type.name === "code")) return null;
  const before = $from.parent.textBetween(Math.max(0, $from.parentOffset - 60), $from.parentOffset, undefined, "￼");
  const wiki = /\[\[([^\][\n￼]{0,50})$/.exec(before);
  if (wiki) return { from: $from.pos - wiki[1]!.length - 2, query: wiki[1]!, trigger: "[[" };
  const at = /(^|[\s(“"'])@([^\s@￼]{0,30}(?: [^\s@￼]{1,30}){0,2})$/.exec(before);
  if (!at) return null;
  // At most one space between words: two spaces (or a trailing one after a third word) closes it.
  const query = at[2]!;
  return { from: $from.pos - query.length - 1, query, trigger: "@" };
}

/** Whether `title` matches `q`, and how well: lower is better. */
function rank(title: string, q: string): number | null {
  const t = title.toLowerCase();
  if (q === "") return 3;
  if (t === q) return 0;
  if (t.startsWith(q)) return 1;
  if (t.split(/[\s/\-–—_.,:]+/).some((w) => w.startsWith(q))) return 2;
  if (t.includes(q)) return 3;
  return null;
}

/** Dates a mention offers, in English and in the app's language: made when shown, once the language is in. */
const dates = (): [string, string, number][] => [
  ["Today", t("Today"), 0],
  ["Tomorrow", t("Tomorrow"), 1],
  ["Yesterday", t("Yesterday"), -1],
];

/** The list for a query. */
export function items(s: Pick<PickState, "query" | "mode" | "trigger">, people: readonly Person[], current: PageId | null): Item[] {
  const q = s.query.trim().toLowerCase();
  const out: Item[] = [];
  if (s.mode === "mention" && s.trigger === "@") {
    for (const p of people) {
      if (rank(p.name, q) !== null || (q && p.email.toLowerCase().startsWith(q)))
        out.push({ kind: "person", label: p.name || p.email, hint: p.email, person: p });
    }
    out.splice(4);
  }
  const pages = allPages()
    .filter((p) => (s.mode === "database" ? p.kind === "database" : true))
    .filter((p) => !(s.mode === "link" && p.id === current))
    .map((p) => ({ p, r: rank(p.title.trim() || "Untitled", q) }))
    .filter((x): x is { p: PageInfo; r: number } => x.r !== null)
    // Best matches first; among equals, pages before journal entries (there are many of those).
    .sort((a, b) => a.r - b.r || Number(a.p.kind === "journal") - Number(b.p.kind === "journal"))
    .slice(0, 8);
  for (const { p } of pages) out.push({ kind: "page", label: nameOf(p.id), hint: pathOf(p.id).join(" / "), page: p.id });
  if (s.mode === "mention" && s.trigger === "@" && q.length >= 2) {
    for (const [word, shown, n] of dates()) {
      if (word.toLowerCase().startsWith(q) || shown.toLowerCase().startsWith(q)) {
        const day = addDays(today(), n);
        out.push({ kind: "date", label: dayTitle(day), hint: shown, day });
      }
    }
  }
  return out;
}

/** Replaces `from`–cursor with what was picked. */
function apply(view: EditorView, s: PickState, item: Item): void {
  if (s.from === null) return;
  const { state } = view;
  let to = state.selection.from;
  // `[[` auto-closed to `[[]]`: the closers go too.
  if (s.trigger === "[[" && state.doc.textBetween(to, Math.min(to + 2, state.selection.$from.end())) === "]]") to += 2;
  if (s.mode !== "mention") {
    const $s = state.doc.resolve(s.from);
    const pos = $s.before(blockDepth($s));
    const tr = state.tr.delete(s.from, to);
    if (!item.page) return;
    tr.setNodeAttribute(
      pos,
      "kind",
      s.mode === "database" ? { type: "database", database: item.page, view: null } : { type: "page", page: item.page },
    );
    // A line after it to carry on in.
    const block = tr.doc.nodeAt(pos)!;
    const after = pos + block.nodeSize;
    tr.insert(after, blockType.create({ id: null, kind: { type: "paragraph" }, indent: attrsOf(block).indent }));
    tr.setSelection(TextSelection.create(tr.doc, after + 1));
    view.dispatch(tr.setMeta(key, CLOSED).scrollIntoView());
    view.focus();
    return;
  }
  if (item.kind === "page" && item.page) {
    insertMention(view, s.from, to, item.page);
    return;
  }
  let text: string;
  let href: string | null = null;
  if (item.kind === "person" && item.person) {
    text = `@${item.person.name || item.person.email}`;
    href = `drusite:person/${item.person.user}`;
  } else {
    text = item.label;
    const entry = allPages().find((p) => p.kind === "journal" && !p.template && p.day === item.day);
    if (entry) href = `drusite:page/${entry.id}`;
  }
  const marks = href ? [schema.marks.link!.create({ href })] : [];
  const tr = state.tr.replaceWith(s.from, to, [schema.text(text, marks), schema.text(" ")]);
  view.dispatch(tr.setSelection(TextSelection.create(tr.doc, s.from + text.length + 1)).scrollIntoView());
  view.focus();
}

/** The picker's tallest, when there's room for it. */
const MAX_HEIGHT = 340;

class PickerView {
  private dom: HTMLDivElement;
  private list: Item[] = [];
  private rows: HTMLElement[] = [];
  private shown: string | null = null;
  private pressed = false;
  private onBlur: () => void;
  private onMove: (e?: Event) => void;
  /** The menu's height with all its rows, before `place` fits it to the room there is. */
  private natural = 0;
  /** The phone's formatting bar can show after the menu opened (once the keyboard is up). */
  private barWatch: ResizeObserver | null;
  private watched: Element | null = null;

  constructor(
    private readonly view: EditorView,
    private readonly people: () => readonly Person[],
    private readonly current: () => PageId | null,
  ) {
    this.dom = document.createElement("div");
    this.dom.className = "popover mention-menu";
    this.dom.setAttribute("role", "listbox");
    this.dom.setAttribute("aria-label", t("Mention"));
    this.dom.hidden = true;
    this.dom.addEventListener("mousedown", (e) => e.preventDefault());
    this.dom.addEventListener("pointerdown", () => (this.pressed = true));
    const release = () => setTimeout(() => (this.pressed = false), 400);
    this.dom.addEventListener("pointerup", release);
    this.dom.addEventListener("pointercancel", release);
    this.dom.addEventListener("click", (e) => {
      this.pressed = false;
      const row = (e.target as Element).closest<HTMLElement>("[data-index]");
      if (row) pick(this.view, Number(row.dataset.index), this.people(), this.current());
    });
    // The highlight follows the mouse, as in the `/` menu: the row under it is the one Enter picks.
    // Not when the rows scroll under a still pointer, and not for a finger (a tap picks).
    let pointer = "";
    this.dom.addEventListener("pointermove", (e) => {
      if (e.pointerType === "touch") return;
      const at = `${e.clientX},${e.clientY}`;
      if (at === pointer) return;
      pointer = at;
      const row = (e.target as Element).closest<HTMLElement>("[data-index]");
      const s = key.getState(this.view.state);
      if (!row || !s || s.from === null) return;
      const i = Number(row.dataset.index);
      if (s.index !== i) this.view.dispatch(this.view.state.tr.setMeta(key, { ...s, index: i }));
    });
    document.body.append(this.dom);
    this.onBlur = () => {
      if (!this.pressed) this.hide();
    };
    // Not for the menu's own list scrolling: moving the menu then would fight it.
    this.onMove = (e?: Event) => {
      if (e?.target instanceof Node && this.dom.contains(e.target)) return;
      if (!this.dom.hidden) this.place();
    };
    view.dom.addEventListener("blur", this.onBlur);
    window.addEventListener("resize", this.onMove);
    window.addEventListener("scroll", this.onMove, true);
    // The keyboard resizes the visual viewport, not the window.
    window.visualViewport?.addEventListener("resize", this.onMove);
    this.barWatch = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => this.onMove());
  }

  private hide() {
    this.dom.hidden = true;
    this.shown = null;
  }

  update(view: EditorView) {
    const s = key.getState(view.state)!;
    if (s.from === null || !view.hasFocus()) return this.hide();
    const sig = `${s.mode} ${s.trigger} ${s.query} ${this.people().length}`;
    const opening = this.dom.hidden;
    if (sig !== this.shown) {
      this.list = items(s, this.people(), this.current());
      this.render(s);
      this.shown = sig;
      this.dom.hidden = false;
      this.dom.style.maxHeight = `${MAX_HEIGHT}px`;
      // offsetHeight, not the bounding box: the opening animation scales the menu.
      this.natural = this.dom.offsetHeight;
    }
    this.rows.forEach((r, i) => {
      r.classList.toggle("active", i === s.index);
      r.setAttribute("aria-selected", String(i === s.index));
    });
    this.dom.hidden = false;
    if (opening) this.keepLineInView();
    this.place();
    this.rows[s.index]?.scrollIntoView({ block: "nearest" });
  }

  /**
   * The line being typed on stays above the keyboard and the phone's formatting bar, so what's
   * typed after `@` can be seen while the menu is open.
   */
  private keepLineInView() {
    const caret = this.view.coordsAtPos(this.view.state.selection.from);
    const limit = visibleBottom() - 8;
    if (caret.bottom > limit) window.scrollBy({ top: caret.bottom - limit });
  }

  private render(s: PickState) {
    const parts: HTMLElement[] = [];
    let section = "";
    this.rows = [];
    this.list.forEach((item, i) => {
      const name = item.kind === "person" ? t("People") : item.kind === "date" ? t("Date") : s.mode === "database" ? t("Databases") : t("Pages");
      if (name !== section) {
        section = name;
        const head = document.createElement("div");
        head.className = "menu-label";
        head.textContent = name;
        parts.push(head);
      }
      const row = document.createElement("div");
      row.className = "menu-item";
      row.setAttribute("role", "option");
      row.dataset.index = String(i);
      const icon = document.createElement("span");
      icon.className = "slash-icon";
      if (item.kind === "page") icon.append(pageIconEl(item.page!, 18));
      else icon.innerHTML = iconSvg(item.kind === "person" ? "user-round" : "calendar", 18);
      const label = document.createElement("span");
      label.className = "menu-item-label";
      label.textContent = item.label;
      row.append(icon, label);
      if (item.hint) {
        const hint = document.createElement("span");
        hint.className = "mention-hint";
        hint.textContent = item.hint;
        row.append(hint);
      }
      this.rows.push(row);
      parts.push(row);
    });
    if (this.list.length === 0) {
      const none = document.createElement("div");
      none.className = "mention-empty";
      none.textContent =
        s.mode === "database" ? t("No database has that name.") : s.trigger === "@" ? t("No page or person has that name.") : t("No page has that name.");
      parts.push(none);
    }
    this.dom.replaceChildren(...parts);
  }

  /** Below the line being typed on, or above it; never over it (`placeByLine`). */
  private place() {
    const bar = document.querySelector(".phone-toolbar");
    if (bar && bar !== this.watched && this.barWatch) {
      this.barWatch.disconnect();
      this.barWatch.observe(bar);
      this.watched = bar;
    }
    const caret = this.view.coordsAtPos(this.view.state.selection.from);
    const { top, left, maxHeight } = placeByLine(caret, { width: this.dom.offsetWidth, height: this.natural }, MAX_HEIGHT);
    this.dom.style.maxHeight = `${maxHeight}px`;
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  destroy() {
    this.view.dom.removeEventListener("blur", this.onBlur);
    window.removeEventListener("resize", this.onMove);
    window.removeEventListener("scroll", this.onMove, true);
    window.visualViewport?.removeEventListener("resize", this.onMove);
    this.barWatch?.disconnect();
    this.dom.remove();
  }
}

function pick(view: EditorView, index: number, people: readonly Person[], current: PageId | null) {
  const s = key.getState(view.state)!;
  const item = items(s, people, current)[index];
  if (s.from === null || !item) return;
  apply(view, s, item);
}

/** How long a list of members read from the server is used before it's asked for again. */
const PEOPLE_FOR = 5 * 60_000;

export interface MentionHost {
  client: CoreClient;
  /** The page being edited, once it exists. */
  page: () => PageId | null;
}

export function mentionPicker(host: MentionHost): Plugin<PickState> {
  let people: Person[] = [];
  let asked = 0;
  let viewRef: EditorView | null = null;
  /** The workspace's members, from the server; none when not signed in to one. */
  const loadPeople = () => {
    if (Date.now() - asked < PEOPLE_FOR) return;
    asked = Date.now();
    host.client
      .api<{ members: { user: string; name: string; email: string }[] }>("GET", "ws/members")
      .then((r) => {
        people = r.members.map((m) => ({ user: m.user, name: m.name, email: m.email }));
        // Redraw the open list with them.
        if (viewRef) viewRef.dispatch(viewRef.state.tr.setMeta("drusite-people", true));
      })
      .catch(() => (people = []));
  };
  return new Plugin<PickState>({
    key,
    state: {
      init: () => CLOSED,
      apply(tr, prev, _old, state) {
        const meta = tr.getMeta(key) as PickState | undefined;
        if (meta) return meta;
        const forBlock = tr.getMeta(PICK_FOR_BLOCK) as PickMode | undefined;
        if (forBlock) {
          const $from = state.selection.$from;
          return { from: $from.start(), query: "", index: 0, mode: forBlock, trigger: null, dismissed: null };
        }
        if (prev.from !== null && prev.mode !== "mention") {
          // Picking for a block: what's typed in it is the query, while the cursor stays in it.
          const from = tr.mapping.map(prev.from, -1);
          const $from = state.selection.$from;
          if (!state.selection.empty || $from.parent.type !== blockType || $from.start() !== from) return CLOSED;
          const query = $from.parent.textBetween(0, $from.parentOffset, undefined, "￼");
          if (query.length > 60) return CLOSED;
          return { ...prev, from, query, index: query === prev.query ? prev.index : 0 };
        }
        const t = trigger(state);
        const dismissed = prev.dismissed !== null && t && tr.mapping.map(prev.dismissed) === t.from ? t.from : null;
        if (!t || dismissed !== null) return { ...CLOSED, dismissed };
        const index = t.query === prev.query && prev.from !== null ? prev.index : 0;
        return { from: t.from, query: t.query, index, mode: "mention", trigger: t.trigger, dismissed: null };
      },
    },
    view: (view) => {
      viewRef = view;
      const picker = new PickerView(view, () => people, host.page);
      return {
        update(v) {
          const s = key.getState(v.state)!;
          if (s.from !== null && s.trigger === "@") loadPeople();
          picker.update(v);
        },
        destroy() {
          viewRef = null;
          picker.destroy();
        },
      };
    },
    props: {
      handleKeyDown(view, e) {
        const s = key.getState(view.state)!;
        if (s.from === null || !view.hasFocus()) return false;
        const n = items(s, people, host.page()).length;
        if (e.key === "Escape") {
          view.dispatch(view.state.tr.setMeta(key, { ...CLOSED, dismissed: s.mode === "mention" ? s.from : null }));
          return true;
        }
        if (n === 0) return false;
        const set = (index: number) => view.dispatch(view.state.tr.setMeta(key, { ...s, index }));
        if (e.key === "ArrowDown") set((s.index + 1) % n);
        else if (e.key === "ArrowUp") set((s.index - 1 + n) % n);
        else if (e.key === "Enter" || e.key === "Tab") pick(view, s.index, people, host.page());
        else return false;
        return true;
      },
    },
  });
}
