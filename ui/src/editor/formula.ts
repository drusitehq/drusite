// SPDX-License-Identifier: AGPL-3.0-or-later

// Formulas, in LaTeX: in a line (a `formula` node; the core's text with the `math` mark), or on
// a line of their own (an equation block, whose text is the LaTeX). Both show typeset; a click
// (or Enter on a selected one) opens the editor (lib/page/FormulaEditor.svelte). Typed: `$x^2$` in
// a line, `$$` and a space or Enter on an empty line.

import { InputRule } from "prosemirror-inputrules";
import type { Node } from "prosemirror-model";
import { type Command, NodeSelection, Plugin, TextSelection } from "prosemirror-state";
import type { EditorView, NodeView } from "prosemirror-view";
import { mount, unmount } from "svelte";

import { t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { attrsOf } from "./convert";
import { renderMath } from "./math";
import { blockDom, blockType, formulaType, schema } from "./schema";
import { blockAround } from "./tree";

let closeOpen: (() => void) | null = null;

/** Opens the formula editor by `anchor`. `onsave` gets the LaTeX; `ondelete` is Delete (or an empty save). */
export async function editFormula(
  anchor: HTMLElement,
  opts: { latex: string; display: boolean; isNew?: boolean },
  onsave: (latex: string) => void,
  ondelete: () => void,
  onclose?: () => void,
): Promise<void> {
  closeOpen?.();
  const { default: FormulaEditor } = await import("../lib/page/FormulaEditor.svelte");
  const target = document.createElement("div");
  document.body.append(target);
  let done = false;
  const close = () => {
    if (done) return;
    done = true;
    if (closeOpen === close) closeOpen = null;
    void unmount(app);
    target.remove();
    onclose?.();
  };
  const app = mount(FormulaEditor, {
    target,
    props: {
      anchor,
      latex: opts.latex,
      display: opts.display,
      isNew: opts.isNew ?? false,
      onsave: (latex: string) => {
        close();
        onsave(latex);
      },
      ondelete: () => {
        close();
        ondelete();
      },
      onclose: close,
    },
  });
  closeOpen = close;
}

/** The formula node at `pos`: edits it in place, or takes it out. */
function editInline(view: EditorView, getPos: () => number | undefined, anchor: HTMLElement, isNew = false): void {
  const pos = getPos();
  if (pos === undefined || !view.editable) return;
  const node = view.state.doc.nodeAt(pos);
  if (!node || node.type !== formulaType) return;
  const latex = String(node.attrs.latex);
  void editFormula(
    anchor,
    { latex, display: false, isNew },
    (next) => {
      const at = getPos();
      if (at === undefined || view.state.doc.nodeAt(at)?.type !== formulaType) return;
      const tr = view.state.tr.setNodeAttribute(at, "latex", next);
      view.dispatch(tr.setSelection(TextSelection.create(tr.doc, at + 1)));
      view.focus();
    },
    () => {
      const at = getPos();
      if (at === undefined || view.state.doc.nodeAt(at)?.type !== formulaType) return;
      view.dispatch(view.state.tr.delete(at, at + 1));
      view.focus();
    },
    () => view.focus(),
  );
}

/** A formula in a line: drawn typeset; a click opens it. */
export function formulaView(node: Node, view: EditorView, getPos: () => number | undefined): NodeView {
  const dom = document.createElement("span");
  dom.className = "formula";
  dom.contentEditable = "false";
  dom.setAttribute("role", "button");
  dom.setAttribute("aria-label", t("Formula: {latex}", { latex: String(node.attrs.latex) }));
  let latex = String(node.attrs.latex);
  renderMath(dom, latex, false);
  dom.addEventListener("mousedown", (e) => e.preventDefault());
  dom.addEventListener("click", (e) => {
    e.preventDefault();
    editInline(view, getPos, dom);
  });
  return {
    dom,
    update(next) {
      if (next.type !== formulaType) return false;
      const l = String(next.attrs.latex);
      if (l !== latex) {
        latex = l;
        renderMath(dom, latex, false);
        dom.setAttribute("aria-label", t("Formula: {latex}", { latex }));
      }
      return true;
    },
    selectNode: () => dom.classList.add("selected"),
    deselectNode: () => dom.classList.remove("selected"),
    stopEvent: (e) => e.type === "click" || e.type === "mousedown",
    ignoreMutation: () => true,
  };
}

/** Edits the equation block at `pos` (`isNew`: Cancel turns it back into an empty line). */
export function editEquation(view: EditorView, pos: number, isNew = false): void {
  const node = view.state.doc.nodeAt(pos);
  if (!node || attrsOf(node).kind.type !== "equation" || !view.editable) return;
  const anchor = view.nodeDOM(pos) as HTMLElement | null;
  if (!anchor) return;
  const id = attrsOf(node).id;
  const find = (): number | null => {
    const now = view.state.doc.nodeAt(pos);
    if (now && attrsOf(now).kind.type === "equation" && attrsOf(now).id === id) return pos;
    let found: number | null = null;
    view.state.doc.descendants((n, p) => {
      if (found !== null) return false;
      if (n.type === blockType && attrsOf(n).id === id) found = p;
      return true;
    });
    return found;
  };
  void editFormula(
    anchor,
    { latex: node.textContent, display: true, isNew },
    (latex) => {
      const at = find();
      if (at === null) return;
      const block = view.state.doc.nodeAt(at)!;
      const tr = view.state.tr.replaceWith(at + 1, at + 1 + block.content.size, schema.text(latex));
      view.dispatch(tr.setSelection(NodeSelection.create(tr.doc, at)));
      view.focus();
    },
    () => {
      const at = find();
      if (at === null) return;
      const block = view.state.doc.nodeAt(at)!;
      // An equation taken away leaves an empty line where it was, to carry on typing in.
      const tr = view.state.tr.replaceWith(at, at + block.nodeSize, blockType.create({ id: attrsOf(block).id, kind: { type: "paragraph" }, indent: attrsOf(block).indent }));
      view.dispatch(tr.setSelection(TextSelection.create(tr.doc, at + 1)));
      view.focus();
    },
    () => view.focus(),
  );
}

/** A formula on a line of its own: typeset and centred. Its LaTeX is the block's text, hidden. */
export function equationView(node: Node, view: EditorView, getPos: () => number | undefined): NodeView {
  const dom = document.createElement("div");
  const setAttrs = (n: Node) => {
    const spec = blockDom(n) as [string, Record<string, string>];
    for (const [k, v] of Object.entries(spec[1])) dom.setAttribute(k, v);
  };
  setAttrs(node);
  const shown = document.createElement("div");
  shown.className = "equation-shown";
  shown.contentEditable = "false";
  shown.setAttribute("role", "button");
  const contentDOM = document.createElement("div");
  contentDOM.hidden = true;
  dom.append(shown, contentDOM);
  let latex: string | null = null;
  const draw = (n: Node) => {
    const l = n.textContent.trim();
    if (l === latex) return;
    latex = l;
    if (l === "") {
      shown.classList.add("equation-empty");
      shown.innerHTML = iconSvg("sigma", 16);
      shown.append(t("Add a formula"));
      shown.setAttribute("aria-label", t("Add a formula"));
    } else {
      shown.classList.remove("equation-empty");
      renderMath(shown, l, true);
      shown.setAttribute("aria-label", t("Formula: {latex}", { latex: l }));
    }
  };
  draw(node);
  shown.addEventListener("mousedown", (e) => e.preventDefault());
  shown.addEventListener("click", () => {
    const pos = getPos();
    if (pos !== undefined) editEquation(view, pos);
  });
  return {
    dom,
    contentDOM,
    update(next) {
      if (next.type !== blockType || attrsOf(next).kind.type !== "equation") return false;
      setAttrs(next);
      draw(next);
      return true;
    },
    stopEvent: (e) => shown.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => shown.contains(m.target as globalThis.Node),
  };
}

/** Inserts a formula in the line at the selection: the selected text is its LaTeX to start with. */
export const insertInlineFormula: Command = (state, dispatch, view) => {
  const { from, to, $from } = state.selection;
  if ($from.parent.type !== blockType || !$from.sameParent(state.selection.$to)) return false;
  const kind = attrsOf($from.parent).kind.type;
  if (kind === "code" || kind === "equation") return false;
  const latex = state.doc.textBetween(from, to, " ", " ").trim();
  if (!dispatch) return true;
  const tr = state.tr.replaceWith(from, to, formulaType.create({ latex }));
  tr.setSelection(NodeSelection.create(tr.doc, from));
  dispatch(tr);
  if (view) {
    requestAnimationFrame(() => {
      const dom = view.nodeDOM(from) as HTMLElement | null;
      if (dom) editInline(view, () => from, dom, latex === "");
    });
  }
  return true;
};

/** Edits a selected formula (in a line or a block): Enter on it. */
const editSelected: Command = (state, _dispatch, view) => {
  const sel = state.selection;
  if (!view) return false;
  if (sel instanceof NodeSelection && sel.node.type === formulaType) {
    const dom = view.nodeDOM(sel.from) as HTMLElement | null;
    if (dom) editInline(view, () => sel.from, dom);
    return true;
  }
  const around = blockAround(sel.$from);
  const node = sel instanceof NodeSelection ? sel.node : around?.node;
  const pos = sel instanceof NodeSelection ? sel.from : around?.pos;
  if (!node || pos === undefined || node.type !== blockType || attrsOf(node).kind.type !== "equation") return false;
  editEquation(view, pos);
  return true;
};

/** `$$` alone on a line, then a space or Enter: the line becomes a formula block. */
function equationFrom(view: EditorView, pos: number): boolean {
  const tr = view.state.tr;
  const block = tr.doc.nodeAt(pos)!;
  tr.delete(pos + 1, pos + 1 + block.content.size).setNodeAttribute(pos, "kind", { type: "equation" });
  tr.setSelection(NodeSelection.create(tr.doc, pos));
  view.dispatch(tr);
  requestAnimationFrame(() => editEquation(view, pos, true));
  return true;
}

/**
 * `$x^2$` in a line: the closing `$` makes the formula. Not after a letter or digit, and not
 * when the inside starts or ends with a space, so amounts ("$5 and $10") stay text.
 */
export function formulaRules(): InputRule[] {
  return [
    new InputRule(/(?<![\w\\$])\$([^\s$](?:[^$]*[^\s$\\])?)\$$/, (state, match, start, end) => {
      const $start = state.doc.resolve(start);
      if ($start.parent.type !== blockType) return null;
      const kind = attrsOf($start.parent).kind.type;
      if (kind === "code" || kind === "equation") return null;
      // The rule fires on the closing `$` (typed, not yet in the document).
      return state.tr.replaceWith(start, end, formulaType.create({ latex: match[1]! }));
    }),
  ];
}

/** The plugin: an equation block's keys, and `$$` making one. */
export function formulaPlugin(): Plugin {
  return new Plugin({
    props: {
      handleTextInput(view, from, to, text) {
        const $from = view.state.doc.resolve(from);
        const around = blockAround($from);
        if (!around || around.node.type !== blockType) return false;
        const kind = attrsOf(around.node).kind.type;
        // An equation's text is its LaTeX, edited in the editor: typing there opens it.
        if (kind === "equation") {
          editEquation(view, around.pos);
          return true;
        }
        // `$$` and a space on an empty line.
        if (kind === "paragraph" && text === " " && from === to && around.node.textContent === "$$" && $from.parentOffset === 2) {
          return equationFrom(view, around.pos);
        }
        return false;
      },
      handleKeyDown(view, event) {
        const { state } = view;
        const sel = state.selection;
        if (event.key === "Enter" && !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey) {
          const around = blockAround(sel.$from);
          // `$$` and Enter on an empty line.
          if (sel.empty && around && around.node.type === blockType && attrsOf(around.node).kind.type === "paragraph" && around.node.textContent === "$$") {
            return equationFrom(view, around.pos);
          }
          return editSelected(state, view.dispatch, view);
        }
        // Backspace or Delete in an equation's (hidden) text takes the formula away, not a letter of it.
        if (event.key === "Backspace" || event.key === "Delete") {
          const around = blockAround(sel.$from);
          if (sel instanceof TextSelection && around && attrsOf(around.node).kind.type === "equation") {
            const tr = state.tr.replaceWith(around.pos, around.pos + around.node.nodeSize, blockType.create({ id: attrsOf(around.node).id, kind: { type: "paragraph" }, indent: attrsOf(around.node).indent }));
            view.dispatch(tr.setSelection(TextSelection.create(tr.doc, around.pos + 1)));
            return true;
          }
        }
        return false;
      },
    },
  });
}
