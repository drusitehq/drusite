// SPDX-License-Identifier: AGPL-3.0-or-later

// How blocks look: list numbers, folded toggles, and the parts of a block that aren't text (a
// to-do's checkbox, a toggle's arrow, a callout's icon, a divider's rule).

import type { Node } from "prosemirror-model";
import { type EditorState, Plugin, PluginKey, TextSelection, type Transaction } from "prosemirror-state";
import { ReplaceStep } from "prosemirror-transform";
import { Decoration, DecorationSet, type EditorView, type NodeView } from "prosemirror-view";

import { t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { attachmentView } from "./attachments";
import { CALLOUT_VARIANTS, drawCalloutIcon, pickCalloutIcon, withIcon } from "./callout-icon.svelte";
import { equationView } from "./formula";
import { canvasView } from "./canvas.svelte";
import { databaseView } from "./database.svelte";
import { pageBlockView } from "./pages";
import { meetingHost, type MeetingSlot, type MeetingTabs } from "./meeting-host";
import { queryView } from "./query";

import { codeBlockView } from "./codeblock";
import { attrsOf } from "./convert";
import { blockDom, blockType, columnsType, schema } from "./schema";
import { findBlock } from "./tree";

import type { MeetingPart } from "./meeting-host";
export type { MeetingPart };

interface Display {
  /** Toggles that are folded, by block ID (view state only, never saved). */
  folded: ReadonlySet<string>;
  /** The tab shown of each meeting's tabs, by its first tab's block ID (view state only). */
  tabs: ReadonlyMap<string, MeetingPart>;
  decorations: DecorationSet;
}

const key = new PluginKey<Display>("drusite-display");
const FOLD = "drusite-fold";
const TAB = "drusite-meeting-tab";

/** A meeting's tabs: consecutive meeting sections at one indent, each owning the blocks under it. */
export interface TabGroup {
  first: string;
  indent: number;
  parts: { part: MeetingPart; pos: number; text: boolean; audio: boolean }[];
}

/** The meetings' tab groups, and the group each meeting section is in. */
export function tabGroups(doc: Node): Map<number, TabGroup> {
  const byPos = new Map<number, TabGroup>();
  let group: TabGroup | null = null;
  let current: TabGroup["parts"][number] | null = null;
  doc.forEach((node, pos) => {
    const { id, kind, indent } = attrsOf(node);
    if (kind.type === "meetingSection") {
      if (!group || indent !== group.indent) group = { first: id ?? `at-${pos}`, indent, parts: [] };
      current = { part: kind.part as MeetingPart, pos, text: false, audio: false };
      group.parts.push(current);
      byPos.set(pos, group);
      return;
    }
    if (group && indent <= group.indent) {
      group = null;
      current = null;
    } else if (current) {
      if (node.textContent.trim() !== "") current.text = true;
      if (kind.type === "attachment" && /^(audio|video)\//.test(kind.mime)) current.audio = true;
    }
  });
  return byPos;
}

/** The tab a group shows: the one chosen here, else the Summary once it has words, else Notes. */
export function shownTab(group: TabGroup, tabs: ReadonlyMap<string, MeetingPart>): MeetingPart {
  const chosen = tabs.get(group.first);
  if (chosen && group.parts.some((p) => p.part === chosen)) return chosen;
  if (group.parts.some((p) => p.part === "summary" && p.text)) return "summary";
  return group.parts.find((p) => p.part === "notes")?.part ?? group.parts[0]!.part;
}

/** Numbers for numbered lists, hiding for folded toggles' children, and a meeting's tabs. */
function decorate(doc: Node, folded: ReadonlySet<string>, tabs: ReadonlyMap<string, MeetingPart> = new Map()): DecorationSet {
  const decos: Decoration[] = [];
  const groups = tabGroups(doc);
  decorateRun(doc, doc, 0, decos, folded, tabs, groups);
  // Each column numbers and folds its own blocks.
  doc.forEach((row, rowPos) => {
    if (row.type !== columnsType) return;
    row.forEach((column, offset) => decorateRun(doc, column, rowPos + 1 + offset + 1, decos, folded, tabs, groups));
  });
  const only = doc.childCount === 1 ? doc.firstChild : null;
  if (only && only.content.size === 0 && attrsOf(only).kind.type === "paragraph") {
    decos.push(Decoration.node(0, only.nodeSize, { class: "empty-hint" }));
  }
  return DecorationSet.create(doc, decos);
}

/** `decorate` for the blocks of one holder (the page, or a column) starting at `start`. */
function decorateRun(
  doc: Node,
  holder: Node,
  start: number,
  decos: Decoration[],
  folded: ReadonlySet<string>,
  tabs: ReadonlyMap<string, MeetingPart>,
  groups: Map<number, TabGroup>,
): void {
  // counters[indent] = the number of the last numbered block at that indent in the current run.
  const counters: number[] = [];
  let hideDeeperThan: number | null = null;
  // The blocks under a tab that isn't shown are hidden, like a folded toggle's.
  let tabHidesDeeperThan: number | null = null;
  // The blocks of the tab shown sit flush under the tab bar, one indent less.
  let tabBodyDeeperThan: number | null = null;
  // The empty line alone in a tab shown, which gets that tab's hint.
  let emptyTab: { at: number; size: number; part: MeetingPart } | null = null;
  // Each block's decoration, kept until callouts' boxes are known (`calloutBoxes`).
  const entries: Entry[] = [];
  holder.forEach((node, offset) => {
    const pos = start + offset;
    const { id, kind, indent } = attrsOf(node);
    if (hideDeeperThan !== null && indent <= hideDeeperThan) hideDeeperThan = null;
    if (tabHidesDeeperThan !== null && indent <= tabHidesDeeperThan) tabHidesDeeperThan = null;
    if (tabBodyDeeperThan !== null && indent <= tabBodyDeeperThan) tabBodyDeeperThan = null;
    const group = groups.get(pos);
    if (group && kind.type === "meetingSection") {
      const shown = shownTab(group, tabs);
      const first = group.parts[0]!.pos === pos;
      const filled = { summary: false, notes: false, transcript: false };
      for (const p of group.parts) filled[p.part] ||= p.text;
      const recorded = group.parts.some((p) => p.audio);
      decos.push(
        Decoration.node(
          pos,
          pos + node.nodeSize,
          first ? { class: "meeting-tabs-head" } : { class: "meeting-tab-hidden" },
          { tabs: group.parts.map((p) => p.part), shown, group: group.first, first, filled, recorded },
        ),
      );
      // A tab shown with nothing in it but one empty line says what goes there.
      if (kind.part === shown) {
        const next = doc.nodeAt(pos + node.nodeSize);
        const end = childrenEnd(doc, pos);
        if (next && next.content.size === 0 && attrsOf(next).kind.type === "paragraph" && end === pos + node.nodeSize + next.nodeSize) {
          emptyTab = { at: pos + node.nodeSize, size: next.nodeSize, part: kind.part as MeetingPart };
        }
      }
      tabHidesDeeperThan = kind.part === shown ? null : indent;
      tabBodyDeeperThan = kind.part === shown ? indent : null;
      entries.push({ node, pos, attrs: null, hidden: true, number: null });
      return;
    }
    const hidden = hideDeeperThan !== null || tabHidesDeeperThan !== null;
    counters.length = Math.min(counters.length, indent + 1);
    let attrs: Record<string, string> | null = null;
    let number: number | null = null;
    if (kind.type === "numbered") {
      number = (counters[indent] ?? 0) + 1;
      counters[indent] = number;
      attrs = { "data-number": `${listMarker(number, indent)}.` };
    } else {
      counters[indent] = 0;
    }
    if (hidden) attrs = { ...attrs, class: "folded-away" };
    else if (emptyTab?.at === pos) attrs = { ...attrs, class: "meeting-body meeting-empty", "data-meeting-hint": emptyTab.part };
    else if (tabBodyDeeperThan !== null) attrs = { ...attrs, class: "meeting-body" };
    entries.push({ node, pos, attrs, hidden, number });
    if (!hidden && kind.type === "toggle" && id !== null && folded.has(id)) hideDeeperThan = indent;
  });
  calloutBoxes(entries);
  for (const e of entries) if (e.attrs) decos.push(Decoration.node(e.pos, e.pos + e.node.nodeSize, e.attrs));
}

/** A block of a run, with the decoration it gets (`decorateRun`). */
interface Entry {
  node: Node;
  pos: number;
  attrs: Record<string, string> | null;
  /** Folded away (or a meeting's tab, which callouts don't hold). */
  hidden: boolean;
  /** Its number, if it's a numbered item. */
  number: number | null;
}

/** Adds `name` to a decoration's classes. */
function addClass(e: Entry, name: string): void {
  const now = e.attrs?.class;
  e.attrs = { ...e.attrs, class: now ? `${now} ${name}` : name };
}

/**
 * A callout's box, or a quote's bar, holds the blocks nested under it, as in Notion and as
 * GitHub shows an alert's body or a quote's paragraphs: they're marked `in-callout` (with the
 * callout's indent, kind and colour) or `in-quote` (with the quote's indent), and drawn inside it
 * (styles/blocks.css), the last of them closing it. The outermost callout or quote draws the box.
 * Lists in it count from it, so its steps are 1, 2, 3 rather than a, b, c.
 */
function calloutBoxes(entries: Entry[]): void {
  // The callouts and quotes open around the block, outermost first.
  const open: { indent: number; entry: Entry }[] = [];
  let last: { entry: Entry; name: string } | null = null;
  const close = () => {
    if (last) addClass(last.entry, last.name);
    last = null;
  };
  for (const e of entries) {
    const { kind, indent } = attrsOf(e.node);
    while (open.length && open.at(-1)!.indent >= indent) open.pop();
    if (open.length === 0) close();
    if (e.hidden) continue;
    const outer = open[0];
    if (outer) {
      const box = attrsOf(outer.entry.node);
      const depth = indent - open.at(-1)!.indent - 1;
      const quote = box.kind.type === "quote";
      addClass(e, quote ? "in-quote" : "in-callout");
      e.attrs = { ...e.attrs, style: `--box-indent: ${box.indent * INDENT_STEP}px`, "data-depth": String(depth) };
      if (!quote) {
        e.attrs["data-callout"] = (box.kind.type === "callout" && box.kind.variant) || "plain";
        if (box.style?.background) e.attrs["data-callout-background"] = box.style.background;
      }
      if (e.number !== null) e.attrs["data-number"] = `${listMarker(e.number, depth)}.`;
      if (!last) addClass(outer.entry, "opens-box");
      last = { entry: e, name: quote ? "last-in-quote" : "last-in-callout" };
    }
    if (kind.type === "callout" || kind.type === "quote") open.push({ indent, entry: e });
  }
  close();
}

/** How far each indent level steps in (styles/editor.css's `--indent`). */
const INDENT_STEP = 26;

/** Whether a transaction only typed inside blocks, which can't change numbering or folding. */
function onlyText(tr: Transaction): boolean {
  if (tr.before.childCount !== tr.doc.childCount || tr.doc.childCount === 1) return false;
  return tr.steps.every((step) => {
    if (!(step instanceof ReplaceStep)) return false;
    const { from, to, slice } = step as unknown as { from: number; to: number; slice: { openStart: number; content: { firstChild: Node | null } } };
    const $from = tr.before.resolve(from);
    const $to = tr.before.resolve(to);
    // In a block's text, or in one cell of a table.
    return $from.depth >= 1 && $from.sameParent($to) && $from.parent.isTextblock && (slice.content.firstChild?.isText ?? true);
  });
}

export const displayPlugin = new Plugin<Display>({
  key,
  state: {
    init: (_, state) => ({ folded: new Set(), tabs: new Map(), decorations: decorate(state.doc, new Set()) }),
    apply(tr, value) {
      const fold = tr.getMeta(FOLD) as string | undefined;
      const tab = tr.getMeta(TAB) as { group: string; part: MeetingPart } | undefined;
      let folded = value.folded;
      let tabs = value.tabs;
      if (fold !== undefined) {
        const next = new Set(folded);
        if (next.has(fold)) next.delete(fold);
        else next.add(fold);
        folded = next;
      }
      if (tab !== undefined) tabs = new Map(tabs).set(tab.group, tab.part);
      // Typing in a meeting's Summary can make it the tab shown first: decorate again then too.
      if (fold === undefined && tab === undefined && (!tr.docChanged || (onlyText(tr) && !touchesMeeting(tr)))) {
        return { folded, tabs, decorations: value.decorations.map(tr.mapping, tr.doc) };
      }
      return { folded, tabs, decorations: decorate(tr.doc, folded, tabs) };
    },
  },
  props: {
    decorations: (state) => key.getState(state)?.decorations ?? DecorationSet.empty,
    // A time in a meeting's transcript (`00:03:12`) plays the recording from there.
    handleClickOn(view, _pos, _node, _nodePos, event) {
      const target = event.target as HTMLElement | null;
      const code = target?.closest("code");
      const time = code?.textContent?.trim() ?? "";
      if (!code || !/^\d{1,2}:\d{2}(:\d{2})?$/.test(time)) return false;
      // The recording the line is under: the last one before it.
      const all = [...view.dom.querySelectorAll<HTMLAudioElement>("audio.attachment-audio")];
      const audio =
        all.filter((a) => a.compareDocumentPosition(code) & globalThis.Node.DOCUMENT_POSITION_FOLLOWING).pop() ?? all[0];
      if (!audio) return false;
      const seconds = time.split(":").reduce((t, n) => t * 60 + Number(n), 0);
      audio.currentTime = seconds;
      void audio.play().catch(() => {});
      return true;
    },
    // A meeting's tab has no text: Backspace at the start of the line under it stays put, rather
    // than merging that line into the tab.
    handleKeyDown(view, event) {
      if (event.key !== "Backspace") return false;
      const { $from, empty } = view.state.selection;
      if (!empty || $from.depth !== 1 || $from.parentOffset !== 0) return false;
      const index = $from.index(0);
      if (index === 0) return false;
      const before = view.state.doc.child(index - 1);
      if (attrsOf(before).kind.type !== "meetingSection") return false;
      // An empty line under a tab can go back to the tab's indent no further.
      return true;
    },
    // A divider's text isn't shown, so typing with the cursor on one starts a new line below it.
    handleTextInput(view, from, to, text) {
      const $from = view.state.doc.resolve(from);
      if ($from.depth !== 1 || attrsOf($from.parent).kind.type !== "divider" || to !== from) return false;
      const after = $from.after(1);
      const para = blockType.create({ id: null, kind: { type: "paragraph" }, indent: attrsOf($from.parent).indent }, schema.text(text));
      const tr = view.state.tr.insert(after, para);
      view.dispatch(tr.setSelection(TextSelection.create(tr.doc, after + 1 + text.length)).scrollIntoView());
      return true;
    },
  },
});

/** Whether a page has a meeting's tabs, whose choice of tab depends on what's typed. */
function touchesMeeting(tr: Transaction): boolean {
  let found = false;
  tr.doc.forEach((n) => {
    if (!found && attrsOf(n).kind.type === "meetingSection") found = true;
  });
  return found;
}

/** Shows one tab of a meeting. A cursor in what's hidden moves to the tab's first line. */
export function showTab(view: EditorView, group: string, part: MeetingPart): void {
  const tr = view.state.tr.setMeta(TAB, { group, part }).setMeta("addToHistory", false);
  const groups = tabGroups(view.state.doc);
  for (const g of new Set(groups.values())) {
    if (g.first !== group) continue;
    const section = g.parts.find((p) => p.part === part);
    if (!section) break;
    const header = view.state.doc.nodeAt(section.pos)!;
    const start = section.pos + header.nodeSize;
    const end = childrenEnd(view.state.doc, section.pos);
    const { from } = view.state.selection;
    if (end > start && (from < start || from > end)) tr.setSelection(TextSelection.create(tr.doc, start + 1));
  }
  view.dispatch(tr);
}

/** Folds or unfolds a toggle. A cursor inside what folds away moves to the end of the toggle. */
export function toggleFold(view: EditorView, id: string): void {
  const { state } = view;
  const tr = state.tr.setMeta(FOLD, id).setMeta("addToHistory", false);
  const at = blockPos(state.doc, id);
  if (at !== null && !isFolded(state, id)) {
    const toggle = state.doc.nodeAt(at)!;
    const end = at + toggle.nodeSize;
    const hiddenTo = childrenEnd(state.doc, at);
    const { from, to } = state.selection;
    if (hiddenTo > end && to > end && from < hiddenTo) tr.setSelection(TextSelection.create(tr.doc, end - 1));
  }
  view.dispatch(tr);
  // The arrow's node view isn't redrawn for a change of view state alone (the outline unfolds
  // toggles too), so set it here.
  const arrow = view.dom.querySelector(`[data-block-id="${id}"] > .toggle-arrow`);
  arrow?.setAttribute("aria-expanded", String(!isFolded(view.state, id)));
}

/** Where block `id` starts, or null. */
const blockPos = findBlock;

/** The end of the blocks nested under the block at `pos` (those after it, indented deeper). */
export function childrenEnd(doc: Node, pos: number): number {
  const indent = attrsOf(doc.nodeAt(pos)!).indent;
  let at = pos + doc.nodeAt(pos)!.nodeSize;
  for (let next = doc.nodeAt(at); next && attrsOf(next).indent > indent; next = doc.nodeAt(at)) at += next.nodeSize;
  return at;
}

/** The tab chosen in each meeting's tab bar on this view, by its first tab's block ID. */
export function chosenTabs(state: EditorState): ReadonlyMap<string, MeetingPart> {
  return key.getState(state)?.tabs ?? new Map();
}

export function isFolded(state: EditorState, id: string): boolean {
  return key.getState(state)?.folded.has(id) ?? false;
}

function control(tag: string, className: string): HTMLElement {
  const el = document.createElement(tag);
  el.className = className;
  el.contentEditable = "false";
  return el;
}

/** Kinds whose view has more than text. */
const CUSTOM: ReadonlySet<string> = new Set(["todo", "toggle", "callout", "divider", "query", "attachment", "database", "canvas", "meetingSection", "page", "equation", "column"]);

const TAB_TITLES: Record<MeetingPart, string> = { get summary() { return t("Summary"); }, get notes() { return t("Notes"); }, get transcript() { return t("Transcript"); } };
const TAB_ICONS: Record<MeetingPart, Parameters<typeof iconSvg>[0]> = {
  summary: "list",
  notes: "square-pen",
  transcript: "text-quote",
};

/** A meeting's tab bar, drawn by the first of its tabs; the others draw nothing. At its end, the
 *  app's controls (meeting-host.ts): Start transcribing, Summarize, and how they're going. */
function meetingTabsView(
  node: Node,
  view: EditorView,
  decorations: readonly Decoration[],
  dom: HTMLElement,
  contentDOM: HTMLElement,
  setAttrs: (n: Node) => void,
): NodeView {
  const bar = control("div", "meeting-tabs");
  const list = control("div", "meeting-tab-list");
  list.setAttribute("role", "tablist");
  list.setAttribute("aria-label", t("Meeting notes"));
  const end = control("div", "meeting-tabs-end");
  bar.append(list, end);
  contentDOM.classList.add("divider-text");
  dom.append(bar, contentDOM);
  type Spec = {
    tabs: MeetingPart[];
    shown: MeetingPart;
    group: string;
    first: boolean;
    filled: MeetingTabs["filled"];
    recorded: boolean;
  };
  const specOf = (decos: readonly Decoration[]): Spec | null =>
    (decos.map((d) => (d as unknown as { spec: Partial<Spec> }).spec).find((s) => s?.tabs) as Spec | undefined) ?? null;
  let slot: MeetingSlot | null = null;
  const render = (spec: Spec | null) => {
    list.replaceChildren();
    if (!spec?.first) {
      slot?.destroy();
      slot = null;
      return;
    }
    for (const part of spec.tabs) {
      const tab = document.createElement("button");
      tab.type = "button";
      tab.className = "meeting-tab";
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", String(part === spec.shown));
      tab.tabIndex = part === spec.shown ? 0 : -1;
      tab.innerHTML = iconSvg(TAB_ICONS[part]);
      tab.append(TAB_TITLES[part]);
      tab.addEventListener("mousedown", (e) => e.preventDefault());
      tab.addEventListener("click", () => showTab(view, spec.group, part));
      tab.addEventListener("keydown", (e) => {
        const i = spec.tabs.indexOf(part);
        const to = e.key === "ArrowRight" ? spec.tabs[i + 1] : e.key === "ArrowLeft" ? spec.tabs[i - 1] : undefined;
        if (!to) return;
        e.preventDefault();
        showTab(view, spec.group, to);
        requestAnimationFrame(() => (list.querySelector(`[aria-selected="true"]`) as HTMLElement | null)?.focus());
      });
      list.append(tab);
    }
    const tabs: MeetingTabs = {
      shown: spec.shown,
      filled: spec.filled,
      recorded: spec.recorded,
      show: (part) => showTab(view, spec.group, part),
    };
    if (slot) slot.update(tabs);
    else {
      const host = meetingHost();
      if (host) slot = host(end, tabs);
    }
  };
  render(specOf(decorations));
  return {
    dom,
    contentDOM,
    update(next, decos) {
      if (attrsOf(next).kind.type !== "meetingSection") return false;
      node = next;
      setAttrs(next);
      render(specOf(decos));
      return true;
    },
    destroy() {
      slot?.destroy();
      slot = null;
    },
    stopEvent: (e) => bar.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => bar.contains(m.target as globalThis.Node),
  };
}

/** Classes the display plugin puts on blocks, which a view's own attributes mustn't wipe. */
const DECORATED = [
  "folded-away",
  "meeting-body",
  "meeting-empty",
  "meeting-tabs-head",
  "meeting-tab-hidden",
  "empty-hint",
  "is-empty",
  "is-empty-current",
  "in-callout",
  "last-in-callout",
  "in-quote",
  "last-in-quote",
  "empty-text",
  "opens-box",
];

/** Sets a block's own attributes, keeping the display plugin's classes. */
function setBlockAttrs(dom: HTMLElement, attrs: Record<string, string>): void {
  const kept = DECORATED.filter((c) => dom.classList.contains(c));
  for (const [k, v] of Object.entries(attrs)) dom.setAttribute(k, v);
  if (kept.length) dom.classList.add(...kept);
}

/** One view for every block: the text, plus whatever its kind shows next to the text. */
export function blockView(
  node: Node,
  view: EditorView,
  getPos: () => number | undefined,
  decorations: readonly Decoration[] = [],
): NodeView {
  const kind = attrsOf(node).kind;
  if (kind.type === "code") return codeBlockView(node, view, getPos, decorations);
  if (kind.type === "equation") return equationView(node, view, getPos);
  if (!CUSTOM.has(kind.type)) {
    // Plain blocks: just the schema's DOM, with attributes kept up to date.
    const spec = blockDom(node) as [string, Record<string, string>, ...unknown[]];
    const dom = document.createElement(spec[0]);
    for (const [k, v] of Object.entries(spec[1])) dom.setAttribute(k, v);
    const contentDOM = dom;
    return {
      dom,
      contentDOM,
      update(next) {
        if (next.type !== node.type || CUSTOM.has(attrsOf(next).kind.type) || attrsOf(next).kind.type === "code") return false;
        // A different element (heading level, code, quote) means a fresh view.
        const fresh = blockDom(next) as [string, Record<string, string>];
        if (fresh[0].toUpperCase() !== dom.tagName) return false;
        setBlockAttrs(dom, fresh[1]);
        if (!attrsOf(next).id) dom.removeAttribute("data-block-id");
        return true;
      },
    };
  }

  const dom = document.createElement("div");
  const contentDOM = document.createElement("div");
  contentDOM.className = "block-text";
  const setAttrs = (n: Node) => {
    const spec = blockDom(n) as [string, Record<string, string>];
    setBlockAttrs(dom, spec[1]);
  };
  setAttrs(node);
  const id = () => attrsOf(node).id;

  if (kind.type === "todo") {
    const box = control("input", "todo-box checkbox") as HTMLInputElement;
    box.type = "checkbox";
    box.checked = kind.checked;
    box.addEventListener("mousedown", (e) => e.preventDefault());
    // No preventDefault on click: for a checkbox it makes the browser restore the old state after
    // the handler runs, undoing what update() just showed. The model sets the state either way.
    box.addEventListener("click", () => {
      const pos = getPos();
      if (pos === undefined) return;
      const current = attrsOf(view.state.doc.nodeAt(pos)!).kind;
      if (current.type !== "todo") return;
      view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", { type: "todo", checked: !current.checked }));
    });
    dom.append(box, contentDOM);
    return {
      dom,
      contentDOM,
      update(next) {
        const k = attrsOf(next).kind;
        if (k.type !== "todo") return false;
        node = next;
        box.checked = k.checked;
        setAttrs(next);
        return true;
      },
      stopEvent: (e) => e.target === box,
      ignoreMutation: (m) => m.target === box,
    };
  }

  if (kind.type === "meetingSection") return meetingTabsView(node, view, decorations, dom, contentDOM, setAttrs);
  if (kind.type === "query") return queryView(node, view, getPos, setAttrs);
  if (kind.type === "database") return databaseView(node, view, getPos);
  if (kind.type === "canvas") return canvasView(node, view, getPos);
  if (kind.type === "page") return pageBlockView(node);
  if (kind.type === "attachment") return attachmentView(node, setAttrs, dom, contentDOM);

  if (kind.type === "toggle") {
    const arrow = control("button", "toggle-arrow");
    arrow.setAttribute("aria-label", t("Fold"));
    arrow.innerHTML = iconSvg("chevron-right");
    const sync = () => {
      const folded = id() !== null && isFolded(view.state, id()!);
      arrow.setAttribute("aria-expanded", String(!folded));
    };
    sync();
    arrow.addEventListener("mousedown", (e) => e.preventDefault());
    arrow.addEventListener("click", () => {
      const current = id();
      if (current) toggleFold(view, current);
      sync();
    });
    dom.append(arrow, contentDOM);
    return {
      dom,
      contentDOM,
      update(next) {
        if (attrsOf(next).kind.type !== "toggle") return false;
        node = next;
        setAttrs(next);
        sync();
        return true;
      },
      stopEvent: (e) => e.target === arrow,
      ignoreMutation: (m) => m.target === arrow || arrow.contains(m.target as globalThis.Node),
    };
  }

  if (kind.type === "callout") {
    // A button, as Notion's: it opens the icon picker (editor/callout-icon.svelte.ts).
    const icon = control("button", "callout-icon") as HTMLButtonElement;
    icon.type = "button";
    icon.tabIndex = -1;
    icon.setAttribute("aria-label", t("Change callout icon"));
    icon.setAttribute("aria-haspopup", "dialog");
    drawCalloutIcon(icon, kind);
    // A kind of callout is titled with its kind's name, above its text.
    const title = control("div", "callout-title");
    const drawTitle = (k: Extract<typeof kind, { type: "callout" }>) => {
      const v = k.variant ? CALLOUT_VARIANTS.find((c) => c.variant === k.variant) : undefined;
      title.hidden = !v;
      title.textContent = v?.label ?? "";
    };
    drawTitle(kind);
    icon.addEventListener("mousedown", (e) => e.preventDefault());
    icon.addEventListener("click", () => {
      const k = attrsOf(node).kind;
      if (!view.editable || k.type !== "callout") return;
      void pickCalloutIcon(icon, k, (picked) => {
        const pos = getPos();
        const now = pos === undefined ? null : attrsOf(view.state.doc.nodeAt(pos)!).kind;
        if (pos === undefined || now?.type !== "callout") return;
        view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", withIcon(now, picked)));
      });
    });
    dom.append(icon, title, contentDOM);
    return {
      dom,
      contentDOM,
      update(next) {
        const k = attrsOf(next).kind;
        if (k.type !== "callout") return false;
        node = next;
        drawCalloutIcon(icon, k);
        drawTitle(k);
        setAttrs(next);
        return true;
      },
      stopEvent: (e) => icon.contains(e.target as globalThis.Node),
      ignoreMutation: (m) => icon.contains(m.target as globalThis.Node) || title.contains(m.target as globalThis.Node),
    };
  }

  // A column inside a column (only another app makes one): kept, as a thin rule.
  if (kind.type === "column") {
    dom.append(control("hr", "divider-rule"), contentDOM);
    contentDOM.classList.add("divider-text");
    return { dom, contentDOM, update: (next) => attrsOf(next).kind.type === "column" && (setAttrs(next), true) };
  }

  // Divider: a rule. Any text it holds (only possible through a concurrent edit) is kept but
  // not shown.
  dom.append(control("hr", "divider-rule"), contentDOM);
  contentDOM.classList.add("divider-text");
  return {
    dom,
    contentDOM,
    update(next) {
      if (attrsOf(next).kind.type !== "divider") return false;
      node = next;
      setAttrs(next);
      return true;
    },
  };
}

/** Letters, as a list nested one level shows its numbers: a … z, then aa, ab … */
function letters(n: number): string {
  let out = "";
  for (let k = n; k > 0; k = Math.floor((k - 1) / 26)) out = String.fromCharCode(97 + ((k - 1) % 26)) + out;
  return out;
}

/** Lowercase Roman numerals, as a list nested two levels shows its numbers. */
function roman(n: number): string {
  const parts: [number, string][] = [
    [1000, "m"], [900, "cm"], [500, "d"], [400, "cd"], [100, "c"], [90, "xc"],
    [50, "l"], [40, "xl"], [10, "x"], [9, "ix"], [5, "v"], [4, "iv"], [1, "i"],
  ];
  let out = "";
  let k = n;
  for (const [v, r] of parts) for (; k >= v; k -= v) out += r;
  return out;
}

/** The marker of the `n`th item of a numbered list at `indent`: 1, 2 …, then a, b …, then i, ii …, as in Notion. */
export function listMarker(n: number, indent: number): string {
  const style = indent % 3;
  return style === 0 ? String(n) : style === 1 ? letters(n) : roman(n);
}
