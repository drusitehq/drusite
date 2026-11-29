// SPDX-License-Identifier: AGPL-3.0-or-later

// An open canvas on the UI's side: its shapes as they're shown, what's on its way to the core,
// and undo. Every change is shown at once and sent as one batch; a drag shows every frame but
// is sent at most every 250 ms, and the core's answer (or another device's change) replaces
// what's shown for every shape that isn't being changed here right now.

import type { CoreClient } from "../../core/client";
import type { PageId, PageView, Shape, ShapeEdit, ShapeId } from "../../core/types";
import { byZ } from "./geometry";

/** How often a drag in progress is sent, so other devices see it move. */
const SEND_EVERY_MS = 250;
const UNDO_DEPTH = 200;

type Snapshot = Map<ShapeId, Shape | null>;

interface Step {
  before: Snapshot;
  after: Snapshot;
}

export class CanvasDoc {
  /** Bumped whenever what's shown changes, for Svelte to redraw. */
  version = $state(0);
  readonly shapes = new Map<ShapeId, Shape>();
  /** In stacking order. */
  ordered: Shape[] = [];
  /** Can these be undone and redone right now. */
  canUndo = $state(false);
  canRedo = $state(false);

  private queued = new Map<ShapeId, ShapeEdit>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private sending: Promise<void> = Promise.resolve();
  private undos: Step[] = [];
  private redos: Step[] = [];
  private gesture: Snapshot | null = null;
  private stop: (() => void) | null = null;
  private closed = false;

  constructor(
    private client: CoreClient,
    readonly page: PageId,
    private onerror: (e: unknown) => void,
  ) {}

  /** Opens the canvas in the core and starts following changes from elsewhere. */
  async open(): Promise<PageView> {
    const view = await this.client.openPage(this.page);
    this.replaceAll(view.shapes);
    this.stop = this.client.subscribe((e) => {
      if (e.type === "pageChanged" && e.page === this.page) this.take(e.patch.shapes, e.patch.shapesRemoved);
      if (e.type === "pageReloaded" && e.view.id === this.page) this.replaceAll(e.view.shapes);
    });
    return view;
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    this.stop?.();
    await this.flush();
    await this.client.closePage(this.page).catch(() => {});
  }

  get(id: ShapeId): Shape | undefined {
    return this.shapes.get(id);
  }

  private replaceAll(shapes: Shape[]): void {
    this.shapes.clear();
    for (const s of shapes) this.shapes.set(s.id, s);
    // What's still being sent here wins until the core has it.
    for (const [id, e] of this.queued) {
      if (e.type === "put") this.shapes.set(id, e.shape);
      else this.shapes.delete(id);
    }
    this.reorder();
  }

  /** Takes shapes as the core has them now, except those this view is still sending. */
  private take(shapes: Shape[], removed: ShapeId[]): void {
    let changed = false;
    for (const s of shapes) {
      if (this.queued.has(s.id)) continue;
      this.shapes.set(s.id, s);
      changed = true;
    }
    for (const id of removed) {
      if (this.queued.has(id)) continue;
      changed = this.shapes.delete(id) || changed;
    }
    if (changed) this.reorder();
  }

  private reorder(): void {
    this.ordered = [...this.shapes.values()].sort(byZ);
    this.version++;
  }

  /** Starts a gesture (a drag, a resize): what `ids` are now is what undo goes back to. */
  begin(ids: Iterable<ShapeId>): void {
    this.gesture ??= new Map();
    for (const id of ids) if (!this.gesture.has(id)) this.gesture.set(id, structuredClone(this.shapes.get(id) ?? null));
  }

  /** Shows `shapes` and `removed` now, and sends them soon (or `now`). Part of the gesture. */
  change(shapes: Shape[], removed: ShapeId[] = [], now = true): void {
    this.begin([...shapes.map((s) => s.id), ...removed]);
    for (const s of shapes) {
      this.shapes.set(s.id, s);
      this.queued.set(s.id, { type: "put", shape: s });
    }
    for (const id of removed) {
      this.shapes.delete(id);
      this.queued.set(id, { type: "delete", shape: id });
    }
    this.reorder();
    if (now) void this.flush();
    else this.timer ??= setTimeout(() => void this.flush(), SEND_EVERY_MS);
  }

  /** Ends the gesture: it becomes one step of undo, and everything goes to the core. */
  end(): void {
    const before = this.gesture;
    this.gesture = null;
    if (before) {
      const after: Snapshot = new Map();
      let same = true;
      for (const [id, was] of before) {
        const now = structuredClone(this.shapes.get(id) ?? null);
        after.set(id, now);
        if (JSON.stringify(was) !== JSON.stringify(now)) same = false;
      }
      if (!same) {
        this.undos.push({ before, after });
        if (this.undos.length > UNDO_DEPTH) this.undos.shift();
        this.redos = [];
      }
    }
    this.canUndo = this.undos.length > 0;
    this.canRedo = this.redos.length > 0;
    void this.flush();
  }

  /** One whole change (a paste, a delete): `change`, then `end`. */
  commit(shapes: Shape[], removed: ShapeId[] = []): void {
    this.change(shapes, removed);
    this.end();
  }

  private restore(snap: Snapshot): ShapeId[] {
    const put: Shape[] = [];
    const gone: ShapeId[] = [];
    for (const [id, s] of snap) {
      if (s) put.push(structuredClone(s));
      else gone.push(id);
    }
    this.change(put, gone);
    this.gesture = null;
    return [...snap.keys()];
  }

  undo(): ShapeId[] {
    const step = this.undos.pop();
    if (!step) return [];
    this.redos.push(step);
    const ids = this.restore(step.before);
    this.canUndo = this.undos.length > 0;
    this.canRedo = true;
    return ids.filter((id) => this.shapes.has(id));
  }

  redo(): ShapeId[] {
    const step = this.redos.pop();
    if (!step) return [];
    this.undos.push(step);
    const ids = this.restore(step.after);
    this.canUndo = true;
    this.canRedo = this.redos.length > 0;
    return ids.filter((id) => this.shapes.has(id));
  }

  /** Sends everything queued, one batch at a time, in order. */
  flush(): Promise<void> {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.queued.size === 0) return this.sending;
    const edits = [...this.queued.values()];
    const sent = new Map(this.queued);
    this.queued.clear();
    this.sending = this.sending.then(async () => {
      try {
        const out = await this.client.editCanvas(this.page, edits);
        // Take the core's word for what was sent, unless it's changed here again since.
        this.take(
          out.patch.shapes.filter((s) => sent.has(s.id)),
          out.patch.shapesRemoved.filter((id) => sent.has(id)),
        );
      } catch (e) {
        this.onerror(e);
      }
    });
    return this.sending;
  }
}
