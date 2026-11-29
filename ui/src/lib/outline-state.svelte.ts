// SPDX-License-Identifier: AGPL-3.0-or-later

// The page outline's shared state: whether it's on (per device, like the theme), and the open
// page's headings, for the page menu's "Outline" where there's no room for the strip.

import { OUTLINE_MIN, type OutlineItem } from "../editor/outline";

const KEY = "drusite.outline";

function stored(): boolean {
  try {
    return localStorage.getItem(KEY) !== "off";
  } catch {
    return true;
  }
}

export const outline = $state({
  /** Settings → Appearance → Show page outline. */
  enabled: stored(),
  /** The open page's headings. */
  items: [] as OutlineItem[],
  /** The heading you're reading, by block ID. */
  current: null as string | null,
  /** Whether the strip has room beside the page; when it hasn't, the page menu offers Outline. */
  stripShown: false,
  /** Scrolls the open page to a heading. */
  jump: null as ((item: OutlineItem) => void) | null,
});

export function setOutlineEnabled(on: boolean): void {
  outline.enabled = on;
  try {
    if (on) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, "off");
  } catch {
    // Private browsing: it lasts until the window closes.
  }
}

/** Whether the page menu should offer Outline. */
export function outlineInMenu(): boolean {
  return outline.enabled && !outline.stripShown && outline.items.length >= OUTLINE_MIN && outline.jump !== null;
}
