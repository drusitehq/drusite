// SPDX-License-Identifier: AGPL-3.0-or-later

// A code block's or a table's caption: a plain line under it, as Notion's and Flowplan's. It's
// the block's kind's `caption`, written when the field is left (or Enter), and shows only when
// there is one, or while one is being added from the block's menu ("Add caption").

import type { EditorView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { attrsOf } from "./convert";

export interface CaptionField {
  /** The line, to put under the block. */
  dom: HTMLElement;
  /** Shows the block's caption as it is now. */
  update(caption: string | undefined): void;
}

/** The caption line of the block at `getPos()`. */
export function captionField(view: EditorView, getPos: () => number | undefined): CaptionField {
  const dom = document.createElement("div");
  dom.className = "block-caption";
  dom.contentEditable = "false";
  const input = document.createElement("input");
  input.type = "text";
  input.className = "block-caption-input";
  input.placeholder = t("Write a caption…");
  input.setAttribute("aria-label", t("Caption"));
  input.spellcheck = true;
  dom.append(input);
  let shown = "";

  const show = (caption: string) => {
    shown = caption;
    if (document.activeElement !== input) input.value = caption;
    dom.classList.toggle("has-caption", caption !== "");
  };

  const commit = () => {
    const pos = getPos();
    const node = pos === undefined ? null : view.state.doc.nodeAt(pos);
    if (pos === undefined || !node) return;
    const caption = input.value.replace(/\s+/g, " ").trim();
    const kind = attrsOf(node).kind as BlockKind;
    if (kind.type !== "code" && kind.type !== "table") return;
    if ((kind.caption ?? "") === caption) return;
    const next = { ...kind, caption: caption || undefined } as BlockKind;
    view.dispatch(view.state.tr.setNodeMarkup(pos, undefined, { ...node.attrs, kind: next }));
  };

  /** Back to the block's text, after its caption. */
  const back = () => {
    dom.classList.remove("adding");
    view.focus();
  };

  input.addEventListener("keydown", (e) => {
    e.stopPropagation();
    if (e.key === "Enter") {
      e.preventDefault();
      commit();
      back();
    } else if (e.key === "Escape") {
      e.preventDefault();
      input.value = shown;
      back();
    }
  });
  input.addEventListener("blur", () => {
    commit();
    dom.classList.remove("adding");
    dom.classList.toggle("has-caption", input.value.trim() !== "");
  });

  return {
    dom,
    update: (caption) => show(caption ?? ""),
  };
}

/** Opens the caption line of the code block or table at `pos`, to write in. */
export function editCaption(view: EditorView, pos: number) {
  const block = view.nodeDOM(pos) as HTMLElement | null;
  const line = block?.querySelector<HTMLElement>(":scope > .block-caption, :scope > .tbl-scroll ~ .block-caption");
  const input = line?.querySelector<HTMLInputElement>("input");
  if (!line || !input) return;
  line.classList.add("adding");
  input.focus();
  input.setSelectionRange(input.value.length, input.value.length);
}
