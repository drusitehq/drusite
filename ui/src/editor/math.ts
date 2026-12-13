// SPDX-License-Identifier: AGPL-3.0-or-later

// Typesetting LaTeX with KaTeX. KaTeX is loaded the first time a page shows a formula, as the
// code highlighter is, so a page without one never pays for it.

import "katex/dist/katex.min.css";

type Katex = typeof import("katex").default;

let katex: Katex | null = null;
let loading: Promise<Katex> | null = null;
const waiting = new Set<() => void>();

function load(): Promise<Katex> {
  loading ??= import("katex").then((m) => {
    katex = m.default;
    for (const fn of waiting) fn();
    waiting.clear();
    return katex;
  });
  return loading;
}

/**
 * Draws `latex` into `el`, as a formula in a line or (`display`) on a line of its own. Until
 * KaTeX has loaded it shows the LaTeX; a formula KaTeX can't read shows its LaTeX, marked.
 */
export function renderMath(el: HTMLElement, latex: string, display: boolean): void {
  const source = latex.trim();
  el.dataset.latex = source;
  if (!katex) {
    el.textContent = source;
    el.classList.add("math-pending");
    const again = () => {
      if (el.dataset.latex === source) renderMath(el, source, display);
    };
    waiting.add(again);
    void load();
    return;
  }
  el.classList.remove("math-pending");
  try {
    katex.render(source, el, { displayMode: display, throwOnError: true, output: "htmlAndMathml", strict: "ignore" });
    el.classList.remove("math-error");
    el.removeAttribute("title");
  } catch (e) {
    el.textContent = source;
    el.classList.add("math-error");
    el.title = e instanceof Error ? e.message.replace(/^KaTeX parse error: /, "") : String(e);
  }
}

/** Whether `latex` is a formula KaTeX can read: null if so, else why not. Loads KaTeX first. */
export async function mathError(latex: string): Promise<string | null> {
  const k = await load();
  try {
    k.renderToString(latex, { throwOnError: true, strict: "ignore" });
    return null;
  } catch (e) {
    return e instanceof Error ? e.message.replace(/^KaTeX parse error: /, "") : String(e);
  }
}
