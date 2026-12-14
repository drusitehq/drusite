// SPDX-License-Identifier: AGPL-3.0-or-later

// Every block has a handle on its left, as in Notion and Flowplan: drag it to move the block (to a
// block's side to put the two in columns), click it for the block menu (turn it into something
// else, colour it, duplicate it, move it …), and `+` beside it adds a block below. Blocks can be
// selected several at once: a handle's click (⇧ to extend), Escape in a block, ⇧↑ ⇧↓, a rectangle
// dragged from the margin, or "Select several" on a touch screen. With blocks selected, the keys
// act on them: Delete, ⌘D, ⌘⇧↑ ⌘⇧↓, Tab, ⌘C, ⌘X, `/` for the menu, Escape to stop.

import type { Node } from "prosemirror-model";
import { type EditorState, Plugin, PluginKey, TextSelection, type Transaction } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView } from "prosemirror-view";
import { mount, unmount } from "svelte";

import type { BlockKind, Hue, TextDir } from "../core/types";
import { plural, t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import type { BlockMenuItem } from "../lib/page/block-menu";
import {
  type Unit,
  canIndent,
  copyUnits,
  cursorNear,
  deleteTicked,
  deleteUnits,
  duplicateUnits,
  headings,
  indentUnits,
  moveUnits,
  nodesOf,
  setTasks,
  siblingUnit,
  stepUnits,
  styleUnits,
  taskRun,
  turnUnitsInto,
  unitAt,
  unitsAt,
  unitsToEdge,
  withoutIds,
  TAKES_BLOCKS,
} from "./blockops";
import { CALLOUT_VARIANTS, pickCalloutIcon, withIcon } from "./callout-icon.svelte";
import { editCaption } from "./caption";
import { MAX_COLUMNS, addColumn, columnOf, equalWidths, reindent, unwrapColumns, wrapInColumns } from "./columns";
import { attrsOf } from "./convert";
import { editEquation } from "./formula";
import { TURN_INTO_PAGE } from "./pages";
import { queryHost } from "./query";
import { blockType, columnType, columnsType, tableType } from "./schema";
import { SLASH_ITEMS } from "./slash";

/** The blocks selected (where each starts), and the one a ⇧ extends from. */
interface Selected {
  starts: number[];
  anchor: number | null;
  /** "Select several" on a touch screen: a tap selects or unselects a block. */
  picking: boolean;
}

const NONE: Selected = { starts: [], anchor: null, picking: false };
export const blockSelectKey = new PluginKey<Selected>("block-select");

/** Transaction meta: the new block selection. */
const SET = "drusite-block-select";

/** What the handle needs of the page around it. */
export interface HandleHost {
  /** The open page's ID, once it has one (a draft's is made on its first change). */
  page: () => string | null;
}

/** The blocks selected, or none. */
export function selectedStarts(state: EditorState): number[] {
  return blockSelectKey.getState(state)?.starts ?? [];
}

/** Sets the block selection (and puts the cursor out of the way, at its first block). */
export function selectBlocks(view: EditorView, starts: number[], anchor: number | null = starts[0] ?? null, picking?: boolean): void {
  const state = view.state;
  const was = blockSelectKey.getState(state) ?? NONE;
  const sorted = [...new Set(starts)].sort((a, b) => a - b);
  const tr = state.tr.setMeta(SET, { starts: sorted, anchor, picking: picking ?? (sorted.length > 0 && was.picking) } satisfies Selected);
  const first = sorted[0];
  if (first !== undefined) {
    const sel = TextSelection.findFrom(state.doc.resolve(first), 1, true) ?? TextSelection.near(state.doc.resolve(first));
    tr.setSelection(sel);
  }
  view.dispatch(tr.setMeta("addToHistory", false));
}

/** Ends a block selection (and "Select several"). */
export function clearBlocks(view: EditorView): void {
  const s = blockSelectKey.getState(view.state);
  if (s && (s.starts.length || s.picking)) view.dispatch(view.state.tr.setMeta(SET, NONE).setMeta("addToHistory", false));
}

/** Whether `pos` starts a block that can be selected: a block, a table, or a row of columns. */
function selectable(doc: Node, pos: number): boolean {
  const n = doc.nodeAt(pos);
  return !!n && (n.type === blockType || n.type === tableType || n.type === columnsType);
}

/** The block the cursor is in, or the row of columns it's in when `row`. */
function cursorBlock(state: EditorState): number | null {
  const { $from } = state.selection;
  for (let d = $from.depth; d > 0; d--) {
    const t = $from.node(d).type;
    if (t === blockType || t === tableType) return $from.before(d);
  }
  return null;
}

/** Escape in a block: selects it. */
export function selectCursorBlock(state: EditorState, _dispatch?: (tr: Transaction) => void, view?: EditorView): boolean {
  // With text selected, Escape leaves the selection be (the toolbar's Escape comes back to it).
  if (!state.selection.empty) return false;
  const pos = cursorBlock(state);
  if (pos === null || !view) return false;
  selectBlocks(view, [pos]);
  return true;
}

// ---- Keys with blocks selected ----

const MAC = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
const MOD = MAC ? "⌘" : "Ctrl+";
const SHIFT = MAC ? "⇧" : "Shift+";

/** The keyboard shortcut that turns a block into each kind, where there is one. */
const KIND_KEYS: Record<string, string> = {
  paragraph: `${MAC ? "⌥⌘" : "Ctrl+Alt+"}0`,
  h1: `${MAC ? "⌥⌘" : "Ctrl+Alt+"}1`,
  h2: `${MAC ? "⌥⌘" : "Ctrl+Alt+"}2`,
  h3: `${MAC ? "⌥⌘" : "Ctrl+Alt+"}3`,
  bulleted: `${MOD}${SHIFT}8`,
  numbered: `${MOD}${SHIFT}7`,
  todo: `${MOD}${SHIFT}9`,
};

/** Runs `fn` on the selected blocks in one transaction, then selects `select(tr)` (the same, mapped, by default). */
function act(view: EditorView, fn: (tr: Transaction, units: Unit[]) => number[] | null | void): void {
  const starts = selectedStarts(view.state);
  const units = unitsAt(view.state.doc, starts);
  if (units.length === 0) return;
  const tr = view.state.tr;
  const since = tr.steps.length;
  const next = fn(tr, units);
  if (!tr.docChanged && next === undefined) return;
  const keep = next ?? starts.map((s) => tr.mapping.slice(since).map(s, 1)).filter((p) => selectable(tr.doc, p));
  tr.setMeta(SET, { starts: keep, anchor: keep[0] ?? null, picking: blockSelectKey.getState(view.state)?.picking ?? false } satisfies Selected);
  if (keep.length === 0) cursorNear(tr, units[0]!.pos, since);
  view.dispatch(tr.scrollIntoView());
}

/** The selected blocks' next or previous block, with ⇧ added to the selection. */
function stepSelection(view: EditorView, dir: -1 | 1, extend: boolean): void {
  const state = view.state;
  const s = blockSelectKey.getState(state)!;
  const units = unitsAt(state.doc, s.starts);
  const edge = dir < 0 ? units[0] : units[units.length - 1];
  if (!edge) return;
  const next = siblingUnit(state.doc, edge, dir);
  if (!next) return;
  if (!extend) return selectBlocks(view, [next.pos]);
  const anchor = s.anchor ?? edge.pos;
  // Extending toward the anchor takes the far end off; away from it adds the next one.
  const away = dir > 0 ? next.pos > anchor : next.pos < anchor;
  if (away) selectBlocks(view, [...s.starts, next.pos], anchor);
  else selectBlocks(view, s.starts.filter((p) => p !== edge.pos), anchor);
}

function keyWithSelection(view: EditorView, e: KeyboardEvent): boolean {
  const s = blockSelectKey.getState(view.state);
  if (!s || s.starts.length === 0) return false;
  const mod = MAC ? e.metaKey : e.ctrlKey;
  const k = e.key;
  if (k === "Escape") {
    clearBlocks(view);
    return true;
  }
  if (k === "ArrowUp" || k === "ArrowDown") {
    const dir = k === "ArrowUp" ? -1 : 1;
    if (mod && e.shiftKey) act(view, (tr, units) => stepUnits(tr, units, dir));
    else stepSelection(view, dir, e.shiftKey);
    return true;
  }
  if (!view.editable) {
    if (mod && k.toLowerCase() === "c") return false;
    return k !== "Tab";
  }
  if (k === "Backspace" || k === "Delete") {
    act(view, (tr, units) => {
      deleteUnits(tr, units);
      return [];
    });
    return true;
  }
  if (k === "Enter") {
    // Back to typing, at the end of the first block selected.
    const first = s.starts[0]!;
    const node = view.state.doc.nodeAt(first);
    const tr = view.state.tr.setMeta(SET, NONE);
    if (node?.isTextblock) tr.setSelection(TextSelection.create(tr.doc, first + 1 + node.content.size));
    view.dispatch(tr);
    return true;
  }
  if (k === "Tab") {
    act(view, (tr, units) => void indentUnits(tr, units, e.shiftKey ? -1 : 1));
    return true;
  }
  if (mod && k.toLowerCase() === "d") {
    act(view, (tr, units) => duplicateUnits(tr, units));
    return true;
  }
  if (mod && k.toLowerCase() === "a") {
    selectBlocks(view, topLevel(view.state.doc));
    return true;
  }
  if (mod && e.shiftKey && k.toLowerCase() === "l") {
    copyBlockLink(view, s.starts[0]!);
    return true;
  }
  // ⌘C and ⌘X go on to the copy and cut events (`handleDOMEvents`), which write the blocks.
  if (mod && (k.toLowerCase() === "c" || k.toLowerCase() === "x")) return false;
  if (k === "/") {
    openMenuFor(view, s.starts);
    return true;
  }
  // Nothing else types over selected blocks.
  return k.length === 1 && !mod;
}

function topLevel(doc: Node): number[] {
  const out: number[] = [];
  doc.forEach((_, pos) => out.push(pos));
  return out;
}

// ---- Block links ----

/** Copies a link to the block at `pos` (`drusite:page/<page>#<block>`). */
export function copyBlockLink(view: EditorView, pos: number): void {
  const node = view.state.doc.nodeAt(pos);
  const page = hosts.get(view)?.page();
  const id = node ? attrsOf(node.type === columnsType ? node.firstChild! : node).id : null;
  if (!page || !id || id.startsWith("tmp-")) {
    queryHost()?.error?.(new Error(t("The block isn't saved yet: try again in a moment.")));
    return;
  }
  void navigator.clipboard?.writeText(`drusite:page/${page}#${id}`).then(
    () => notice(t("Link to block copied")),
    (e: unknown) => queryHost()?.error?.(e),
  );
}

function notice(text: string): void {
  window.dispatchEvent(new CustomEvent("drusite:notice", { detail: text }));
}

// ---- The menu ----

let closeMenu: (() => void) | null = null;

/** The name of what the menu acts on: its kind, or how many blocks. */
function titleOf(units: readonly Unit[]): string {
  if (units.length > 1) return plural(units.length, "{n} block", "{n} blocks");
  const n = units[0]!.node;
  if (n.type === columnsType) return t("Columns");
  if (n.type === tableType) return t("Table");
  const kind = attrsOf(n).kind;
  if (kind.type === "todo") return t("Task list");
  if (kind.type === "equation") return t("Formula");
  if (kind.type === "attachment") return kind.mime.startsWith("image/") ? t("Image") : t("File");
  if (kind.type === "database") return t("Database");
  if (kind.type === "canvas") return t("Canvas");
  if (kind.type === "page") return t("Page");
  if (kind.type === "query") return t("Filter");
  if (kind.type === "divider") return t("Divider");
  const item = SLASH_ITEMS.find((i) => typeof i.kind === "object" && i.kind.type === kind.type && (kind.type !== "heading" || (i.kind as { level?: string }).level === kind.level));
  return item?.label ?? t("Text");
}

const HUES: { hue: Hue; label: () => string }[] = [
  { hue: "gray", label: () => t("Gray") },
  { hue: "brown", label: () => t("Brown") },
  { hue: "orange", label: () => t("Orange") },
  { hue: "yellow", label: () => t("Yellow") },
  { hue: "green", label: () => t("Green") },
  { hue: "blue", label: () => t("Blue") },
  { hue: "purple", label: () => t("Purple") },
  { hue: "pink", label: () => t("Pink") },
  { hue: "red", label: () => t("Red") },
];

/** The Colour submenu: the text's colour, then the background's. */
function colourItems(view: EditorView, units: Unit[]): BlockMenuItem[] {
  const first = units[0]!.node.type === columnsType ? units[0]!.node.firstChild! : units[0]!.node;
  const style = attrsOf(first).style ?? null;
  const set = (key: "color" | "background", value: Hue | null) => () => act(view, (tr, us) => void styleUnits(tr, us, key, value));
  return [
    { label: t("Default text"), swatch: { color: "var(--text)" }, checked: !style?.color, keywords: "colour color", run: set("color", null) },
    ...HUES.map(({ hue, label }) => ({ label: label(), swatch: { color: `var(--ink-${hue})` }, checked: style?.color === hue, keywords: "colour color text", run: set("color", hue) })),
    { label: t("Default background"), group: true, swatch: { background: "transparent" }, checked: !style?.background, keywords: "colour color background", run: set("background", null) },
    ...HUES.map(({ hue, label }) => ({
      label: t("{colour} background", { colour: label() }),
      swatch: { background: `var(--tag-${hue})` },
      checked: style?.background === hue,
      keywords: "colour color background highlight",
      run: set("background", hue),
    })),
  ];
}

function directionItems(view: EditorView, units: Unit[]): BlockMenuItem[] {
  const first = units[0]!.node.type === columnsType ? units[0]!.node.firstChild! : units[0]!.node;
  const dir = attrsOf(first).style?.dir ?? null;
  const set = (value: TextDir | null) => () => act(view, (tr, us) => void styleUnits(tr, us, "dir", value));
  return [
    { label: t("Automatic"), icon: "pilcrow", checked: dir === null, run: set(null) },
    { label: t("Left to right"), icon: "pilcrow-right", checked: dir === "ltr", run: set("ltr") },
    { label: t("Right to left"), icon: "pilcrow-left", checked: dir === "rtl", run: set("rtl") },
  ];
}

/** Turn into: the kinds of block with text, a formula, columns and a page. */
function turnIntoItems(view: EditorView, units: Unit[]): BlockMenuItem[] {
  const textual = units.every((u) => u.node.type === blockType);
  const current = units.length === 1 && units[0]!.node.type === blockType ? attrsOf(units[0]!.node).kind : null;
  // A kind of callout is chosen in the callout's own menu.
  const kinds = SLASH_ITEMS.filter((i): i is (typeof SLASH_ITEMS)[number] & { kind: BlockKind } => typeof i.kind === "object" && !(i.kind.type === "callout" && i.kind.variant));
  const items: BlockMenuItem[] = kinds.map((i) => ({
    label: i.label,
    icon: i.icon,
    hint: KIND_KEYS[i.kind.type === "heading" ? i.kind.level : i.kind.type],
    disabled: !textual,
    checked: !!current && sameKind(current, i.kind),
    run: () => {
      act(view, (tr, us) => void turnUnitsInto(tr, us, i.kind));
      if (i.kind.type === "equation" && units.length === 1) {
        const pos = units[0]!.pos;
        requestAnimationFrame(() => editEquation(view, pos));
      }
    },
  }));
  const inPage = units.every((u) => u.holderPos < 0) && units.every((u) => u.node.type !== columnsType);
  items.push(
    { label: t("Page"), icon: "file-text", group: true, disabled: units.length !== 1 || !textual, run: () => turnIntoPage(view, units[0]!) },
    { label: t("2 columns"), icon: "columns-2", disabled: !inPage, run: () => intoColumns(view, units, 2) },
    { label: t("3 columns"), icon: "columns-3", disabled: !inPage, run: () => intoColumns(view, units, 3) },
  );
  return items;
}

function sameKind(a: BlockKind, b: BlockKind): boolean {
  if (a.type !== b.type) return false;
  if (a.type === "heading" && b.type === "heading") return a.level === b.level;
  if (a.type === "callout" && b.type === "callout") return (a.variant ?? null) === (b.variant ?? null);
  return true;
}

function turnIntoPage(view: EditorView, u: Unit): void {
  const tr = view.state.tr.setMeta(SET, NONE);
  tr.setSelection(TextSelection.create(tr.doc, u.pos + 1 + u.node.content.size));
  view.dispatch(tr.setMeta(TURN_INTO_PAGE, true));
}

/** The selected blocks into a row of `count` columns, all in the first. */
function intoColumns(view: EditorView, units: Unit[], count: number): void {
  const tr = view.state.tr.setMeta(SET, NONE);
  const from = units[0]!.pos;
  const to = units[units.length - 1]!.end;
  if (!wrapInColumns(tr, from, to, count)) return;
  tr.setSelection(TextSelection.near(tr.doc.resolve(from + 3)));
  view.dispatch(tr.scrollIntoView());
  view.focus();
}

/** Each selected block side by side, in a column of its own. */
function sideBySide(view: EditorView, units: Unit[]): void {
  const doc = view.state.doc;
  const groups = units.map((u) => nodesOf(doc, u));
  const indent = attrsOf(units[0]!.node).indent;
  const row = columnsType.create({ indent }, groups.map((g) => columnOf(reindent(g, -attrsOf(g[0]!).indent))));
  const tr = view.state.tr.setMeta(SET, NONE);
  deleteUnits(tr, units.slice(1));
  tr.replaceWith(units[0]!.pos, units[0]!.end, row);
  view.dispatch(tr.scrollIntoView());
}

function moveItems(view: EditorView, units: Unit[]): BlockMenuItem[] {
  const first = units[0]!;
  const last = units[units.length - 1]!;
  const sameHolder = units.every((u) => u.holderPos === first.holderPos);
  const up = sameHolder && !!siblingUnit(view.state.doc, first, -1);
  const down = sameHolder && !!siblingUnit(view.state.doc, last, 1);
  const items: BlockMenuItem[] = [
    { label: t("Up"), icon: "arrow-up", hint: `${MOD}${SHIFT}↑`, disabled: !up, run: () => act(view, (tr, us) => stepUnits(tr, us, -1)) },
    { label: t("Down"), icon: "arrow-down", hint: `${MOD}${SHIFT}↓`, disabled: !down, run: () => act(view, (tr, us) => stepUnits(tr, us, 1)) },
    { label: t("To the top"), icon: "chevrons-up", disabled: !up, run: () => act(view, (tr, us) => unitsToEdge(tr, us, -1)) },
    { label: t("To the end"), icon: "chevrons-down", disabled: !down, run: () => act(view, (tr, us) => unitsToEdge(tr, us, 1)) },
  ];
  const heads = headings(view.state).filter((h) => !units.some((u) => h.pos >= u.pos && h.pos < u.end));
  for (const [i, h] of heads.entries()) {
    items.push({
      label: t("Below “{heading}”", { heading: h.text.length > 40 ? `${h.text.slice(0, 40)}…` : h.text }),
      icon: "heading",
      group: i === 0,
      keywords: "heading section",
      run: () =>
        act(view, (tr, us) => {
          const node = tr.doc.nodeAt(h.pos)!;
          return moveUnits(tr, us, h.pos + node.nodeSize, 0);
        }),
    });
  }
  return items;
}

/** The menu's actions for the selected blocks, by what they are. */
export function menuItems(view: EditorView, units: Unit[]): BlockMenuItem[] {
  const one = units.length === 1 ? units[0]! : null;
  const node = one?.node;
  const kind = node && node.type === blockType ? attrsOf(node).kind : null;
  const items: BlockMenuItem[] = [{ label: t("Turn into"), icon: "refresh-cw", items: turnIntoItems(view, units) }];

  // What only some blocks have.
  if (kind?.type === "todo" && one) {
    const run = taskRun(view.state.doc, one.pos);
    const ticked = run.filter((p) => (attrsOf(view.state.doc.nodeAt(p)!).kind as { checked?: boolean }).checked).length;
    items.push(
      { label: t("Mark all as open"), icon: "square", disabled: ticked === 0, run: () => act(view, (tr) => void setTasks(tr, run, false)) },
      { label: t("Check all"), icon: "square-check", disabled: ticked === run.length, run: () => act(view, (tr) => void setTasks(tr, run, true)) },
      {
        label: t("Delete checked items"),
        icon: "list-x",
        danger: true,
        disabled: ticked === 0,
        run: () =>
          act(view, (tr) => {
            deleteTicked(tr, run);
            return [];
          }),
      },
    );
  }
  if (kind?.type === "callout" && one) {
    items.push(
      {
        label: t("Callout type"),
        icon: "info",
        items: [
          { label: t("Plain"), icon: "message-square-text", checked: !kind.variant, run: () => setCallout(view, one.pos, (k) => ({ ...k, variant: null })) },
          ...CALLOUT_VARIANTS.map((v) => ({
            label: v.label,
            icon: v.icon,
            checked: kind.variant === v.variant,
            run: () => setCallout(view, one.pos, (k) => ({ ...k, variant: v.variant, ...(k.variant ? {} : { icon: "" }) })),
          })),
        ],
      },
      {
        label: t("Symbol"),
        icon: "smile-plus",
        items: [
          { label: t("Choose emoji or character…"), icon: "smile-plus", run: () => pickSymbol(view, one.pos) },
          { label: t("Remove symbol"), icon: "x", disabled: !kind.variant || (!kind.icon && !kind.image), run: () => setCallout(view, one.pos, (k) => withIcon(k, null)) },
        ],
      },
    );
  }
  if (kind?.type === "equation" && one) items.push({ label: t("Edit formula"), icon: "sigma", run: () => editEquation(view, one.pos) });
  // Links to pages: in the text (a mention) or as cards (a line of their own, with the page's icon).
  const mentions: string[] = [];
  node?.forEach((n) => {
    if (n.type.name === "mention") mentions.push(String(n.attrs.page));
  });
  if (one && (mentions.length || kind?.type === "page")) {
    const card = kind?.type === "page";
    items.push({
      label: mentions.length > 1 ? t("Show page links") : t("Show page link"),
      icon: "file-text",
      items: [
        { label: t("In the text"), icon: "at-sign", checked: !card, run: () => card && pageLinkToChip(view, one.pos) },
        { label: t("As a card"), icon: "file-text", checked: card, run: () => !card && pageLinksToCards(view, one.pos) },
      ],
    });
  }
  if (node?.type === columnsType && one) {
    items.push(
      { label: t("Equal widths"), icon: "columns-2", run: () => equalWidths(view, one.pos) },
      {
        label: t("Add a column"),
        icon: "plus",
        disabled: node.childCount >= MAX_COLUMNS,
        run: () => {
          const tr = view.state.tr.setMeta(SET, NONE);
          const at = addColumn(tr, one.pos);
          if (at !== null) tr.setSelection(TextSelection.create(tr.doc, at + 2));
          view.dispatch(tr);
          view.focus();
        },
      },
      {
        label: t("Unstack columns"),
        icon: "list",
        keywords: "unwrap remove columns",
        run: () => {
          const tr = view.state.tr.setMeta(SET, NONE);
          unwrapColumns(tr, one.pos);
          view.dispatch(tr);
        },
      },
    );
  }
  // A table is a node of its own, its kind in its attrs as a block's is.
  const captioned = node && (node.type === blockType || node.type === tableType) ? attrsOf(node).kind : null;
  if ((captioned?.type === "code" || captioned?.type === "table") && one) {
    items.push({
      label: captioned.caption ? t("Edit caption") : t("Add caption"),
      icon: "type",
      keywords: "caption title label",
      run: () => editCaption(view, one.pos),
    });
  }
    if (kind?.type === "attachment" && one) {
    items.push({
      label: kind.mime.startsWith("image/") ? t("Add caption") : t("Edit caption"),
      icon: "type",
      run: () => {
        const tr = view.state.tr.setMeta(SET, NONE);
        tr.setSelection(TextSelection.create(tr.doc, one.pos + 1 + one.node.content.size));
        view.dispatch(tr);
        view.focus();
      },
    });
  }
  if (units.length > 1 && units.length <= MAX_COLUMNS && units.every((u) => u.holderPos < 0 && u.node.type !== columnsType)) {
    items.push({ label: t("Side by side"), icon: "columns-3", keywords: "columns", run: () => sideBySide(view, units) });
  }

  // Colour and direction, for what has text.
  if (!kind || !["divider", "database", "canvas", "query", "meetingSection"].includes(kind.type)) {
    items.push({ label: t("Colour"), icon: "palette", keywords: "color", items: colourItems(view, units) });
    items.push({ label: t("Text direction"), icon: "pilcrow-right", keywords: "rtl ltr", items: directionItems(view, units) });
  }
  items.push(
    { label: t("Indent"), icon: "list-indent-increase", hint: "Tab", disabled: !canIndent(units, 1), run: () => act(view, (tr, us) => void indentUnits(tr, us, 1)) },
    { label: t("Outdent"), icon: "list-indent-decrease", hint: `${SHIFT}Tab`, disabled: !canIndent(units, -1), run: () => act(view, (tr, us) => void indentUnits(tr, us, -1)) },
    { label: t("Copy"), icon: "copy", hint: `${MOD}C`, group: true, run: () => copyUnits(view, unitsAt(view.state.doc, selectedStarts(view.state))) },
    {
      label: t("Cut"),
      icon: "scissors",
      hint: `${MOD}X`,
      disabled: !view.editable,
      run: () => {
        copyUnits(view, unitsAt(view.state.doc, selectedStarts(view.state)));
        act(view, (tr, us) => {
          deleteUnits(tr, us);
          return [];
        });
      },
    },
    { label: t("Duplicate"), icon: "files", hint: `${MOD}D`, run: () => act(view, (tr, us) => duplicateUnits(tr, us)) },
    { label: t("Move"), icon: "move-vertical", items: moveItems(view, units) },
    { label: t("Add block below"), icon: "between-horizontal-start", run: () => addBlock(view, units[units.length - 1]!, 1) },
    { label: t("Add block above"), icon: "between-horizontal-end", run: () => addBlock(view, units[0]!, -1) },
    { label: t("Copy link to block"), icon: "link-2", hint: `${MOD}${SHIFT}L`, group: true, disabled: units.length !== 1, run: () => copyBlockLink(view, units[0]!.pos) },
    {
      label: t("Select several"),
      icon: "circle-check-big",
      run: () => selectBlocks(view, units.map((u) => u.pos), units[0]!.pos, true),
    },
    {
      label: t("Delete"),
      icon: "trash-2",
      danger: true,
      hint: MAC ? "⌫" : "Del",
      run: () =>
        act(view, (tr, us) => {
          deleteUnits(tr, us);
          return [];
        }),
    },
  );
  if (!view.editable) return items.filter((i) => i.label === t("Copy") || i.label === t("Copy link to block"));
  return items;
}

/** A block's mentions as cards: lines linking to each page, after it (in its place if it held nothing else). */
function pageLinksToCards(view: EditorView, pos: number): void {
  const node = view.state.doc.nodeAt(pos);
  if (!node) return;
  const pages: string[] = [];
  const at: number[] = [];
  node.forEach((n, offset) => {
    if (n.type.name === "mention") {
      pages.push(String(n.attrs.page));
      at.push(pos + 1 + offset);
    }
  });
  if (!pages.length) return;
  const tr = view.state.tr.setMeta(SET, NONE);
  for (const p of at.reverse()) tr.delete(p, p + 1);
  const left = tr.doc.nodeAt(pos)!;
  const indent = attrsOf(left).indent;
  const cards = pages.map((page) => blockType.create({ id: null, kind: { type: "page", page }, indent }));
  if (left.textContent.trim() === "") tr.replaceWith(pos, pos + left.nodeSize, cards);
  else tr.insert(pos + left.nodeSize, cards);
  view.dispatch(tr.scrollIntoView());
}

/** A line linking to a page, as a mention of it in a line of text. */
function pageLinkToChip(view: EditorView, pos: number): void {
  const node = view.state.doc.nodeAt(pos);
  const k = node ? attrsOf(node).kind : null;
  if (!node || k?.type !== "page") return;
  const mention = view.state.schema.nodes.mention!.create({ page: k.page });
  const tr = view.state.tr.setMeta(SET, NONE);
  tr.replaceWith(pos, pos + node.nodeSize, blockType.create({ id: attrsOf(node).id, kind: { type: "paragraph" }, indent: attrsOf(node).indent }, mention));
  view.dispatch(tr.scrollIntoView());
}

type Callout = Extract<BlockKind, { type: "callout" }>;

function setCallout(view: EditorView, pos: number, change: (k: Callout) => Callout): void {
  const node = view.state.doc.nodeAt(pos);
  const k = node ? attrsOf(node).kind : null;
  if (!k || k.type !== "callout") return;
  const next = change(k);
  if (!next.variant) delete next.variant;
  // A plain callout shows its emoji: one that had a kind's symbol gets the default back.
  if (!next.variant && !next.icon && !next.image) next.icon = "💡";
  view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", next));
}

function pickSymbol(view: EditorView, pos: number): void {
  const dom = view.nodeDOM(pos) as HTMLElement | null;
  const icon = dom?.querySelector<HTMLElement>(".callout-icon");
  const node = view.state.doc.nodeAt(pos);
  const k = node ? attrsOf(node).kind : null;
  if (!icon || !k || k.type !== "callout") return;
  void pickCalloutIcon(icon, k, (picked) => setCallout(view, pos, (now) => withIcon(now, picked)));
}

/** A new empty line below (or above) a block, with the cursor in it and the slash menu open. */
function addBlock(view: EditorView, u: Unit, dir: -1 | 1): void {
  const indent = u.node.type === columnsType ? Number(u.node.attrs.indent) || 0 : attrsOf(u.node).indent;
  const at = dir > 0 ? u.end : u.pos;
  const tr = view.state.tr.setMeta(SET, NONE);
  tr.insert(at, blockType.create({ id: null, kind: { type: "paragraph" }, indent }, view.state.schema.text("/")));
  tr.setSelection(TextSelection.create(tr.doc, at + 2));
  view.dispatch(tr.scrollIntoView());
  view.focus();
}

/** Opens the block menu for the blocks starting at `starts`, by `anchor` (their handle). */
export function openMenuFor(view: EditorView, starts: number[], anchor?: HTMLElement, focus = true, side: "left" | "below" = "left"): void {
  const units = unitsAt(view.state.doc, starts);
  if (units.length === 0) return;
  closeMenu?.();
  const at = anchor ?? (view.nodeDOM(units[0]!.pos) as HTMLElement | null);
  if (!at) return;
  void import("../lib/page/BlockMenu.svelte").then(({ default: BlockMenu }) => {
    const target = document.createElement("div");
    document.body.append(target);
    let done = false;
    const close = () => {
      if (done) return;
      done = true;
      if (closeMenu === close) closeMenu = null;
      void unmount(app);
      target.remove();
      hosts.get(view)?.menuClosed();
    };
    const app = mount(BlockMenu, {
      target,
      props: { anchor: at, title: titleOf(units), items: menuItems(view, units), onclose: close, focus, side },
    });
    closeMenu = close;
    hosts.get(view)?.menuOpened();
  });
}

// ---- The handle ----

/** The handle's views, by editor: for the menu to keep the handle shown while it's open. */
const hosts = new WeakMap<EditorView, HandleView>();

/** How far a block must be from the screen's left edge for a finger's handle to sit beside it. */
const TOUCH_ROOM = 36;

/** Opens the block menu for the block the cursor is in (the phone's keyboard bar has it). */
export function openCursorMenu(view: EditorView, anchor: HTMLElement): void {
  const pos = cursorBlock(view.state);
  if (pos === null) return;
  selectBlocks(view, [pos]);
  openMenuFor(view, [pos], anchor, false);
}

/** Whether this device is used with a finger (no hover). */
const coarse = (): boolean => window.matchMedia?.("(hover: none), (pointer: coarse)").matches ?? false;

class HandleView {
  readonly dom: HTMLElement;
  private readonly add: HTMLButtonElement;
  private readonly grip: HTMLButtonElement;
  private readonly line: HTMLElement;
  private readonly band: HTMLElement;
  private readonly bar: HTMLElement;
  /** The block the handle is for: where it starts. */
  private target: number | null = null;
  private menuOpen = false;
  private hidden = true;
  private frame = 0;
  private dragging: Drag | null = null;

  constructor(
    private readonly view: EditorView,
    private readonly host: HandleHost,
  ) {
    hosts.set(view, this);
    this.dom = document.createElement("div");
    this.dom.className = "block-handle";
    this.dom.hidden = true;
    this.add = document.createElement("button");
    this.add.type = "button";
    this.add.className = "block-handle-add";
    this.add.innerHTML = iconSvg("plus", 16);
    this.add.setAttribute("aria-label", t("Add a block below"));
    this.add.title = `${t("Click to add a block below")}\n${t("{key}-click to add one above", { key: MAC ? "⌥" : "Alt" })}`;
    this.grip = document.createElement("button");
    this.grip.type = "button";
    this.grip.className = "block-handle-grip";
    this.grip.innerHTML = iconSvg("grip-vertical", 16);
    this.grip.setAttribute("aria-label", t("Block menu"));
    this.grip.setAttribute("aria-haspopup", "menu");
    this.grip.title = t("Drag to move · Click to open menu");
    this.dom.append(this.add, this.grip);
    this.line = document.createElement("div");
    this.line.className = "block-drop-line";
    this.line.hidden = true;
    this.band = document.createElement("div");
    this.band.className = "block-select-band";
    this.band.hidden = true;
    this.bar = document.createElement("div");
    this.bar.className = "block-pick-bar";
    this.bar.hidden = true;
    const parent = view.dom.parentElement;
    parent?.append(this.dom, this.line);
    document.body.append(this.band, this.bar);

    this.add.addEventListener("mousedown", (e) => e.preventDefault());
    this.add.addEventListener("click", (e) => this.target !== null && this.addAt(this.target, e.altKey ? -1 : 1));
    this.grip.addEventListener("pointerdown", this.onGripDown);
    this.grip.addEventListener("keydown", (e) => {
      if ((e.key === "Enter" || e.key === " ") && this.target !== null) {
        e.preventDefault();
        this.openMenu(this.target, true, e.shiftKey);
      }
    });
    document.addEventListener("pointermove", this.onMove, { passive: true });
    view.dom.addEventListener("keydown", this.onKey);
    parent?.addEventListener("pointerdown", this.onBandDown);
    window.addEventListener("scroll", this.onScroll, true);
  }

  /** The open page's ID, once it has one. */
  page(): string | null {
    return this.host.page();
  }

  menuOpened() {
    this.menuOpen = true;
    this.dom.classList.add("menu-open");
  }

  menuClosed() {
    this.menuOpen = false;
    this.dom.classList.remove("menu-open");
    if (!blockSelectKey.getState(this.view.state)?.picking && document.activeElement === document.body) this.view.focus();
  }

  update(view: EditorView) {
    const s = blockSelectKey.getState(view.state) ?? NONE;
    this.drawBar(s);
    if (!view.editable && !s.starts.length) {
      this.hide();
      return;
    }
    // On a touch screen the handle is the cursor's block's.
    if (coarse() && !this.menuOpen) {
      const pos = view.hasFocus() ? cursorBlock(view.state) : null;
      // Only where the margin has room for it (a tablet's): a phone's has the block menu in the
      // bar above the keyboard instead (lib/PhoneToolbar.svelte). A table has handles of its own.
      const el = pos === null ? null : (view.nodeDOM(pos) as HTMLElement | null);
      const room = !!el && el.getBoundingClientRect().left >= TOUCH_ROOM;
      this.show(pos !== null && room && view.state.doc.nodeAt(pos)?.type !== tableType ? pos : null);
      return;
    }
    if (this.target !== null && !selectable(view.state.doc, this.target)) this.hide();
    else if (this.target !== null && !this.hidden) this.place();
  }

  private readonly onKey = () => {
    // Out of the way while typing; the pointer brings it back.
    if (!this.menuOpen && !coarse()) this.hide();
  };

  private readonly onScroll = () => {
    if (!this.hidden) this.place();
  };

  private readonly onMove = (e: PointerEvent) => {
    if (e.pointerType === "touch" || this.dragging || this.menuOpen || coarse()) return;
    cancelAnimationFrame(this.frame);
    const { clientX: x, clientY: y } = e;
    this.frame = requestAnimationFrame(() => this.hover(x, y));
  };

  /** The block under the pointer gets the handle. */
  private hover(x: number, y: number) {
    const view = this.view;
    if (!view.editable || view.isDestroyed) return this.hide();
    if (this.dom.contains(document.elementFromPoint(x, y))) return;
    const found = blockAtPoint(view, x, y, this.target);
    if (found === null) {
      // Off to the side of the page, the handle stays for the block it's beside.
      const r = view.dom.getBoundingClientRect();
      if (x < r.left - 90 || x > r.right + 40 || y < r.top - 20 || y > r.bottom + 20) this.hide();
      return;
    }
    this.show(found);
  }

  private show(pos: number | null) {
    if (pos === null || !selectable(this.view.state.doc, pos)) return this.hide();
    this.target = pos;
    this.hidden = false;
    this.dom.hidden = false;
    this.dom.classList.toggle("touch", coarse());
    this.place();
  }

  private hide() {
    if (this.menuOpen) return;
    this.hidden = true;
    this.dom.hidden = true;
  }

  /** Puts the handle beside its block's first line. */
  private place() {
    const el = this.target === null ? null : (this.view.nodeDOM(this.target) as HTMLElement | null);
    const parent = this.view.dom.parentElement;
    if (!el || !parent) return;
    const r = el.getBoundingClientRect();
    const p = parent.getBoundingClientRect();
    const node = this.view.state.doc.nodeAt(this.target!);
    const style = getComputedStyle(el);
    const line = parseFloat(style.lineHeight) || parseFloat(style.fontSize) * 1.6 || 24;
    const boxed = !!node && (node.type !== blockType || ["callout", "code", "attachment", "database", "canvas", "equation", "query"].includes(attrsOf(node).kind.type));
    const pad = boxed ? 4 : parseFloat(style.paddingTop) || 0;
    const h = this.dom.offsetHeight || 24;
    const top = r.top - p.top + pad + (boxed ? 0 : Math.max(0, (line - h) / 2));
    const indent = parseFloat(style.marginLeft) || 0;
    // In the margin, never off the screen (a phone's margin is narrow: the grip fits it).
    // A table's rows have handles of their own just left of it: the block's goes beyond them.
    const clear = node?.type === tableType ? 26 : 0;
    const left = Math.max(1 - p.left, r.left - p.left - this.dom.offsetWidth - 2 - clear + (node?.type === columnsType ? indent : 0));
    this.dom.style.transform = `translate(${Math.round(left)}px, ${Math.round(top)}px)`;
  }

  private addAt(pos: number, dir: -1 | 1) {
    const u = unitAt(this.view.state.doc, pos);
    if (u) addBlock(this.view, u, dir);
  }

  private openMenu(pos: number, focus: boolean, extend: boolean) {
    const view = this.view;
    const s = blockSelectKey.getState(view.state) ?? NONE;
    let starts = s.starts.includes(pos) ? s.starts : [pos];
    if (extend && s.anchor !== null) starts = rangeBetween(view.state.doc, s.anchor, pos) ?? starts;
    selectBlocks(view, starts, extend ? s.anchor : pos);
    openMenuFor(view, starts, this.grip, focus);
  }

  private readonly onGripDown = (e: PointerEvent) => {
    if (this.target === null || e.button !== 0) return;
    e.preventDefault();
    const start = { x: e.clientX, y: e.clientY };
    const pos = this.target;
    const touch = e.pointerType === "touch";
    const grip = this.grip;
    grip.setPointerCapture(e.pointerId);
    let drag: Drag | null = null;
    const move = (ev: PointerEvent) => {
      if (!drag && Math.hypot(ev.clientX - start.x, ev.clientY - start.y) > (touch ? 10 : 4) && this.view.editable) {
        const s = blockSelectKey.getState(this.view.state) ?? NONE;
        const starts = s.starts.includes(pos) ? s.starts : [pos];
        drag = new Drag(this.view, unitsAt(this.view.state.doc, starts), this.line, ev);
        this.dragging = drag;
        this.dom.classList.add("dragging");
      }
      drag?.move(ev);
    };
    const up = (ev: PointerEvent) => {
      grip.removeEventListener("pointermove", move);
      grip.removeEventListener("pointerup", up);
      grip.removeEventListener("pointercancel", up);
      this.dom.classList.remove("dragging");
      if (drag) {
        drag.drop(ev.type === "pointerup", ev.altKey);
        this.dragging = null;
        this.hide();
        return;
      }
      if (ev.type === "pointerup") this.openMenu(pos, !touch, ev.shiftKey);
    };
    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", up);
    grip.addEventListener("pointercancel", up);
  };

  /** A rectangle dragged from the page's margin (or below its text) selects the blocks it touches. */
  private readonly onBandDown = (e: PointerEvent) => {
    const view = this.view;
    if (e.button !== 0 || e.pointerType === "touch" || this.dom.contains(e.target as globalThis.Node)) return;
    if (blockSelectKey.getState(view.state)?.picking) return;
    const target = e.target as HTMLElement;
    // In the text, a press places the cursor or selects text, as ever.
    const inText = view.dom.contains(target) && target !== view.dom && !target.matches(".columns, .column, .column-content");
    if (inText) {
      clearBlocks(view);
      return;
    }
    const start = { x: e.clientX, y: e.clientY };
    let active = false;
    const move = (ev: PointerEvent) => {
      if (!active && Math.hypot(ev.clientX - start.x, ev.clientY - start.y) < 6) return;
      if (!active) {
        active = true;
        this.band.hidden = false;
        window.getSelection()?.removeAllRanges();
      }
      ev.preventDefault();
      const r = new DOMRect(Math.min(start.x, ev.clientX), Math.min(start.y, ev.clientY), Math.abs(ev.clientX - start.x), Math.abs(ev.clientY - start.y));
      Object.assign(this.band.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
      const hits = blocksIn(view, r);
      if (hits.join() !== selectedStarts(view.state).join()) selectBlocks(view, hits);
    };
    const up = () => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      this.band.hidden = true;
      if (!active) clearBlocks(view);
      else view.focus();
    };
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
  };

  /** "Select several" on a touch screen: a bar at the foot with what's selected and what to do. */
  private drawBar(s: Selected) {
    if (!s.picking) {
      this.bar.hidden = true;
      return;
    }
    this.bar.hidden = false;
    this.bar.replaceChildren();
    const count = document.createElement("span");
    count.className = "block-pick-count";
    count.textContent = t("{n} selected", { n: s.starts.length });
    const actions = document.createElement("button");
    actions.type = "button";
    actions.className = "btn";
    actions.textContent = t("Actions");
    actions.disabled = s.starts.length === 0;
    // Over the bar, not beside it on its left, over its count.
    actions.addEventListener("click", () => openMenuFor(this.view, selectedStarts(this.view.state), actions, false, "below"));
    const done = document.createElement("button");
    done.type = "button";
    done.className = "btn primary";
    done.textContent = t("Done");
    done.addEventListener("click", () => clearBlocks(this.view));
    this.bar.append(count, actions, done);
  }

  destroy() {
    cancelAnimationFrame(this.frame);
    closeMenu?.();
    document.removeEventListener("pointermove", this.onMove);
    window.removeEventListener("scroll", this.onScroll, true);
    this.view.dom.removeEventListener("keydown", this.onKey);
    this.view.dom.parentElement?.removeEventListener("pointerdown", this.onBandDown);
    this.dom.remove();
    this.line.remove();
    this.band.remove();
    this.bar.remove();
  }
}

/** The blocks between two (in the same holder, both included). */
function rangeBetween(doc: Node, a: number, b: number): number[] | null {
  const $a = doc.resolve(a);
  const $b = doc.resolve(b);
  if ($a.parent !== $b.parent) return null;
  const [lo, hi] = a < b ? [a, b] : [b, a];
  const out: number[] = [];
  const holderStart = $a.depth === 0 ? 0 : $a.start();
  let p = holderStart;
  $a.parent.forEach((n) => {
    if (p >= lo && p <= hi) out.push(p);
    p += n.nodeSize;
  });
  return out;
}

/** The top of the selectable block a DOM element is in (a block in a column, else a top-level one). */
function startOf(view: EditorView, el: Element | null): number | null {
  for (let e: Element | null = el; e && e !== view.dom; e = e.parentElement) {
    const isBlock = e.classList.contains("block") || e.classList.contains("columns");
    if (!isBlock || !(e.parentElement === view.dom || e.parentElement?.classList.contains("column-content"))) continue;
    try {
      const pos = view.posAtDOM(e, 0) - 1;
      if (pos >= 0 && view.nodeDOM(pos) === e) return pos;
    } catch {
      return null;
    }
  }
  return null;
}

/** The block the handle is for at (x, y): in a column, its block; beside the page, the block level with y. */
function blockAtPoint(view: EditorView, x: number, y: number, current: number | null): number | null {
  const r = view.dom.getBoundingClientRect();
  if (y < r.top || y > r.bottom) return null;
  if (x < r.left || x > r.right) {
    // In the margin: the block level with y keeps (or gets) the handle.
    if (current !== null) {
      const el = view.nodeDOM(current) as HTMLElement | null;
      const b = el?.getBoundingClientRect();
      if (b && y >= b.top && y <= b.bottom) return current;
    }
    if (x < r.left - 90 || x > r.right + 40) return null;
    x = Math.max(r.left + 2, Math.min(x, r.right - 2));
  }
  const el = document.elementFromPoint(x, y);
  if (!el || !view.dom.contains(el)) {
    // Between blocks (their margins): the nearest one above or below.
    return nearestTop(view, y);
  }
  // Over a row of columns but no block in it (its gap, below a short column): the row.
  if (el.matches(".columns, .column, .column-content, .column-resize")) {
    const row = el.closest(".columns");
    const col = el.closest(".column");
    if (col && el !== col.querySelector(".column-resize")) {
      const kids = [...col.querySelectorAll(":scope > .column-content > *")] as HTMLElement[];
      const near = kids.find((k) => {
        const b = k.getBoundingClientRect();
        return y >= b.top - 2 && y <= b.bottom + 2;
      });
      if (near) return startOf(view, near);
    }
    return row ? startOf(view, row) : null;
  }
  return startOf(view, el);
}

/** The top-level block nearest to `y`. */
function nearestTop(view: EditorView, y: number): number | null {
  let best: number | null = null;
  let dist = Infinity;
  view.state.doc.forEach((_, pos) => {
    const el = view.nodeDOM(pos) as HTMLElement | null;
    const b = el?.getBoundingClientRect();
    if (!b) return;
    const d = y < b.top ? b.top - y : y > b.bottom ? y - b.bottom : 0;
    if (d < dist) {
      dist = d;
      best = pos;
    }
  });
  return dist < 24 ? best : null;
}

/** The blocks a rectangle touches: blocks in columns one by one, rows of columns never whole. */
function blocksIn(view: EditorView, rect: DOMRect): number[] {
  const out: number[] = [];
  const hit = (el: HTMLElement) => {
    const b = el.getBoundingClientRect();
    return b.bottom >= rect.top && b.top <= rect.bottom && b.right >= rect.left && b.left <= rect.right;
  };
  view.state.doc.forEach((node, pos) => {
    if (node.type !== columnsType) {
      const el = view.nodeDOM(pos) as HTMLElement | null;
      if (el && hit(el)) out.push(pos);
      return;
    }
    node.forEach((column, offset) => {
      const at = pos + 1 + offset;
      column.forEach((child, o) => {
        const el = view.nodeDOM(at + 1 + o) as HTMLElement | null;
        if (el && hit(el)) out.push(at + 1 + o);
      });
    });
  });
  return out;
}

// ---- Dragging ----

interface Drop {
  /** Between blocks: where, and at what indent. */
  at?: number;
  indent?: number;
  /** Beside a block: into columns with it, on its left or right. */
  beside?: { pos: number; side: "left" | "right" };
}

/** A drag of blocks by a handle: a ghost under the pointer, and a line where they'd land. */
class Drag {
  private readonly ghost: HTMLElement;
  private where: Drop | null = null;
  private scroll = 0;
  private lastY = 0;

  constructor(
    private readonly view: EditorView,
    private readonly units: Unit[],
    private readonly line: HTMLElement,
    e: PointerEvent,
  ) {
    this.ghost = document.createElement("div");
    this.ghost.className = "block-drag-ghost";
    for (const u of units.slice(0, 3)) {
      const el = view.nodeDOM(u.pos) as HTMLElement | null;
      if (el) this.ghost.append(el.cloneNode(true));
    }
    document.body.append(this.ghost);
    view.dom.classList.add("dragging-blocks");
    for (const u of units) (view.nodeDOM(u.pos) as HTMLElement | null)?.classList.add("being-dragged");
    this.move(e);
  }

  move(e: PointerEvent) {
    this.ghost.style.transform = `translate(${e.clientX + 12}px, ${e.clientY + 8}px)`;
    this.lastY = e.clientY;
    this.where = this.find(e.clientX, e.clientY);
    this.drawLine();
    this.autoScroll();
  }

  /** Scrolls the page while the pointer is near its top or bottom. */
  private autoScroll() {
    cancelAnimationFrame(this.scroll);
    const edge = 60;
    const y = this.lastY;
    const dy = y < edge ? -(edge - y) / 4 : y > window.innerHeight - edge ? (y - (window.innerHeight - edge)) / 4 : 0;
    if (!dy) return;
    const scroller = scrollParent(this.view.dom);
    this.scroll = requestAnimationFrame(() => {
      scroller.scrollBy(0, dy);
      this.autoScroll();
    });
  }

  private find(x: number, y: number): Drop | null {
    const view = this.view;
    const r = view.dom.getBoundingClientRect();
    const cx = Math.max(r.left + 2, Math.min(x, r.right - 2));
    let pos = blockAtPoint(view, cx, Math.max(r.top + 1, Math.min(y, r.bottom - 1)), null);
    if (pos === null) {
      // Below the last block: after it.
      if (y > r.bottom - 4) return { at: view.state.doc.content.size, indent: 0 };
      return null;
    }
    if (this.units.some((u) => pos! >= u.pos && pos! < u.end)) return null;
    const node = view.state.doc.nodeAt(pos)!;
    const el = view.nodeDOM(pos) as HTMLElement;
    const b = el.getBoundingClientRect();
    const rows = this.units.some((u) => u.node.type === columnsType);
    const $pos = view.state.doc.resolve(pos);
    const inColumn = $pos.parent.type === columnType;
    // Beside a block (well onto its text's first letters, or its right edge): columns. Not for a
    // row, nor beside one. The margin left of the text (the grip, a bullet or a checkbox) and the
    // text's first 24px are where a hand drags a block up or down from its grip, wandering a
    // little: there it only ever moves between blocks. 48px in is where nesting under it starts.
    const textLeft = b.left + (parseFloat(getComputedStyle(el).paddingLeft) || 0);
    const zone = Math.min(48, b.width * 0.15);
    if (!rows && node.type !== columnsType) {
      const rowFull = inColumn && $pos.node($pos.depth - 1).childCount >= MAX_COLUMNS;
      if (!rowFull && x >= textLeft + 24 && x < textLeft + 48) return { beside: { pos, side: "left" } };
      if (!rowFull && x > b.right - zone) return { beside: { pos, side: "right" } };
    }
    if (rows && inColumn) {
      // A row of columns stays in the page: before or after the row this block's in.
      const rowPos = $pos.before($pos.depth - 1);
      const row = view.state.doc.nodeAt(rowPos)!;
      const rb = (view.nodeDOM(rowPos) as HTMLElement).getBoundingClientRect();
      return y < (rb.top + rb.bottom) / 2 ? { at: rowPos, indent: Number(row.attrs.indent) || 0 } : { at: rowPos + row.nodeSize, indent: Number(row.attrs.indent) || 0 };
    }
    const a = attrsOf(node);
    const before = y < (b.top + b.bottom) / 2;
    if (before) return { at: pos, indent: a.indent };
    // After it: nested under it when the pointer is well into its text (dragging down the margin
    // keeps the depth), as in Notion.
    const u = unitAt(view.state.doc, pos)!;
    const nest = node.type === blockType && x > textLeft + 48 && !rows;
    if (nest) return { at: pos + node.nodeSize, indent: a.indent + 1 };
    return { at: u.end, indent: a.indent };
  }

  private drawLine() {
    const d = this.where;
    const parent = this.view.dom.parentElement!;
    if (!d) {
      this.line.hidden = true;
      return;
    }
    const p = parent.getBoundingClientRect();
    this.line.hidden = false;
    if (d.beside) {
      const b = (this.view.nodeDOM(d.beside.pos) as HTMLElement).getBoundingClientRect();
      this.line.className = "block-drop-line vertical";
      const x = d.beside.side === "left" ? b.left - 4 : b.right + 2;
      Object.assign(this.line.style, { transform: `translate(${x - p.left}px, ${b.top - p.top}px)`, width: "", height: `${b.height}px` });
      return;
    }
    this.line.className = "block-drop-line";
    const doc = this.view.state.doc;
    const $at = doc.resolve(d.at!);
    const holderDom = $at.parent.type === columnType ? (this.view.nodeDOM($at.before()) as HTMLElement).querySelector(".column-content")! : this.view.dom;
    const h = holderDom.getBoundingClientRect();
    const after = $at.nodeBefore ? (this.view.nodeDOM(d.at! - $at.nodeBefore.nodeSize) as HTMLElement | null) : null;
    const next = $at.nodeAfter ? (this.view.nodeDOM(d.at!) as HTMLElement | null) : null;
    const y = next ? next.getBoundingClientRect().top - 1 : after ? after.getBoundingClientRect().bottom + 1 : h.top;
    const left = h.left + 26 * (d.indent ?? 0);
    Object.assign(this.line.style, { transform: `translate(${left - p.left}px, ${y - p.top}px)`, width: `${Math.max(40, h.right - left)}px`, height: "" });
  }

  drop(commit: boolean, copy: boolean) {
    cancelAnimationFrame(this.scroll);
    this.ghost.remove();
    this.line.hidden = true;
    this.view.dom.classList.remove("dragging-blocks");
    for (const u of this.units) (this.view.nodeDOM(u.pos) as HTMLElement | null)?.classList.remove("being-dragged");
    const d = this.where;
    if (!commit || !d || !this.view.editable) return;
    const view = this.view;
    const tr = view.state.tr;
    let starts: number[] | null = null;
    if (d.beside) starts = besideDrop(tr, this.units, d.beside.pos, d.beside.side, copy);
    else if (copy) {
      const nodes = this.units.flatMap((u) => nodesOf(tr.doc, u).map(withoutIds));
      const shift = (d.indent ?? 0) - attrsOf(nodes[0]!).indent;
      const shifted = reindent(nodes, shift);
      tr.insert(d.at!, shifted);
      starts = [d.at!];
    } else starts = moveUnits(tr, this.units, d.at!, d.indent ?? 0);
    if (!starts || !tr.docChanged) return;
    tr.setMeta(SET, { starts, anchor: starts[0] ?? null, picking: false } satisfies Selected);
    view.dispatch(tr.scrollIntoView());
    view.focus();
  }
}

/** Puts dragged blocks beside the block at `pos`, in columns. Where they start now, or null. */
function besideDrop(tr: Transaction, units: Unit[], pos: number, side: "left" | "right", copy: boolean): number[] | null {
  const doc = tr.doc;
  const moving = units.flatMap((u) => nodesOf(doc, u)).map((n) => (copy ? withoutIds(n) : n));
  const $pos = doc.resolve(pos);
  const since = tr.steps.length;
  if (!copy) {
    tr.setMeta(TAKES_BLOCKS, true);
    for (const u of [...units].reverse()) tr.delete(u.pos, u.end);
  }
  const map = (p: number, assoc = 1) => tr.mapping.slice(since).map(p, assoc);
  const columnNode = columnOf(reindent(moving, -attrsOf(moving[0]!).indent));
  if ($pos.parent.type === columnType) {
    // Into the row it's in: a new column beside its column.
    const colPos = $pos.before();
    const col = doc.nodeAt(colPos)!;
    const at = side === "left" ? map(colPos, -1) : map(colPos + col.nodeSize, 1);
    tr.insert(at, columnNode);
    return [at + 1];
  }
  const target = unitAt(doc, pos);
  if (!target) return null;
  const from = map(target.pos, 1);
  const to = map(target.end, -1);
  const targetNodes = nodesOf(doc, target);
  const indent = attrsOf(target.node).indent;
  const there = columnOf(reindent(targetNodes, -indent));
  const row = columnsType.create({ indent }, side === "left" ? [columnNode, there] : [there, columnNode]);
  tr.replaceWith(from, to, row);
  return [from];
}

function scrollParent(el: HTMLElement): HTMLElement {
  for (let p = el.parentElement; p; p = p.parentElement) {
    const y = getComputedStyle(p).overflowY;
    if ((y === "auto" || y === "scroll") && p.scrollHeight > p.clientHeight) return p;
  }
  return (document.scrollingElement as HTMLElement) ?? document.documentElement;
}

// ---- The plugin ----

/** The handle, the block selection, and their keys. */
export function blockHandles(host: HandleHost): Plugin {
  return new Plugin<Selected>({
    key: blockSelectKey,
    state: {
      init: () => NONE,
      apply(tr, value) {
        const set = tr.getMeta(SET) as Selected | undefined;
        if (set) return set;
        if (value.starts.length === 0) return value;
        // A click in the text (or anything that moves the cursor) ends it.
        if (tr.selectionSet && !tr.docChanged && !value.picking) return NONE;
        if (!tr.docChanged) return value;
        const starts = value.starts.map((p) => tr.mapping.map(p, 1)).filter((p) => selectable(tr.doc, p));
        return { ...value, starts: [...new Set(starts)], anchor: value.anchor === null ? null : tr.mapping.map(value.anchor, 1) };
      },
    },
    view: (view) => {
      const handle = new HandleView(view, host);
      return { update: (v) => handle.update(v), destroy: () => handle.destroy() };
    },
    props: {
      decorations(state) {
        const s = blockSelectKey.getState(state);
        if (!s || s.starts.length === 0) return null;
        const decos: Decoration[] = [];
        for (const u of unitsAt(state.doc, s.starts)) {
          state.doc.nodesBetween(u.pos, u.end, (n, pos) => {
            if (pos >= u.pos && pos < u.end) decos.push(Decoration.node(pos, pos + n.nodeSize, { class: "block-selected" }));
            return false;
          });
        }
        return DecorationSet.create(state.doc, decos);
      },
      attributes(state): Record<string, string> {
        const s = blockSelectKey.getState(state);
        if (!s) return {};
        return s.picking ? { class: "has-block-selection picking-blocks" } : s.starts.length ? { class: "has-block-selection" } : {};
      },
      handleKeyDown(view, e) {
        const mod = MAC ? e.metaKey : e.ctrlKey;
        // ⌘⇧L: a link to the block the cursor's in.
        if (mod && e.shiftKey && e.key.toLowerCase() === "l" && selectedStarts(view.state).length === 0) {
          const pos = cursorBlock(view.state);
          if (pos !== null) copyBlockLink(view, pos);
          return pos !== null;
        }
        // ⌘⇧↑ ⌘⇧↓ in a block: moves it.
        if (mod && e.shiftKey && (e.key === "ArrowUp" || e.key === "ArrowDown") && selectedStarts(view.state).length === 0 && view.editable) {
          const pos = cursorBlock(view.state);
          const u = pos === null ? null : unitAt(view.state.doc, pos);
          if (!u) return false;
          const tr = view.state.tr;
          const head = view.state.selection.head - u.pos;
          const starts = stepUnits(tr, [u], e.key === "ArrowUp" ? -1 : 1);
          if (!starts) return true;
          tr.setSelection(TextSelection.near(tr.doc.resolve(Math.min(starts[0]! + head, tr.doc.content.size))));
          view.dispatch(tr.scrollIntoView());
          return true;
        }
        // ⌘D in a block: a copy of it below.
        if (mod && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "d" && selectedStarts(view.state).length === 0 && view.editable) {
          const pos = cursorBlock(view.state);
          const u = pos === null ? null : unitAt(view.state.doc, pos);
          if (!u) return false;
          const tr = view.state.tr;
          duplicateUnits(tr, [u]);
          view.dispatch(tr.scrollIntoView());
          return true;
        }
        return keyWithSelection(view, e);
      },
      handleDOMEvents: {
        // "Select several": a tap on a block selects or unselects it, and places no cursor.
        mousedown(view, e) {
          if (!blockSelectKey.getState(view.state)?.picking) return false;
          e.preventDefault();
          return true;
        },
        click(view, e) {
          const s = blockSelectKey.getState(view.state);
          if (!s?.picking) return false;
          e.preventDefault();
          const pos = startOf(view, e.target as Element);
          if (pos === null) return true;
          const starts = s.starts.includes(pos) ? s.starts.filter((p) => p !== pos) : [...s.starts, pos];
          selectBlocks(view, starts, pos, true);
          return true;
        },
        copy(view, e) {
          const starts = selectedStarts(view.state);
          if (starts.length === 0) return false;
          copyUnits(view, unitsAt(view.state.doc, starts), e);
          return true;
        },
        cut(view, e) {
          const starts = selectedStarts(view.state);
          if (starts.length === 0 || !view.editable) return false;
          copyUnits(view, unitsAt(view.state.doc, starts), e);
          act(view, (tr, us) => {
            deleteUnits(tr, us);
            return [];
          });
          return true;
        },
      },

    },
  });
}
