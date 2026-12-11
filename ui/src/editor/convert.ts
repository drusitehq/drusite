// SPDX-License-Identifier: AGPL-3.0-or-later

// Converting between the core's blocks and ProseMirror nodes, and the per-character view of a
// block's formatting that the binding compares.

import type { Mark as PmMark, Node } from "prosemirror-model";

import type { Block, BlockKind, Mark, Marks, Span } from "../core/types";
import { type BlockAttrs, MARK_KEYS, MENTION, type MarkKey, blockType, cellType, rowType, schema, tableType } from "./schema";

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
    if (value === undefined) continue;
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

export function unitsOfNode(node: Node): Units {
  if (node.type === tableType) return unitsOfTable(node);
  let text = "";
  const marks: MarkSet[] = [];
  node.forEach((child) => {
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
  let marks: MarkSet[] = [];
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
      marks = marks.concat(u.marks);
    });
  });
  return { text, marks };
}

/** A table's cells by row from the core's spans: every row as long as the longest (`drusite_model::table::rows`). */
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
  const width = Math.max(...rows.map((r) => r.length));
  for (const r of rows) while (r.length < width) r.push([]);
  return rows;
}

/** A table node from cells of inline content, by row: rows padded to the same length. */
export function tableNode(attrs: BlockAttrs, rows: readonly (readonly (readonly Node[])[])[]): Node {
  const width = Math.max(1, ...rows.map((r) => r.length));
  const body = (rows.length ? rows : [[]]).map((r) =>
    rowType.create(
      null,
      Array.from({ length: width }, (_, c) => cellType.create(null, r[c] ?? [])),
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

/** A run of text as nodes: its text, with each mention (a page link's ￼) a mention node. */
export function inlineNodes(text: string, set: MarkSet): Node[] {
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

export function blockNode(block: Block): Node {
  if (block.kind.type === "table") {
    const cells = tableCells(block.spans).map((row) =>
      row.map((cell) => cell.filter((s) => s.text.length > 0).flatMap((s) => inlineNodes(s.text, marksFromCore(s.marks)))),
    );
    return tableNode({ id: block.id, kind: block.kind, indent: block.indent }, cells);
  }
  const content = block.spans.filter((s) => s.text.length > 0).flatMap((s) => inlineNodes(s.text, marksFromCore(s.marks)));
  const attrs: BlockAttrs = { id: block.id, kind: block.kind, indent: block.indent };
  return blockType.create(attrs, content);
}

export function docNode(blocks: Block[]): Node {
  const nodes = blocks.length > 0 ? blocks.map(blockNode) : [blockType.create()];
  return schema.node("doc", null, nodes);
}

/** What a table's row or cell reads as, where a block's attributes are asked of it: text. */
const IN_TABLE: BlockAttrs = { id: null, kind: { type: "paragraph" }, indent: 0 };

export function attrsOf(node: Node): BlockAttrs {
  return node.type === blockType || node.type === tableType ? (node.attrs as BlockAttrs) : IN_TABLE;
}

export function sameKind(a: BlockKind, b: BlockKind): boolean {
  switch (a.type) {
    case "heading":
      return b.type === "heading" && a.level === b.level;
    case "todo":
      return b.type === "todo" && a.checked === b.checked;
    case "code":
      return b.type === "code" && a.language === b.language && !!a.wrap === !!b.wrap;
    case "callout":
      return b.type === "callout" && a.icon === b.icon && (a.image?.blob ?? null) === (b.image?.blob ?? null) && !!a.image?.sealed === !!b.image?.sealed;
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
        (a.widths ?? []).join() === (b.widths ?? []).join()
      );
    default:
      return a.type === b.type;
  }
}
