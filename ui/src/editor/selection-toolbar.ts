// SPDX-License-Identifier: AGPL-3.0-or-later

// The formatting toolbar over selected text, as in Notion: Turn into ▾ | bold, italic,
// underline, strikethrough, inline code | link. With a mouse or a trackpad it floats above the
// selection, once the selection is made (the button is up, or a keyboard selection has paused).
// Alt+F10 moves the focus into it, the arrows move along it, and Escape goes back to the text.
//
// On a touch screen it doesn't float: the system's own Cut/Copy/Paste menu sits on the selection
// there. The bar above the keyboard shows the same tools while text is selected instead
// (`lib/PhoneToolbar.svelte`), from the same commands here.

import { toggleMark } from "prosemirror-commands";
import type { MarkType } from "prosemirror-model";
import { type Command, type EditorState, NodeSelection, Plugin, PluginKey } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { clampX, visibleBottom, visibleTop } from "../lib/ui/floating";
import { t } from "../lib/i18n/i18n";
import { hideHint, hint } from "../lib/ui/hint";
import { menuRows } from "../lib/ui/menu-rows";
import { setKind } from "./commands";
import { attrsOf } from "./convert";
import { insertInlineFormula } from "./formula";
import { editLink, linkEditorOpen } from "./linkedit";
import { SLASH_ITEMS } from "./slash";
import { cellAt } from "./table";
import { schema } from "./schema";

const marks = schema.marks;
const MOD = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl+";

/** Partly formatted text gets the formatting all over, as in Notion, rather than losing it. */
const ALL = { removeWhenPresent: false };

/** One formatting button: what it shows, what it does, and when it's on. */
export interface Format {
  name: string;
  icon: IconName;
  shortcut: string;
  run: Command;
  mark?: MarkType;
}

/** The formatting a selection can get, in the toolbar's order. */
export const FORMATS: Format[] = [
  { get name() { return t("Bold"); }, icon: "bold", shortcut: `${MOD}B`, run: toggleMark(marks.bold!, null, ALL), mark: marks.bold! },
  { get name() { return t("Italic"); }, icon: "italic", shortcut: `${MOD}I`, run: toggleMark(marks.italic!, null, ALL), mark: marks.italic! },
  { get name() { return t("Underline"); }, icon: "underline", shortcut: `${MOD}U`, run: toggleMark(marks.underline!, null, ALL), mark: marks.underline! },
  { get name() { return t("Strikethrough"); }, icon: "strikethrough", shortcut: `${MOD}⇧X`, run: toggleMark(marks.strikethrough!, null, ALL), mark: marks.strikethrough! },
  { get name() { return t("Inline code"); }, icon: "code", shortcut: `${MOD}E`, run: toggleMark(marks.code!, null, ALL), mark: marks.code! },
  { get name() { return t("Inline formula"); }, icon: "radical", shortcut: `${MOD}⇧E`, run: insertInlineFormula },
  { get name() { return t("Link"); }, icon: "link", shortcut: `${MOD}K`, run: editLink, mark: marks.link! },
];

/** Whether all the selected text has `type` (or, with nothing selected, typing would add it). */
export function markActive(state: EditorState, type: MarkType): boolean {
  const { from, to, empty, $from } = state.selection;
  if (empty) return !!type.isInSet(state.storedMarks ?? $from.marks());
  let all = true;
  let any = false;
  state.doc.nodesBetween(from, to, (node) => {
    if (!node.isInline || !all) return;
    if (node.isText) {
      any = true;
      if (!type.isInSet(node.marks)) all = false;
    }
  });
  return any && all;
}

/** The kinds of block Turn into offers: the slash menu's that hold text. */
export const TURN_INTO: { label: string; icon: IconName; kind: BlockKind }[] = SLASH_ITEMS.filter(
  (i): i is (typeof SLASH_ITEMS)[number] & { kind: BlockKind } => typeof i.kind === "object" && !(i.kind.type === "callout" && i.kind.variant),
).map((i) => ({
  get label() {
    return i.label;
  },
  icon: i.icon,
  kind: i.kind,
}));

function sameKind(a: BlockKind, b: BlockKind): boolean {
  if (a.type !== b.type) return false;
  if (a.type === "heading" && b.type === "heading") return a.level === b.level;
  return true;
}

/** What the selected blocks are, if they're all the same kind: Turn into's label. */
export function selectedKind(state: EditorState): (typeof TURN_INTO)[number] | null {
  const { from, to } = state.selection;
  let kind: BlockKind | null = null;
  let mixed = false;
  state.doc.nodesBetween(from, to, (node) => {
    const k = attrsOf(node).kind;
    if (!kind) kind = k;
    else if (!sameKind(kind, k)) mixed = true;
    return false;
  });
  if (!kind || mixed) return null;
  return TURN_INTO.find((t) => sameKind(t.kind, kind!)) ?? null;
}

/** Turns the selected blocks into `kind`, keeping their text (a to-do starts unticked). */
export function turnInto(kind: BlockKind): Command {
  return setKind(kind.type === "todo" ? { type: "todo", checked: false } : kind);
}

/**
 * The Turn into menu, under (or over) `anchor`: picking one runs `pick` with its kind. Closes on a
 * pick, Escape, or a press outside it; `onclose` hears of it. `focus` puts the focus in it, for a
 * menu opened from the keyboard; opened by a touch, it leaves the focus in the page, so a phone's
 * keyboard stays up.
 */
export function openTurnInto(
  anchor: DOMRect,
  current: BlockKind | null,
  pick: (kind: BlockKind) => void,
  onclose?: () => void,
  focus = true,
): HTMLElement {
  const menu = document.createElement("div");
  menu.className = "popover turn-into-menu";
  menu.setAttribute("role", "menu");
  menu.setAttribute("aria-label", t("Turn into"));
  const rows = TURN_INTO.map((t) => {
    const row = document.createElement("button");
    row.type = "button";
    row.className = "menu-item";
    row.setAttribute("role", "menuitemradio");
    const on = !!current && sameKind(current, t.kind);
    row.setAttribute("aria-checked", String(on));
    row.innerHTML = iconSvg(t.icon, 16);
    const label = document.createElement("span");
    label.className = "menu-item-label";
    label.textContent = t.label;
    row.append(label);
    if (on) row.insertAdjacentHTML("beforeend", iconSvg("check", 14));
    row.addEventListener("mousedown", (e) => e.preventDefault());
    row.addEventListener("click", () => {
      close();
      pick(t.kind);
    });
    return row;
  });
  menu.append(...rows);
  document.body.append(menu);
  const h = Math.min(menu.scrollHeight, 360);
  const below = anchor.bottom + 6;
  const top = below + h > visibleBottom() - 8 && anchor.top - 6 - h > visibleTop() ? anchor.top - 6 - h : below;
  menu.style.top = `${Math.max(visibleTop() + 8, top)}px`;
  menu.style.left = `${clampX(anchor.left, menu.offsetWidth)}px`;
  menu.style.maxHeight = `${Math.min(360, visibleBottom() - 8 - Math.max(visibleTop() + 8, top))}px`;
  const index = Math.max(0, rows.findIndex((r) => r.getAttribute("aria-checked") === "true"));
  if (focus) rows[index]?.focus();
  // One row highlighted, under the mouse or moved with ↑ ↓ (which also move the focus).
  menuRows(menu, () => rows, { focusRows: true }).set(index);
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  };
  const onDown = (e: PointerEvent) => {
    if (!menu.contains(e.target as Node)) close();
  };
  menu.addEventListener("keydown", onKey);
  document.addEventListener("pointerdown", onDown, true);
  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    document.removeEventListener("pointerdown", onDown, true);
    menu.remove();
    onclose?.();
  }
  return menu;
}

/** Whether a selection gets the toolbar: some text, outside a code block, not a whole block. */
export function formattable(state: EditorState): boolean {
  const sel = state.selection;
  if (sel.empty || sel instanceof NodeSelection) return false;
  let text = false;
  state.doc.nodesBetween(sel.from, sel.to, (node) => {
    if (text) return false;
    if (node.isTextblock) {
      if (attrsOf(node).kind.type !== "code" && node.textContent.length > 0) text = true;
      return false;
    }
    return true;
  });
  return text;
}

/** Whether this pointer floats a toolbar over a selection (a mouse or a trackpad). */
function finePointer(): boolean {
  return window.matchMedia?.("(hover: hover) and (pointer: fine)").matches ?? true;
}

const key = new PluginKey("selection-toolbar");
const toolbars = new WeakMap<EditorView, SelectionToolbar>();

/** How long a keyboard selection rests before the toolbar shows. */
const SETTLE = 350;

class SelectionToolbar {
  private dom: HTMLDivElement;
  private turn: HTMLButtonElement;
  private buttons: { format: Format; el: HTMLButtonElement }[];
  private down = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private menu: HTMLElement | null = null;
  private onDown: () => void;
  private onUp: () => void;
  private onScroll: () => void;
  private onBlur: (e: FocusEvent) => void;

  constructor(private view: EditorView) {
    this.dom = document.createElement("div");
    this.dom.className = "popover selection-toolbar";
    this.dom.setAttribute("role", "toolbar");
    this.dom.setAttribute("aria-label", t("Format"));
    this.dom.hidden = true;
    this.turn = document.createElement("button");
    this.turn.type = "button";
    this.turn.className = "st-turn";
    this.turn.setAttribute("aria-haspopup", "menu");
    this.turn.tabIndex = 0;
    hint(this.turn, t("Turn into"));
    this.turn.addEventListener("click", (e) => this.openTurnInto(e.detail === 0));
    const sep = () => {
      const s = document.createElement("span");
      s.className = "st-sep";
      return s;
    };
    this.buttons = FORMATS.map((format) => {
      const el = document.createElement("button");
      el.type = "button";
      el.className = "icon-btn st-btn";
      el.tabIndex = -1;
      el.innerHTML = iconSvg(format.icon, 16);
      hint(el, format.name, format.shortcut);
      el.addEventListener("click", () => {
        format.run(this.view.state, this.view.dispatch, this.view);
        if (format.icon !== "link") this.view.focus();
      });
      return { format, el };
    });
    const [link, ...rest] = [this.buttons[this.buttons.length - 1]!, ...this.buttons.slice(0, -1)];
    this.dom.append(this.turn, sep(), ...rest.map((b) => b.el), sep(), link.el);
    // Keep the selection while the toolbar is used.
    this.dom.addEventListener("mousedown", (e) => e.preventDefault());
    this.dom.addEventListener("keydown", (e) => this.key(e));
    document.body.append(this.dom);

    this.onDown = () => {
      this.down = true;
      this.hide();
    };
    this.onUp = () => {
      if (!this.down) return;
      this.down = false;
      // After the browser has set the selection the release made.
      setTimeout(() => this.refresh(true));
    };
    this.onScroll = () => {
      if (!this.dom.hidden) this.place();
    };
    this.onBlur = (e) => {
      const to = e.relatedTarget as Node | null;
      if (to && (this.dom.contains(to) || this.menu?.contains(to))) return;
      setTimeout(() => {
        if (!this.view.hasFocus() && !this.dom.contains(document.activeElement) && !this.menu) this.hide();
      });
    };
    view.dom.addEventListener("mousedown", this.onDown);
    document.addEventListener("mouseup", this.onUp);
    view.dom.addEventListener("blur", this.onBlur);
    this.dom.addEventListener("focusout", this.onBlur);
    window.addEventListener("scroll", this.onScroll, true);
    window.addEventListener("resize", this.onScroll);
  }

  /** Alt+F10: into the toolbar, if it's showing. */
  focus(): boolean {
    if (this.dom.hidden) return false;
    this.turn.focus();
    return true;
  }

  private key(e: KeyboardEvent) {
    const all = [this.turn, ...this.buttons.map((b) => b.el)];
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === "Escape") {
      e.preventDefault();
      this.view.focus();
    } else if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && at >= 0) {
      e.preventDefault();
      all[(at + (e.key === "ArrowRight" ? 1 : -1) + all.length) % all.length]!.focus();
    }
  }

  private openTurnInto(fromKeyboard: boolean) {
    if (this.menu) return;
    const r = this.turn.getBoundingClientRect();
    const current = selectedKind(this.view.state);
    this.menu = openTurnInto(
      r,
      current?.kind ?? null,
      (kind) => {
        turnInto(kind)(this.view.state, this.view.dispatch);
        this.view.focus();
      },
      () => {
        this.menu = null;
      },
      fromKeyboard,
    );
  }

  private hide() {
    clearTimeout(this.timer);
    this.dom.hidden = true;
    hideHint(this.dom);
  }

  update(view: EditorView) {
    this.refresh(false, view);
  }

  private refresh(now: boolean, view = this.view) {
    clearTimeout(this.timer);
    const show = finePointer() && !this.down && formattable(view.state) && !linkEditorOpen(view) && (view.hasFocus() || this.dom.contains(document.activeElement) || !!this.menu);
    if (!show) {
      this.hide();
      return;
    }
    // Already showing: follow the selection at once. A new one: once it has settled.
    if (!this.dom.hidden || now) this.draw();
    else this.timer = setTimeout(() => this.draw(), SETTLE);
  }

  private draw() {
    const state = this.view.state;
    if (!formattable(state)) return this.hide();
    const kind = selectedKind(state);
    // A table's cells hold text; the table doesn't turn into another kind.
    const inTable = cellAt(state.selection.$from) !== null;
    this.turn.hidden = inTable;
    (this.turn.nextElementSibling as HTMLElement | null)?.toggleAttribute("hidden", inTable);
    this.turn.innerHTML = "";
    const label = document.createElement("span");
    label.textContent = kind?.label ?? t("Turn into");
    this.turn.append(label);
    this.turn.insertAdjacentHTML("beforeend", iconSvg("chevron-down", 14));
    this.turn.setAttribute("aria-label", kind ? t("Turn into (now {kind})", { kind: kind.label }) : t("Turn into (now mixed)"));
    for (const { format, el } of this.buttons) {
      const on = !!format.mark && markActive(state, format.mark);
      el.classList.toggle("on", on);
      el.setAttribute("aria-pressed", String(on));
      // Links go on text in one block.
      if (format.icon === "link") el.disabled = !editLink(state);
    }
    this.dom.hidden = false;
    this.place();
  }

  private place() {
    const { from, to } = this.view.state.selection;
    let a: { left: number; top: number; bottom: number };
    let b: { right: number; top: number; bottom: number };
    try {
      a = this.view.coordsAtPos(from, 1);
      b = this.view.coordsAtPos(to, -1);
    } catch {
      return;
    }
    const w = this.dom.offsetWidth;
    const h = this.dom.offsetHeight;
    // Above where the selection starts, as in Notion; under its end when there's no room above.
    let top = Math.min(a.top, b.top) - h - 8;
    if (top < visibleTop() + 8) top = Math.max(a.bottom, b.bottom) + 8;
    top = Math.min(top, visibleBottom() - h - 8);
    const left = clampX(a.left, w);
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  destroy() {
    clearTimeout(this.timer);
    toolbars.delete(this.view);
    this.view.dom.removeEventListener("mousedown", this.onDown);
    document.removeEventListener("mouseup", this.onUp);
    this.view.dom.removeEventListener("blur", this.onBlur);
    window.removeEventListener("scroll", this.onScroll, true);
    window.removeEventListener("resize", this.onScroll);
    this.menu?.remove();
    this.dom.remove();
  }
}

/** Alt+F10: puts the focus in the toolbar over the selection. */
export const focusToolbar: Command = (_state, _dispatch, view) => (view ? (toolbars.get(view)?.focus() ?? false) : false);

export function selectionToolbar(): Plugin {
  return new Plugin({
    key,
    view: (view) => {
      const bar = new SelectionToolbar(view);
      toolbars.set(view, bar);
      return bar;
    },
    props: {
      handleKeyDown(view, e) {
        return e.key === "F10" && e.altKey && focusToolbar(view.state, undefined, view);
      },
    },
  });
}
