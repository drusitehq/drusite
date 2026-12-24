// SPDX-License-Identifier: AGPL-3.0-or-later

// How many of a row's things fit in the lines it may take, with "+N" for the rest (FitRow.svelte).

export interface Fit {
  /** How wide the row is, and the gap between two things on a line. */
  width: number;
  gap: number;
  /** The most lines it takes. */
  lines: number;
  /** What's before them, each thing itself, "+N", and what's after, all by width. */
  lead: number[];
  items: number[];
  more: number;
  tail: number[];
}

/** How many lines things this wide take, one after another, wrapped. */
export function linesOf(widths: number[], width: number, gap: number): number {
  let lines = 0;
  let at = Infinity;
  for (const w of widths) {
    if (at + gap + w > width) {
      lines += 1;
      at = w;
    } else at += gap + w;
  }
  return lines;
}

/** How many things show: all of them if they fit, else as many as leave room for "+N" too. At
 *  least one, however narrow the row. */
export function fits({ width, gap, lines, lead, items, more, tail }: Fit): number {
  if (linesOf([...lead, ...items, ...tail], width, gap) <= lines) return items.length;
  for (let n = items.length - 1; n > 1; n--) {
    if (linesOf([...lead, ...items.slice(0, n), more, ...tail], width, gap) <= lines) return n;
  }
  return Math.min(1, items.length);
}
