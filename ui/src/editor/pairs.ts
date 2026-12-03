// SPDX-License-Identifier: AGPL-3.0-or-later

// Auto-closing Markdown and brackets, as Obsidian does (Settings → Editor, on unless switched
// off on this device):
//
// - Typing an opening `*`, `_`, `` ` ``, `~`, `=`, `"`, `(` or `[` adds its closing partner after
//   the cursor. Inside an empty pair of the same character it opens another: `**` is `**|**`.
// - Typing inside an empty pair of Markdown's formatting (`*`, `**`, `***`, `_`, `__`, `___`,
//   `` ` ``, `~~`) formats as you type, as Obsidian's live preview shows it: the delimiters go
//   and the text is italic, bold, code or struck from its first letter. Typing the closing
//   delimiter at its end ends the formatting (`*Test*` typed through still makes italic), and
//   Backspace straight after puts the Markdown back, as the shortcuts' Backspace does.
// - Typing the closing character when it's already next steps over it. It's typed rather than
//   skipped (the one there goes), so the Markdown shortcuts in `markdown.ts` still see it.
// - With text selected, typing one wraps it.
// - Backspace in an empty pair deletes both.
// - A space straight after a Markdown delimiter's opening takes its closing away, since it can't
//   be emphasis then: `a = b`, `2 * 3` and `a ** b` stay as typed.
//
// It stays out of the way where a pair would get in it: after or before a letter or digit (`2*3`,
// `snake_case`), and in code, where only the backtick steps over (to finish inline code). At the
// start of a line block shortcuts still work: `* `, `" `, `[] `, ```` ```js ```` and `***`.

import { type Command, type EditorState, Plugin, PluginKey, TextSelection } from "prosemirror-state";
import type { Mark, MarkType, ResolvedPos } from "prosemirror-model";

import { inCodeBlock } from "./markdown";
import { schema } from "./schema";

/** Each opening character and what closes it. */
export const PAIRS: Readonly<Record<string, string>> = {
  "*": "*",
  _: "_",
  "`": "`",
  "~": "~",
  "=": "=",
  '"': '"',
  "(": ")",
  "[": "]",
};

const CLOSERS = new Set(Object.values(PAIRS));
/** Markdown's delimiters, which open another inside an empty pair (`**` for bold). */
const NEST = new Set(["*", "_", "`", "~", "="]);
const WORD = /[\p{L}\p{N}]/u;

/** The marks a run of a delimiter formats with, typed live (`**` is bold). */
function formatting(c: string, run: number): MarkType[] | null {
  const m = schema.marks;
  if (c === "*" || c === "_") return ([[m.italic!], [m.bold!], [m.bold!, m.italic!]] as MarkType[][])[run - 1] ?? null;
  if (c === "`" && run === 1) return [m.code!];
  if (c === "~" && run === 2) return [m.strikethrough!];
  return null;
}

/** Text being formatted as it's typed: from `start` to the cursor at `end`, in `types`. */
interface Live {
  start: number;
  end: number;
  types: MarkType[];
  c: string;
  run: number;
}

/** Formatting just ended by typing its delimiter: the rest of the delimiter is still to come. */
interface Closed {
  start: number;
  end: number;
  text: string;
  types: MarkType[];
  c: string;
  run: number;
  /** How many more of `c` are taken as the rest of the closing delimiter. */
  left: number;
}

interface PairState {
  live: Live | null;
  closed: Closed | null;
}

const pairsKey = new PluginKey<PairState>("auto-pairs");

function withTypes(marks: readonly Mark[], types: MarkType[]): readonly Mark[] {
  return types.reduce((set, t) => t.create().addToSet(set), marks);
}

// ---- The setting: this device's, like the theme ----

const KEY = "drusite.autoPair";

/** Whether typing auto-closes pairs: on unless switched off on this device. */
export function autoPairOn(): boolean {
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

export function setAutoPair(on: boolean) {
  try {
    if (on) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, "off");
  } catch {
    // A private window may refuse: the default holds.
  }
}

// ---- Where the cursor is ----

/** Whether `$pos` is in code: a code block, or inline code. */
function inCode(state: EditorState, $pos: ResolvedPos): boolean {
  if (inCodeBlock($pos)) return true;
  const code = schema.marks.code!;
  return !!code.isInSet(state.storedMarks ?? $pos.marks()) || !!($pos.nodeAfter && code.isInSet($pos.nodeAfter.marks));
}

/** The text of the cursor's block before and after it (anything not text counts as a space). */
function around($pos: ResolvedPos): { before: string; after: string } {
  const parent = $pos.parent;
  return {
    before: parent.textBetween(0, $pos.parentOffset, undefined, " "),
    after: parent.textBetween($pos.parentOffset, parent.content.size, undefined, " "),
  };
}

/**
 * Whether the cursor is inside an empty pair of `c` that this typing opened: the `c`s just before
 * it start a run (nothing but a space or punctuation before them), and the same follow.
 */
function inEmptyPair(before: string, after: string, c: string): boolean {
  const run = before.length - before.replace(new RegExp(`[${escape(c)}]+$`), "").length;
  if (run === 0 || !after.startsWith(c)) return false;
  const ahead = before.slice(0, before.length - run);
  return !WORD.test(ahead.slice(-1));
}

function escape(c: string): string {
  return c.replace(/[\\\]^-]/g, "\\$&");
}

// ---- Typing ----

/**
 * What typing `c` at `from`–`to` does: "pair" adds the closing partner (or wraps a selection),
 * "step" types over the one that's next, null is ordinary typing.
 */
export function pairAction(
  state: EditorState,
  from: number,
  to: number,
  c: string,
): "pair" | "wrap" | "step" | "unpair" | "unfence" | null {
  if (c.length !== 1) return null;
  const $from = state.doc.resolve(from);
  if (from !== to) {
    const $to = state.doc.resolve(to);
    if (!PAIRS[c] || !$from.sameParent($to) || !$from.parent.isTextblock || inCode(state, $from)) return null;
    return "wrap";
  }
  if (!$from.parent.isTextblock) return null;
  const { before, after } = around($from);
  const next = after.charAt(0);
  const code = inCode(state, $from);
  if (code) return c === "`" && next === "`" ? "step" : null;
  if (/^\s$/.test(c)) {
    if (lineStartClosers(state, " ") > 0) return "unfence";
    const open = before.slice(-1);
    // After a Markdown delimiter's opening, and after a `"` that starts the line (`" ` is a quote).
    const quote = open === '"' && before === '"';
    return (NEST.has(open) || quote) && inEmptyPair(before, after, open) ? "unpair" : null;
  }
  if (next === c && CLOSERS.has(c) && !(NEST.has(c) && inEmptyPair(before, after, c))) return "step";
  if (!PAIRS[c]) return null;
  // At the start of a line everything closes. Block shortcuts still work: a space after `*` or
  // `"` takes its closer away (`* ` is a list, `" ` a quote), `]` steps over to make `[] ` a
  // to-do, and Enter after ```` ```js ```` or `***` takes the closers away (see `handleKeyDown`).
  // After a letter or digit, or a run of this character that follows one (`snake__`).
  const lead = before.replace(new RegExp(`[${escape(c)}]+$`), "");
  if (WORD.test(lead.slice(-1))) return null;
  if (next && WORD.test(next)) return null;
  // Not before the closer of something else (`(|)` and `[`: `[(|)]` is fine; `"|abc` isn't).
  if (next && !/\s/.test(next) && !CLOSERS.has(next)) return null;
  return "pair";
}

/** The plugin; it goes before the input rules, so a step over still triggers them. */
export function autoPairs(enabled: () => boolean = autoPairOn): Plugin {
  return new Plugin<PairState>({
    key: pairsKey,
    state: {
      init: () => ({ live: null, closed: null }),
      apply(tr, prev) {
        const meta = tr.getMeta(pairsKey) as PairState | undefined;
        if (meta) return meta;
        if (!prev.live && !prev.closed) return prev;
        const head = tr.selection.empty ? tr.selection.head : -1;
        let live = prev.live;
        // Live while the cursor stays at its end, as it does while typing on.
        if (live) {
          const end = tr.mapping.map(live.end, 1);
          live = head === end ? { ...live, start: tr.mapping.map(live.start, -1), end } : null;
        }
        let closed = prev.closed;
        // Closed until anything else happens; the core's bookkeeping (IDs) moves no text.
        if (closed) {
          const end = tr.mapping.map(closed.end, -1);
          const movesText = tr.steps.some((step) => {
            let moves = false;
            step.getMap().forEach(() => (moves = true));
            return moves;
          });
          closed = !movesText && head === end ? { ...closed, start: tr.mapping.map(closed.start, 1), end } : null;
        }
        return { live, closed };
      },
    },
    props: {
      // Wrapping a selection happens on the key, while the selection is still there: WebKit
      // replaces it before ProseMirror sees the text typed.
      handleKeyDown(view, event) {
        if (!enabled() || view.composing || event.ctrlKey || event.metaKey || event.altKey) return false;
        if (event.key === "Enter" && !event.shiftKey) {
          // ```` ```js|``` ```` or `***|***`: the closers go, so Enter makes the block as typed.
          const n = lineStartClosers(view.state, "Enter");
          if (n > 0) view.dispatch(view.state.tr.delete(view.state.selection.from, view.state.selection.from + n));
          return false;
        }
        const { from, to } = view.state.selection;
        if (from === to || event.key.length !== 1 || pairAction(view.state, from, to, event.key) !== "wrap") return false;
        const close = PAIRS[event.key]!;
        const tr = view.state.tr.insertText(close, to).insertText(event.key, from);
        tr.setSelection(TextSelection.create(tr.doc, from + 1, to + 1));
        view.dispatch(tr);
        return true;
      },
      handleTextInput(view, from, to, text) {
        if (!enabled()) return false;
        if (formatLive(view, from, to, text)) return true;
        const action = pairAction(view.state, from, to, text);
        if (!action) return false;
        const close = PAIRS[text] ?? text;
        const { state } = view;
        if (action === "unfence") {
          // ```` ```ts|``` ```` and a space: the closers go, and the space makes the code block.
          view.dispatch(state.tr.delete(from, from + lineStartClosers(state, " ")));
          return false;
        }
        if (action === "unpair") {
          // As many closing characters go as were opened, then the space is typed as usual.
          view.dispatch(state.tr.delete(from, from + closingRun(state, from)));
          return false;
        }
        if (action === "step") {
          // The one there goes and the typed one goes in its place: the input rules see it typed.
          view.dispatch(state.tr.delete(from, from + 1));
          return false;
        }
        if (action === "wrap") {
          const tr = state.tr.insertText(close, to).insertText(text, from);
          tr.setSelection(TextSelection.create(tr.doc, from + 1, to + 1));
          view.dispatch(tr);
          return true;
        }
        const tr = state.tr.insertText(text + close, from, to);
        tr.setSelection(TextSelection.create(tr.doc, from + 1));
        view.dispatch(tr.scrollIntoView());
        return true;
      },
    },
  });
}

/**
 * Formatting as it's typed: the first letter in an empty pair of Markdown's formatting starts it,
 * each letter after carries it on, and the delimiter at its end ends it. True when it took the
 * typing over; false to let it go on as usual (with the formatting on the letter about to go in).
 */
function formatLive(view: import("prosemirror-view").EditorView, from: number, to: number, text: string): boolean {
  if (from !== to || text.length !== 1) return false;
  const { state } = view;
  const ps = pairsKey.getState(state);
  if (ps?.closed && from === ps.closed.end && text === ps.closed.c && ps.closed.left > 0) {
    view.dispatch(state.tr.setMeta(pairsKey, { live: null, closed: { ...ps.closed, left: ps.closed.left - 1 } }));
    return true;
  }
  const $from = state.doc.resolve(from);
  const marks = state.storedMarks ?? $from.marks();
  if (ps?.live && from === ps.live.end) {
    const live = ps.live;
    if (text === live.c) {
      // The closing delimiter: the formatting ends here; the rest of the delimiter is taken too.
      const tr = state.tr.setStoredMarks(marks.filter((m) => !live.types.includes(m.type)));
      tr.setMeta(pairsKey, {
        live: null,
        closed: { start: live.start, end: from, text: state.doc.textBetween(live.start, from), types: live.types, c: live.c, run: live.run, left: live.run - 1 },
      });
      view.dispatch(tr);
      return true;
    }
    // Carry the formatting on to what's typed next (code doesn't grow by itself).
    view.dispatch(state.tr.setStoredMarks(withTypes(marks, live.types)));
    return false;
  }
  // The first letter typed in an empty pair of Markdown's formatting.
  if (/\s/.test(text) || !$from.parent.isTextblock || inCode(state, $from)) return false;
  const { before, after } = around($from);
  const c = before.slice(-1);
  if (!c || text === c || !NEST.has(c) || !inEmptyPair(before, after, c)) return false;
  let run = 0;
  while (run < before.length && before[before.length - 1 - run] === c) run++;
  let closers = 0;
  while (closers < after.length && after[closers] === c) closers++;
  const types = formatting(c, run);
  if (!types || closers !== run) return false;
  const start = from - run;
  const tr = state.tr.delete(from, from + run).delete(start, from);
  const formatted = withTypes(tr.doc.resolve(start).marks(), types);
  tr.insert(start, schema.text(text, formatted));
  tr.setSelection(TextSelection.create(tr.doc, start + 1)).setStoredMarks(formatted);
  tr.setMeta(pairsKey, { live: { start, end: start + 1, types, c, run }, closed: null });
  view.dispatch(tr.scrollIntoView());
  return true;
}

/**
 * With the cursor after a delimiter run that starts its line (```` ```js ````, `***`) and
 * nothing after it but the run's closers: how many closers there are.
 */
function lineStartClosers(state: EditorState, key: "Enter" | " "): number {
  const sel = state.selection;
  if (!(sel instanceof TextSelection) || !sel.$cursor || !sel.$cursor.parent.isTextblock || inCodeBlock(sel.$cursor)) return 0;
  const { before, after } = around(sel.$cursor);
  const c = before.charAt(0);
  if (!NEST.has(c) || after === "" || after.split("").some((x) => x !== c)) return 0;
  let open = 0;
  while (before[open] === c) open++;
  if (open !== after.length || open < 3) return 0;
  const rest = before.slice(open);
  // A code block's fence, with its language or none (space or Enter), or a divider (Enter).
  const fence = c === "`" && /^[\w+#.-]*$/.test(rest);
  const divider = key === "Enter" && rest === "" && (c === "*" || c === "_");
  return fence || divider ? after.length : 0;
}

/** How many closing characters after `pos` match the opening run just before it. */
function closingRun(state: EditorState, pos: number): number {
  const { before, after } = around(state.doc.resolve(pos));
  const c = before.slice(-1);
  let open = 0;
  while (open < before.length && before[before.length - 1 - open] === c) open++;
  let close = 0;
  while (close < after.length && after[close] === c) close++;
  return Math.min(open, close);
}

/** Backspace in an empty pair: deletes both. */
export function deletePair(enabled: () => boolean = autoPairOn): Command {
  return (state, dispatch) => {
    if (!enabled()) return false;
    const sel = state.selection;
    if (!(sel instanceof TextSelection) || !sel.empty || !sel.$cursor) return false;
    const $c = sel.$cursor;
    // Straight after formatting typed live and closed: the Markdown comes back as it was typed.
    const closed = pairsKey.getState(state)?.closed;
    if (closed && $c.pos === closed.end && state.doc.textBetween(closed.start, closed.end) === closed.text) {
      const delim = closed.c.repeat(closed.run);
      const plain = state.doc.resolve(closed.start).marks().filter((m) => !closed.types.includes(m.type));
      if (dispatch) {
        const tr = state.tr.replaceWith(closed.start, closed.end, schema.text(delim + closed.text + delim, plain));
        tr.setSelection(TextSelection.create(tr.doc, closed.start + closed.text.length + 2 * delim.length));
        dispatch(tr);
      }
      return true;
    }
    if (!$c.parent.isTextblock || inCodeBlock($c)) return false;
    const { before, after } = around($c);
    const open = before.slice(-1);
    if (!open || PAIRS[open] !== after.charAt(0)) return false;
    // `snake_|_` or `2*|*` was never a pair of ours: only one opened after a space or punctuation.
    if (WORD.test(before.slice(-2, -1))) return false;
    dispatch?.(state.tr.delete($c.pos - 1, $c.pos + 1));
    return true;
  };
}
