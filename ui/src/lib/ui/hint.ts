// SPDX-License-Identifier: AGPL-3.0-or-later

// Hints on icon buttons, as in Notion: a small dark label (and its shortcut) above the button
// while the pointer rests on it, or while it has the keyboard's focus. The browser's own title
// tooltips are slow, pale, and show a second time over this, so buttons with a hint have none.
//
// One hint shows at a time. The first waits a moment; moving straight on to the next button shows
// its hint at once, as in Notion. A press, a key, scrolling or leaving the button hides it. A
// finger never shows one (a tap is a press): touch screens have long-press menus for that.

import { safeInsets } from "../../core/insets";
import { clampX } from "./floating";

const DELAY = 450;
/** How long after a hint hides the next one shows at once. */
const WARM = 400;

let el: HTMLDivElement | null = null;
let owner: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let hiddenAt = 0;

function tooltip(): HTMLDivElement {
  if (!el) {
    el = document.createElement("div");
    el.className = "button-hint";
    el.setAttribute("role", "tooltip");
    el.id = "drusite-hint";
  }
  return el;
}

function hide(): void {
  clearTimeout(timer);
  if (!owner) return;
  owner.removeAttribute("aria-describedby");
  owner = null;
  el?.remove();
  hiddenAt = performance.now();
  window.removeEventListener("scroll", hide, true);
  window.removeEventListener("blur", hide);
  document.removeEventListener("keydown", onKey, true);
  document.removeEventListener("pointermove", onMove, true);
}

/**
 * The pointer moved: off the button, the hint goes. WebKit (the Mac app's too) sends no
 * pointerleave once what was under the pointer is replaced, as Copy's icon is by a check.
 */
function onMove(e: PointerEvent): void {
  if (owner && !owner.contains(e.target as Node)) hide();
}

function onKey(e: KeyboardEvent): void {
  // Tab moves the focus on, and the next button shows its own hint.
  if (e.key !== "Tab" && e.key !== "Shift") hide();
}

function show(button: HTMLElement): void {
  const label = button.dataset.hint;
  if (!label || !button.isConnected) return;
  const tip = tooltip();
  tip.replaceChildren(document.createTextNode(label));
  const keys = button.dataset.hintKeys;
  if (keys) {
    const k = document.createElement("span");
    k.className = "button-hint-keys";
    k.textContent = keys;
    tip.append(k);
  }
  document.body.append(tip);
  const r = button.getBoundingClientRect();
  const w = tip.offsetWidth;
  const h = tip.offsetHeight;
  const above = r.top - 6 - h;
  tip.style.top = `${above >= safeInsets().top + 4 ? above : r.bottom + 6}px`;
  tip.style.left = `${clampX(r.left + r.width / 2 - w / 2, w, 4)}px`;
  owner = button;
  button.setAttribute("aria-describedby", tip.id);
  window.addEventListener("scroll", hide, true);
  window.addEventListener("blur", hide);
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("pointermove", onMove, true);
}

function want(button: HTMLElement): void {
  if (owner === button) return;
  const warm = owner !== null || performance.now() - hiddenAt < WARM;
  hide();
  if (warm) show(button);
  else timer = setTimeout(() => show(button), DELAY);
}

/**
 * Gives `button` a hint: `label`, and `keys` (a shortcut such as ⌘B) after it. Call again to
 * change it; a hint that's showing changes too. The label is also the button's accessible name
 * unless it has one.
 */
export function hint(button: HTMLElement, label: string, keys?: string): void {
  button.removeAttribute("title");
  if (!button.hasAttribute("aria-label") || button.dataset.hint === button.getAttribute("aria-label")) button.setAttribute("aria-label", label);
  const first = button.dataset.hint === undefined;
  button.dataset.hint = label;
  if (keys) button.dataset.hintKeys = keys;
  else delete button.dataset.hintKeys;
  if (owner === button) show(button);
  if (!first) return;
  button.addEventListener("pointerenter", (e) => {
    if (e.pointerType !== "touch") want(button);
  });
  button.addEventListener("pointerleave", hide);
  button.addEventListener("pointerdown", hide);
  button.addEventListener("focus", () => {
    if (button.matches(":focus-visible")) want(button);
  });
  button.addEventListener("blur", () => {
    if (owner === button) hide();
  });
}

/** Shows `button`'s hint now, as "Copied" right after a press. */
export function showHint(button: HTMLElement): void {
  hide();
  show(button);
}

/** Hides the hint showing, or only one on a button inside `within`, as when that goes away. */
export function hideHint(within?: HTMLElement): void {
  if (!within || (owner && within.contains(owner))) hide();
}
