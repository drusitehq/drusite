// SPDX-License-Identifier: AGPL-3.0-or-later

// Hints on icon buttons, as in Notion: a small dark label (and its shortcut) above the button
// while the pointer rests on it, or while it has the keyboard's focus. The browser's own title
// tooltips are slow, pale, and show a second time over this, so buttons with a hint have none.
//
// One hint shows at a time. The first waits a moment; moving straight on to the next button shows
// its hint at once, as in Notion. A press, a key, scrolling or leaving the button hides it. A
// finger never shows one (a tap is a press): touch screens have long-press menus for that. A
// button whose popover is open (`aria-expanded`) shows none: what it says is already in view,
// and the hint would sit over the popover's backdrop.

import { safeInsets } from "../../core/insets";
import { clampX } from "./floating";

const DELAY = 450;
/** How long after a hint hides the next one shows at once. */
const WARM = 400;

let el: HTMLDivElement | null = null;
let owner: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let hiddenAt = 0;
/** Hides the hint when its button opens what it's for (`aria-expanded` turns true). */
let opened: MutationObserver | null = null;

/** Whether what the button opens (a popup: a menu, a list, a dialog) is open. A button that
 *  only shows or folds a section (no `aria-haspopup`) still says what it does. */
const expanded = (b: HTMLElement): boolean => b.getAttribute("aria-expanded") === "true" && b.hasAttribute("aria-haspopup") && b.getAttribute("aria-haspopup") !== "false";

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
  opened?.disconnect();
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
  if (!label || !button.isConnected || expanded(button)) return;
  const tip = tooltip();
  tip.replaceChildren(document.createTextNode(label));
  const keys = button.dataset.hintKeys;
  if (keys) {
    const k = document.createElement("span");
    k.className = "button-hint-keys";
    k.textContent = keys;
    tip.append(k);
  }
  // Measured at the left edge: where the last hint sat would leave it less room, and wrap it.
  tip.style.left = "0px";
  document.body.append(tip);
  const r = button.getBoundingClientRect();
  const w = tip.offsetWidth;
  const h = tip.offsetHeight;
  const above = r.top - 6 - h;
  tip.style.top = `${above >= safeInsets().top + 4 ? above : r.bottom + 6}px`;
  tip.style.left = `${clampX(r.left + r.width / 2 - w / 2, w, 4)}px`;
  owner = button;
  button.setAttribute("aria-describedby", tip.id);
  opened ??= new MutationObserver(() => {
    if (owner && expanded(owner)) hide();
  });
  opened.observe(button, { attributes: true, attributeFilter: ["aria-expanded"] });
  window.addEventListener("scroll", hide, true);
  window.addEventListener("blur", hide);
  document.addEventListener("keydown", onKey, true);
  document.addEventListener("pointermove", onMove, true);
}

function want(button: HTMLElement): void {
  if (owner === button || expanded(button)) return;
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

/** `use:tip={label}` on a button: its hint, kept to the label as it changes. */
export function tip(node: HTMLElement, label: string) {
  hint(node, label);
  return { update: (l: string) => hint(node, l) };
}

/** A shortcut at the end of a title, as "Select (V)" or "Undo (⌘Z)". */
const KEYS = /^(.*\S)\s+\(([^()]{1,12})\)$/;

/**
 * Whether `b` shows no words of its own (an icon, or an emoji or a symbol drawn as one): such a
 * button is all a hint is for. A button with a label beside its icon needs none.
 */
function iconOnly(b: HTMLElement): boolean {
  const text = (b.innerText ?? b.textContent ?? "").replace(/\s+/g, "");
  return !text || !/[\p{L}\p{N}]{2}/u.test(text);
}

/** The button under `e`, if it should have a hint and hasn't one yet: its label, from its title or its name. */
function wanting(target: EventTarget | null): HTMLElement | null {
  const b = target instanceof Element ? (target.closest('button, [role="button"]') as HTMLElement | null) : null;
  if (!b || b.closest("[data-no-hint]")) return null;
  // Not in text being edited; a block inside it that isn't (a database in a page) has its own.
  const editable = b.parentElement?.closest("[contenteditable]");
  if (editable && editable.getAttribute("contenteditable") !== "false") return null;
  // A title Svelte has set again since (Copy → Copied) is the hint's new label.
  if (b.dataset.hint !== undefined && !b.hasAttribute("title")) return null;
  const label = (b.getAttribute("title") ?? b.getAttribute("aria-label") ?? "").trim();
  if (!label || !iconOnly(b)) return null;
  const m = KEYS.exec(label);
  if (m) hint(b, m[1]!, m[2]!);
  else hint(b, label);
  return b;
}

let watching = false;

/**
 * Hints on every button in the app that's only an icon, as in Notion, without each one asking:
 * from its title (shortcut and all) or, failing that, its accessible name. Buttons that call
 * `hint` themselves keep theirs.
 */
export function hintEverywhere(): void {
  if (watching) return;
  watching = true;
  document.addEventListener(
    "pointerover",
    (e) => {
      if (e.pointerType === "touch") return;
      const b = wanting(e.target);
      if (b) want(b);
    },
    true,
  );
  document.addEventListener(
    "focusin",
    (e) => {
      const b = wanting(e.target);
      if (b && b.matches(":focus-visible")) want(b);
    },
    true,
  );
}
