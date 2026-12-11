// SPDX-License-Identifier: AGPL-3.0-or-later

// Placing a popover (a menu, a select's list) next to what opened it, inside the window and
// clear of the system's bars (the navigation bar, a tablet's taskbar, a cutout: core/insets.ts).

import { safeInsets } from "../../core/insets";

export interface Place {
  top: number;
  left: number;
  /** The popover's minimum width: its anchor's, for a select. */
  minWidth?: number;
}

const GAP = 4;
const EDGE = 8;

/**
 * The bottom of what's visible: above the on-screen keyboard (which on phones covers the window
 * rather than shrinking it), the phone's formatting bar, and the navigation bar or taskbar.
 */
export function visibleBottom(): number {
  const vv = window.visualViewport;
  let bottom = vv ? vv.offsetTop + vv.height : window.innerHeight;
  bottom = Math.min(bottom, window.innerHeight - safeInsets().bottom);
  const bar = document.querySelector(".phone-toolbar")?.getBoundingClientRect();
  if (bar && bar.height > 0) bottom = Math.min(bottom, bar.top);
  return bottom;
}

/**
 * The top of what's visible: below the phone's top bar (which also covers the status bar's safe
 * area), and below where iOS moves the visual viewport when its keyboard opens.
 */
export function visibleTop(): number {
  const vv = Math.max(window.visualViewport?.offsetTop ?? 0, safeInsets().top);
  const bar = document.querySelector(".topbar")?.getBoundingClientRect();
  return bar && bar.height > 0 && getComputedStyle(document.querySelector(".topbar")!).position !== "static"
    ? Math.max(vv, bar.bottom)
    : vv;
}

/**
 * A menu for the line being typed on (the `@` picker): below the line, or above it when there's
 * more room there (the keyboard, the phone's formatting bar, the window's edge). It never covers
 * the line: when neither side fits the menu, it gets shorter and its list scrolls.
 */
export function placeByLine(
  caret: { top: number; bottom: number; left: number },
  size: { width: number; height: number },
  maxHeight: number,
): Place & { maxHeight: number } {
  const top = visibleTop() + EDGE;
  const bottom = visibleBottom() - EDGE;
  const below = caret.bottom + GAP;
  const above = caret.top - GAP;
  const h = Math.min(size.height, maxHeight);
  const roomBelow = bottom - below;
  const roomAbove = above - top;
  if (h <= roomBelow || (h > roomAbove && roomBelow >= roomAbove)) {
    const fit = Math.min(h, Math.max(96, roomBelow));
    return { top: below, left: leftOf(caret.left, size.width), maxHeight: fit };
  }
  const fit = Math.min(h, roomAbove);
  return { top: above - fit, left: leftOf(caret.left, size.width), maxHeight: fit };
}

/** The left edge of what's visible: right of a cutout or a side navigation bar. */
export const visibleLeft = (): number => safeInsets().left;

/** The right edge of what's visible: left of a cutout or a side navigation bar. */
export const visibleRight = (): number => window.innerWidth - safeInsets().right;

/** `x` for something `width` wide, moved as little as needed to be `EDGE` inside what's visible. */
export function clampX(x: number, width: number, edge = EDGE): number {
  return Math.max(visibleLeft() + edge, Math.min(x, visibleRight() - edge - width));
}

function leftOf(x: number, width: number): number {
  return clampX(x - 12, width);
}

/** Below `anchor` (above if there's no room), left edges lined up, kept on screen. */
export function placeBelow(anchor: DOMRect, size: { width: number; height: number }, matchWidth = false): Place {
  const vh = visibleBottom();
  let top = anchor.bottom + GAP;
  const vt = visibleTop() + EDGE;
  if (top + size.height > vh - EDGE && anchor.top - GAP - size.height > vt) top = anchor.top - GAP - size.height;
  top = Math.max(vt, Math.min(top, vh - EDGE - size.height));
  const left = clampX(anchor.left, size.width);
  return { top, left, minWidth: matchWidth ? anchor.width : undefined };
}

/**
 * `el`'s box, cut to what its scrolling ancestors show of it: a cell of a table scrolled sideways
 * is partly hidden, and what opens from it lines up with the part that shows. A box scrolled out
 * of sight entirely is the edge it went past, with no width (or height).
 */
export function visibleRect(el: Element): DOMRect {
  const r = el.getBoundingClientRect();
  let { left, top, right, bottom } = r;
  for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
    const s = getComputedStyle(p);
    if (s.overflowX === "visible" && s.overflowY === "visible") continue;
    const c = p.getBoundingClientRect();
    if (s.overflowX !== "visible") {
      left = Math.max(left, c.left);
      right = Math.min(right, c.right);
    }
    if (s.overflowY !== "visible") {
      top = Math.max(top, c.top);
      bottom = Math.min(bottom, c.bottom);
    }
  }
  // Past the left (or top) edge: that edge. Past the right (or bottom): that one.
  if (right < left) [left, right] = r.right < left ? [left, left] : [right, right];
  if (bottom < top) [top, bottom] = r.bottom < top ? [top, top] : [bottom, bottom];
  return new DOMRect(left, top, right - left, bottom - top);
}

/**
 * Over `anchor`, its top-left corner on the anchor's, as Notion opens a cell's editor over the
 * cell: moved up and left as little as needed to stay on screen.
 */
export function placeOver(anchor: DOMRect, size: { width: number; height: number }): Place {
  const vt = visibleTop() + EDGE;
  const vb = visibleBottom() - EDGE;
  const top = Math.max(vt, Math.min(anchor.top, vb - size.height));
  return { top, left: clampX(anchor.left, size.width) };
}

/** How something dismissable was closed: Escape, or a pointer going down outside it. */
export type Dismissed = "escape" | "outside";

/** What's open and dismissable, the newest last. Escape closes only the newest: a select's list
 *  open in a property's form closes, and the form stays. */
const layers: ((how: Dismissed) => void)[] = [];

function escape(e: KeyboardEvent) {
  const top = layers.at(-1);
  if (e.key !== "Escape" || !top) return;
  e.stopPropagation();
  top("escape");
}

/** Closes something when a pointer goes down outside `nodes`, or on Escape. Returns the undo. */
export function dismissable(nodes: () => (Element | null | undefined)[], close: (how: Dismissed) => void): () => void {
  const down = (e: PointerEvent) => {
    if (!nodes().some((n) => n?.contains(e.target as Node))) close("outside");
  };
  // Its own function, so the same `close` opened twice is two layers.
  const layer = (how: Dismissed) => close(how);
  layers.push(layer);
  if (layers.length === 1) document.addEventListener("keydown", escape, true);
  document.addEventListener("pointerdown", down, true);
  return () => {
    document.removeEventListener("pointerdown", down, true);
    const at = layers.indexOf(layer);
    if (at >= 0) layers.splice(at, 1);
    if (layers.length === 0) document.removeEventListener("keydown", escape, true);
  };
}

/**
 * A Svelte action: moves the element to <body>, so no transformed or clipping ancestor holds it.
 *
 * The element must not be the first or last node of a component or `{#if}`/`{#each}` block with
 * other nodes in it. Svelte's production build removes a block by walking from its first node to
 * its last through `nextSibling`; when the last has moved to <body>, the walk never reaches it and
 * removes everything after the block instead (a property form closing once took the page's text
 * with it). Wrap it in an element that stays (`<div class="portal-home" hidden>`), or make it the
 * only node of its block. `e2e/properties.spec.ts` checks this on the production build.
 */
export function portal(node: HTMLElement) {
  document.body.append(node);
  return { destroy: () => node.remove() };
}
