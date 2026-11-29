// SPDX-License-Identifier: AGPL-3.0-or-later

// The page outline: the page's headings, and how to show one that's folded away or in a meeting
// tab that isn't shown.

import type { EditorState } from "prosemirror-state";
import { TextSelection } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import { attrsOf } from "./convert";
import { type MeetingPart, chosenTabs, isFolded, showTab, shownTab, tabGroups, toggleFold } from "./blocks";

/** How many headings a page needs before it gets an outline. */
export const OUTLINE_MIN = 3;

export interface OutlineItem {
  id: string;
  /** 1, 2 or 3. */
  level: number;
  text: string;
  /** Folded toggles it's inside, outermost first. Unfolding them all shows it. */
  folds: string[];
  /** The meeting tab it's under, when that tab isn't shown. */
  tab: { group: string; part: MeetingPart } | null;
  /** The meeting tab it's under, shown or not: the outline groups those headings by it. */
  section: MeetingPart | null;
}

/** The page's headings, in order. Empty headings are left out. */
export function outlineOf(state: EditorState): OutlineItem[] {
  const doc = state.doc;
  const groups = tabGroups(doc);
  const tabs = chosenTabs(state);
  const items: OutlineItem[] = [];
  // Toggles above the current block, by indent: those it's nested in.
  const toggles: { id: string; indent: number; folded: boolean }[] = [];
  let section: { group: string; part: MeetingPart; indent: number; shown: boolean } | null = null;
  doc.forEach((node, pos) => {
    const { id, kind, indent } = attrsOf(node);
    while (toggles.length > 0 && toggles[toggles.length - 1]!.indent >= indent) toggles.pop();
    if (section && indent <= section.indent) section = null;
    const group = groups.get(pos);
    if (group && kind.type === "meetingSection") {
      section = {
        group: group.first,
        part: kind.part as MeetingPart,
        indent,
        shown: shownTab(group, tabs) === kind.part,
      };
      return;
    }
    if (kind.type === "toggle" && id !== null) toggles.push({ id, indent, folded: isFolded(state, id) });
    if (kind.type !== "heading" || id === null) return;
    const text = node.textContent.replace(/\s+/g, " ").trim();
    if (text === "") return;
    items.push({
      id,
      level: Number(String(kind.level).replace("h", "")) || 1,
      text,
      folds: toggles.filter((t) => t.folded).map((t) => t.id),
      tab: section && !section.shown ? { group: section.group, part: section.part } : null,
      section: section?.part ?? null,
    });
  });
  return items;
}

/** Whether a heading is out of sight: in a folded toggle, or a meeting tab that isn't shown. */
export function isTucked(item: OutlineItem): boolean {
  return item.folds.length > 0 || item.tab !== null;
}

/** The heading's element on the page, if it's drawn. */
export function headingElement(view: EditorView, id: string): HTMLElement | null {
  return view.dom.querySelector<HTMLElement>(`[data-block-id="${id}"]`);
}

/**
 * Brings a heading into sight (unfolding toggles, switching a meeting's tab), scrolls it to just
 * under the top bar and flashes it. Doesn't take the focus, so a phone's keyboard stays down.
 */
export function jumpTo(view: EditorView, item: OutlineItem, offset: number): void {
  if (item.tab) showTab(view, item.tab.group, item.tab.part);
  for (const fold of item.folds) if (isFolded(view.state, fold)) toggleFold(view, fold);
  const el = headingElement(view, item.id);
  if (!el) return;
  const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  const top = el.getBoundingClientRect().top + window.scrollY - offset;
  window.scrollTo({ top: Math.max(0, top), behavior: reduce ? "auto" : "smooth" });
  el.classList.remove("revealed");
  void el.offsetWidth;
  el.classList.add("revealed");
  // Put the cursor there too, on screens with a keyboard, so typing continues at the heading.
  let at = -1;
  view.state.doc.forEach((node, offsetInDoc) => {
    if (at < 0 && attrsOf(node).id === item.id) at = offsetInDoc;
  });
  if (at >= 0 && !(window.matchMedia?.("(pointer: coarse)").matches ?? false)) {
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at + 1)));
  }
}

/**
 * The heading you're reading: the last one above a line a third of the way down the page area.
 * At the very bottom of the page it's the last heading, even if that never reaches the line.
 */
export function currentHeading(view: EditorView, items: OutlineItem[], top: number): string | null {
  const line = top + (window.innerHeight - top) / 3;
  const atBottom = window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 2;
  let current: string | null = null;
  let last: string | null = null;
  for (const item of items) {
    if (isTucked(item)) continue;
    const el = headingElement(view, item.id);
    if (!el) continue;
    last = item.id;
    if (el.getBoundingClientRect().top <= line) current = item.id;
  }
  if (atBottom && last && window.scrollY > 0) return last;
  return current;
}
