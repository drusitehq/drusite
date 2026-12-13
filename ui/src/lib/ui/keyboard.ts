// SPDX-License-Identifier: AGPL-3.0-or-later

// Whether an on-screen keyboard has shrunk the window (Android, where the app gives the
// keyboard's room back to the page: MainActivity.kt). iOS covers the window instead, which the
// visual viewport shows (see PhoneToolbar.svelte).

/** The tallest the window has been at each width: the keyboard changes the height, not the width. */
const tallest = new Map<number, number>();

function note(): number {
  const h = Math.max(tallest.get(window.innerWidth) ?? 0, window.innerHeight);
  tallest.set(window.innerWidth, h);
  return h;
}

// From the start, before any keyboard is up: a page opened while one is (a new page whose title
// has the focus) still knows the window's full height.
if (typeof window !== "undefined") note();

/** Whether the window is shorter than it has been at this width, by more than a bar's height. */
export function windowShrunk(): boolean {
  return window.innerHeight < note() - 120;
}

/**
 * Brings a phone's keyboard up now, for a field that's only about to appear (a filter rule's value,
 * in a sheet that opens after this tap). iOS shows its keyboard only for a field focused while the
 * tap is handled; once it's up, the focus can move on to the real field and it stays. A hidden
 * field holds the focus until then, and goes as soon as it loses it.
 */
export function holdKeyboard() {
  const field = document.createElement("input");
  field.setAttribute("aria-hidden", "true");
  field.tabIndex = -1;
  // 16px, or iOS zooms the page to it; in the window, or iOS scrolls the page to it.
  field.style.cssText = "position:fixed;top:0;left:0;width:1px;height:1px;opacity:0;border:0;padding:0;font-size:16px;pointer-events:none";
  document.body.append(field);
  field.addEventListener("blur", () => field.remove(), { once: true });
  field.focus({ preventScroll: true });
  // Nothing took the focus: the keyboard goes again.
  setTimeout(() => document.activeElement === field && field.blur(), 1500);
}
