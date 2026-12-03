// SPDX-License-Identifier: AGPL-3.0-or-later

// Auto-closing Markdown and brackets, as Obsidian does (Settings → Editor, on unless switched
// off on this device):
//
// - Typing an opening `*`, `_`, `` ` ``, `~`, `=`, `"`, `(` or `[` adds its closing partner after
//   the cursor. Inside an empty pair of the same character it opens another: `**` is `**|**`.
// - Typing the closing character when it's already next steps over it. It's typed rather than
//   skipped (the one there goes), so the Markdown shortcuts in `markdown.ts` still see it:
//   `*word*` still turns italic.
// - With text selected, typing one wraps it.
// - Backspace in an empty pair deletes both.
// - A space straight after a Markdown delimiter's opening takes its closing away, since it can't
//   be emphasis then: `a = b`, `2 * 3` and `a ** b` stay as typed.
//
// It stays out of the way where a pair would get in it: at the start of a line (where `* `,
// `` ``` `` and `" ` make blocks), after or before a letter or digit (`2*3`, `snake_case`), and in
// code, where only the backtick steps over (to finish inline code).

import { type Command, type EditorState, Plugin, TextSelection } from "prosemirror-state";
import type { ResolvedPos } from "prosemirror-model";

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
  // At the start of the line nothing was paired (see `pair`), so this isn't a pair of ours.
  if (ahead.trim() === "") return false;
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
export function pairAction(state: EditorState, from: number, to: number, c: string): "pair" | "wrap" | "step" | "unpair" | null {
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
    const open = before.slice(-1);
    return NEST.has(open) && inEmptyPair(before, after, open) ? "unpair" : null;
  }
  if (next === c && CLOSERS.has(c) && !(NEST.has(c) && inEmptyPair(before, after, c))) return "step";
  if (!PAIRS[c]) return null;
  // The start of a line, or only this character typed there so far: block shortcuts' place.
  if (before.trim() === "" || before.split("").every((x) => x === c)) return null;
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
  return new Plugin({
    props: {
      // Wrapping a selection happens on the key, while the selection is still there: WebKit
      // replaces it before ProseMirror sees the text typed.
      handleKeyDown(view, event) {
        if (!enabled() || view.composing || event.ctrlKey || event.metaKey || event.altKey) return false;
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
        const action = pairAction(view.state, from, to, text);
        if (!action) return false;
        const close = PAIRS[text] ?? text;
        const { state } = view;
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
