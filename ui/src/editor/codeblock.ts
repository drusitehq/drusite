// SPDX-License-Identifier: AGPL-3.0-or-later

// Code blocks, as in Notion:
//
// - Highlighted in their language, or in the one detected when the block doesn't say (Auto):
//   a shell command reads as Shell, not JavaScript (`languages.ts`). The highlighter loads on its
//   own the first time a page shows a code block (`highlight.ts`); until then, and for plain
//   text, the code shows as it is. Highlighting is decorations: the text the core holds, and the
//   Markdown export, stay plain code.
// - A toolbar at the block's top right, on hover or while the cursor is in the block (keyboard,
//   touch): the language (a searchable list, Auto-detect first), Copy, Wrap (long lines wrap
//   rather than scroll; kept with the block), and ⋯ with Turn into, Duplicate and Delete.
//   Alt+F10 in the block moves the focus to it; the arrows move along it; Escape goes back.

import type { Node } from "prosemirror-model";
import { Plugin, PluginKey, type EditorState, TextSelection } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView, type NodeView } from "prosemirror-view";

import type { BlockKind } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { clampX, visibleBottom, visibleTop } from "../lib/ui/floating";
import { hideHint, hint, showHint } from "../lib/ui/hint";
import { menuRows } from "../lib/ui/menu-rows";
import { captionField } from "./caption";
import { attrsOf } from "./convert";
import { LANGUAGES, type Language, PLAIN, languageOf, quickGuess } from "./languages";
import { copyText } from "./links";
import { blockDom, blockType } from "./schema";
import { blockDepth, forEachBlock } from "./tree";
import { openTurnInto } from "./selection-toolbar";
import { pipeTable, turnIntoTable } from "./table";

type Highlighter = typeof import("./highlight");

let highlighter: Highlighter | null = null;
let loading: Promise<Highlighter> | null = null;

/** Loads the highlighter, once. */
function loadHighlighter(): Promise<Highlighter> {
  loading ??= import("./highlight").then((m) => (highlighter = m));
  return loading;
}

/** What's worked out for a block's code, kept while the code stays the same. */
interface Worked {
  /** The language shown: the block's, or the one detected. Null for plain text. */
  language: Language | null;
  tokens: { from: number; to: number; className: string }[];
}

const cache = new Map<string, Worked>();
const CACHE_SIZE = 300;

/** Past this, a block is highlighted once typing pauses rather than on every key. */
const BIG = 20_000;

function work(code: string, stored: string): Worked | null {
  const k = `${stored}\u0000${code}`;
  const hit = cache.get(k);
  if (hit) {
    cache.delete(k);
    cache.set(k, hit);
    return hit;
  }
  let language = languageOf(stored);
  if (!language && stored.trim() === "") {
    const quick = quickGuess(code);
    const id = quick ?? (highlighter ? highlighter.detect(code) : null);
    if (!quick && !highlighter) return null;
    language = id ? languageOf(id) : null;
  }
  if (language?.hljs && !highlighter) return null;
  const tokens = language?.hljs && highlighter ? highlighter.tokens(code, language.hljs) : [];
  const worked = { language, tokens };
  cache.set(k, worked);
  if (cache.size > CACHE_SIZE) cache.delete(cache.keys().next().value!);
  return worked;
}

interface CodeState {
  decorations: DecorationSet;
  /** Blocks too big to highlight on every key, waiting for a pause. */
  waiting: boolean;
}

const key = new PluginKey<CodeState>("code-blocks");

/** Whether the document has a code block, so the highlighter is worth loading. */
function hasCode(doc: Node): boolean {
  let found = false;
  forEachBlock(doc, (n) => {
    if (!found && attrsOf(n).kind.type === "code") found = true;
  });
  return found;
}

function decorate(state: EditorState, previous: DecorationSet | null, now: boolean): CodeState {
  const decos: Decoration[] = [];
  let waiting = false;
  const head = state.selection.$head;
  const depth = blockDepth(head);
  const current = depth >= 1 ? head.before(depth) : -1;
  forEachBlock(state.doc, (node, pos) => {
    const kind = attrsOf(node).kind;
    if (kind.type !== "code") return;
    const code = node.textContent;
    const big = code.length > BIG && !cache.has(`${kind.language}\u0000${code}`);
    const worked = big && !now ? null : work(code, kind.language);
    if (big && !now) {
      waiting = true;
      // Meanwhile, the colours it had, moved along with the edit.
      if (previous) decos.push(...previous.find(pos + 1, pos + node.nodeSize - 1).filter((d) => d.spec.token));
    }
    const detected = kind.language.trim() === "" ? (worked ? (worked.language?.id ?? PLAIN) : null) : null;
    decos.push(Decoration.node(pos, pos + node.nodeSize, pos === current ? { class: "code-current" } : {}, { code: true, detected }));
    for (const t of worked?.tokens ?? []) decos.push(Decoration.inline(pos + 1 + t.from, pos + 1 + t.to, { class: t.className }, { token: true }));
  });
  return { decorations: DecorationSet.create(state.doc, decos), waiting };
}

export function codeBlocks(): Plugin<CodeState> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  return new Plugin<CodeState>({
    key,
    state: {
      init: (_, state) => decorate(state, null, false),
      apply(tr, prev, _old, state) {
        const meta = tr.getMeta(key) as "now" | undefined;
        if (!tr.docChanged && !tr.selectionSet && !meta) return prev;
        return decorate(state, prev.decorations.map(tr.mapping, tr.doc), meta === "now");
      },
    },
    view(view) {
      const refresh = (now = false) => view.dispatch(view.state.tr.setMeta(key, now ? "now" : "loaded"));
      if (hasCode(view.state.doc)) void loadHighlighter().then(() => !view.isDestroyed && refresh());
      return {
        update(v, prevState) {
          if (!highlighter && v.state.doc !== prevState.doc && hasCode(v.state.doc)) void loadHighlighter().then(() => !v.isDestroyed && refresh());
          clearTimeout(timer);
          if (key.getState(v.state)?.waiting) timer = setTimeout(() => !v.isDestroyed && refresh(true), 400);
        },
        destroy: () => clearTimeout(timer),
      };
    },
    props: {
      decorations: (state) => key.getState(state)?.decorations,
      handleKeyDown(view, e) {
        if (!(e.key === "F10" && e.altKey)) return false;
        const { $head } = view.state.selection;
        const depth = blockDepth($head);
        if (depth < 1 || attrsOf($head.node(depth)).kind.type !== "code") return false;
        const dom = view.nodeDOM($head.before(depth)) as HTMLElement | null;
        const first = dom?.querySelector<HTMLButtonElement>(".code-toolbar button:not([hidden])");
        if (!first) return false;
        dom!.classList.add("code-focus");
        first.focus();
        return true;
      },
    },
  });
}

// ---- The view ----

function button(icon: IconName, label: string, className = "icon-btn code-tool"): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = className;
  b.innerHTML = iconSvg(icon, 15);
  hint(b, label);
  b.tabIndex = -1;
  return b;
}

/**
 * A popover list under `anchor`, kept on screen; closes on a press outside or Escape. `take`
 * puts the focus in it; a menu opened by a touch leaves it in the page, so a phone's keyboard
 * stays up. `align` lines its right edge up with the opener's (end) or its left edge (start).
 */
export function popover(
  opener: HTMLElement,
  className: string,
  build: (close: () => void) => HTMLElement[],
  focus?: () => void,
  take = true,
  align: "start" | "end" = "end",
): HTMLDivElement {
  hideHint();
  const anchor = opener.getBoundingClientRect();
  const box = document.createElement("div");
  box.className = `popover ${className}`;
  // The button stays pressed while its menu is open.
  opener.setAttribute("aria-expanded", "true");
  const close = () => {
    document.removeEventListener("pointerdown", down, true);
    opener.setAttribute("aria-expanded", "false");
    box.remove();
    focus?.();
  };
  const down = (e: PointerEvent) => {
    if (!box.contains(e.target as globalThis.Node)) close();
  };
  box.append(...build(close));
  box.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
    }
  });
  document.body.append(box);
  const h = box.offsetHeight;
  const below = anchor.bottom + 4;
  const top = below + h > visibleBottom() - 8 && anchor.top - 4 - h > visibleTop() ? anchor.top - 4 - h : below;
  box.style.top = `${Math.max(visibleTop() + 8, Math.min(top, visibleBottom() - 8 - h))}px`;
  const x = align === "start" ? anchor.left : anchor.right - box.offsetWidth;
  box.style.left = `${clampX(x, box.offsetWidth)}px`;
  document.addEventListener("pointerdown", down, true);
  if (take) (box.querySelector("input, button") as HTMLElement | null)?.focus();
  return box;
}

export function menuItem(label: string, icon: IconName, run: () => void, extra = ""): HTMLButtonElement {
  const row = document.createElement("button");
  row.type = "button";
  row.className = `menu-item ${extra}`;
  row.setAttribute("role", "menuitem");
  row.innerHTML = iconSvg(icon, 16);
  const l = document.createElement("span");
  l.className = "menu-item-label";
  l.textContent = label;
  row.append(l);
  row.addEventListener("mousedown", (e) => e.preventDefault());
  row.addEventListener("click", run);
  return row;
}

/** Arrow keys move along a row (or down a list) of buttons, as in a toolbar. */
function arrowsMove(container: HTMLElement, selector: string, keys: [string, string]) {
  container.addEventListener("keydown", (e) => {
    const all = [...container.querySelectorAll<HTMLElement>(selector)].filter((b) => !b.hidden);
    const at = all.indexOf(document.activeElement as HTMLElement);
    if (at < 0 || (e.key !== keys[0] && e.key !== keys[1])) return;
    e.preventDefault();
    all[(at + (e.key === keys[1] ? 1 : -1) + all.length) % all.length]!.focus();
  });
}

/** A code block: the code, with its toolbar. */
export function codeBlockView(node: Node, view: EditorView, getPos: () => number | undefined, decorations: readonly Decoration[]): NodeView {
  const spec = blockDom(node) as [string, Record<string, string>];
  const dom = document.createElement("pre");
  const setAttrs = (n: Node) => {
    const s = blockDom(n) as [string, Record<string, string>];
    const kept = ["code-current", "code-focus", "folded-away", "meeting-body", "meeting-tab-hidden", "empty-hint"].filter((c) => dom.classList.contains(c));
    for (const [k, v] of Object.entries(s[1])) dom.setAttribute(k, v);
    if (!attrsOf(n).id) dom.removeAttribute("data-block-id");
    if (kept.length) dom.classList.add(...kept);
  };
  for (const [k, v] of Object.entries(spec[1])) dom.setAttribute(k, v);

  const bar = document.createElement("div");
  bar.className = "code-toolbar";
  bar.contentEditable = "false";
  bar.setAttribute("role", "toolbar");
  bar.setAttribute("aria-label", t("Code block"));
  const lang = document.createElement("button");
  lang.type = "button";
  lang.className = "code-lang";
  lang.tabIndex = -1;
  lang.setAttribute("aria-haspopup", "listbox");
  const copy = button("copy", t("Copy code"));
  const wrap = button("wrap-text", t("Wrap lines"));
  const more = button("ellipsis", t("More actions"));
  more.setAttribute("aria-haspopup", "menu");
  // On a pipe table kept as code (language `table`, as older versions imported one).
  const toTable = document.createElement("button");
  toTable.type = "button";
  toTable.className = "code-to-table";
  toTable.tabIndex = -1;
  toTable.innerHTML = iconSvg("grid-3x3", 14);
  toTable.append(t("Turn into table"));
  toTable.hidden = true;
  toTable.addEventListener("click", () => {
    const pos = getPos();
    const tr = pos === undefined ? null : turnIntoTable(view.state, pos);
    if (tr) view.dispatch(tr.scrollIntoView());
    view.focus();
  });
  bar.append(toTable, lang, copy, wrap, more);
  const contentDOM = document.createElement("code");
  const caption = captionField(view, getPos);
  dom.append(bar, contentDOM, caption.dom);
  arrowsMove(bar, "button", ["ArrowLeft", "ArrowRight"]);
  bar.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      backToText();
    }
  });
  bar.addEventListener("mousedown", (e) => {
    if (e.target !== bar) e.preventDefault();
  });

  let kind = attrsOf(node).kind as Extract<BlockKind, { type: "code" }>;
  let detected: string | null = null;
  const detectedIn = (decos: readonly Decoration[]) =>
    (decos.map((d) => (d as unknown as { spec: { code?: boolean; detected?: string | null } }).spec).find((s) => s?.code)?.detected ?? null) as string | null;

  const backToText = () => {
    dom.classList.remove("code-focus");
    view.focus();
  };
  /** Changes this block's kind, as one step to undo. */
  const setKind = (next: BlockKind) => {
    const pos = getPos();
    if (pos === undefined) return;
    view.dispatch(view.state.tr.setNodeAttribute(pos, "kind", next));
  };

  const render = () => {
    const chosen = languageOf(kind.language);
    const auto = kind.language.trim() === "";
    const found = detected ? languageOf(detected) : null;
    const label = auto ? (found && found.id !== PLAIN ? t("Auto · {language}", { language: found.label }) : t("Auto")) : (chosen?.label ?? kind.language);
    lang.replaceChildren(document.createTextNode(label));
    lang.insertAdjacentHTML("beforeend", iconSvg("chevron-down", 13));
    lang.setAttribute("aria-label", t("Language: {language}", { language: label }));
    toTable.hidden = kind.language.trim().toLowerCase() !== "table" || !pipeTable(node.textContent);
    wrap.setAttribute("aria-pressed", String(!!kind.wrap));
    wrap.classList.toggle("on", !!kind.wrap);
  };
  detected = detectedIn(decorations);
  render();
  caption.update(kind.caption);
  /** Redraws the open language list, if any; gives the current language's row. */
  let draw = (): number => -1;

  lang.addEventListener("click", () => {
    const search = document.createElement("input");
    search.className = "input";
    search.type = "text";
    search.placeholder = t("Search for a language");
    search.setAttribute("aria-label", t("Search for a language"));
    search.autocomplete = "off";
    search.setAttribute("autocapitalize", "off");
    search.setAttribute("autocorrect", "off");
    search.spellcheck = false;
    const list = document.createElement("div");
    list.className = "code-lang-list";
    list.setAttribute("role", "listbox");
    list.setAttribute("aria-label", t("Languages"));
    const none = document.createElement("div");
    none.className = "menu-empty";
    none.textContent = t("No language found");
    const box = popover(lang, "code-lang-menu", (close) => {
      const choose = (id: string) => {
        close();
        setKind({ type: "code", language: id, ...(kind.wrap ? { wrap: true } : {}) });
        backToText();
      };
      draw = () => {
        const q = search.value.trim().toLowerCase();
        const found = detected ? languageOf(detected) : null;
        const options: { id: string; label: string }[] = [
          { id: "", label: found && found.id !== PLAIN ? t("Auto-detect ({language})", { language: found.label }) : t("Auto-detect") },
          ...LANGUAGES.map((l) => ({ id: l.id, label: l.label })),
        ].filter((o) => !q || o.label.toLowerCase().includes(q) || languageOf(q)?.id === o.id);
        const current = languageOf(kind.language)?.id ?? kind.language;
        list.replaceChildren(
          ...options.map((o) => {
            const row = menuItem(o.label, o.id === "" ? "sparkles" : "code", () => choose(o.id));
            row.setAttribute("role", "option");
            row.tabIndex = -1;
            row.setAttribute("aria-selected", String(o.id === current));
            if (o.id === current) row.insertAdjacentHTML("beforeend", iconSvg("check", 14));
            return row;
          }),
        );
        if (!options.length) list.append(none);
        return options.findIndex((o) => o.id === current);
      };
      draw();
      return [search, list];
    });
    // One row highlighted, under the mouse or moved with ↑ ↓; Enter in the search picks it.
    const rows = menuRows(box, () => [...list.querySelectorAll<HTMLElement>(".menu-item")], { focusRows: false, keysFrom: search });
    search.addEventListener("input", () => {
      draw();
      rows.set(0);
    });
    rows.set(Math.max(0, draw()));
  });

  let copied: ReturnType<typeof setTimeout> | undefined;
  copy.addEventListener("click", () => {
    void copyText(node.textContent).then(() => {
      copy.innerHTML = iconSvg("check", 15);
      hint(copy, t("Copied"));
      if (copy.matches(":hover, :focus-visible")) showHint(copy);
      clearTimeout(copied);
      copied = setTimeout(() => {
        copy.innerHTML = iconSvg("copy", 15);
        hint(copy, t("Copy code"));
      }, 1500);
    });
  });

  wrap.addEventListener("click", () => {
    const { wrap: on, ...rest } = kind;
    setKind(on ? rest : { ...rest, wrap: true });
  });

  more.addEventListener("click", () => {
    const anchor = more.getBoundingClientRect();
    const box = popover(more, "code-more-menu", (close) => {
      // A pipe table kept as code (as older versions read one): the table it is.
      const table = pipeTable(node.textContent)
        ? [
            menuItem(t("Turn into table"), "grid-3x3", () => {
              close();
              const pos = getPos();
              const tr = pos === undefined ? null : turnIntoTable(view.state, pos);
              if (tr) view.dispatch(tr.scrollIntoView());
              view.focus();
            }),
          ]
        : [];
      const turn = menuItem(t("Turn into"), "repeat-2", () => {
        close();
        openTurnInto(anchor, kind, (next) => setKind(next.type === "todo" ? { type: "todo", checked: false } : next), backToText);
      });
      turn.insertAdjacentHTML("beforeend", iconSvg("chevron-right", 14));
      const dup = menuItem(t("Duplicate"), "copy", () => {
        close();
        const pos = getPos();
        if (pos === undefined) return;
        const current = view.state.doc.nodeAt(pos)!;
        const copied = blockType.create({ ...current.attrs, id: null }, current.content);
        const at = pos + current.nodeSize;
        const tr = view.state.tr.insert(at, copied);
        view.dispatch(tr.setSelection(TextSelection.create(tr.doc, at + 1)).scrollIntoView());
        backToText();
      });
      const del = menuItem(
        t("Delete"),
        "trash-2",
        () => {
          close();
          const pos = getPos();
          if (pos === undefined) return;
          const { state } = view;
          const current = state.doc.nodeAt(pos)!;
          const tr = state.tr;
          // The page keeps a line to type on.
          if (state.doc.childCount === 1 && state.doc.firstChild === current) tr.replaceWith(pos, pos + current.nodeSize, blockType.create({ id: null, kind: { type: "paragraph" }, indent: 0 }));
          else tr.delete(pos, pos + current.nodeSize);
          tr.setSelection(TextSelection.near(tr.doc.resolve(Math.min(pos, tr.doc.content.size - 1))));
          view.dispatch(tr.scrollIntoView());
          view.focus();
        },
        "danger",
      );
      return [...table, turn, dup, del];
    });
    const rows = menuRows(box, () => [...box.querySelectorAll<HTMLElement>(".menu-item")], { focusRows: true });
    rows.set(0);
  });

  return {
    dom,
    contentDOM,
    update(next, decos) {
      const k = attrsOf(next).kind;
      if (k.type !== "code") return false;
      node = next;
      kind = k;
      detected = detectedIn(decos);
      setAttrs(next);
      render();
      caption.update(k.caption);
      return true;
    },
    stopEvent: (e) => bar.contains(e.target as globalThis.Node) || caption.dom.contains(e.target as globalThis.Node),
    // The toolbar, and the block's own classes (code-focus), aren't the text: no edit to read back.
    ignoreMutation: (m) => (m.type === "attributes" && m.target === dom) || bar.contains(m.target as globalThis.Node) || m.target === bar || caption.dom.contains(m.target as globalThis.Node),
  };
}
