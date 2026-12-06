// SPDX-License-Identifier: AGPL-3.0-or-later

// The caret, drawn in WebKit (the Mac app, Linux's, Safari) with a mouse or trackpad. WebKit draws
// it on any line but a block's first from the bottom of the line above's text, so with the page's
// line spacing it's a third taller there and reaches up into the gap: after a line break, or on a
// wrapped line. Chromium (and Notion) draw it the height of the text on every line, and so does
// this, from the text's own box. At a wrapped line's edge the caret could be at the end of one
// line or the start of the next, and only the browser knows which: its own caret shows there, as
// it does while composing (an input method's) and on touch screens, with their handles.

import { Plugin, TextSelection } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

const ua = typeof navigator === "undefined" ? "" : navigator.userAgent;
const WEBKIT = /AppleWebKit/.test(ua) && !/Chrom|Edg|Android/.test(ua);

/** Where the caret goes, in the viewport, or null where the browser's own should show. */
function caretBox(view: EditorView): { left: number; top: number; bottom: number } | null {
  const sel = view.state.selection;
  if (!(sel instanceof TextSelection) || !sel.empty || view.composing) return null;
  if (view.root.activeElement !== view.dom || !document.hasFocus()) return null;
  const { $head, head } = sel;
  const after = view.coordsAtPos(head, 1);
  const before = view.coordsAtPos(head, -1);
  if (Math.abs(after.top - before.top) < 1) return after;
  // Two lines meet here. After a line break the caret is on the new line, before one on the old.
  const text = $head.parent.textBetween(Math.max(0, $head.parentOffset - 1), Math.min($head.parent.content.size, $head.parentOffset + 1), undefined, " ");
  const prev = $head.parentOffset > 0 ? text[0] : "";
  const next = text[prev ? 1 : 0];
  if (prev === "\n") return after;
  if (next === "\n") return before;
  return null;
}

export function drawnCaret(): Plugin {
  return new Plugin({
    view(view) {
      const host = view.dom.parentElement;
      const pointer = typeof matchMedia === "function" && matchMedia("(hover: hover) and (pointer: fine)").matches;
      if (!WEBKIT || !host || !pointer || typeof ResizeObserver === "undefined") return {};
      const caret = document.createElement("div");
      caret.className = "drawn-caret";
      caret.setAttribute("aria-hidden", "true");
      host.append(caret);
      let frame = 0;
      const draw = () => {
        cancelAnimationFrame(frame);
        frame = 0;
        const at = caretBox(view);
        // The browser's own caret is hidden only while this one shows.
        host.classList.toggle("caret-drawn", !!at);
        caret.hidden = !at;
        if (!at) return;
        // On whole pixels, as WebKit draws its own on a block's first line.
        const box = host.getBoundingClientRect();
        caret.style.transform = `translate(${Math.floor(at.left) - box.left}px, ${Math.round(at.top) - box.top}px)`;
        caret.style.height = `${Math.floor(at.bottom - at.top)}px`;
        // Solid while it moves, then blinking, as the system's.
        caret.classList.remove("blink");
        void caret.offsetWidth;
        caret.classList.add("blink");
      };
      const later = () => {
        if (!frame) frame = requestAnimationFrame(draw);
      };
      // What moves the text without a change to the editor: its width, pictures loading, a table
      // scrolling, the window losing focus.
      const resize = new ResizeObserver(later);
      resize.observe(view.dom);
      const events: [EventTarget, string][] = [
        [view.dom, "focus"],
        [view.dom, "blur"],
        [view.dom, "compositionstart"],
        [view.dom, "compositionend"],
        [window, "focus"],
        [window, "blur"],
      ];
      for (const [target, name] of events) target.addEventListener(name, later);
      document.addEventListener("scroll", later, { capture: true, passive: true });
      draw();
      return {
        update: draw,
        destroy() {
          cancelAnimationFrame(frame);
          resize.disconnect();
          for (const [target, name] of events) target.removeEventListener(name, later);
          document.removeEventListener("scroll", later, { capture: true });
          host.classList.remove("caret-drawn");
          caret.remove();
        },
      };
    },
  });
}
