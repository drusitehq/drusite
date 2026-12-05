// SPDX-License-Identifier: AGPL-3.0-or-later

// One highlighted row in a menu, as in Notion: the pointer and the arrow keys both move it, so the
// row under the mouse and the row Enter picks are the same one. A finger doesn't move it (a tap
// picks the row).
//
// With `focusRows`, the highlighted row also has the focus (a menu of buttons alone). Without it
// the focus stays where it is, in the menu's search field, and Enter there picks the row.

export type MenuRows = {
  /** Highlights row `i` of the rows there are now (none for -1), and keeps it in view. */
  set(i: number, scroll?: boolean): void;
  /** The highlighted row, if any. */
  current(): HTMLElement | null;
};

export function menuRows(
  menu: HTMLElement,
  rows: () => HTMLElement[],
  opts: { focusRows: boolean; keysFrom?: HTMLElement },
): MenuRows {
  let index = -1;
  const all = () => rows().filter((r) => !r.hidden);
  const set = (i: number, scroll = true) => {
    const list = all();
    index = list.length ? Math.max(-1, Math.min(i, list.length - 1)) : -1;
    list.forEach((r, n) => r.classList.toggle("active", n === index));
    const row = list[index];
    if (!row) return;
    // Only while the menu has the focus: a menu opened from a touch toolbar leaves it in the text.
    if (opts.focusRows && document.activeElement !== row && menu.contains(document.activeElement)) row.focus({ preventScroll: true });
    if (scroll) row.scrollIntoView({ block: "nearest" });
  };
  menu.addEventListener("pointermove", (e) => {
    if (e.pointerType === "touch") return;
    const row = (e.target as HTMLElement).closest?.<HTMLElement>(".menu-item");
    if (!row || !menu.contains(row)) return;
    const at = all().indexOf(row);
    if (at >= 0 && at !== index) set(at, false);
  });
  (opts.keysFrom ?? menu).addEventListener("keydown", (e) => {
    const list = all();
    if (!list.length) return;
    let next: number | null = null;
    if (e.key === "ArrowDown") next = index < 0 ? 0 : (index + 1) % list.length;
    else if (e.key === "ArrowUp") next = index < 0 ? list.length - 1 : (index - 1 + list.length) % list.length;
    else if (e.key === "Home" && opts.focusRows) next = 0;
    else if (e.key === "End" && opts.focusRows) next = list.length - 1;
    else if (e.key === "Enter" && !opts.focusRows && index >= 0) {
      e.preventDefault();
      list[index]!.click();
      return;
    }
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    set(next);
  });
  return { set, current: () => all()[index] ?? null };
}
