// SPDX-License-Identifier: AGPL-3.0-or-later

// Converting between the core's blocks and ProseMirror nodes, and the per-character view of a
// block's formatting that the binding compares.

import type { Mark as PmMark, Node } from "prosemirror-model";

import type { Block, BlockKind, BlockStyle, Mark, Marks, Span } from "../core/types";
import { type BlockAttrs, MARK_KEYS, MENTION, type MarkKey, blockType, cellType, columnType, columnsType, formulaType, rowType, schema, tableType } from "./schema";

/** A table's separators in the core's text (`drusite_model::table`): before each cell after a row's first, and each row after the first. */
export const CELL = "\u001f";
export const ROW = "\u001e";

/** The prefix of a link to a page. */
const PAGE = "drusite:page/";

/** Formatting as a map from mark key to value (`true`, or the link's href). */
export type MarkSet = ReadonlyMap<MarkKey, string | true>;

export const NO_MARKS: MarkSet = new Map();

export function marksFromCore(marks: Marks): MarkSet {
  const out = new Map<MarkKey, string | true>();
  if (marks.bold) out.set("bold", true);
  if (marks.italic) out.set("italic", true);
  if (marks.underline) out.set("underline", true);
  if (marks.strikethrough) out.set("strikethrough", true);
  if (marks.code) out.set("code", true);
  if (marks.link !== null) out.set("link", marks.link);
  if (marks.math) out.set("math", true);
  return out;
}

export function marksFromPm(marks: readonly PmMark[]): MarkSet {
  const out = new Map<MarkKey, string | true>();
  for (const m of marks) {
    const key = m.type.name as MarkKey;
    out.set(key, key === "link" ? String(m.attrs.href) : true);
  }
  return out;
}

export function pmMarks(set: MarkSet): PmMark[] {
  const out: PmMark[] = [];
  for (const key of MARK_KEYS) {
    const value = set.get(key);
    // A formula is a node, not a mark (`inlineNodes`).
    if (value === undefined || key === "math") continue;
    out.push(key === "link" ? schema.marks.link!.create({ href: value }) : schema.marks[key]!.create());
  }
  return out;
}

export function coreMark(key: MarkKey, value: string | true): Mark {
  return key === "link" ? { type: "link", href: String(value) } : { type: key };
}

export function sameMarks(a: MarkSet, b: MarkSet): boolean {
  if (a.size !== b.size) return false;
  for (const [k, v] of a) if (b.get(k) !== v) return false;
  return true;
}

/** A block's text with the formatting of each UTF-16 code unit. */
export interface Units {
  text: string;
  marks: MarkSet[];
}

/** A formula's formatting to the core: the `math` mark alone. */
const MATH: MarkSet = new Map([["math", true]]);

export function unitsOfNode(node: Node): Units {
  if (node.type === tableType) return unitsOfTable(node);
  // A column has no text of its own; its blocks are blocks of their own.
  if (node.type === columnType) return { text: "", marks: [] };
  let text = "";
  const marks: MarkSet[] = [];
  node.forEach((child) => {
    if (child.type === formulaType) {
      const latex = String(child.attrs.latex);
      text += latex;
      for (let i = 0; i < latex.length; i++) marks.push(MATH);
      return;
    }
    if (child.type.name === "mention") {
      const set = new Map(marksFromPm(child.marks));
      set.set("link", `${PAGE}${String(child.attrs.page)}`);
      text += MENTION;
      marks.push(set);
      return;
    }
    const t = child.text ?? "";
    const set = marksFromPm(child.marks);
    text += t;
    for (let i = 0; i < t.length; i++) marks.push(set);
  });
  return { text, marks };
}

/** A table's cells as the core's text: separators between them, with no formatting. */
function unitsOfTable(table: Node): Units {
  let text = "";
  const marks: MarkSet[] = [];
  table.forEach((row, _, r) => {
    if (r > 0) {
      text += ROW;
      marks.push(NO_MARKS);
    }
    row.forEach((cell, _, c) => {
      if (c > 0) {
        text += CELL;
        marks.push(NO_MARKS);
      }
      const u = unitsOfNode(cell);
      text += u.text;
      for (const m of u.marks) marks.push(m);
    });
  });
  return { text, marks };
}

/** A table up to this many cells is always padded. */
const PADDED_CELLS = 4096;
/** Past that, one is padded to at most this many times the cells it holds. */
const PADDED_RATIO = 16;

/**
 * How long a table's rows are made with empty cells: as long as the longest, so the table is a
 * rectangle. A few thousand separators can ask for millions of cells that way (many short rows
 * and one very long), so past a size the padding is limited by the cells really there, and a
 * table asking for more keeps its rows as they are (1): every cell with text still shows.
 */
export function paddedWidth(rows: Iterable<{ readonly length: number }>): number {
  let count = 0;
  let held = 0;
  let width = 1;
  for (const { length } of rows) {
    count += 1;
    held += length;
    if (length > width) width = length;
  }
  return count * width <= Math.max(PADDED_CELLS, PADDED_RATIO * held) ? width : 1;
}

/** A table's cells by row from the core's spans: rows padded as `paddedWidth` says (`drusite_model::table::rows`). */
export function tableCells(spans: Span[]): Span[][][] {
  const rows: Span[][][] = [[[]]];
  for (const span of spans) {
    let run = "";
    const flush = () => {
      if (!run) return;
      const cell = rows[rows.length - 1]![rows[rows.length - 1]!.length - 1]!;
      cell.push({ text: run, marks: span.marks });
      run = "";
    };
    for (const ch of span.text) {
      if (ch === CELL) {
        flush();
        rows[rows.length - 1]!.push([]);
      } else if (ch === ROW) {
        flush();
        rows.push([[]]);
      } else run += ch;
    }
    flush();
  }
  const width = paddedWidth(rows);
  for (const r of rows) while (r.length < width) r.push([]);
  return rows;
}

/** A table node from cells of inline content, by row: rows padded as `paddedWidth` says. */
export function tableNode(attrs: BlockAttrs, rows: readonly (readonly (readonly Node[])[])[]): Node {
  const width = paddedWidth(rows);
  const body = (rows.length ? rows : [[]]).map((r) =>
    rowType.create(
      null,
      Array.from({ length: Math.max(width, r.length) }, (_, c) => cellType.create(null, r[c] ?? [])),
    ),
  );
  return tableType.create(attrs, body);
}

export function unitsOfSpans(spans: Span[]): Units {
  let text = "";
  const marks: MarkSet[] = [];
  for (const span of spans) {
    const set = marksFromCore(span.marks);
    text += span.text;
    for (let i = 0; i < span.text.length; i++) marks.push(set);
  }
  return { text, marks };
}

/** A run of text as nodes: its text, with each mention (a page link's ￼) a mention node, and a
 *  formula's LaTeX a formula node. */
export function inlineNodes(text: string, set: MarkSet): Node[] {
  if (set.has("math")) return [formulaType.create({ latex: text })];
  const link = set.get("link");
  if (typeof link !== "string" || !link.startsWith(PAGE) || !text.includes(MENTION)) return [schema.text(text, pmMarks(set))];
  const page = link.slice(PAGE.length);
  const rest = new Map(set);
  rest.delete("link");
  rest.delete("code");
  const out: Node[] = [];
  for (const [i, part] of text.split(MENTION).entries()) {
    if (i > 0) out.push(schema.nodes.mention!.create({ page }, null, pmMarks(rest)));
    if (part) out.push(schema.text(part, pmMarks(set)));
  }
  return out;
}

/** A block's style as the editor keeps it: null for none. */
export function styleOf(style: BlockStyle | null | undefined): BlockStyle | null {
  if (!style) return null;
  const out: BlockStyle = {};
  if (style.color) out.color = style.color;
  if (style.background) out.background = style.background;
  if (style.dir) out.dir = style.dir;
  return Object.keys(out).length ? out : null;
}

export function sameStyle(a: BlockStyle | null | undefined, b: BlockStyle | null | undefined): boolean {
  return (a?.color ?? null) === (b?.color ?? null) && (a?.background ?? null) === (b?.background ?? null) && (a?.dir ?? null) === (b?.dir ?? null);
}

/** A block as a node; `base` is the indent its column's blocks count from (0 outside columns). */
export function blockNode(block: Block, base = 0): Node {
  const attrs: BlockAttrs = { id: block.id, kind: block.kind, indent: Math.max(0, block.indent - base), style: styleOf(block.style) };
  if (block.kind.type === "table") {
    const cells = tableCells(block.spans).map((row) =>
      row.map((cell) => cell.filter((s) => s.text.length > 0).flatMap((s) => inlineNodes(s.text, marksFromCore(s.marks)))),
    );
    return tableNode(attrs, cells);
  }
  const content = block.spans.filter((s) => s.text.length > 0).flatMap((s) => inlineNodes(s.text, marksFromCore(s.marks)));
  return blockType.create(attrs, content);
}

/**
 * The page's blocks as the editor's nodes: consecutive columns at one indent become a row of
 * them, each holding the blocks after it with a deeper indent. A column inside a column (only
 * another app could make one) stays a block of its own.
 */
export function docNodes(blocks: readonly Block[]): Node[] {
  const out: Node[] = [];
  let i = 0;
  while (i < blocks.length) {
    const b = blocks[i]!;
    if (b.kind.type !== "column") {
      out.push(blockNode(b));
      i++;
      continue;
    }
    const indent = b.indent;
    const columns: Node[] = [];
    while (i < blocks.length && blocks[i]!.kind.type === "column" && blocks[i]!.indent === indent) {
      const marker = blocks[i++]!;
      const kids: Node[] = [];
      while (i < blocks.length && blocks[i]!.indent > indent) kids.push(blockNode(blocks[i++]!, indent + 1));
      columns.push(columnType.create({ id: marker.id, kind: marker.kind, indent: 0, style: styleOf(marker.style) }, kids));
    }
    out.push(columnsType.create({ indent }, columns));
  }
  return out;
}

export function docNode(blocks: Block[]): Node {
  const nodes = blocks.length > 0 ? docNodes(blocks) : [blockType.create()];
  return schema.node("doc", null, nodes);
}

/** What a table's row or cell reads as, where a block's attributes are asked of it: text. */
const IN_TABLE: BlockAttrs = { id: null, kind: { type: "paragraph" }, indent: 0 };

/**
 * A node's block attributes. A row of columns reads as a column at the row's indent (its own
 * columns are found inside it); a table's row or cell as text.
 */
export function attrsOf(node: Node): BlockAttrs {
  if (node.type === blockType || node.type === tableType || node.type === columnType) return node.attrs as BlockAttrs;
  if (node.type === columnsType) return { id: null, kind: { type: "column" }, indent: Number(node.attrs.indent) || 0 };
  return IN_TABLE;
}

export function sameKind(a: BlockKind, b: BlockKind): boolean {
  switch (a.type) {
    case "heading":
      return b.type === "heading" && a.level === b.level;
    case "todo":
      return b.type === "todo" && a.checked === b.checked;
    case "code":
      return b.type === "code" && a.language === b.language && !!a.wrap === !!b.wrap && (a.caption ?? "") === (b.caption ?? "");
    case "callout":
      return (
        b.type === "callout" &&
        a.icon === b.icon &&
        (a.variant ?? null) === (b.variant ?? null) &&
        (a.image?.blob ?? null) === (b.image?.blob ?? null) &&
        !!a.image?.sealed === !!b.image?.sealed
      );
    case "column":
      return b.type === "column" && (a.width ?? 0) === (b.width ?? 0);
    case "query":
      return b.type === "query" && a.query === b.query;
    case "database":
      return b.type === "database" && a.database === b.database && a.view === b.view;
    case "attachment":
      return b.type === "attachment" && a.blob === b.blob && a.name === b.name && a.mime === b.mime && a.size === b.size;
    case "meetingSection":
      return b.type === "meetingSection" && a.part === b.part;
    case "canvas":
      return b.type === "canvas" && a.canvas === b.canvas && a.frame === b.frame && a.height === b.height;
    case "canvasText":
      return b.type === "canvasText" && a.shape === b.shape;
    case "table":
      return (
        b.type === "table" &&
        a.headerRow === b.headerRow &&
        a.headerColumn === b.headerColumn &&
        !!a.fitWidth === !!b.fitWidth &&
        (a.widths ?? []).join() === (b.widths ?? []).join() &&
        (a.caption ?? "") === (b.caption ?? "")
      );
    default:
      return a.type === b.type;
  }
}
