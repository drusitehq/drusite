// SPDX-License-Identifier: AGPL-3.0-or-later

// A canvas inside a page: a block whose kind names a canvas (a subpage), shown as a live
// preview. The preview is its own chunk, loaded when the first such block is shown.

import type { Node } from "prosemirror-model";
import type { EditorView, NodeView } from "prosemirror-view";
import { mount, unmount } from "svelte";

import type { PageId, PageInfo, ShapeId } from "../core/types";
import { attrsOf } from "./convert";
import { blockAround } from "./tree";
import { canvasBlocked } from "../lib/updates-check";
import { queryHost } from "./query";
import { blockDom } from "./schema";

/** Set on a transaction to make a canvas in the block the cursor is in. */
export const MAKE_CANVAS = "drusite.makeCanvas";

export function canvasView(node: Node, view: EditorView, getPos: () => number | undefined): NodeView {
  const dom = document.createElement("div");
  const setAttrs = (n: Node) => {
    const spec = blockDom(n) as [string, Record<string, string>];
    for (const [k, v] of Object.entries(spec[1])) dom.setAttribute(k, v);
  };
  const contentDOM = document.createElement("div");
  contentDOM.hidden = true;
  const widget = document.createElement("div");
  widget.className = "canvas-embed";
  widget.contentEditable = "false";
  dom.append(widget, contentDOM);
  setAttrs(node);

  const host = queryHost();
  const kind = attrsOf(node).kind;
  if (kind.type !== "canvas" || !host) return { dom, contentDOM };
  const props = $state({ pages: host.pages() as PageInfo[], canvas: kind.canvas, frame: kind.frame, height: kind.height });
  const stop = host.client.subscribe((e) => {
    if (e.type === "pagesChanged") props.pages = e.pages;
  });
  const setKind = (change: { frame?: ShapeId | null; height?: number }) => {
    const pos = getPos();
    if (pos === undefined) return;
    const k = attrsOf(view.state.doc.nodeAt(pos)!).kind;
    if (k.type === "canvas") view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", { ...k, ...change }));
  };
  let app: ReturnType<typeof mount> | null = null;
  let gone = false;
  void import("../lib/canvas/CanvasBlock.svelte").then(({ default: CanvasBlock }) => {
    if (gone) return;
    app = mount(CanvasBlock, {
      target: widget,
      props: {
        client: host.client,
        get canvas() {
          return props.canvas;
        },
        get frame() {
          return props.frame;
        },
        get height() {
          return props.height;
        },
        get pages() {
          return props.pages;
        },
        onopen: host.open,
        onframe: (frame: ShapeId | null) => setKind({ frame }),
        onheight: (height: number) => setKind({ height }),
      },
    });
  });

  return {
    dom,
    contentDOM,
    update(next) {
      const k = attrsOf(next).kind;
      if (k.type !== "canvas" || k.canvas !== props.canvas) return false;
      setAttrs(next);
      props.frame = k.frame;
      props.height = k.height;
      return true;
    },
    stopEvent: (e) => widget.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => widget.contains(m.target as globalThis.Node),
    destroy: () => {
      gone = true;
      stop();
      if (app) void unmount(app);
    },
  };
}

/** Makes a canvas inside the page, and puts it in the block at the cursor. */
export async function makeCanvas(view: EditorView, page: PageId): Promise<void> {
  const host = queryHost();
  if (!host) return;
  const blocked = canvasBlocked();
  if (blocked) throw new Error(blocked);
  const canvas = await host.client.createCanvas(page, "Canvas", true);
  const { state } = view;
  const at = blockAround(state.selection.$from)?.pos;
  if (at === undefined) return;
  if (!state.doc.nodeAt(at)) return;
  view.dispatch(state.tr.setNodeAttribute(at, "kind", { type: "canvas", canvas: canvas.id, frame: null, height: 360 }));
}
