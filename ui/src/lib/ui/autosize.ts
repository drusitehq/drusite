// SPDX-License-Identifier: AGPL-3.0-or-later

// A textarea as tall as its text: a page's title and description wrap onto as many lines as they
// take, at any width, instead of being cut off.

/**
 * Keeps `node` as tall as its content. It fits again when its text changes, when its width does
 * (a narrower window, a rotated tablet, a phone's outer screen) and once web fonts have loaded,
 * since each of those can change how many lines the text takes.
 */
export function autosize(node: HTMLTextAreaElement, _value?: unknown) {
  let width = -1;
  const fit = () => {
    node.style.height = "auto";
    node.style.height = `${node.scrollHeight}px`;
  };
  const watch =
    typeof ResizeObserver === "undefined"
      ? null
      : new ResizeObserver((entries) => {
          const w = entries[entries.length - 1]!.contentRect.width;
          if (w === width) return;
          width = w;
          fit();
        });
  watch?.observe(node);
  node.addEventListener("input", fit);
  void document.fonts?.ready.then(fit);
  fit();
  return {
    /** The value changed from outside (another device renamed the page): fit it. */
    update() {
      fit();
    },
    destroy() {
      watch?.disconnect();
      node.removeEventListener("input", fit);
    },
  };
}

/** The text a one-line field keeps: what's pasted or dropped into it loses its line breaks. */
export function oneLine(text: string): string {
  return text.replace(/\s*[\r\n]+\s*/g, " ");
}
