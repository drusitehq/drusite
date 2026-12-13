// SPDX-License-Identifier: AGPL-3.0-or-later

// The editor's schema: a page is a flat list of blocks, exactly as the core stores it. Every
// block is the same node type; what kind of block it is (paragraph, heading, to-do, …) is an
// attribute, as in the core, so changing it never replaces the node. The one exception is a
// table: one block to the core (its text is its cells, `table.ts`), but rows of cells here, each
// cell holding text, so the cursor moves through them as through any table.

import { type DOMOutputSpec, DOMParser, type Mark, type Node, type ParseRule, Schema, type TagParseRule } from "prosemirror-model";

import type { BlockKind, BlockStyle } from "../core/types";
import { nameOf } from "./names";

export interface BlockAttrs {
  /** The core's ID for the block, a temporary `tmp-…` one until the core has made it, or null. */
  id: string | null;
  kind: BlockKind;
  /** Inside a column, counted from the column (the core's is the column's, plus one, plus this). */
  indent: number;
  /** Its colours and text direction; null for none. */
  style?: BlockStyle | null;
}

export const MAX_INDENT = 8;

/** A mention of a page, as the core holds it: this one character, linked to the page. */
export const MENTION = "\ufffc";

function kindFromDom(el: HTMLElement): BlockKind | null {
  const raw = el.getAttribute("data-kind");
  if (!raw) return null;
  try {
    return JSON.parse(raw) as BlockKind;
  } catch {
    return null;
  }
}

function styleFromDom(el: HTMLElement): BlockStyle | null {
  const style: BlockStyle = {};
  const color = el.getAttribute("data-color");
  const background = el.getAttribute("data-background");
  const dir = el.getAttribute("dir");
  if (color) style.color = color as BlockStyle["color"];
  if (background) style.background = background as BlockStyle["background"];
  if (dir === "ltr" || dir === "rtl") style.dir = dir;
  return Object.keys(style).length ? style : null;
}

function blockAttrs(kind: BlockKind) {
  return (el: HTMLElement): BlockAttrs => ({
    id: el.getAttribute("data-block-id"),
    kind: kindFromDom(el) ?? kind,
    indent: Number(el.getAttribute("data-indent") ?? 0) || 0,
    style: styleFromDom(el),
  });
}

/** A block's colours and direction as DOM attributes. */
export function styleDom(style: BlockStyle | null | undefined, attrs: Record<string, string>): Record<string, string> {
  if (style?.color) attrs["data-color"] = style.color;
  if (style?.background) attrs["data-background"] = style.background;
  if (style?.dir) attrs.dir = style.dir;
  return attrs;
}

function hasParagraphs(el: HTMLElement): boolean {
  return [...el.children].some((c) => c.tagName === "P");
}

/** A pasted list item: numbered inside `<ol>`, a to-do with a checkbox, indented by how deeply it's nested. */
function listItemAttrs(li: HTMLElement): BlockAttrs {
  if (li.hasAttribute("data-kind")) return blockAttrs({ type: "bulleted" })(li);
  const box = li.querySelector<HTMLInputElement>(":scope > input[type=checkbox], :scope > p > input[type=checkbox]");
  let depth = -1;
  for (let p: HTMLElement | null = li; p; p = p.parentElement) if (p.tagName === "UL" || p.tagName === "OL") depth++;
  const kind: BlockKind = box
    ? { type: "todo", checked: box.checked || box.hasAttribute("checked") }
    : li.parentElement?.tagName === "OL"
      ? { type: "numbered" }
      : { type: "bulleted" };
  return { id: null, kind, indent: Math.max(0, Math.min(depth, MAX_INDENT)) };
}

/** A table's attributes from HTML: Drusite's own, or a header row when the first row is headings. */
function tableAttrs(el: HTMLElement): BlockAttrs {
  const own = kindFromDom(el);
  if (own?.type === "table") return blockAttrs(own)(el);
  const rows = [...el.querySelectorAll("tr")].filter((r) => r.closest("table") === el);
  const first = rows[0];
  const headerRow = !!first && (first.parentElement?.tagName === "THEAD" || [...first.children].every((c) => c.tagName === "TH"));
  const body = rows.slice(headerRow ? 1 : 0);
  const headerColumn = body.length > 0 && body.every((r) => r.firstElementChild?.tagName === "TH");
  return { id: null, kind: { type: "table", headerRow, headerColumn }, indent: 0 };
}

export function blockDom(node: Node): DOMOutputSpec {
  const { id, kind, indent, style } = node.attrs as BlockAttrs;
  const attrs: Record<string, string> = styleDom(style, {
    class: `block block-${kind.type}${kind.type === "code" && kind.wrap ? " code-wrap" : ""}${kind.type === "callout" && kind.variant ? ` callout-${kind.variant}` : ""}`,
    "data-kind": JSON.stringify(kind),
    "data-indent": String(indent),
  });
  if (id) attrs["data-block-id"] = id;
  switch (kind.type) {
    case "heading":
      return [kind.level, attrs, 0];
    case "quote":
      return ["blockquote", attrs, 0];
    case "code":
      return ["pre", { ...attrs, spellcheck: "false" }, ["code", 0]];
    default:
      return ["div", attrs, 0];
  }
}

export const schema = new Schema({
  nodes: {
    doc: { content: "(block | table | columns)+" },
    block: {
      content: "inline*",
      marks: "_",
      attrs: {
        id: { default: null },
        kind: { default: { type: "paragraph" } },
        indent: { default: 0 },
        style: { default: null },
      },
      defining: true,
      // Line breaks (Shift-Enter, and every line of a code block) are text. Without this, when the
      // browser edits a block's DOM directly and ProseMirror reads it back, they turn into spaces.
      whitespace: "pre",
      toDOM: blockDom,
      parseDOM: [
        { tag: "[data-kind]", getAttrs: blockAttrs({ type: "paragraph" }) },
        { tag: "h1", getAttrs: blockAttrs({ type: "heading", level: "h1" }) },
        { tag: "h2", getAttrs: blockAttrs({ type: "heading", level: "h2" }) },
        { tag: "h3", getAttrs: blockAttrs({ type: "heading", level: "h3" }) },
        { tag: "h4", getAttrs: blockAttrs({ type: "heading", level: "h3" }) },
        { tag: "h5", getAttrs: blockAttrs({ type: "heading", level: "h3" }) },
        { tag: "h6", getAttrs: blockAttrs({ type: "heading", level: "h3" }) },
        // A quote or list item holding paragraphs (as many apps paste them) becomes one block per
        // paragraph, each keeping the quote's or the item's kind.
        { tag: "blockquote", getAttrs: (el: HTMLElement) => (hasParagraphs(el) ? false : blockAttrs({ type: "quote" })(el)) },
        { tag: "blockquote > p", getAttrs: blockAttrs({ type: "quote" }) },
        { tag: "pre", getAttrs: blockAttrs({ type: "code", language: "" }), preserveWhitespace: "full" },
        { tag: "li", getAttrs: (el: HTMLElement) => (hasParagraphs(el) ? false : listItemAttrs(el)) },
        { tag: "li > p", getAttrs: (el: HTMLElement) => listItemAttrs(el.parentElement!) },
        { tag: "hr", getAttrs: blockAttrs({ type: "divider" }) },
        { tag: "p", getAttrs: blockAttrs({ type: "paragraph" }) },
      ],
    },
    // A table block: the same attributes as any block. Its kind holds the header switches.
    table: {
      content: "table_row+",
      attrs: {
        id: { default: null },
        kind: { default: { type: "table", headerRow: true, headerColumn: false } },
        indent: { default: 0 },
        style: { default: null },
      },
      isolating: true,
      toDOM: (node: Node) => {
        const { id, kind, indent, style } = node.attrs as BlockAttrs;
        const attrs: Record<string, string> = styleDom(style, { class: "block block-table", "data-kind": JSON.stringify(kind), "data-indent": String(indent) });
        if (id) attrs["data-block-id"] = id;
        return ["table", attrs, ["tbody", 0]];
      },
      parseDOM: [{ tag: "table", priority: 60, getAttrs: tableAttrs }],
    },
    // A row of columns side by side: the core's consecutive column blocks at one indent
    // (`indent`), each column here holding the blocks the core has under it.
    columns: {
      content: "column+",
      attrs: { indent: { default: 0 } },
      isolating: true,
      toDOM: (node: Node) => ["div", { class: "columns", "data-indent": String(node.attrs.indent) }, 0],
      parseDOM: [{ tag: "div.columns", priority: 60, getAttrs: (el: HTMLElement) => ({ indent: Number(el.getAttribute("data-indent") ?? 0) || 0 }) }],
    },
    // One column: the core's column block. Its blocks' indents count from it.
    column: {
      content: "(block | table)*",
      attrs: {
        id: { default: null },
        kind: { default: { type: "column" } },
        indent: { default: 0 },
        style: { default: null },
      },
      isolating: true,
      toDOM: (node: Node) => {
        const { id, kind } = node.attrs as BlockAttrs;
        const attrs: Record<string, string> = { class: "column", "data-kind": JSON.stringify(kind) };
        if (id) attrs["data-block-id"] = id;
        return ["div", attrs, 0];
      },
      parseDOM: [{ tag: "div.column", priority: 60, getAttrs: (el: HTMLElement) => ({ id: el.getAttribute("data-block-id"), kind: kindFromDom(el) ?? { type: "column" } }) }],
    },
    table_row: {
      content: "table_cell+",
      toDOM: () => ["tr", 0],
      parseDOM: [{ tag: "tr" }],
    },
    table_cell: {
      content: "inline*",
      marks: "_",
      isolating: true,
      whitespace: "pre",
      toDOM: () => ["td", 0],
      parseDOM: [
        { tag: "td" },
        { tag: "th" },
        // What other apps put inside a cell (paragraphs, lists, a sheet's divs) is the cell's text.
        { tag: "p, div, h1, h2, h3, h4, h5, h6, li, ul, ol, blockquote, pre, [data-kind]", context: "table_cell/", skip: true, priority: 80 },
      ],
    },
    text: { group: "inline" },
    // A formula in a line: to the core, its LaTeX as text with the `math` mark. Shown typeset;
    // a click opens it to edit (`formula.ts`).
    formula: {
      group: "inline",
      inline: true,
      atom: true,
      selectable: true,
      marks: "",
      attrs: { latex: { default: "" } },
      leafText: (n: Node) => String(n.attrs.latex),
      toDOM: (n: Node) => ["span", { class: "formula", "data-formula": String(n.attrs.latex), contenteditable: "false" }, String(n.attrs.latex)],
      parseDOM: [{ tag: "span[data-formula]", priority: 60, getAttrs: (el: HTMLElement) => ({ latex: el.getAttribute("data-formula") ?? "" }) }],
    },
    // A mention of a page (`@Page`): one character to the core, shown as the page's current
    // title, so it follows renames. It takes formatting, but never a link of its own.
    mention: {
      group: "inline",
      inline: true,
      atom: true,
      selectable: true,
      marks: "bold italic underline strikethrough",
      attrs: { page: {} },
      leafText: () => MENTION,
      toDOM: (n: Node) => {
        const page = String(n.attrs.page);
        return ["a", { class: "mention", href: `drusite:page/${page}`, "data-mention": page, contenteditable: "false" }, nameOf(page)];
      },
      parseDOM: [{ tag: "a[data-mention]", priority: 60, getAttrs: (el: HTMLElement) => ({ page: el.getAttribute("data-mention") }) }],
    },
  },
  // `inclusive` matches how the core's marks grow: typing at the end of bold text continues
  // it; code and links don't grow.
  marks: {
    link: {
      attrs: { href: {} },
      inclusive: false,
      // The address shows as a tooltip (a link to a page needs none): see where it goes before it opens.
      toDOM: (m: Mark) => {
        const href = String(m.attrs.href);
        const title = href.startsWith("drusite:page/") ? {} : { title: href };
        return ["a", { href, rel: "noopener noreferrer", target: "_blank", ...title }, 0];
      },
      parseDOM: [{ tag: "a[href]", getAttrs: (el: HTMLElement) => ({ href: el.getAttribute("href") }) }],
    },
    bold: {
      toDOM: () => ["strong", 0],
      parseDOM: [{ tag: "strong" }, { tag: "b" }, { style: "font-weight=bold" }, { style: "font-weight=700" }],
    },
    italic: {
      toDOM: () => ["em", 0],
      parseDOM: [{ tag: "em" }, { tag: "i" }, { style: "font-style=italic" }],
    },
    underline: {
      toDOM: () => ["u", 0],
      parseDOM: [{ tag: "u" }, { style: "text-decoration=underline" }],
    },
    strikethrough: {
      toDOM: () => ["s", 0],
      parseDOM: [{ tag: "s" }, { tag: "del" }, { style: "text-decoration=line-through" }],
    },
    code: {
      inclusive: false,
      // Markdown shortcuts don't fire inside inline code.
      code: true,
      // Code isn't words: no spelling squiggles under it.
      toDOM: () => ["code", { spellcheck: "false" }, 0],
      parseDOM: [{ tag: "code" }],
    },
  },
});

export const blockType = schema.nodes.block!;
export const tableType = schema.nodes.table!;
export const rowType = schema.nodes.table_row!;
export const cellType = schema.nodes.table_cell!;
export const columnsType = schema.nodes.columns!;
export const columnType = schema.nodes.column!;
export const formulaType = schema.nodes.formula!;

/**
 * For pasted HTML. Blocks keep their line breaks, but HTML from elsewhere wraps its source lines
 * wherever it likes, so outside a `<pre>` or Drusite's own blocks its whitespace collapses as a
 * browser would show it.
 */
const isTag = (rule: ParseRule): rule is TagParseRule => "tag" in rule && typeof rule.tag === "string";
export const clipboardParser = new DOMParser(
  schema,
  DOMParser.fromSchema(schema).rules.map((rule): ParseRule => {
    if (isTag(rule) && rule.node === "table_cell" && !rule.skip) return { ...rule, preserveWhitespace: false };
    if (!isTag(rule) || rule.node !== "block" || rule.tag === "pre") return rule;
    return { ...rule, preserveWhitespace: rule.tag === "[data-kind]" ? ("full" as const) : false };
  }),
);

/** The mark keys the core knows, in the order the core reports them. `math` is no mark here: a
 *  formula is a node of its own (`formula`). */
export const MARK_KEYS = ["bold", "italic", "underline", "strikethrough", "code", "link", "math"] as const;
export type MarkKey = (typeof MARK_KEYS)[number];

/** Marks that grow when you type at their end, as in the core. */
export const EXPANDS_AFTER: ReadonlySet<MarkKey> = new Set(["bold", "italic", "underline", "strikethrough"]);
