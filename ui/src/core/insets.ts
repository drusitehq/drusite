// SPDX-License-Identifier: AGPL-3.0-or-later

// The room the system takes at the window's edges: the status bar, the navigation bar (three
// buttons, a gesture handle, a tablet's taskbar), a camera cutout, the home indicator.
//
// CSS reads it as `--inset-top`, `--inset-right`, `--inset-bottom` and `--inset-left`
// (styles/tokens.css): the larger of `env(safe-area-inset-*)` and what the Android app passes in
// as `--sys-inset-*`, since Android's WebView doesn't always report the bars as safe areas.

interface Bridge {
  get(): string;
}

declare global {
  interface Window {
    /** Android: the current insets, "top,right,bottom,left" in CSS pixels (MainActivity.kt). */
    DrusiteInsets?: Bridge;
    /** Android calls this when the insets change: rotation, a new navigation mode, the keyboard. */
    drusiteInsets?: (top: number, right: number, bottom: number, left: number) => void;
  }
}

const SIDES = ["top", "right", "bottom", "left"] as const;
export type Insets = Record<(typeof SIDES)[number], number>;

/** Sets the Android app's insets on the root, for `--inset-*`. */
export function applySystemInsets(top: number, right: number, bottom: number, left: number) {
  const root = document.documentElement.style;
  [top, right, bottom, left].forEach((px, i) => {
    const name = `--sys-inset-${SIDES[i]}`;
    if (Number.isFinite(px) && px > 0) root.setProperty(name, `${Math.round(px)}px`);
    else root.removeProperty(name);
  });
  probed = null;
  window.dispatchEvent(new Event("drusite-insets"));
}

/** Takes the Android app's insets now, and whenever they change. Does nothing elsewhere. */
export function watchSystemInsets() {
  window.drusiteInsets = applySystemInsets;
  const now = window.DrusiteInsets?.get();
  if (now) {
    const [t = 0, r = 0, b = 0, l = 0] = now.split(",").map(Number);
    applySystemInsets(t, r, b, l);
  }
  window.addEventListener("resize", () => (probed = null));
}

let probed: Insets | null = null;

/** The insets as CSS resolves them, in pixels: for placing menus and popovers clear of them. */
export function safeInsets(): Insets {
  if (probed) return probed;
  const probe = document.createElement("div");
  probe.style.cssText =
    "position:fixed;visibility:hidden;pointer-events:none;" +
    "padding:var(--inset-top,0px) var(--inset-right,0px) var(--inset-bottom,0px) var(--inset-left,0px)";
  document.body.append(probe);
  const s = getComputedStyle(probe);
  const px = (v: string) => parseFloat(v) || 0;
  const insets = {
    top: px(s.paddingTop),
    right: px(s.paddingRight),
    bottom: px(s.paddingBottom),
    left: px(s.paddingLeft),
  };
  probe.remove();
  // Not kept while the page is still starting (no styles yet), so a later look measures again.
  if (document.readyState === "complete") probed = insets;
  return insets;
}
