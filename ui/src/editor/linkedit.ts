// SPDX-License-Identifier: AGPL-3.0-or-later

// Making and changing links, as in Notion:
//
// - ⌘K or Ctrl+K with text selected (or the selection toolbar's Link, or the phone bar's) opens
//   a small form under it: the address, or a page to search for, and the link's text. With the
//   cursor in a link, ⌘K edits that link. Elsewhere ⌘K is search, as it always was.
// - The link popover's Edit opens the same form; its Remove takes the link off and keeps the text.
// - Pasting a web address over selected text links the text to it.
//
// An address with no scheme gets `https://` (`example.com`); one Drusite won't open (see
// `links.ts`) is refused here, with the reason, rather than saved to be refused on a click.

import type { Command, EditorState } from "prosemirror-state";
import { TextSelection } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import { t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { placeBelow } from "../lib/ui/floating";
import { attrsOf } from "./convert";
import { PAGE_LINK, isWebLink, linkedPage } from "./links";
import { allPages, nameOf, pathOf } from "./names";
import { pageIconEl } from "./pages";
import { schema } from "./schema";

const linkType = schema.marks.link!;

/** A link in the text: where it is and where it goes. */
export interface LinkRange {
  from: number;
  to: number;
  href: string;
}

/** The whole link around `pos` (in it, or at either end of it), if there's one. */
export function linkAround(state: EditorState, pos: number): LinkRange | null {
  const $pos = state.doc.resolve(pos);
  const parent = $pos.parent;
  if (!parent.isTextblock) return null;
  const start = $pos.start();
  // The child at the position, or the one just before it (at a link's end).
  let index = $pos.index();
  let mark = parent.maybeChild(index) && linkType.isInSet(parent.child(index).marks);
  if (!mark && $pos.textOffset === 0 && index > 0) {
    index -= 1;
    mark = linkType.isInSet(parent.child(index).marks);
  }
  if (!mark) return null;
  let first = index;
  while (first > 0 && mark.isInSet(parent.child(first - 1).marks)) first--;
  let last = index;
  while (last + 1 < parent.childCount && mark.isInSet(parent.child(last + 1).marks)) last++;
  let from = start;
  for (let i = 0; i < first; i++) from += parent.child(i).nodeSize;
  let to = from;
  for (let i = first; i <= last; i++) to += parent.child(i).nodeSize;
  return { from, to, href: String(mark.attrs.href) };
}

/**
 * What a typed address means: a link Drusite opens (with `https://` added to a bare domain, and
 * `mailto:` to an email address), a page, or why it isn't one.
 */
export function normalizeHref(raw: string): { href: string } | { error: string } {
  const text = raw.trim();
  if (text === "") return { error: t("Type an address, or the name of a page.") };
  if (linkedPage(text)) return { href: text };
  if (/^[^\s@/]+@[^\s@/]+\.[^\s@/]+$/.test(text)) return { href: `mailto:${text}` };
  const withScheme = /^[a-z][a-z0-9+.-]*:/i.test(text) ? text : /^[^\s/]+\.[^\s/]{2,}(\/\S*)?$/.test(text) ? `https://${text}` : text;
  if (isWebLink(withScheme)) return { href: withScheme };
  return { error: t("Drusite links only to web pages, email addresses and pages here.") };
}

/** Links `from`–`to` to `href`, showing `text` (the text there now, if not given), and puts the cursor after it. */
export function setLink(view: EditorView, from: number, to: number, href: string, text?: string): void {
  const { state } = view;
  const tr = state.tr;
  const current = state.doc.textBetween(from, to, undefined, "￼");
  let end = to;
  if (text !== undefined && text !== "" && text !== current) {
    // The new text keeps the formatting of what it replaces (its first letter's).
    const at = from < to ? state.doc.nodeAt(from) : null;
    const marks = (at?.isText ? at.marks : state.doc.resolve(from).marks()).filter((m) => m.type !== linkType);
    tr.replaceWith(from, to, schema.text(text, marks));
    end = from + text.length;
  }
  if (from === end) return;
  tr.removeMark(from, end, linkType).addMark(from, end, linkType.create({ href }));
  tr.setSelection(TextSelection.create(tr.doc, end)).removeStoredMark(linkType);
  view.dispatch(tr.scrollIntoView());
}

/** Takes the link off `from`–`to`, keeping the text. */
export function removeLink(view: EditorView, from: number, to: number): void {
  view.dispatch(view.state.tr.removeMark(from, to, linkType));
}

/** Whether a selection can be linked: text, in one block, outside a code block. */
function linkable(state: EditorState): boolean {
  const { $from, $to, empty } = state.selection;
  if (empty || !$from.sameParent($to) || !$from.parent.isTextblock) return false;
  return attrsOf($from.parent).kind.type !== "code";
}

/**
 * ⌘K: edits the link the cursor is in, or links the selected text. Nothing to link (an empty
 * selection outside a link): not taken, so ⌘K goes on to search.
 */
export const editLink: Command = (state, dispatch, view) => {
  const sel = state.selection;
  let range: LinkRange | null = null;
  if (sel.empty) {
    range = linkAround(state, sel.from);
    if (!range) return false;
  } else {
    if (!linkable(state)) return false;
    const whole = linkAround(state, sel.from);
    range = whole && whole.from <= sel.from && whole.to >= sel.to ? whole : { from: sel.from, to: sel.to, href: "" };
  }
  if (dispatch && view) openLinkEditor(view, range);
  return true;
};

const editors = new WeakMap<EditorView, LinkEditor>();

/** Opens the link form for `range` (an `href` of "" for a new link). */
export function openLinkEditor(view: EditorView, range: LinkRange): void {
  let editor = editors.get(view);
  if (!editor) {
    editor = new LinkEditor(view);
    editors.set(view, editor);
  }
  editor.open(range);
}

/** Whether the link form is open (the selection toolbar and popover stay away meanwhile). */
export function linkEditorOpen(view: EditorView): boolean {
  return editors.get(view)?.isOpen() ?? false;
}

/** Closes the link form, if it's open, without saving. */
export function closeLinkEditor(view: EditorView): void {
  editors.get(view)?.close(false);
}

interface PageHit {
  id: string;
  label: string;
  hint: string;
}

/** Pages whose titles match `q`, best first. */
function findPages(q: string): PageHit[] {
  const query = q.trim().toLowerCase();
  if (query === "") return [];
  return allPages()
    .map((p) => {
      const t = (p.title.trim() || "Untitled").toLowerCase();
      const r = t === query ? 0 : t.startsWith(query) ? 1 : t.split(/[\s/\-–—_.,:]+/).some((w) => w.startsWith(query)) ? 2 : t.includes(query) ? 3 : null;
      return { p, r };
    })
    .filter((x) => x.r !== null)
    .sort((a, b) => a.r! - b.r! || Number(a.p.kind === "journal") - Number(b.p.kind === "journal"))
    .slice(0, 6)
    .map(({ p }) => ({ id: p.id, label: nameOf(p.id), hint: pathOf(p.id).join(" / ") }));
}

/** Whether what's typed looks like an address rather than a page's name. */
function looksLikeAddress(text: string): boolean {
  return /^[a-z][a-z0-9+.-]*:/i.test(text.trim()) || /^[^\s/]+\.[^\s/]{2,}/.test(text.trim()) || /@/.test(text);
}

class LinkEditor {
  private dom: HTMLFormElement;
  private address: HTMLInputElement;
  private text: HTMLInputElement;
  private results: HTMLDivElement;
  private error: HTMLDivElement;
  private remove: HTMLButtonElement;
  private range: LinkRange | null = null;
  private hits: PageHit[] = [];
  private index = 0;
  private onDown: (e: PointerEvent) => void;

  constructor(private view: EditorView) {
    const input = (placeholder: string, label: string) => {
      const i = document.createElement("input");
      i.className = "input";
      i.type = "text";
      i.placeholder = placeholder;
      i.autocomplete = "off";
      i.setAttribute("aria-label", label);
      return i;
    };
    const div = (className: string) => {
      const d = document.createElement("div");
      d.className = className;
      return d;
    };
    this.dom = document.createElement("form");
    this.dom.className = "popover link-editor";
    this.dom.setAttribute("role", "dialog");
    this.dom.setAttribute("aria-label", t("Link"));
    this.dom.hidden = true;
    this.address = input(t("Paste a link or search pages"), t("Link address or page"));
    this.address.spellcheck = false;
    // An address isn't a word: no capital, no correction (iOS's would change `kub` to `kin`).
    this.address.setAttribute("autocapitalize", "off");
    this.address.setAttribute("autocorrect", "off");
    this.text = input(t("Link text"), t("Link text"));
    this.results = div("link-editor-results");
    this.results.setAttribute("role", "listbox");
    this.results.setAttribute("aria-label", t("Pages"));
    this.error = div("link-editor-error");
    this.error.setAttribute("role", "alert");
    this.remove = document.createElement("button");
    this.remove.type = "button";
    this.remove.className = "btn link-editor-remove";
    this.remove.innerHTML = iconSvg("unlink", 14);
    const removeLabel = document.createElement("span");
    removeLabel.textContent = t("Remove link");
    this.remove.append(removeLabel);
    const save = document.createElement("button");
    save.type = "submit";
    save.className = "btn primary";
    save.textContent = t("Save");
    const actions = div("link-editor-actions");
    actions.append(this.remove, save);
    this.dom.append(this.address, this.results, this.text, this.error, actions);
    document.body.append(this.dom);

    this.dom.addEventListener("submit", (e) => {
      e.preventDefault();
      this.save();
    });
    this.address.addEventListener("input", () => this.search());
    this.dom.addEventListener("keydown", (e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        this.close(true);
      } else if (e.target === this.address && this.hits.length && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        this.index = (this.index + (e.key === "ArrowDown" ? 1 : -1) + this.hits.length) % this.hits.length;
        this.drawHits();
      } else if (e.target === this.address && e.key === "Enter" && this.hits.length) {
        e.preventDefault();
        this.pick(this.hits[this.index]!);
      }
    });
    this.remove.addEventListener("click", () => {
      const r = this.range;
      this.close(true);
      if (r) removeLink(this.view, r.from, r.to);
    });
    this.onDown = (e) => {
      if (!this.dom.hidden && !this.dom.contains(e.target as Node)) this.close(false);
    };
    document.addEventListener("pointerdown", this.onDown, true);
  }

  isOpen(): boolean {
    return !this.dom.hidden;
  }

  open(range: LinkRange) {
    this.range = range;
    const page = linkedPage(range.href);
    this.address.value = page ? nameOf(page) : range.href;
    this.address.dataset.page = page ?? "";
    this.text.value = this.view.state.doc.textBetween(range.from, range.to, undefined, "￼");
    this.remove.hidden = range.href === "";
    this.error.textContent = "";
    this.hits = [];
    this.drawHits();
    this.dom.hidden = false;
    this.place();
    // On a phone the keyboard comes up for it; the field is 16px so iOS doesn't zoom in.
    this.address.focus();
    this.address.select();
  }

  private place() {
    if (!this.range) return;
    const a = this.view.coordsAtPos(this.range.from);
    const b = this.view.coordsAtPos(this.range.to);
    const anchor = new DOMRect(a.left, a.top, Math.max(0, b.right - a.left), Math.max(a.bottom, b.bottom) - a.top);
    const { top, left } = placeBelow(anchor, { width: this.dom.offsetWidth, height: this.dom.offsetHeight });
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  private search() {
    this.address.dataset.page = "";
    this.error.textContent = "";
    const q = this.address.value;
    this.hits = looksLikeAddress(q) ? [] : findPages(q);
    this.index = 0;
    this.drawHits();
    this.place();
  }

  private drawHits() {
    this.results.replaceChildren(
      ...this.hits.map((h, i) => {
        const row = document.createElement("button");
        row.type = "button";
        row.className = `menu-item${i === this.index ? " active" : ""}`;
        row.setAttribute("role", "option");
        row.setAttribute("aria-selected", String(i === this.index));
        const label = document.createElement("span");
        label.className = "menu-item-label";
        label.textContent = h.label;
        const hint = document.createElement("span");
        hint.className = "mention-hint";
        hint.textContent = h.hint;
        row.append(pageIconEl(h.id, 16), label, hint);
        row.addEventListener("mousedown", (e) => e.preventDefault());
        row.addEventListener("click", () => this.pick(h));
        // The highlight follows the mouse: the row under it is the one Enter picks.
        row.addEventListener("pointermove", (e) => {
          if (e.pointerType === "touch" || this.index === i) return;
          this.index = i;
          [...this.results.children].forEach((r, n) => {
            r.classList.toggle("active", n === i);
            r.setAttribute("aria-selected", String(n === i));
          });
        });
        return row;
      }),
    );
    this.results.hidden = this.hits.length === 0;
  }

  private pick(h: PageHit) {
    this.address.value = h.label;
    this.address.dataset.page = h.id;
    if (this.text.value.trim() === "") this.text.value = h.label;
    this.hits = [];
    this.drawHits();
    this.save();
  }

  private save() {
    const r = this.range;
    if (!r) return;
    const page = this.address.dataset.page;
    const got = page ? { href: `${PAGE_LINK}${page}` } : normalizeHref(this.address.value);
    if ("error" in got) {
      this.error.textContent = got.error;
      this.place();
      return;
    }
    const text = this.text.value.trim() === "" && r.from === r.to ? this.address.value.trim() : this.text.value;
    this.close(true);
    setLink(this.view, r.from, r.to, got.href, text);
  }

  /** Hides the form; `refocus` puts the focus back in the page, where it was. */
  close(refocus: boolean) {
    if (this.dom.hidden) return;
    this.dom.hidden = true;
    const r = this.range;
    this.range = null;
    if (refocus && r) {
      const { state } = this.view;
      const to = Math.min(r.to, state.doc.content.size);
      this.view.dispatch(state.tr.setSelection(TextSelection.create(state.doc, Math.min(r.from, to), to)));
      this.view.focus();
    }
  }

  destroy() {
    document.removeEventListener("pointerdown", this.onDown, true);
    this.dom.remove();
    editors.delete(this.view);
  }
}

/** Tears down the link form of `view`, with the editor. */
export function destroyLinkEditor(view: EditorView): void {
  editors.get(view)?.destroy();
}
