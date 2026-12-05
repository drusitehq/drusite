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
