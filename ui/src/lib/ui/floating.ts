// SPDX-License-Identifier: AGPL-3.0-or-later

// Placing a popover (a menu, a select's list) next to what opened it, inside the window and
// clear of the system's bars (the navigation bar, a tablet's taskbar, a cutout: core/insets.ts).

import { safeInsets } from "../../core/insets";

export interface Place {
  top: number;
  left: number;
  /** The popover's minimum width: its anchor's, for a select. */
  minWidth?: number;
  /** It's over what opened it, not under it. */
  above?: boolean;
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

export interface PlaceOptions {
  /** What opened it. Inside another popover, the new one keeps clear of that popover's edge
   *  when it opens from the popover's foot (or head), and a row (`.menu-item`) as wide as the
   *  popover lines up with the popover's edges, which are what's seen, rather than the row's. */
  from?: Element | null;
  /** It can get shorter (its list scrolls): it never covers what opened it, and gets
   *  `Place.maxHeight`, how tall it may be. */
  fit?: boolean;
  /** With `fit`, a form rather than a list: when neither side holds it all it takes the side
   *  with more room, whichever that is, so as little of it as can be scrolls (its buttons stay
   *  pinned to its foot: Popover.svelte). */
  roomiest?: boolean;
  /** Which side it's on already (`Place.above`), when it's placed again as the page scrolls: it
   *  stays there while a useful part of it has room, rather than jump across what opened it. */
  above?: boolean;
}

/** How near another popover's foot (or head) an anchor is for what opens from it to go past it. */
const FOOT = 2 * EDGE;
/** A list squeezed below what opened it is never shorter than this: under it, it goes above. */
const FIT = 200;

/**
 * Whether `row` is in the foot of `popover`, a popover of content (not a menu or a list, whose
 * rows are all alike): a quiet row with nothing under it to the popover's bottom but more rows
 * like it ("Add a sort", "Delete sort").
 */
function inFoot(row: Element, popover: Element): boolean {
  if (!row.matches(".menu-item") || popover.matches('[role="menu"], [role="listbox"]')) return false;
  for (let n: Element | null = row; n && n !== popover; n = n.parentElement) {
    for (let s = n.nextElementSibling; s; s = s.nextElementSibling) {
      if (!s.matches(".menu-item, .menu-sep, [hidden]")) return false;
    }
  }
  return true;
}

/** Whether a phone's layout is showing: there every list and menu is a sheet from the bottom. */
export const isPhone = (): boolean => window.matchMedia?.("(max-width: 700px)").matches ?? false;

/**
 * Below `anchor` (above if there's no room), kept on screen. Its left edge lines up with the
 * anchor's, or its right edge with the anchor's when there's no room for that, never with
 * nothing in particular. With `fit` it never covers the anchor: it gets shorter instead.
 */
export function placeBelow(
  anchor: DOMRect,
  size: { width: number; height: number },
  matchWidth = false,
  { from, fit, roomiest, above: was }: PlaceOptions = {},
): Place & { maxHeight?: number } {
  const vt = visibleTop() + EDGE;
  const vb = visibleBottom() - EDGE;
  const hostEl = from?.parentElement?.closest(".popover");
  const host = hostEl?.getBoundingClientRect();
  let edges = anchor;
  let below = anchor.bottom + GAP;
  let above = anchor.top - GAP;
  if (from && hostEl && host) {
    // Opened from a popover's last row (or first), or a row of its foot ("Add a sort" over
    // "Delete sort"): past that popover, a gap clear of its edge, so the two cards' borders and
    // shadows don't run together. Not from a field (`.framed`, a rule's value): its list is just
    // under the field, as from any field, over the popover's padding, the two shadows layered,
    // rather than a gap away showing a strip of what's under both.
    if (!from.matches(".framed")) {
      if (host.bottom - anchor.bottom <= FOOT || inFoot(from, hostEl)) below = host.bottom + GAP;
      if (anchor.top - host.top <= FOOT) above = host.top - GAP;
    }
    // A row across the popover ("Add a sort"), which has no frame: the popover's edges are the
    // ones seen. A field's frame is, so a field's list keeps to the field's.
    if (from?.matches(".menu-item") && anchor.width >= host.width - 2 * FOOT) edges = host;
  }
  const width = matchWidth ? Math.max(size.width, edges.width) : size.width;
  let left = edges.left;
  if (left + width > visibleRight() - EDGE) left = edges.right - width;
  left = clampX(left, width);
  const minWidth = matchWidth ? edges.width : undefined;

  const h = size.height;
  const roomBelow = vb - below;
  const roomAbove = above - vt;
  const under = { top: below, left, minWidth, above: false };
  if (fit && was !== undefined && (was ? roomAbove : roomBelow) >= Math.min(FIT, h)) {
    if (!was) return h <= roomBelow ? under : { ...under, maxHeight: roomBelow };
    return h <= roomAbove ? { top: above - h, left, minWidth, above: true } : { top: vt, left, minWidth, above: true, maxHeight: roomAbove };
  }
  if (h <= roomBelow) return under;
  if (h <= roomAbove) return { top: above - h, left, minWidth, above: true };
  if (fit) {
    // Neither side holds it all: shorter, below when there's room enough for a useful list.
    // A form (`roomiest`) takes the side with more room, so as little of it as can be is cut.
    const stayBelow = roomiest ? roomBelow >= roomAbove : roomBelow >= Math.min(FIT, h) || roomBelow >= roomAbove;
    if (stayBelow) return { ...under, maxHeight: Math.max(0, roomBelow) };
    return { top: vt, left, minWidth, above: true, maxHeight: Math.max(0, roomAbove) };
  }
  // It keeps its height: on screen, over the anchor if it must be. (A popover of content never
  // gets here: it has `fit`, and never covers what opened it.)
  return { top: Math.max(vt, Math.min(below, vb - h)), left, minWidth };
}

/**
 * Beside `anchor` at its whole height: right of it, or left when only that side has the room, its
 * top on the anchor's, moved up as little as needed to end inside what's visible. For a form that
 * fits neither above nor below what opened it (a date's editor by a cell near the window's foot):
 * whole beside it rather than cut short under or over it. `null` when neither side has the room.
 */
export function placeBeside(anchor: DOMRect, size: { width: number; height: number }): Place | null {
  const vt = visibleTop() + EDGE;
  const vb = visibleBottom() - EDGE;
  if (size.height > vb - vt) return null;
  const top = Math.max(vt, Math.min(anchor.top, vb - size.height));
  if (anchor.right + GAP + size.width <= visibleRight() - EDGE) return { top, left: anchor.right + GAP };
  if (anchor.left - GAP - size.width >= visibleLeft() + EDGE) return { top, left: anchor.left - GAP - size.width };
  return null;
}

/**
 * `maxHeight` for `box`, a list given less room than it needs (`placeBelow`'s `fit`), made as
 * little lower as needed for the list that scrolls in it (`scroller`, `box` itself or a part
 * under a search field) to end halfway down a row: a list cut through a row reads as more to
 * scroll to, in every engine, where one cut between two rows looks complete. As the lists' CSS
 * caps cut them (`.pick-list`).
 */
export function cutMidRow(box: HTMLElement, scroller: HTMLElement, maxHeight: number): number {
  const head = scroller === box ? 0 : box.offsetHeight - scroller.offsetHeight;
  const room = maxHeight - head;
  if (scroller.scrollHeight <= room) return maxHeight;
  // Offsets, not boxes on screen: while it scales in, those are a little smaller.
  const base = scroller === box ? 0 : scroller.offsetTop;
  let cut = 0;
  for (const row of scroller.querySelectorAll<HTMLElement>(".menu-item")) {
    const middle = row.offsetTop - base + row.offsetHeight / 2;
    if (middle > room) break;
    cut = middle;
  }
  return cut > 0 ? head + Math.round(cut) : maxHeight;
}

/**
 * `at`, a list's place given less room than it needs, cut to end halfway down a row (`cutMidRow`).
 * One over what opened it gives up the difference at its top, so it still ends right above it.
 */
export function cutPlace<P extends Place & { maxHeight?: number }>(at: P, box: HTMLElement, scroller: HTMLElement): P {
  if (at.maxHeight === undefined) return at;
  const maxHeight = cutMidRow(box, scroller, at.maxHeight);
  return { ...at, maxHeight, top: at.above ? at.top + at.maxHeight - maxHeight : at.top };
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

/**
 * How big `box` is when nothing but its own styles hold it: not cut to the `maxHeight` it was given
 * when it was last placed. Its laid-out size, as on screen it's smaller while it scales in.
 * `scroller` is the part of it that scrolls (itself, or the list under a search field), which stays
 * where it was scrolled to.
 */
export function wholeSize(box: HTMLElement, scroller: HTMLElement = box): { width: number; height: number } {
  const held = box.style.maxHeight;
  if (!held) return { width: box.offsetWidth, height: box.offsetHeight };
  const at = scroller.scrollTop;
  box.style.maxHeight = "";
  const size = { width: box.offsetWidth, height: box.offsetHeight };
  box.style.maxHeight = held;
  scroller.scrollTop = at;
  return size;
}

/**
 * Keeps something open by `from`, what it opened from, for as long as it's open: `place` runs again
 * whenever `from` has moved on the screen, whatever moved it (the page or a table scrolled, the
 * window resized, the form it's in moved or grew). When `from` is scrolled out of sight, `gone`
 * runs: a list by itself, with nothing beside it to say what it's for, closes. Returns the undo.
 */
export function stayBy(from: Element, place: () => void, gone: () => void): () => void {
  let last = from.getBoundingClientRect();
  let frame = 0;
  let after = 0;
  const look = () => {
    const r = from.getBoundingClientRect();
    // Drawn anew, or shown only under the pointer (a row's "…"): nowhere to follow it to.
    if (!from.isConnected || (r.width === 0 && r.height === 0)) return;
    if (r.top === last.top && r.left === last.left && r.width === last.width && r.height === last.height) return;
    last = r;
    const seen = visibleRect(from);
    // Partly in sight is in sight: a scroll box's edge, the top bar and the keyboard cover it.
    if (seen.height <= 0 || seen.width <= 0 || seen.bottom <= visibleTop() || seen.top >= visibleBottom()) gone();
    else place();
  };
  const watch = () => {
    look();
    frame = requestAnimationFrame(watch);
  };
  frame = requestAnimationFrame(watch);
  // In the frame of the scroll itself, after a form it's in has followed (Popover.svelte asks for
  // its frame first, having opened first): so the two move together.
  const scrolled = () => {
    cancelAnimationFrame(after);
    after = requestAnimationFrame(look);
  };
  window.addEventListener("scroll", scrolled, true);
  return () => {
    cancelAnimationFrame(frame);
    cancelAnimationFrame(after);
    window.removeEventListener("scroll", scrolled, true);
  };
}

/** How something dismissable was closed: Escape, or a pointer going down outside it. */
export type Dismissed = "escape" | "outside";

/** What's open and dismissable, the newest last. Escape closes only the newest: a select's list
 *  open in a property's form closes, and the form stays. */
const layers: ((how: Dismissed) => void)[] = [];
/** Each layer's nodes, so a click in a newer one (a select's list, moved to <body>) doesn't count
 *  as outside an older one it was opened from (the Share popover the select is in). */
const nodesOf = new Map<(how: Dismissed) => void, () => (Element | null | undefined)[]>();

function escape(e: KeyboardEvent) {
  const top = layers.at(-1);
  if (e.key !== "Escape" || !top) return;
  e.stopPropagation();
  top("escape");
}

/** Closes something when a pointer goes down outside `nodes`, or on Escape. Returns the undo. */
export function dismissable(nodes: () => (Element | null | undefined)[], close: (how: Dismissed) => void): () => void {
  // Its own function, so the same `close` opened twice is two layers.
  const layer = (how: Dismissed) => close(how);
  const down = (e: PointerEvent) => {
    const target = e.target as Node;
    if (nodes().some((n) => n?.contains(target))) return;
    const newer = layers.slice(layers.indexOf(layer) + 1);
    if (newer.some((l) => nodesOf.get(l)?.().some((n) => n?.contains(target)))) return;
    close("outside");
  };
  layers.push(layer);
  nodesOf.set(layer, nodes);
  if (layers.length === 1) document.addEventListener("keydown", escape, true);
  document.addEventListener("pointerdown", down, true);
  return () => {
    document.removeEventListener("pointerdown", down, true);
    const at = layers.indexOf(layer);
    if (at >= 0) layers.splice(at, 1);
    nodesOf.delete(layer);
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
