// SPDX-License-Identifier: AGPL-3.0-or-later

// Markdown in the editor: the inline shortcuts typed as you go (`**bold**`, `` `code` ``,
// `[text](url)`, …) and plain-text Markdown pasted from elsewhere. Block shortcuts typed at the
// start of a line (`# `, `- `, …) are in `commands.ts`. Nothing here adds to the schema: what has
// no mark or block kind (highlight, footnotes) stays as the text that was typed. A pasted pipe
// table is a table (`table.ts`).

import { InputRule } from "prosemirror-inputrules";
import { Fragment, type Mark, type MarkType, type Node, type ResolvedPos, Slice } from "prosemirror-model";

import type { BlockKind } from "../core/types";
import { attrsOf, tableNode } from "./convert";
import { type BlockAttrs, MAX_INDENT, MENTION, blockType, schema } from "./schema";
import { blockDepth } from "./tree";
import { isDelimiterRow, splitRow } from "./table";

const marks = schema.marks;

/** Whether the block at `$pos` is a code block, where no shortcut fires. */
export function inCodeBlock($pos: ResolvedPos): boolean {
  const depth = blockDepth($pos);
  return depth >= 1 && attrsOf($pos.node(depth)).kind.type === "code";
}

/** A code language that would make the block something other than code when exported. */
export function reservedLanguage(lang: string): boolean {
  return lang.toLowerCase().startsWith("drusite-");
}

/**
 * A rule that wraps what's between two delimiters in `types`: the last group of `pattern` is
 * the text, and everything before it in the match the opening delimiter. The delimiters go.
 * Typing after it is plain again, even for marks that otherwise grow.
 */
function markRule(pattern: RegExp, types: MarkType[]): InputRule {
  return new InputRule(
    pattern,
    (state, match, start, end) => {
      if (inCodeBlock(state.doc.resolve(start))) return null;
      const content = match[match.length - 1]!;
      const open = match[0].indexOf(content);
      const textStart = start + open;
      const textEnd = textStart + content.length;
      const tr = state.tr;
      // The closing delimiter is what's already there after the text, plus what was just typed.
      tr.delete(textEnd, end);
      for (const type of types) tr.addMark(textStart, textEnd, type.create());
      tr.delete(start, textStart);
      for (const type of types) tr.removeStoredMark(type);
      return tr;
    },
    { inCodeMark: false },
  );
}

/** `[text](url)`: the text, linked. */
const linkRule = new InputRule(
  /(?<!!)\[([^\]\n]+)\]\(([^()\s]+)\)$/,
  (state, match, start, end) => {
    if (inCodeBlock(state.doc.resolve(start))) return null;
    const [, text, href] = match as unknown as [string, string, string];
    const existing = state.doc.resolve(start).marks().filter((m) => m.type !== marks.link);
    const node = schema.text(text, [...existing, marks.link!.create({ href })]);
    return state.tr.replaceWith(start, end, node).removeStoredMark(marks.link!);
  },
  { inCodeMark: false },
);

/** Trailing punctuation that ends a sentence rather than an address. */
const URL_TAIL = /[.,;:!?'")\]]+$/;

/** A web address followed by a space or punctuation becomes a link to itself. */
const autolinkRule = new InputRule(
  /(?<![\w/:.@-])(https?:\/\/[^\s<>]+)(\s)$/,
  (state, match, start, end) => {
    const $start = state.doc.resolve(start);
    if (inCodeBlock($start)) return null;
    const url = match[1]!.replace(URL_TAIL, "");
    if (url.length <= "https://".length) return null;
    const from = start;
    const to = start + url.length;
    if (state.doc.rangeHasMark(from, to, marks.link!)) return null;
    return state.tr.addMark(from, to, marks.link!.create({ href: url })).insertText(match[2]!, end);
  },
  { inCodeMark: false },
);

/** The web address just before the cursor, not linked yet: linked, for Enter after it. */
export function autolinkBefore(state: import("prosemirror-state").EditorState): import("prosemirror-state").Transaction | null {
  const { $cursor } = state.selection as import("prosemirror-state").TextSelection;
  if (!$cursor || inCodeBlock($cursor) || marks.code!.isInSet($cursor.marks())) return null;
  const before = $cursor.parent.textBetween(Math.max(0, $cursor.parentOffset - 500), $cursor.parentOffset, undefined, "\ufffc");
  const m = /(?<![\w/:.@-])(https?:\/\/[^\s<>]+)$/.exec(before);
  if (!m) return null;
  const url = m[1]!.replace(URL_TAIL, "");
  if (url.length <= "https://".length) return null;
  const from = $cursor.pos - m[1]!.length;
  const to = from + url.length;
  if (state.doc.rangeHasMark(from, to, marks.link!)) return null;
  return state.tr.addMark(from, to, marks.link!.create({ href: url }));
}

// The opening delimiter can't follow a letter, digit or another of itself, nor a path's or an
// address's punctuation (`/ \ . : =`), and the text can't start or end with a space: so
// `snake_case_word`, `2*3*4`, `a ** b`, `/usr/_local_/bin` and `https://x.com/_a_` stay as they are.
const TEXT = (d: string) => `([^${d}\\s](?:[^${d}\\n]*[^${d}\\s])?)`;
const NOT_AFTER = (d: string) => `(?<![\\w${d}/\\\\.:=])`;

/**
 * The inline shortcuts, most specific first. Each fires when its closing delimiter is typed, as
 * in Notion and Typora, and what's typed after it is plain.
 */
export function inlineRules(): InputRule[] {
  const b = marks.bold!;
  const i = marks.italic!;
  return [
    // Inline code: anything between single backticks, not ``` (that's a code block), after
    // anything but a letter or digit.
    markRule(/(?<![`\w])`([^`\n]+)`$/, [marks.code!]),
    markRule(new RegExp(`${NOT_AFTER("*")}\\*\\*\\*${TEXT("*")}\\*\\*\\*$`), [b, i]),
    markRule(new RegExp(`${NOT_AFTER("_")}___${TEXT("_")}___$`), [b, i]),
    markRule(new RegExp(`${NOT_AFTER("*")}\\*\\*${TEXT("*")}\\*\\*$`), [b]),
    markRule(new RegExp(`${NOT_AFTER("_")}__${TEXT("_")}__$`), [b]),
    markRule(new RegExp(`${NOT_AFTER("*")}\\*${TEXT("*")}\\*$`), [i]),
    markRule(new RegExp(`${NOT_AFTER("_")}_${TEXT("_")}_$`), [i]),
    markRule(new RegExp(`${NOT_AFTER("~")}~~${TEXT("~")}~~$`), [marks.strikethrough!]),
    linkRule,
    autolinkRule,
  ];
}

// ---------------------------------------------------------------------------------------------
// Pasting plain-text Markdown.

interface Span {
  text: string;
  marks: readonly Mark[];
}

const INLINE: { re: RegExp; apply: (m: RegExpExecArray, outer: readonly Mark[]) => Span[] }[] = [
  // Code spans first: nothing inside them is Markdown.
  { re: /(`+)([^`]|[^`][\s\S]*?[^`])\1(?!`)/, apply: (m, outer) => [{ text: m[2]!.replace(/^ (.*) $/, "$1"), marks: add(outer, marks.code!) }] },
  { re: /\\([\\`*_{}[\]()#+\-.!~|>])/, apply: (m, outer) => [{ text: m[1]!, marks: outer }] },
  {
    // `[text](url)`, `[text](<url with spaces>)`, `[text](url "title")`; a link titled
    // `mention` to a page is a mention of it, as Drusite writes them.
    re: /(?<!!)\[([^\]\n]+)\]\((<[^>\n]*>|[^()\s]+)(?:\s+"([^"]*)")?\)/,
    apply: (m, outer) => {
      const href = m[2]!.replace(/^<(.*)>$/, "$1");
      if (m[3] === "mention" && /^drusite:page\/[\w-]+$/.test(href)) return [{ text: MENTION, marks: add(outer, marks.link!.create({ href })) }];
      return spans(m[1]!, add(outer, marks.link!.create({ href })));
    },
  },
  { re: /<(https?:\/\/[^\s<>]+|mailto:[^\s<>]+)>/, apply: (m, outer) => [{ text: m[1]!.replace(/^mailto:/, ""), marks: add(outer, marks.link!.create({ href: m[1]! })) }] },
  { re: new RegExp(`(?<![\\w*\\\\])\\*\\*\\*${TEXT("*")}\\*\\*\\*(?![\\w*])`), apply: (m, o) => spans(m[1]!, add(add(o, marks.bold!), marks.italic!)) },
  { re: new RegExp(`(?<![\\w_\\\\])___${TEXT("_")}___(?![\\w_])`), apply: (m, o) => spans(m[1]!, add(add(o, marks.bold!), marks.italic!)) },
  { re: new RegExp(`(?<![\\w*\\\\])\\*\\*${TEXT("*")}\\*\\*(?![\\w*])`), apply: (m, o) => spans(m[1]!, add(o, marks.bold!)) },
  { re: new RegExp(`(?<![\\w_\\\\])__${TEXT("_")}__(?![\\w_])`), apply: (m, o) => spans(m[1]!, add(o, marks.bold!)) },
  { re: new RegExp(`(?<![\\w*\\\\])\\*${TEXT("*")}\\*(?![\\w*])`), apply: (m, o) => spans(m[1]!, add(o, marks.italic!)) },
  { re: new RegExp(`(?<![\\w_\\\\])_${TEXT("_")}_(?![\\w_])`), apply: (m, o) => spans(m[1]!, add(o, marks.italic!)) },
  { re: new RegExp(`(?<![\\w~\\\\])~~${TEXT("~")}~~(?![\\w~])`), apply: (m, o) => spans(m[1]!, add(o, marks.strikethrough!)) },
  {
    re: /(?<![\w/:.@-])https?:\/\/[^\s<>]+/,
    apply: (m, outer) => {
      const url = m[0].replace(URL_TAIL, "");
      const rest = m[0].slice(url.length);
      const linked = outer.some((x) => x.type === marks.link) ? outer : add(outer, marks.link!.create({ href: url }));
      return rest ? [{ text: url, marks: linked }, ...spans(rest, outer)] : [{ text: url, marks: linked }];
    },
  },
];

function add(set: readonly Mark[], mark: Mark | MarkType): readonly Mark[] {
  const m = "create" in mark ? mark.create() : mark;
  return m.addToSet(set);
}

/** Inline Markdown as spans of text with marks: the earliest match wins, then the rest. */
function spans(text: string, outer: readonly Mark[] = []): Span[] {
  const out: Span[] = [];
  let rest = text;
  while (rest.length > 0) {
    let best: { m: RegExpExecArray; rule: (typeof INLINE)[number] } | null = null;
    for (const rule of INLINE) {
      const m = rule.re.exec(rest);
      if (m && (!best || m.index < best.m.index)) best = { m, rule };
    }
    if (!best) {
      out.push({ text: rest, marks: outer });
      break;
    }
    if (best.m.index > 0) out.push({ text: rest.slice(0, best.m.index), marks: outer });
    out.push(...best.rule.apply(best.m, outer));
    rest = rest.slice(best.m.index + best.m[0].length);
  }
  return out;
}

function inlineNodes(text: string): Node[] {
  return spans(text)
    .filter((s) => s.text.length > 0)
    .map((s) => {
      const link = s.marks.find((m) => m.type === marks.link);
      if (s.text === MENTION && link) {
        const page = String(link.attrs.href).slice("drusite:page/".length);
        return schema.nodes.mention!.create({ page }, null, s.marks.filter((m) => m !== link && m.type !== marks.code));
      }
      return schema.text(s.text, s.marks);
    });
}

/** A pipe table's cell: inline Markdown, `<br>` a line break. */
function cellNodes(text: string): Node[] {
  return text
    .split(/<br\s*\/?>/i)
    .flatMap((line, i) => (i > 0 ? [schema.text("\n"), ...inlineNodes(line)] : inlineNodes(line)))
    .filter((n) => !n.isText || n.text !== "");
}

/** A table from text that's a pipe table and nothing else, as a code block may hold one. */
export function tableFromMarkdown(text: string, attrs: Partial<BlockAttrs> = {}): Node | null {
  const lines = text.replace(/\r\n?/g, "\n").split("\n").filter((l) => l.trim() !== "");
  const found = lines.length ? pipeTableAt(lines, 0) : null;
  if (!found || found.end !== lines.length - 1) return null;
  return found.node.type.create({ ...found.node.attrs, ...attrs }, found.node.content);
}

/** The pipe table starting at line `i` (its header row, then the delimiter row): its node and its last line. */
function pipeTableAt(lines: string[], i: number): { node: Node; end: number } | null {
  const head = lines[i]!;
  if (!head.includes("|") || i + 1 >= lines.length || !isDelimiterRow(lines[i + 1]!)) return null;
  const first = splitRow(head);
  if (!first) return null;
  const rows = [first];
  let j = i + 2;
  for (; j < lines.length; j++) {
    const row = lines[j]!.trim() ? splitRow(lines[j]!) : null;
    if (!row) break;
    rows.push(row);
  }
  const node = tableNode(
    { id: null, kind: { type: "table", headerRow: true, headerColumn: false }, indent: 0 },
    rows.map((r) => r.map(cellNodes)),
  );
  return { node, end: j - 1 };
}

function block(kind: BlockKind, indent: number, content: Node[] | Fragment): Node {
  return blockType.create({ id: null, kind, indent }, content);
}

/** How many columns of leading space, a tab counting as four. */
function leading(line: string): number {
  let n = 0;
  for (const c of line) {
    if (c === " ") n += 1;
    else if (c === "\t") n += 4;
    else break;
  }
  return n;
}

/**
 * Plain-text Markdown as blocks. Every line is a block, as for any pasted text; a line that
 * starts like a heading, a list item, a to-do, a quote or a divider gets that kind, fenced code
 * becomes a code block, and inline Markdown becomes marks. Nested list items are indented.
 */
export function parseMarkdown(text: string): Node[] {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const out: Node[] = [];
  // The leading space of each open list level, for nesting.
  const levels: number[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    if (line.trim() === "") continue;
    const fence = /^\s*(`{3,}|~{3,})\s*([^\s`]*)\s*$/.exec(line);
    if (fence) {
      const body: string[] = [];
      let j = i + 1;
      // Closed by a line of the same mark, at least as long.
      const mark = fence[1]![0]!;
      const closes = (l: string) => {
        const t = l.trim();
        return t.length >= fence[1]!.length && [...t].every((c) => c === mark);
      };
      while (j < lines.length && !closes(lines[j]!)) body.push(lines[j++]!);
      const lang = reservedLanguage(fence[2]!) ? "" : fence[2]!;
      const code = body.join("\n");
      out.push(block({ type: "code", language: lang }, 0, code ? [schema.text(code)] : []));
      i = j;
      levels.length = 0;
      continue;
    }
    const table = pipeTableAt(lines, i);
    if (table) {
      out.push(table.node);
      i = table.end;
      levels.length = 0;
      continue;
    }
    if (/^\s{0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) {
      out.push(block({ type: "divider" }, 0, []));
      levels.length = 0;
      continue;
    }
    const heading = /^\s{0,3}(#{1,6})\s+(.*?)(?:\s+#+)?\s*$/.exec(line);
    if (heading) {
      const level = `h${Math.min(heading[1]!.length, 3)}` as "h1" | "h2" | "h3";
      out.push(block({ type: "heading", level }, 0, inlineNodes(heading[2]!)));
      levels.length = 0;
      continue;
    }
    const quote = /^\s{0,3}>\s?(.*)$/.exec(line);
    if (quote) {
      out.push(block({ type: "quote" }, 0, inlineNodes(quote[1]!)));
      levels.length = 0;
      continue;
    }
    const item = /^(\s*)([-*+]|\d{1,9}[.)])\s+(?:\[([ xX])\]\s+)?(.*)$/.exec(line);
    if (item) {
      const width = leading(item[1]!);
      while (levels.length > 0 && levels[levels.length - 1]! > width) levels.pop();
      if (levels.length === 0 || levels[levels.length - 1]! < width) levels.push(width);
      const indent = Math.min(levels.length - 1, MAX_INDENT);
      const kind: BlockKind =
        item[3] !== undefined
          ? { type: "todo", checked: item[3] !== " " }
          : /\d/.test(item[2]!)
            ? { type: "numbered" }
            : { type: "bulleted" };
      out.push(block(kind, indent, inlineNodes(item[4]!)));
      continue;
    }
    levels.length = 0;
    out.push(block({ type: "paragraph" }, 0, inlineNodes(line.trim())));
  }
  return out;
}

/**
 * The editor's `clipboardTextParser`: pasted plain text read as Markdown. In a code block, or
 * with Shift held for a plain paste, it's left as text. One line pasted into a block that
 * already has text keeps its block shortcuts as typed and only gets its inline marks.
 */
export function pasteMarkdown(text: string, $context: ResolvedPos, plain: boolean): Slice {
  const lines = text.replace(/\r\n?/g, "\n");
  if (plain || inCodeBlock($context)) {
    if (inCodeBlock($context)) return new Slice(Fragment.from(schema.text(lines)), 0, 0);
    const blocks = lines
      .split("\n")
      .filter((l) => l.length > 0)
      .map((l) => block({ type: "paragraph" }, 0, [schema.text(l)]));
    return blocks.length ? new Slice(Fragment.from(blocks), 1, 1) : Slice.empty;
  }
  const single = !lines.trim().includes("\n");
  const depth = blockDepth($context);
  const here = depth >= 1 ? $context.node(depth) : null;
  if (single && here && here.content.size > 0) {
    const nodes = inlineNodes(lines.trim());
    return nodes.length ? new Slice(Fragment.from(nodes), 0, 0) : Slice.empty;
  }
  const blocks = parseMarkdown(lines);
  if (blocks.length === 0) return Slice.empty;
  // A single plain paragraph goes into the block where it's pasted; anything else is blocks.
  const only = blocks.length === 1 ? attrsOf(blocks[0]!).kind.type : null;
  if (only === "paragraph") return new Slice(blocks[0]!.content, 0, 0);
  return new Slice(Fragment.from(blocks), 0, 0);
}
