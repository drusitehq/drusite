// SPDX-License-Identifier: AGPL-3.0-or-later

// Where pasted blocks go, as in Notion: into the block where they're pasted, not over it.
//
// ProseMirror pastes whole blocks (copied from a web page, or several lines) as blocks of their
// own, and an empty block they land in is replaced: an empty bullet, to-do, quote or callout
// would lose what it was. Instead:
//
// - The first pasted paragraph is the text of the block where it's pasted, which keeps its kind;
//   the last one takes the rest of that block's text. One paragraph is just text.
// - Plain lines pasted into a list item carry the list on: each becomes an item of the same
//   kind, nested as deep as it was relative to the first.
// - In a code block, whatever's pasted is code: its text, a line per block.
//
// Blocks that are something else (a heading, a list from Markdown, a table) are pasted as they
// are, as the person copied them.

import { Fragment, type Node, Slice } from "prosemirror-model";
import type { EditorState } from "prosemirror-state";

import type { BlockKind } from "../core/types";
import { attrsOf } from "./convert";
import { MAX_INDENT, MENTION, blockType, schema } from "./schema";

const LISTS: ReadonlySet<BlockKind["type"]> = new Set(["bulleted", "numbered", "todo"]);

/** Blocks whose text isn't shown: nothing is pasted into them. */
const TEXTLESS: ReadonlySet<BlockKind["type"]> = new Set(["divider", "query", "database", "canvas", "page", "meetingSection", "attachment", "canvasText"]);

const isPlain = (n: Node) => n.type === blockType && attrsOf(n).kind.type === "paragraph";

/** The editor's `transformPasted`. */
export function fitPaste(slice: Slice, state: EditorState): Slice {
  const { $from } = state.selection;
  if ($from.parent.type !== blockType) return slice;
  const host = $from.parent;
  const kind = attrsOf(host).kind;
  if (kind.type === "code") {
    let blocks = false;
    slice.content.forEach((n) => {
      if (n.isBlock) blocks = true;
    });
    if (!blocks) return slice;
    const text = slice.content.textBetween(0, slice.content.size, "\n", MENTION);
    return text ? new Slice(Fragment.from(schema.text(text)), 0, 0) : Slice.empty;
  }
  if (TEXTLESS.has(kind.type)) return slice;
  const first = slice.content.firstChild;
  if (!first || !isPlain(first)) return slice;
  const all: Node[] = [];
  slice.content.forEach((n) => all.push(n));
  // Lines pasted into a list item carry the list on.
  if (LISTS.has(kind.type) && all.every(isPlain)) {
    const base = attrsOf(first).indent;
    const { indent } = attrsOf(host);
    const item: BlockKind = kind.type === "todo" ? { type: "todo", checked: false } : kind;
    for (let i = 1; i < all.length; i++) {
      const n = all[i]!;
      all[i] = blockType.create({ ...n.attrs, kind: item, indent: Math.min(MAX_INDENT, indent + Math.max(0, attrsOf(n).indent - base)) }, n.content);
    }
  }
  // ProseMirror may put the first block in place of an empty host rather than into it: it's the
  // host then, its ID, kind and indent, so the block stays what it was.
  all[0] = blockType.create({ ...host.attrs }, first.content);
  // The last block takes the rest of the host's text when it's text like the first.
  const last = all[all.length - 1]!;
  const openEnd = all.length === 1 || (last.type === blockType && attrsOf(last).kind.type === kind.type) || isPlain(last) ? Math.max(1, slice.openEnd) : slice.openEnd;
  return new Slice(Fragment.from(all), Math.max(1, slice.openStart), openEnd);
}
