// SPDX-License-Identifier: AGPL-3.0-or-later

// Version history for the in-memory core: a snapshot of a page after each change, grouped and
// compared the way the Rust core does it (`crates/drusite-core/src/history.rs`). Enough for the
// UI's tests; it keeps no Loro history.

import type {
  Author,
  BlockKind,
  BlockStatus,
  DiffSpan,
  FieldChange,
  History,
  HistoryVersion,
  PageId,
  Property,
  VersionBlock,
  VersionKind,
  VersionView,
} from "./types";

export interface Snap {
  /** Unix seconds. */
  at: number;
  title: string;
  blocks: { id: string; kind: BlockKind; indent: number; text: string }[];
  properties: Property[];
  kind: "edit" | "restore";
  /** For a restore: when the version put back was made. */
  from?: number;
}

const YOU: Author = { name: "You", email: null, device: "This device", you: true, agent: null };

export class MemoryHistory {
  private readonly snaps = new Map<PageId, Snap[]>();
  private readonly names = new Map<string, string>();
  /** Seconds added to the clock: tests move time on with `advance`. */
  private offset = 0;

  now(): number {
    return Math.floor(Date.now() / 1000) + this.offset;
  }

  advance(seconds: number): void {
    this.offset += seconds;
  }

  record(page: PageId, snap: Omit<Snap, "at" | "kind"> & Partial<Pick<Snap, "kind" | "from">>): void {
    const list = this.snaps.get(page) ?? [];
    const copy: Snap = {
      at: this.now(),
      title: snap.title,
      blocks: snap.blocks.map((b) => ({ ...b })),
      properties: snap.properties.map((p) => ({ ...p })),
      kind: snap.kind ?? "edit",
      ...(snap.from !== undefined ? { from: snap.from } : {}),
    };
    const last = list[list.length - 1];
    if (last && JSON.stringify({ ...last, at: 0 }) === JSON.stringify({ ...copy, at: 0 })) return;
    list.push(copy);
    this.snaps.set(page, list);
  }

  forget(page: PageId): void {
    this.snaps.delete(page);
  }

  private list(page: PageId): Snap[] {
    return this.snaps.get(page) ?? [];
  }

  /** Part of the list, as the Rust core gives it: the newest, or those before a version. */
  history(page: PageId, window: number, part: { before?: string | null; limit?: number | null; onlyNamed?: boolean } = {}): History {
    const all = this.all(page, window);
    const from = part.before ? all.findIndex((v) => v.id === part.before) + 1 : 0;
    if (part.before && from === 0) throw { code: "invalid", message: "That isn't a version of this page." };
    const rest = all.slice(from).filter((v) => !part.onlyNamed || v.named);
    const limit = Math.min(Math.max(part.limit ?? 50, 1), 200);
    return { versions: rest.slice(0, limit), earlier: rest.length > limit };
  }

  private all(page: PageId, window: number): HistoryVersion[] {
    const list = this.list(page);
    const groups: { last: number; at: number; kind: Snap["kind"]; from?: number; changes: number }[] = [];
    list.forEach((s, i) => {
      const g = groups[groups.length - 1];
      if (g && s.kind === "edit" && g.kind === "edit" && window > 0 && s.at - g.at <= window) {
        g.last = i;
        g.at = s.at;
        g.changes += 1;
        return;
      }
      groups.push({ last: i, at: s.at, kind: s.kind, ...(s.from !== undefined ? { from: s.from } : {}), changes: 1 });
    });
    const versions: HistoryVersion[] = groups.map((g, n) => {
      const id = `${page}@${g.last}`;
      const kind: VersionKind =
        g.kind === "restore" ? { type: "restore", from: g.from ?? 0 } : n === 0 ? { type: "created" } : { type: "edit" };
      const name = this.names.get(id);
      return {
        id,
        at: g.at,
        author: YOU,
        devices: [],
        kind,
        named: name ? { name, by: "You" } : null,
        current: n === groups.length - 1,
        changes: g.changes,
      };
    });
    return versions.reverse();
  }

  private at(page: PageId, id: string): Snap {
    const [p, n] = id.split("@");
    const snap = p === page ? this.list(page)[Number(n)] : undefined;
    if (!snap) throw { code: "invalid", message: "That isn't a version of this page." };
    return snap;
  }

  version(page: PageId, id: string, compare: string | null, window: number | null = null): VersionView {
    const s = this.at(page, id);
    const all = compare || window === null ? [] : this.all(page, window);
    const before = compare ?? all[all.findIndex((v) => v.id === id) + 1]?.id;
    const base = before ? this.at(page, before) : null;
    const blocks = diffBlocks(base?.blocks ?? null, s.blocks);
    const oldTitle = base && base.title !== s.title ? base.title : null;
    const fields: FieldChange[] = [];
    if (base) {
      const names = new Set([...base.properties, ...s.properties].map((p) => p.name));
      for (const name of [...names].sort()) {
        const a = base.properties.find((p) => p.name === name);
        const b = s.properties.find((p) => p.name === name);
        const show = (p?: Property) => (p ? String(p.value.value) : null);
        if (show(a) !== show(b)) fields.push({ name, old: show(a), new: show(b) });
      }
    }
    const changes = blocks.filter((b) => b.status !== "same").length + fields.length + (oldTitle !== null ? 1 : 0);
    return { id, title: s.title, oldTitle, fields, blocks, shapes: [], changes };
  }

  /** The snapshot to restore, labelled as a restore of the version it came from. */
  restoring(page: PageId, id: string): Snap {
    return this.at(page, id);
  }

  name(page: PageId, id: string, name: string | null): void {
    this.at(page, id);
    const n = name?.trim().slice(0, 80) ?? "";
    if (n) this.names.set(id, n);
    else this.names.delete(id);
  }
}

function spanOf(text: string, op: string): DiffSpan[] {
  return [{ text, op }];
}

/** A character diff (longest common subsequence), merged into runs. */
export function diffText(a: string, b: string): DiffSpan[] {
  if (a === b) return spanOf(b, "same");
  const n = a.length;
  const m = b.length;
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) dp[i]![j] = a[i] === b[j] ? dp[i + 1]![j + 1]! + 1 : Math.max(dp[i + 1]![j]!, dp[i]![j + 1]!);
  }
  const out: DiffSpan[] = [];
  const push = (text: string, op: string) => {
    const last = out[out.length - 1];
    if (last && last.op === op) last.text += text;
    else out.push({ text, op });
  };
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) {
      push(a[i]!, "same");
      i++;
      j++;
    } else if (j < m && (i === n || dp[i]![j + 1]! >= dp[i + 1]![j]!)) {
      push(b[j]!, "ins");
      j++;
    } else {
      push(a[i]!, "del");
      i++;
    }
  }
  return out;
}

function diffBlocks(old: Snap["blocks"] | null, now: Snap["blocks"]): VersionBlock[] {
  const block = (b: Snap["blocks"][number], status: BlockStatus, spans: DiffSpan[], wasKind: BlockKind | null = null): VersionBlock => ({
    id: b.id,
    kind: b.kind,
    indent: b.indent,
    status,
    wasKind,
    spans,
  });
  if (!old) return now.map((b) => block(b, "same", spanOf(b.text, "same")));
  const olds = new Map(old.map((b) => [b.id, b]));
  const news = new Set(now.map((b) => b.id));
  const out: VersionBlock[] = [];
  const removedAfter = new Map<string | null, Snap["blocks"]>();
  let prev: string | null = null;
  for (const b of old) {
    if (!news.has(b.id)) removedAfter.set(prev, [...(removedAfter.get(prev) ?? []), b]);
    else prev = b.id;
  }
  const pushRemoved = (after: string | null) => {
    for (const b of removedAfter.get(after) ?? []) out.push(block(b, "removed", spanOf(b.text, "del")));
  };
  pushRemoved(null);
  const keptOld = old.filter((b) => news.has(b.id)).map((b) => b.id);
  const keptNew = now.filter((b) => olds.has(b.id)).map((b) => b.id);
  for (const b of now) {
    const o = olds.get(b.id);
    if (!o) {
      out.push(block(b, "added", spanOf(b.text, "ins")));
      continue;
    }
    const spans = diffText(o.text, b.text);
    const kindChanged = JSON.stringify(o.kind) !== JSON.stringify(b.kind);
    const moved = keptOld.indexOf(b.id) !== keptNew.indexOf(b.id);
    const changed = spans.some((s) => s.op !== "same") || kindChanged || o.indent !== b.indent;
    out.push(block(b, changed ? "changed" : moved ? "moved" : "same", spans, kindChanged ? o.kind : null));
    pushRemoved(b.id);
  }
  return out;
}
