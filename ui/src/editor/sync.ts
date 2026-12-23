// SPDX-License-Identifier: AGPL-3.0-or-later

// Keeping the core's copy of the open page in step with what ProseMirror shows.
//
// The page's document lives in the core. ProseMirror applies an edit at once, so typing never
// waits on IPC; the binding then works out which blocks the edit touched (`region.ts`), turns
// the change into the core's edits (`diff.ts`) and queues them. The queue sends one batch at a
// time, in order. Blocks ProseMirror creates get a temporary ID until the core answers with the
// real one; an edit that needs a block's real ID waits for it.

import type { Node } from "prosemirror-model";
import { Plugin, PluginKey, type EditorState, type Transaction } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { Block, Edit, PagePatch, PageView } from "../core/types";
import { docNode } from "./convert";
import { type LocalEdit, diffBlocks } from "./diff";
import { patchDoc } from "./patch";
import { blocksIn, changedRegion } from "./region";
import { MAX_INDENT, columnType } from "./schema";
import { findBlock, setCoreIndent } from "./tree";

/** Transaction meta for changes that came from the core: never sent back to it. */
export const FROM_CORE = "drusite-from-core";

let tmpCounter = 0;
export function tmpId(): string {
  tmpCounter += 1;
  return `tmp-${tmpCounter}`;
}

const isFromCore = (tr: Transaction) => tr.getMeta(FROM_CORE) === true;

/**
 * Gives every block a usable ID: a block ProseMirror created (Enter, paste, undo of a delete)
 * or copied (whose ID is now on two blocks) gets a fresh temporary one. Also keeps indents from
 * skipping a level, as the core does.
 */
export const idPlugin = new Plugin({
  key: new PluginKey("drusite-ids"),
  appendTransaction(transactions, oldState, newState) {
    if (transactions.every(isFromCore)) return null;
    const steps = transactions.filter((t) => !isFromCore(t)).flatMap((t) => t.steps);
    const region = changedRegion(oldState.doc, newState.doc, steps);
    if (!region) return null;
    const oldIds = new Set(blocksIn(oldState.doc, region.start, region.oldEnd).map((item) => item.id));
    const seen = new Set<string>();
    let tr: Transaction | null = null;
    const before = region.start > 0 ? blocksIn(newState.doc, region.start - 1, region.start) : [];
    let prevIndent = before.length ? before[before.length - 1]!.indent : -1;
    // The indent of the row of columns just before, while the blocks are still in it: a block of
    // the page after a row can't go deeper than the row, or the core would read it as its last column's.
    let rowIndent: number | null = before.length && before[before.length - 1]!.base > 0 ? before[before.length - 1]!.base - 1 : null;
    for (const item of blocksIn(newState.doc, region.start, region.newEnd)) {
      const { id, indent, pos } = item;
      const inRow = item.base > 0 || item.node.type === columnType;
      if (id === null || !oldIds.has(id) || seen.has(id)) {
        tr ??= newState.tr;
        tr.setNodeAttribute(pos, "id", tmpId());
      } else {
        seen.add(id);
      }
      // A column's indent is its row's; the blocks in a column are kept inside it.
      const limit = !inRow && rowIndent !== null ? rowIndent : Math.min(prevIndent + 1, MAX_INDENT);
      rowIndent = inRow ? (item.node.type === columnType ? indent : item.base - 1) : null;
      const shown = item.node.type === columnType ? indent : Math.max(item.base, Math.min(indent, limit));
      if (shown !== indent) {
        tr ??= newState.tr;
        tr.setNodeAttribute(pos, "indent", shown - item.base);
      }
      prevIndent = shown;
    }
    return tr;
  },
});

function idsIn(edit: Edit): string[] {
  const out: string[] = [];
  if ("block" in edit) out.push(edit.block);
  if ("after" in edit && edit.after !== null) out.push(edit.after);
  return out;
}

function withIds(edit: Edit, resolve: (id: string) => string): Edit {
  const e = { ...edit } as Edit & { block?: string; after?: string | null };
  if (e.block !== undefined) e.block = resolve(e.block);
  if (e.after !== undefined && e.after !== null) e.after = resolve(e.after);
  return e;
}

export { findBlock } from "./tree";

/**
 * Makes the page a draft stands for (a journal day not written in yet): its ID, and its view
 * as the core made it.
 */
export type Materialize = () => Promise<PageView>;

/** Whether two lists of blocks show the same thing: kinds, indents and text, in order. */
function sameShape(a: Block[], b: Block[]): boolean {
  const text = (x: Block) => x.spans.map((s) => s.text).join("");
  return (
    a.length === b.length &&
    a.every((x, i) => JSON.stringify(x.kind) === JSON.stringify(b[i]!.kind) && x.indent === b[i]!.indent && text(x) === text(b[i]!))
  );
}

/** The binding for one open page. */
export class PageSync {
  private queue: LocalEdit[] = [];
  private sending: Promise<void> | null = null;
  private readonly alias = new Map<string, string>();
  private view: EditorView | null = null;
  /** The number of edits sent to the core, for tests and diagnostics. */
  sent = 0;
  /** The page, once it exists: a draft's is made by the first edit (`materialize`). */
  page: string;
  private making: Promise<string> | null = null;

  /**
   * A draft (`materialize` given) is a page that doesn't exist yet, shown from `blocks`. The
   * first change makes it: the page made has the same blocks under its own IDs, which take
   * the draft's place, so the change lands where it was made.
   */
  constructor(
    private readonly client: CoreClient,
    page: string,
    private readonly onError: (error: unknown) => void = (e) => console.error(e),
    private materialize: Materialize | null = null,
    private readonly blocks: Block[] = [],
  ) {
    this.page = page;
  }

  /** The page's ID, making the page first if it's a draft. */
  ready(): Promise<string> {
    if (!this.materialize) return Promise.resolve(this.page);
    this.making ??= this.make(this.materialize);
    return this.making;
  }

  private async make(materialize: Materialize): Promise<string> {
    let made: PageView;
    try {
      made = await materialize();
    } catch (error) {
      this.making = null;
      throw error;
    }
    this.page = made.id;
    this.materialize = null;
    if (sameShape(this.blocks, made.blocks)) {
      this.blocks.forEach((b, i) => this.alias.set(b.id, made.blocks[i]!.id));
      // The editor's blocks take the page's IDs.
      const view = this.view;
      if (view) {
        const tr = view.state.tr;
        for (const [draft, real] of this.alias) {
          const pos = findBlock(tr.doc, draft);
          if (pos !== null) tr.setNodeAttribute(pos, "id", real);
        }
        if (tr.docChanged) view.dispatch(tr.setMeta(FROM_CORE, true).setMeta("addToHistory", false));
      }
    } else {
      // Not what the draft showed (another device wrote the day first): show the page as it
      // is. What was typed into the draft can't be placed in it, so it goes.
      this.queue = [];
      this.replace(made.blocks);
    }
    return made.id;
  }

  attach(view: EditorView): void {
    this.view = view;
  }

  /** ProseMirror's `dispatchTransaction`: apply, then queue what changed for the core. */
  dispatch(tr: Transaction): void {
    const view = this.view;
    if (!view) return;
    const before = view.state;
    const { state, transactions } = before.applyTransaction(tr);
    view.updateState(state);
    if (!transactions.some((t) => t.docChanged) || transactions.every(isFromCore)) return;
    this.record(before, state, transactions);
  }

  private record(before: EditorState, after: EditorState, transactions: readonly Transaction[]): void {
    const steps = transactions.filter((t) => !isFromCore(t)).flatMap((t) => t.steps);
    const region = changedRegion(before.doc, after.doc, steps);
    if (!region) return;
    let edits: LocalEdit[];
    try {
      edits = diffBlocks(
        blocksIn(before.doc, region.start, region.oldEnd),
        blocksIn(after.doc, region.start, region.newEnd),
      );
    } catch (error) {
      this.fail(error);
      return;
    }
    if (edits.length === 0) return;
    this.queue.push(...edits);
    void this.pump();
  }

  /** Resolves once everything queued has reached the core. */
  async flush(): Promise<void> {
    while (this.sending) await this.sending;
  }

  private pump(): Promise<void> {
    this.sending ??= this.send().finally(() => {
      this.sending = null;
    });
    return this.sending;
  }

  private async send(): Promise<void> {
    if (this.materialize) {
      try {
        await this.ready();
      } catch (error) {
        this.queue = [];
        this.onError(error);
        return;
      }
    }
    while (this.queue.length > 0) {
      // A batch ends before the first edit that needs a block this batch creates.
      const creating = new Set<string>();
      let n = 0;
      for (const le of this.queue) {
        if (idsIn(le.edit).some((id) => creating.has(id))) break;
        if (le.creates) creating.add(le.creates);
        n += 1;
      }
      const batch = this.queue.splice(0, n);
      const resolve = (id: string) => this.alias.get(id) ?? id;
      let outcome;
      try {
        outcome = await this.client.edit(this.page as never, batch.map((le) => withIds(le.edit, resolve)));
      } catch (error) {
        this.queue = [];
        this.fail(error);
        return;
      }
      this.sent += batch.length;
      const creators = batch.filter((le) => le.creates !== undefined);
      creators.forEach((le, i) => {
        const real = outcome.created[i];
        if (real !== undefined) this.alias.set(le.creates!, real);
      });
      this.adopt(creators.map((le) => le.creates!), outcome.patch);
    }
  }

  /** Puts the core's IDs on blocks that had temporary ones, and the core's indents where they differ. */
  private adopt(created: string[], patch: PagePatch): void {
    const view = this.view;
    // Closed meanwhile (the slash menu's new subpage opened in its place).
    if (!view || view.isDestroyed) return;
    const tr = view.state.tr;
    for (const tmp of created) {
      const real = this.alias.get(tmp);
      const pos = findBlock(tr.doc, tmp);
      if (real !== undefined && pos !== null) tr.setNodeAttribute(pos, "id", real);
    }
    // Indents the core changed by itself (a block's parent outdented or deleted).
    if (this.queue.length === 0) {
      for (const placed of patch.upserted) {
        const pos = findBlock(tr.doc, placed.block.id);
        if (pos !== null) setCoreIndent(tr, pos, placed.block.indent);
      }
    }
    if (tr.docChanged) {
      tr.setMeta(FROM_CORE, true).setMeta("addToHistory", false);
      view.dispatch(tr);
    }
  }

  private fail(error: unknown): void {
    this.onError(error);
    void this.reload();
  }

  /**
   * Replaces what the editor shows with what the core holds: `view` if the core sent one, else
   * read after the edits made so far are in. Typing that goes in while it reads may be missing
   * from what's read, so then it reads again, rather than take that typing off the screen while
   * the core keeps it.
   */
  async reload(view?: PageView): Promise<void> {
    for (;;) {
      await this.flush();
      // A draft has nothing in the core to reload from.
      if (this.materialize) return;
      let fresh = view;
      const sent = this.sent;
      if (!fresh) {
        // Opening is counted, so this read is matched by a close; the editor's own open remains.
        fresh = await this.client.openPage(this.page as never);
        await this.client.closePage(this.page as never);
        if (this.sent !== sent || this.sending || this.queue.length > 0) continue;
      }
      this.queue = [];
      this.alias.clear();
      this.replace(fresh.blocks);
      return;
    }
  }

  /** Shows these blocks, changing only what differs, so the cursor and what can be undone stay. */
  replace(blocks: Block[]): void {
    const view = this.view;
    if (!view || view.isDestroyed) return;
    const tr = patchDoc(view.state.tr, docNode(blocks));
    if (!tr.docChanged) return;
    tr.setMeta(FROM_CORE, true).setMeta("addToHistory", false);
    view.dispatch(tr);
  }
}
