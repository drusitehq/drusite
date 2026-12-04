// SPDX-License-Identifier: AGPL-3.0-or-later

// Placing a popover (a menu, a select's list) next to what opened it, inside the window.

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
 * rather than shrinking it) and above the phone's formatting bar.
 */
export function visibleBottom(): number {
  const vv = window.visualViewport;
  let bottom = vv ? vv.offsetTop + vv.height : window.innerHeight;
  const bar = document.querySelector(".phone-toolbar")?.getBoundingClientRect();
  if (bar && bar.height > 0) bottom = Math.min(bottom, bar.top);
  return bottom;
}

/**
 * The top of what's visible: below the phone's top bar (which also covers the status bar's safe
 * area), and below where iOS moves the visual viewport when its keyboard opens.
 */
export function visibleTop(): number {
  const vv = window.visualViewport?.offsetTop ?? 0;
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

function leftOf(x: number, width: number): number {
  return Math.max(EDGE, Math.min(x - 12, window.innerWidth - EDGE - width));
}

/** Below `anchor` (above if there's no room), left edges lined up, kept on screen. */
export function placeBelow(anchor: DOMRect, size: { width: number; height: number }, matchWidth = false): Place {
  const vw = window.innerWidth;
  const vh = visibleBottom();
  let top = anchor.bottom + GAP;
  const vt = visibleTop() + EDGE;
  if (top + size.height > vh - EDGE && anchor.top - GAP - size.height > vt) top = anchor.top - GAP - size.height;
  top = Math.max(vt, Math.min(top, vh - EDGE - size.height));
  const left = Math.max(EDGE, Math.min(anchor.left, vw - EDGE - size.width));
  return { top, left, minWidth: matchWidth ? anchor.width : undefined };
}

/** Closes something when a pointer goes down outside `nodes`, or on Escape. Returns the undo. */
export function dismissable(nodes: () => (Element | null | undefined)[], close: () => void): () => void {
  const down = (e: PointerEvent) => {
    if (!nodes().some((n) => n?.contains(e.target as Node))) close();
  };
  const key = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
    }
  };
  document.addEventListener("pointerdown", down, true);
  document.addEventListener("keydown", key, true);
  return () => {
    document.removeEventListener("pointerdown", down, true);
    document.removeEventListener("keydown", key, true);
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
