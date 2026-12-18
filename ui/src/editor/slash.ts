// SPDX-License-Identifier: AGPL-3.0-or-later

// The slash menu: `/` at the start of a block, or after a space, lists the kinds of block, and
// typing narrows the list. Picking one turns an empty block into that kind, or adds a new block
// of that kind below one with text. It's another way to the same blocks the Markdown shortcuts
// make. Also here: the hints on empty blocks ("Press / to insert blocks", "Heading 1", "List" …).

import type { Node as PMNode } from "prosemirror-model";
import { NodeSelection, Plugin, PluginKey, type EditorState, TextSelection, type Transaction } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { clampX, visibleBottom, visibleTop } from "../lib/ui/floating";
import { PICK_FILES } from "./attachments";
import { attrsOf } from "./convert";
import { MAKE_CANVAS } from "./canvas.svelte";
import { MAKE_DATABASE } from "./database.svelte";
import { PICK_FOR_BLOCK } from "./mention";
import { MAKE_SUBPAGE, TURN_INTO_PAGE } from "./pages";
import { defaultQueryJson } from "./query";
import { wrapInColumns } from "./columns";
import { editEquation, insertInlineFormula } from "./formula";
import { blockType, columnType } from "./schema";
import { blockDepth, forEachBlock } from "./tree";
import { emptyTable } from "./table";

interface Item {
  /** Its name, in the app's language. */
  label: string;
  /** Its name in English, which a search also finds it by. */
  en: string;
  icon: IconName;
  /** The Markdown shortcut that makes the same block, shown on the right. */
  hint?: string;
  keywords: string;
  /** The block's new kind, or what else picking it does. */
  kind:
    | BlockKind
    | "divider"
    | "table"
    | "filter"
    | "file"
    | "database"
    | "tasks"
    | "meeting"
    | "canvas"
    | "subpage"
    | "fullDatabase"
    | "linkPage"
    | "linkedDatabase"
    | "turnIntoPage"
    | "inlineFormula"
    | "columns2"
    | "columns3";
}

export const SLASH_ITEMS: Item[] = [
  { get label() { return t("Text"); }, en: "Text", icon: "type", keywords: "paragraph plain", kind: { type: "paragraph" } },
  { get label() { return t("Heading 1"); }, en: "Heading 1", icon: "heading-1", hint: "#", keywords: "h1 title", kind: { type: "heading", level: "h1" } },
  { get label() { return t("Heading 2"); }, en: "Heading 2", icon: "heading-2", hint: "##", keywords: "h2 subtitle", kind: { type: "heading", level: "h2" } },
  { get label() { return t("Heading 3"); }, en: "Heading 3", icon: "heading-3", hint: "###", keywords: "h3", kind: { type: "heading", level: "h3" } },
  { get label() { return t("Bulleted list"); }, en: "Bulleted list", icon: "list", hint: "-", keywords: "bullet unordered ul", kind: { type: "bulleted" } },
  { get label() { return t("Numbered list"); }, en: "Numbered list", icon: "list-ordered", hint: "1.", keywords: "ordered ol number", kind: { type: "numbered" } },
  { get label() { return t("To-do list"); }, en: "To-do list", icon: "square-check", hint: "[]", keywords: "todo task checkbox check", kind: { type: "todo", checked: false } },
  { get label() { return t("Toggle"); }, en: "Toggle", icon: "list-collapse", keywords: "fold collapse disclosure", kind: { type: "toggle" } },
  { get label() { return t("Quote"); }, en: "Quote", icon: "text-quote", hint: ">", keywords: "blockquote citation", kind: { type: "quote" } },
  { get label() { return t("Callout"); }, en: "Callout", icon: "message-square-text", hint: "!", keywords: "note tip info aside", kind: { type: "callout", icon: "💡" } },
  { get label() { return t("Note"); }, en: "Note", icon: "info", keywords: "callout alert info note", kind: { type: "callout", icon: "", variant: "note" } },
  { get label() { return t("Tip"); }, en: "Tip", icon: "lightbulb", keywords: "callout alert hint tip", kind: { type: "callout", icon: "", variant: "tip" } },
  { get label() { return t("Important"); }, en: "Important", icon: "circle-alert", keywords: "callout alert important", kind: { type: "callout", icon: "", variant: "important" } },
  { get label() { return t("Warning"); }, en: "Warning", icon: "triangle-alert", keywords: "callout alert warning", kind: { type: "callout", icon: "", variant: "warning" } },
  { get label() { return t("Caution"); }, en: "Caution", icon: "octagon-alert", keywords: "callout alert caution danger", kind: { type: "callout", icon: "", variant: "caution" } },
  { get label() { return t("Code"); }, en: "Code", icon: "code", hint: "```", keywords: "snippet pre monospace", kind: { type: "code", language: "" } },
  { get label() { return t("Block equation"); }, en: "Block equation", icon: "sigma", hint: "$$", keywords: "math formula latex equation tex katex", kind: { type: "equation" } },
  { get label() { return t("Inline formula"); }, en: "Inline formula", icon: "radical", hint: "$", keywords: "math formula latex equation inline tex katex", kind: "inlineFormula" },
  { get label() { return t("2 columns"); }, en: "2 columns", icon: "columns-2", keywords: "columns side layout two", kind: "columns2" },
  { get label() { return t("3 columns"); }, en: "3 columns", icon: "columns-3", keywords: "columns side layout three", kind: "columns3" },
  { get label() { return t("Divider"); }, en: "Divider", icon: "minus", hint: "---", keywords: "rule line hr separator", kind: "divider" },
  { get label() { return t("Table"); }, en: "Table", icon: "grid-3x3", keywords: "table grid cells rows columns simple", kind: "table" },
  { get label() { return t("Page"); }, en: "Page", icon: "file-text", keywords: "subpage sub-page new page child", kind: "subpage" },
  { get label() { return t("Link to page"); }, en: "Link to page", icon: "arrow-up-right", keywords: "link page reference mention", kind: "linkPage" },
  { get label() { return t("Turn into page"); }, en: "Turn into page", icon: "file-text", keywords: "convert subpage move into page", kind: "turnIntoPage" },
  { get label() { return t("Filter"); }, en: "Filter", icon: "list-filter", keywords: "query journal view", kind: "filter" },
  { get label() { return t("Database"); }, en: "Database", icon: "table", keywords: "table inline database view rows", kind: "database" },
  { get label() { return t("Full-page database"); }, en: "Full-page database", icon: "table-properties", keywords: "table database full page rows", kind: "fullDatabase" },
  { get label() { return t("Linked view of database"); }, en: "Linked view of database", icon: "table-properties", keywords: "linked view database existing embed", kind: "linkedDatabase" },
  { get label() { return t("Canvas"); }, en: "Canvas", icon: "presentation", keywords: "canvas whiteboard board edgeless draw sticky notes diagram", kind: "canvas" },
  { get label() { return t("Task board"); }, en: "Task board", icon: "square-kanban", keywords: "tasks kanban board status", kind: "tasks" },
  { get label() { return t("File or image"); }, en: "File or image", icon: "paperclip", keywords: "attachment upload image picture photo", kind: "file" },
  { get label() { return t("Meeting notes"); }, en: "Meeting notes", icon: "circle-dot", keywords: "meeting record transcribe transcript audio call", kind: "meeting" },
];

/**
 * Asks the app to start a meeting (`drusite:new-meeting` on the window); once it has, `link`
 * puts a link to the meeting's page where the menu was.
 */
export interface NewMeeting {
  link: (page: string, title: string) => void;
}

interface SlashState {
  /** Where the `/` is, while the menu is open. */
  from: number | null;
  query: string;
  index: number;
  /** A `/` the user closed the menu on with Escape: it stays closed for that one. */
  dismissed: number | null;
}

const key = new PluginKey<SlashState>("slash");
const CLOSED: SlashState = { from: null, query: "", index: 0, dismissed: null };

/** The `/` before the cursor that opens the menu, and what's typed after it. */
function trigger(state: EditorState): { from: number; query: string } | null {
  const { $from, empty } = state.selection;
  if (!empty || $from.parent.type !== blockType) return null;
  const kind = attrsOf($from.parent).kind.type;
  if (kind === "code" || kind === "divider" || kind === "query" || kind === "attachment" || kind === "page") return null;
  const before = $from.parent.textBetween(Math.max(0, $from.parentOffset - 22), $from.parentOffset, undefined, "\ufffc");
  // One space may follow a word that names something ("/2 col", "/heading 2"), as in Notion.
  const two = /\/([^\s/]{1,20}) ([^\s/]{0,20})$/.exec(before);
  const m = two && matches(two[1]!).length > 0 ? two : /\/([^\s/]{0,20})$/.exec(before);
  if (!m) return null;
  const query = m === two ? `${two[1]} ${two[2]}` : m[1]!;
  const slash = $from.parentOffset - query.length - 1;
  // Only at the block's start, or after a space, so a URL's or a path's slashes don't open it.
  if (slash > 0 && !/\s/.test($from.parent.textBetween(slash - 1, slash, undefined, "\ufffc"))) return null;
  return { from: $from.pos - query.length - 1, query };
}

/** Blocks that hold no typing, or where `/` opens nothing (code), so never get a hint. */
const UNTYPED: ReadonlySet<BlockKind["type"]> = new Set(["meetingSection", "divider", "attachment", "database", "query", "canvas", "canvasText", "page", "code"]);

export function matches(query: string): Item[] {
  const q = query.toLowerCase();
  if (q === "") return SLASH_ITEMS;
  // A name that starts with what's typed comes first ("/note" is Note before Callout, whose
  // keywords say note), then one that has it, then one whose keywords do.
  const rank = (i: Item): number => {
    const names = [i.label, i.en].map((n) => n.toLowerCase());
    if (names.some((n) => n.startsWith(q) || n.replace(/[^\p{L}\p{N}]/gu, "").startsWith(q))) return 0;
    if (names.some((n) => n.includes(q))) return 1;
    return i.keywords.includes(q) ? 2 : 3;
  };
  return SLASH_ITEMS.map((i) => ({ i, r: rank(i) }))
    .filter((x) => x.r < 3)
    .sort((a, b) => a.r - b.r)
    .map((x) => x.i);
}

/** Removes the `/query` and makes the block (or a new one below it) `item`. */
function apply(view: EditorView, from: number, item: Item) {
  const { state } = view;
  const to = state.selection.from;
  const tr: Transaction = state.tr.delete(from, to);
  const $at = tr.doc.resolve(from);
  let pos = $at.before(blockDepth($at));
  const block = tr.doc.nodeAt(pos)!;
  const indent = attrsOf(block).indent;
  if (item.kind === "turnIntoPage") {
    // The block itself becomes the page, its text the title.
    tr.setSelection(TextSelection.create(tr.doc, Math.min(from, pos + 1 + block.content.size)));
    view.dispatch(tr.setMeta(TURN_INTO_PAGE, true).scrollIntoView());
    view.focus();
    return;
  }
  if (item.kind === "subpage" || item.kind === "fullDatabase") {
    // A page or full-page database under this one, opened at once; an `@` mention of it goes
    // where "/page" was typed.
    view.dispatch(tr.setMeta(MAKE_SUBPAGE, item.kind === "subpage" ? "page" : "database").scrollIntoView());
    view.focus();
    return;
  }
  if (item.kind === "inlineFormula") {
    view.dispatch(tr);
    insertInlineFormula(view.state, view.dispatch, view);
    return;
  }
  if (item.kind === "columns2" || item.kind === "columns3") {
    const count = item.kind === "columns2" ? 2 : 3;
    // Columns don't go inside columns: a row goes below the row this block's in.
    const $pos = tr.doc.resolve(pos);
    if ($pos.parent.type === columnType) {
      pos = $pos.before($pos.depth - 1);
      const row = tr.doc.nodeAt(pos)!;
      pos += row.nodeSize;
      tr.insert(pos, blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }));
    } else if (block.content.size > 0) {
      pos += block.nodeSize;
      tr.insert(pos, blockType.create({ id: null, kind: { type: "paragraph" }, indent }));
    }
    wrapInColumns(tr, pos, pos + tr.doc.nodeAt(pos)!.nodeSize, count);
    if (!tr.doc.nodeAt(pos + tr.doc.nodeAt(pos)!.nodeSize)) tr.insert(tr.doc.content.size, blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }));
    tr.setSelection(TextSelection.create(tr.doc, pos + 3));
    view.dispatch(tr.scrollIntoView());
    view.focus();
    return;
  }
  if (block.content.size > 0) {
    // The block has text: the new kind goes in a new block below it.
    const below = pos + block.nodeSize;
    tr.insert(below, blockType.create({ id: null, kind: { type: "paragraph" }, indent }));
    pos = below;
  }
  tr.setSelection(TextSelection.create(tr.doc, pos + 1));
  const paragraphAfter = () => {
    const at = pos + tr.doc.nodeAt(pos)!.nodeSize;
    tr.insert(at, blockType.create({ id: null, kind: { type: "paragraph" }, indent }));
    tr.setSelection(TextSelection.create(tr.doc, at + 1));
  };
  if (item.kind === "divider") {
    tr.setNodeAttribute(pos, "kind", { type: "divider" });
    paragraphAfter();
  } else if (item.kind === "table") {
    // The empty block becomes the table (it keeps its ID), with a line after it to carry on in.
    const here = tr.doc.nodeAt(pos)!;
    tr.replaceWith(pos, pos + here.nodeSize, emptyTable({ id: attrsOf(here).id, indent }));
    const after = pos + tr.doc.nodeAt(pos)!.nodeSize;
    const next = tr.doc.nodeAt(after);
    if (!next) tr.insert(after, blockType.create({ id: null, kind: { type: "paragraph" }, indent }));
    tr.setSelection(TextSelection.create(tr.doc, pos + 3));
  } else if (item.kind === "filter") {
    tr.setNodeAttribute(pos, "kind", { type: "query", query: defaultQueryJson() });
    paragraphAfter();
  } else if (item.kind === "file") {
    tr.setMeta(PICK_FILES, true);
  } else if (item.kind === "meeting") {
    const at = pos;
    const detail: NewMeeting = {
      link(page, title) {
        const node = view.state.doc.nodeAt(at);
        if (!node) return;
        const mark = view.state.schema.marks.link!.create({ href: `drusite:page/${page}` });
        view.dispatch(view.state.tr.insertText(title, at + 1 + node.content.size).addMark(at + 1 + node.content.size, at + 1 + node.content.size + title.length, mark));
      },
    };
    queueMicrotask(() => window.dispatchEvent(new CustomEvent<NewMeeting>("drusite:new-meeting", { detail })));
  } else if (item.kind === "canvas") {
    tr.setMeta(MAKE_CANVAS, true);
    paragraphAfter();
    tr.setSelection(TextSelection.create(tr.doc, pos + 1));
  } else if (item.kind === "linkPage" || item.kind === "linkedDatabase") {
    tr.setMeta(PICK_FOR_BLOCK, item.kind === "linkPage" ? "link" : "database");
  } else if (item.kind === "database" || item.kind === "tasks") {
    tr.setMeta(MAKE_DATABASE, item.kind === "tasks" ? "tasks" : "empty");
    paragraphAfter();
    tr.setSelection(TextSelection.create(tr.doc, pos + 1));
  } else if (item.kind.type === "equation") {
    tr.setNodeAttribute(pos, "kind", item.kind);
    if (!tr.doc.nodeAt(pos + tr.doc.nodeAt(pos)!.nodeSize)) paragraphAfter();
    tr.setSelection(NodeSelection.create(tr.doc, pos));
    view.dispatch(tr.scrollIntoView());
    const at = pos;
    requestAnimationFrame(() => editEquation(view, at, true));
    return;
  } else {
    tr.setNodeAttribute(pos, "kind", item.kind);
  }
  view.dispatch(tr.scrollIntoView());
  view.focus();
}

/** Notion's is about ten rows: enough to choose from, without hiding the page. */
const MAX_HEIGHT = 340;

class MenuView {
  private dom: HTMLDivElement;
  private items: Item[] = [];
  /** The list that scrolls, and its rows, kept while the query stays the same. */
  private list: HTMLDivElement | null = null;
  private rows: HTMLElement[] = [];
  /** The query the rows were made for; null while the menu is closed. */
  private shown: string | null = null;
  private index = -1;
  /** The menu's height with all of it showing, measured when its rows change. */
  private natural = 0;
  /** Set while the pointer's moving the highlight, which mustn't scroll the list to it. */
  private byPointer = false;
  /** Where the pointer last moved to, over the menu. */
  private pointer = "";

  constructor(private view: EditorView) {
    this.dom = document.createElement("div");
    this.dom.className = "popover slash-menu";
    this.dom.setAttribute("role", "listbox");
    this.dom.setAttribute("aria-label", t("Blocks"));
    this.dom.hidden = true;
    // Keep the editor's focus and selection while the menu is used with a pointer.
    this.dom.addEventListener("mousedown", (e) => e.preventDefault());
    // A touch on the menu can take the focus from the editor before its click arrives, which
    // would hide the menu under the finger: while it's pressed, the menu stays.
    this.dom.addEventListener("pointerdown", () => (this.pressed = true));
    const release = () => setTimeout(() => (this.pressed = false), 400);
    this.dom.addEventListener("pointerup", release);
    this.dom.addEventListener("pointercancel", release);
    this.dom.addEventListener("click", (e) => {
      this.pressed = false;
      const row = (e.target as Element).closest<HTMLElement>("[data-index], .slash-close");
      if (!row) return;
      if (row.classList.contains("slash-close")) this.dismiss();
      else pick(this.view, Number(row.dataset.index));
    });
    // The highlight follows the pointer when it moves, not when the rows scroll under a still
    // one: browsers send pointerenter (and some a pointermove) for that too. A finger highlights
    // nothing; a tap picks.
    this.dom.addEventListener("pointermove", (e) => {
      if (e.pointerType === "touch") return;
      const at = `${e.clientX},${e.clientY}`;
      if (at === this.pointer) return;
      this.pointer = at;
      const row = (e.target as Element).closest<HTMLElement>("[data-index]");
      if (!row) return;
      const i = Number(row.dataset.index);
      const st = key.getState(this.view.state)!;
      if (st.from === null || st.index === i) return;
      this.byPointer = true;
      this.view.dispatch(this.view.state.tr.setMeta(key, { ...st, index: i }));
      this.byPointer = false;
    });
    document.body.append(this.dom);
    // Only while the editor has the focus: not over a dialog, and not for a `/` another device typed.
    this.onFocus = () => this.update(this.view);
    this.onBlur = () => {
      if (!this.pressed) this.hide();
    };
    view.dom.addEventListener("focus", this.onFocus);
    view.dom.addEventListener("blur", this.onBlur);
    // The page scrolls the window, and the keyboard resizes the visual viewport: follow the line.
    // Not for the menu's own list scrolling: that's a scroll event too, and moving the menu (or
    // its list) then is what made scrolling it fight back.
    this.onMove = (e?: Event) => {
      if (e?.target instanceof Node && this.dom.contains(e.target)) return;
      if (!this.dom.hidden) this.place();
    };
    window.addEventListener("scroll", this.onMove, true);
    window.addEventListener("resize", this.onMove);
    window.visualViewport?.addEventListener("resize", this.onMove);
    // The phone's formatting bar can show after the menu opened (once the keyboard is up): make
    // room for it then.
    this.barWatch = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(() => this.onMove());
  }

  private barWatch: ResizeObserver | null;
  private watched: Element | null = null;

  private onMove: (e?: Event) => void;

  private onFocus: () => void;
  private pressed = false;

  private dismiss() {
    const st = key.getState(this.view.state)!;
    this.view.dispatch(this.view.state.tr.setMeta(key, { ...CLOSED, dismissed: st.from }));
    this.view.focus();
  }
  private onBlur: () => void;

  private hide() {
    this.dom.hidden = true;
    this.shown = null;
  }

  update(view: EditorView) {
    const s = key.getState(view.state)!;
    if (s.from === null || !view.hasFocus()) return this.hide();
    if (s.query !== this.shown) {
      this.items = matches(s.query);
      if (this.items.length === 0) return this.hide();
      this.render(s);
      this.dom.hidden = false;
      this.measure();
      this.place();
      this.reveal();
      return;
    }
    if (s.index !== this.index) {
      this.highlight(s.index);
      // The keyboard moved it: keep it in view. The pointer's on it already.
      if (!this.byPointer) this.reveal();
    }
    // The caret can move without the query changing (text typed before it on another device).
    this.place();
  }

  /** The menu's full height, before `place` limits it to the room there is. */
  private measure() {
    this.dom.style.maxHeight = `${MAX_HEIGHT}px`;
    // offsetHeight, not the bounding box: the opening animation scales the menu.
    this.natural = this.dom.offsetHeight;
  }

  /**
   * Below the line being typed on, or above it when there's no room below (the keyboard, the
   * window's edge). It never covers that line: when neither side fits it, the list gets shorter
   * and scrolls.
   *
   * Only the menu's own box moves here, never the list's scroll.
   */
  private place() {
    const bar = document.querySelector(".phone-toolbar");
    if (bar && bar !== this.watched && this.barWatch) {
      this.barWatch.disconnect();
      this.barWatch.observe(bar);
      this.watched = bar;
    }
    const caret = this.view.coordsAtPos(this.view.state.selection.from);
    const top = visibleTop() + 8;
    const bottom = visibleBottom() - 8;
    const below = caret.bottom + 4;
    const above = caret.top - 4;
    const h = this.natural;
    const roomBelow = bottom - below;
    const roomAbove = above - top;
    let maxHeight: number;
    let y: number;
    if (h <= roomBelow || (h > roomAbove && roomBelow >= roomAbove)) {
      maxHeight = Math.min(MAX_HEIGHT, Math.max(96, roomBelow));
      y = below;
    } else {
      maxHeight = Math.min(h, roomAbove);
      y = above - maxHeight;
    }
    const w = this.dom.offsetWidth;
    const x = clampX(caret.left - 12, w);
    this.dom.style.maxHeight = `${maxHeight}px`;
    this.dom.style.top = `${y}px`;
    this.dom.style.left = `${x}px`;
  }

  /**
   * Scrolls the list as little as it takes to show the highlighted row; to the top (and its label)
   * for the first. The menu is fixed to the window, so nothing behind it scrolls.
   */
  private reveal() {
    if (this.index === 0 && this.list) this.list.scrollTop = 0;
    else this.rows[this.index]?.scrollIntoView({ block: "nearest" });
  }

  private highlight(index: number) {
    this.index = index;
    this.rows.forEach((row, i) => {
      row.classList.toggle("active", i === index);
      row.setAttribute("aria-selected", String(i === index));
    });
  }

  /** New rows, for a new query. The highlight changes on the rows that are there. */
  private render(s: SlashState) {
    const head = document.createElement("div");
    head.className = "menu-label";
    head.textContent = s.query ? t("Blocks") : t("Basic blocks");
    this.rows = this.items.map((item, i) => {
      const row = document.createElement("div");
      row.className = "menu-item";
      row.setAttribute("role", "option");
      row.innerHTML = `<span class="slash-icon">${iconSvg(item.icon, 18)}</span>`;
      const label = document.createElement("span");
      label.className = "menu-item-label";
      label.textContent = item.label;
      row.append(label);
      if (item.hint) {
        const kbd = document.createElement("kbd");
        kbd.textContent = item.hint;
        row.append(kbd);
      }
      row.dataset.index = String(i);
      return row;
    });
    const list = document.createElement("div");
    list.className = "slash-list";
    list.append(head, ...this.rows);
    this.list = list;
    const close = document.createElement("div");
    close.className = "menu-item slash-close";
    const closeLabel = document.createElement("span");
    closeLabel.className = "menu-item-label";
    closeLabel.textContent = t("Close menu");
    const esc = document.createElement("kbd");
    esc.textContent = "esc";
    close.append(closeLabel, esc);
    this.dom.replaceChildren(list, close);
    this.shown = s.query;
    this.highlight(s.index);
  }

  destroy() {
    this.view.dom.removeEventListener("focus", this.onFocus);
    this.view.dom.removeEventListener("blur", this.onBlur);
    window.removeEventListener("scroll", this.onMove, true);
    window.removeEventListener("resize", this.onMove);
    window.visualViewport?.removeEventListener("resize", this.onMove);
    this.barWatch?.disconnect();
    this.dom.remove();
  }
}

function filterHint(): HTMLElement {
  const hint = document.createElement("span");
  hint.className = "slash-hint";
  hint.textContent = t("Type to filter");
  hint.setAttribute("aria-hidden", "true");
  hint.contentEditable = "false";
  return hint;
}

function pick(view: EditorView, index: number) {
  const s = key.getState(view.state)!;
  const item = matches(s.query)[index];
  if (s.from === null || !item) return;
  apply(view, s.from, item);
}

export function slashMenu(): Plugin<SlashState> {
  return new Plugin<SlashState>({
    key,
    state: {
      init: () => CLOSED,
      apply(tr, prev, _old, state) {
        const meta = tr.getMeta(key) as SlashState | undefined;
        if (meta) return meta;
        const t = trigger(state);
        const dismissed = prev.dismissed !== null && t && tr.mapping.map(prev.dismissed) === t.from ? t.from : null;
        if (!t || dismissed !== null) return { ...CLOSED, dismissed };
        const index = t.query === prev.query && prev.from !== null ? prev.index : 0;
        return { from: t.from, query: t.query, index, dismissed: null };
      },
    },
    view: (view) => new MenuView(view),
    props: {
      handleKeyDown(view, e) {
        const s = key.getState(view.state)!;
        if (s.from === null || !view.hasFocus()) return false;
        const n = matches(s.query).length;
        if (n === 0) return false;
        const set = (index: number) => view.dispatch(view.state.tr.setMeta(key, { ...s, index }));
        if (e.key === "ArrowDown") set((s.index + 1) % n);
        else if (e.key === "ArrowUp") set((s.index - 1 + n) % n);
        else if (e.key === "Enter" || e.key === "Tab") pick(view, s.index);
        else if (e.key === "Escape") view.dispatch(view.state.tr.setMeta(key, { ...CLOSED, dismissed: s.from }));
        else return false;
        return true;
      },
      decorations(state) {
        // "Type to filter" after a `/` with nothing typed after it yet, as in Notion.
        const s = key.getState(state)!;
        if (s.from !== null && s.query === "" && state.selection.from === s.from + 1)
          return DecorationSet.create(state.doc, [
            Decoration.widget(s.from + 1, filterHint, { side: 1, key: "slash-hint", ignoreSelection: true }),
          ]);
        return emptyHints(state);
      },
    },
  });
}

/**
 * Blocks whose hint shows whenever they're empty, as Notion's do: what the block is, so an empty
 * heading or list item doesn't look like a stray line. A paragraph or a callout says what `/` does,
 * and only while the cursor is in it.
 */
const ALWAYS_HINTED: ReadonlySet<BlockKind["type"]> = new Set(["heading", "bulleted", "numbered", "todo", "toggle", "quote"]);

/**
 * The hints on empty blocks: `is-empty` on every empty block of a kind that names itself, and
 * `is-empty-current` on the empty block the cursor is in, unless it's the page's only block and an
 * empty line (that one has the longer hint) or one that isn't typed in. The CSS draws them on the block's text
 * element, where its text starts (editor.css).
 */
export function emptyHints(state: EditorState): DecorationSet | null {
  const { $from, empty } = state.selection;
  // A page whose only block is an empty line has the longer hint (blocks.ts `empty-hint`) instead.
  const onlyLine = state.doc.childCount === 1 && attrsOf(state.doc.firstChild!).kind.type === "paragraph";
  const depth = blockDepth($from);
  const current = empty && depth >= 1 && !onlyLine ? $from.before(depth) : -1;
  // Asked on every update, cursor moves included: the same document and block give the same set.
  const memo = hintMemo.get(state.doc);
  if (memo && memo.current === current) return memo.set;
  const decos: Decoration[] = [];
  forEachBlock(state.doc, (block, pos) => {
    if (block.content.size !== 0 || block.type.name !== "block") return;
    const kind = attrsOf(block).kind.type;
    if (UNTYPED.has(kind)) return;
    // An empty callout is marked too: one with blocks in it hides its empty line (blocks.css).
    const cls = [ALWAYS_HINTED.has(kind) ? "is-empty" : "", kind === "callout" ? "empty-text" : "", pos === current ? "is-empty-current" : ""]
      .filter(Boolean)
      .join(" ");
    if (cls) decos.push(Decoration.node(pos, pos + block.nodeSize, { class: cls }));
  });
  const set = decos.length ? DecorationSet.create(state.doc, decos) : null;
  hintMemo.set(state.doc, { current, set });
  return set;
}

const hintMemo = new WeakMap<PMNode, { current: number; set: DecorationSet | null }>();
