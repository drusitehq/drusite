// SPDX-License-Identifier: AGPL-3.0-or-later

import type { IconName } from "../icons/icons";

/** A row of the block menu (BlockMenu.svelte): an action, or a submenu of them. */
export interface BlockMenuItem {
  label: string;
  icon?: IconName;
  /** A keyboard shortcut, shown at the row's end. */
  hint?: string;
  disabled?: boolean;
  danger?: boolean;
  /** Chosen (a submenu's current choice): a check at the row's end. */
  checked?: boolean;
  /** A colour's sample, drawn as the icon: a CSS colour for the letter, and one behind it. */
  swatch?: { color?: string; background?: string };
  /** A line above it, starting a new group. */
  group?: boolean;
  /** More words a search finds it by. */
  keywords?: string;
  /** A submenu. */
  items?: BlockMenuItem[];
  run?: () => void;
}
