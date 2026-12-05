// SPDX-License-Identifier: AGPL-3.0-or-later

// Auto-closing brackets and quotes (Settings → Editor, on unless switched off on this device):
//
// - Typing `(`, `[` or `"` adds its closing partner after the cursor.
// - Typing the closing character when it's already next steps over it. It's typed rather than
//   skipped (the one there goes), so the Markdown shortcuts in `markdown.ts` still see it:
//   `[text](url)` typed through still makes a link.
// - With text selected, typing one wraps it.
// - Backspace in an empty pair deletes both.
// - A space straight after a `"` that starts the line takes its closer away: `" ` is a quote.
//
// Markdown's own delimiters (`*`, `_`, `` ` ``, `~`) are never paired: they format when the
// closing one is typed, as in Notion and Typora (`markdown.ts`). It stays out of the way where a
// pair would get in it: after or before a letter or digit (`f(x`), and in code.

import { type Command, type EditorState, Plugin, TextSelection } from "prosemirror-state";
import type { ResolvedPos } from "prosemirror-model";

import { inCodeBlock } from "./markdown";
import { schema } from "./schema";

/** Each opening character and what closes it. */
export const PAIRS: Readonly<Record<string, string>> = {
  '"': '"',
  "(": ")",
  "[": "]",
};

const CLOSERS = new Set(Object.values(PAIRS));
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

// ---- Typing ----

/**
 * What typing `c` at `from`–`to` does: "pair" adds the closing partner, "wrap" wraps the
 * selection, "step" types over the closer that's next, "unpair" takes a `"`'s closer away before
 * a space (a quote), null is ordinary typing.
 */
export function pairAction(state: EditorState, from: number, to: number, c: string): "pair" | "wrap" | "step" | "unpair" | null {
  if (c.length !== 1) return null;
  const $from = state.doc.resolve(from);
  if (from !== to) {
    const $to = state.doc.resolve(to);
    if (!PAIRS[c] || !$from.sameParent($to) || !$from.parent.isTextblock || inCode(state, $from)) return null;
    return "wrap";
  }
  if (!$from.parent.isTextblock || inCode(state, $from)) return null;
  const { before, after } = around($from);
  const next = after.charAt(0);
  // `" ` at the start of a line is a quote: the closer goes.
  if (c === " ") return before === '"' && after.startsWith('"') ? "unpair" : null;
  if (next === c && CLOSERS.has(c)) {
    // `""`: the second one closes an empty pair (or steps over a closer typed for it).
    return "step";
  }
  if (!PAIRS[c]) return null;
  if (WORD.test(before.slice(-1))) return null;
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
        const tr = view.state.tr.insertText(PAIRS[event.key]!, to).insertText(event.key, from);
        tr.setSelection(TextSelection.create(tr.doc, from + 1, to + 1));
        view.dispatch(tr);
        return true;
      },
      handleTextInput(view, from, to, text) {
        if (!enabled()) return false;
        const action = pairAction(view.state, from, to, text);
        if (!action) return false;
        const { state } = view;
        if (action === "unpair" || action === "step") {
          // The closer goes, then what was typed goes in as usual: the input rules see it typed.
          view.dispatch(state.tr.delete(from, from + 1));
          return false;
        }
        if (action === "wrap") {
          const tr = state.tr.insertText(PAIRS[text]!, to).insertText(text, from);
          tr.setSelection(TextSelection.create(tr.doc, from + 1, to + 1));
          view.dispatch(tr);
          return true;
        }
        const tr = state.tr.insertText(text + PAIRS[text]!, from, to);
        tr.setSelection(TextSelection.create(tr.doc, from + 1));
        view.dispatch(tr.scrollIntoView());
        return true;
      },
    },
  });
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
    // `f(|)` was never a pair of ours: only one opened after a space or punctuation.
    if (WORD.test(before.slice(-2, -1))) return false;
    dispatch?.(state.tr.delete($c.pos - 1, $c.pos + 1));
    return true;
  };
}
