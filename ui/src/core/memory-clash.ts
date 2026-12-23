// SPDX-License-Identifier: AGPL-3.0-or-later

// Two entries side by side and made one, and the lines they answer differently, for the in-memory
// core: a plain version of drusite-crdt's page/join and page/clash.

import type { Block, BlockId, Clash, ComparedLine, DiffSpan, SettledClash, VersionBlock } from "./types";

export const textOf = (b: Block): string => b.spans.map((s) => s.text).join("");

/** The kind without a tick, which can differ. */
const kindOf = (b: Block): string => JSON.stringify(b.kind.type === "todo" ? { type: "todo" } : { ...b.kind, type: b.kind.type });

const same = (a: Block, b: Block): boolean => kindOf(a) === kindOf(b) && textOf(a) === textOf(b);

/** Both answer the same: one isn't filled in, or they start with the same label. */
function alike(a: Block, b: Block): boolean {
  if (same(a, b)) return true;
  if (kindOf(a) !== kindOf(b) || a.kind.type === "heading") return false;
  const [x, y] = [textOf(a).trim(), textOf(b).trim()];
  if (x.startsWith(y) || y.startsWith(x)) return true;
  let n = 0;
  while (n < x.length && x[n] === y[n]) n += 1;
  return x.slice(0, n).includes(":");
}

export interface Row {
  a: Block | null;
  b: Block | null;
  same: boolean;
}

function inOrder(a: Block[], b: Block[], fits: (x: Block, y: Block) => boolean): [number, number][] {
  const best = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i -= 1)
    for (let j = b.length - 1; j >= 0; j -= 1) best[i]![j] = Math.max(best[i + 1]![j]!, best[i]![j + 1]!, fits(a[i]!, b[j]!) ? best[i + 1]![j + 1]! + 1 : 0);
  const found: [number, number][] = [];
  for (let i = 0, j = 0; i < a.length && j < b.length; ) {
    if (fits(a[i]!, b[j]!) && best[i]![j] === best[i + 1]![j + 1]! + 1) found.push([i++, j++]);
    else if (best[i + 1]![j]! >= best[i]![j + 1]!) i += 1;
    else j += 1;
  }
  return found;
}

function heading(blocks: Block[], from: number, to: number): number {
  const at = blocks.slice(from, to).findIndex((b) => b.kind.type === "heading");
  return at < 0 ? to : from + at;
}

export function rows(a: Block[], b: Block[]): Row[] {
  const out: Row[] = [];
  let [i, j] = [0, 0];
  for (const [ai, bj] of [...inOrder(a, b, (x, y) => same(x, y) && textOf(x).trim() !== ""), [a.length, b.length] as [number, number]]) {
    const [left, right] = [a.slice(i, ai), b.slice(j, bj)];
    let [x, y] = [0, 0];
    for (const [px, py] of [...inOrder(left, right, alike), [left.length, right.length] as [number, number]]) {
      // What only one has stays in its section: up to the first new heading of either, then the rest.
      const [hx, hy] = [heading(left, x, px), heading(right, y, py)];
      for (const l of left.slice(x, hx)) out.push({ a: l, b: null, same: false });
      for (const r of right.slice(y, hy)) out.push({ a: null, b: r, same: false });
      for (const l of left.slice(hx, px)) out.push({ a: l, b: null, same: false });
      for (const r of right.slice(hy, py)) out.push({ a: null, b: r, same: false });
      if (px < left.length) out.push({ a: left[px]!, b: right[py]!, same: same(left[px]!, right[py]!) });
      [x, y] = [px + 1, py + 1];
    }
    if (ai < a.length) out.push({ a: a[ai]!, b: b[bj]!, same: true });
    [i, j] = [ai + 1, bj + 1];
  }
  return out;
}

/** `text` by word, with what `other` doesn't have marked. */
function highlight(text: string, other: string): DiffSpan[] {
  const words = (s: string) => s.match(/\s+|\S+/g) ?? [];
  const has = new Set(words(other));
  const out: DiffSpan[] = [];
  for (const w of words(text)) {
    const op = has.has(w) ? "same" : "ins";
    const last = out.at(-1);
    if (last?.op === op) last.text += w;
    else out.push({ text: w, op });
  }
  return out;
}

export function compared(a: Block[], b: Block[]): ComparedLine[] {
  const line = (x: Block, other: Block | null, alikeKind: boolean): VersionBlock => ({
    id: x.id,
    kind: x.kind,
    indent: x.indent,
    status: alikeKind ? "same" : other ? "changed" : "added",
    wasKind: null,
    spans: alikeKind ? [{ text: textOf(x), op: "same" }] : other ? highlight(textOf(x), textOf(other)) : [{ text: textOf(x), op: "ins" }],
  });
  return rows(a, b).map((r) => {
    const equal = r.same && JSON.stringify(r.a?.kind) === JSON.stringify(r.b?.kind);
    return { left: r.a && line(r.a, r.b, equal), right: r.b && line(r.b, r.a, equal) };
  });
}

/** The lines of a page with more than one answer, by which of its blocks they are. */
export class Clashes {
  private open: { id: string; blocks: BlockId[] }[] = [];
  private readonly chosen = new Map<string, string>();

  add(blocks: BlockId[]): void {
    this.chosen.delete(blocks.at(-1)!);
    this.open.push({ id: blocks.at(-1)!, blocks });
  }

  /** Those still there, and still different. */
  list(page: Block[]): Clash[] {
    return this.open.flatMap(({ id, blocks }) => {
      const there = page.filter((b) => blocks.includes(b.id));
      if (new Set(there.map((b) => textOf(b).trim())).size < 2) return [];
      const first = page.findIndex((b) => b.id === there[0]!.id);
      const heading = page.slice(0, first).findLast((b) => b.kind.type === "heading");
      return [
        {
          id,
          block: there[0]!.id,
          under: heading ? textOf(heading) : null,
          answers: there.map((b, i) => ({
            id: b.id,
            kind: b.kind,
            spans: highlight(textOf(b), textOf(there[i === 0 ? 1 : 0]!)),
            author: { name: "You", email: null, device: i === 0 ? "This device" : "Phone", you: true, agent: null },
            at: 0,
          })),
        },
      ];
    });
  }

  settle(id: string, keep: string | null): { id: string; blocks: BlockId[] } | undefined {
    const at = this.open.findIndex((c) => c.id === id);
    if (at >= 0 && keep !== null) this.chosen.set(id, keep);
    return at < 0 ? undefined : this.open.splice(at, 1)[0];
  }

  get settled(): SettledClash[] {
    return [...this.chosen].map(([id, keep]) => ({ id, keep }));
  }
}
