// SPDX-License-Identifier: AGPL-3.0-or-later

// Other pages, shown in a page as Notion shows them:
//
// - A **page block** (`{ type: "page" }`): a line with the page's icon and current title that
//   opens it, made with "Link to page" (or by an import, or added by Drusite before 1.5.0). It's
//   a link: deleting it never touches the page. Subpages show in the sidebar, not here
//   (`drusite_core::children`).
// - A **mention** (`@Page`): an inline chip with the page's icon and current title.
// - Hovering either, or a link to a page, shows a preview card: the page's path, title,
//   description and first lines.
// - An inline database or canvas is different: its block is where it lives, so deleting the
//   block moves it to the trash, and undoing the delete brings it back.

import type { Node } from "prosemirror-model";
import { type EditorState, NodeSelection, Plugin, PluginKey, TextSelection, type Transaction } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView, type NodeView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { BlockId, BlockKind, PageId, PageInfo } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { placeBelow } from "../lib/ui/floating";
import { attachmentUrl } from "./attachments";
import { attrsOf } from "./convert";
import { nameOf, pageInfo, pageState, pathOf, watchPages } from "./names";
import { blockDom, blockType, schema } from "./schema";
import { blockAround, forEachBlock } from "./tree";
import { queryHost } from "./query";
import { FROM_CORE } from "./sync";
import { linkedBlock, linkedPage, missingPage } from "./links";

const KIND_ICON: Record<PageInfo["kind"], IconName> = {
  page: "file-text",
  journal: "calendar-days",
  database: "table-properties",
  canvas: "presentation",
};

/** A page's icon as an element: its emoji, its picture, or its kind's icon. */
export function pageIconEl(id: string, size = 18): HTMLElement {
  const info = pageInfo(id);
  const span = document.createElement("span");
  span.className = "page-ref-icon";
  span.setAttribute("aria-hidden", "true");
  span.style.setProperty("--size", `${size}px`);
  const icon = info?.icon;
  if (icon?.type === "emoji") {
    span.classList.add("emoji");
    span.textContent = icon.emoji;
  } else if (icon?.type === "image") {
    const img = document.createElement("img");
    img.alt = "";
    img.draggable = false;
    span.append(img);
    attachmentUrl(icon.file.blob, icon.file.mime).then(
      (u) => (img.src = u),
      () => {},
    );
  } else {
    span.innerHTML = iconSvg(info ? KIND_ICON[info.kind] : "file-text", size);
  }
  return span;
}

/** The page a block shows: a link to a page, an inline database, a canvas. */
export function shownPage(kind: BlockKind): PageId | null {
  if (kind.type === "page") return kind.page;
  if (kind.type === "database") return kind.database;
  if (kind.type === "canvas") return kind.canvas;
  return null;
}

/** What the app does for links to pages here. */
export interface PageHost {
  client: CoreClient;
  open?: (id: PageId) => void;
  /** The page being edited, once it exists (a journal day's draft doesn't yet). */
  page: () => PageId | null;
}

// ---- The page block ----

/** A block showing another page: its icon and title, opening it on a click. */
export function pageBlockView(node: Node): NodeView {
  const open = queryHost()?.open;
  const dom = document.createElement("div");
  const setAttrs = (n: Node) => {
    const spec = blockDom(n) as [string, Record<string, string>];
    for (const [k, v] of Object.entries(spec[1])) dom.setAttribute(k, v);
  };
  const contentDOM = document.createElement("div");
  contentDOM.hidden = true;
  const link = document.createElement("button");
  link.type = "button";
  link.className = "page-block-link";
  link.contentEditable = "false";
  dom.append(link, contentDOM);
  setAttrs(node);

  let page = attrsOf(node).kind.type === "page" ? (attrsOf(node).kind as { page: PageId }).page : ("" as PageId);
  const render = () => {
    const state = pageState(page);
    const title = document.createElement("span");
    title.className = "page-block-title";
    title.textContent = nameOf(page);
    link.replaceChildren(pageIconEl(page), title);
    link.dataset.pageLink = page;
    link.classList.toggle("missing", state !== "here");
    if (state === "trash") {
      const note = document.createElement("span");
      note.className = "page-block-note";
      note.textContent = t("In the Trash");
      link.append(note);
    }
    const info = pageInfo(page);
    link.setAttribute(
      "aria-label",
      state === "here" ? (info?.kind === "database" ? t("Open {name} (database)", { name: nameOf(page) }) : t("Open {name}", { name: nameOf(page) })) : nameOf(page),
    );
  };
  render();
  const stop = watchPages(render);
  link.addEventListener("mousedown", (e) => e.preventDefault());
  link.addEventListener("click", () => {
    if (open && !missingPage(page)) open(page);
  });
  return {
    dom,
    contentDOM,
    update(next) {
      const k = attrsOf(next).kind;
      if (k.type !== "page") return false;
      setAttrs(next);
      if (k.page !== page) {
        page = k.page;
        render();
      }
      return true;
    },
    stopEvent: (e) => link.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => link.contains(m.target as globalThis.Node),
    destroy: stop,
  };
}

// ---- Mentions ----

/** A mention: the page's icon and current title, redrawn as it changes. */
export function mentionView(node: Node): NodeView {
  const dom = document.createElement("a");
  dom.className = "mention";
  dom.contentEditable = "false";
  let page = String(node.attrs.page);
  const render = () => {
    dom.dataset.mention = page;
    dom.dataset.pageLink = page;
    dom.href = `drusite:page/${page}`;
    const title = document.createElement("span");
    title.className = "mention-title";
    title.textContent = nameOf(page);
    dom.replaceChildren(pageIconEl(page, 15), title);
    dom.classList.toggle("missing", pageState(page) !== "here");
  };
  render();
  const stop = watchPages(render);
  // A click or a tap opens the page, as in Notion (a touch never reaches ProseMirror's own
  // click handling for a node like this).
  dom.addEventListener("mousedown", (e) => e.preventDefault());
  dom.addEventListener("click", (e) => {
    e.preventDefault();
    const open = queryHost()?.open;
    if (e.button === 0 && open && !missingPage(page)) open(page as PageId);
  });
  return {
    dom,
    stopEvent: (e) => e.type === "mousedown" || e.type === "click",
    update(next) {
      if (next.type !== node.type) return false;
      if (String(next.attrs.page) !== page) {
        page = String(next.attrs.page);
        render();
      }
      return true;
    },
    ignoreMutation: () => true,
    destroy: stop,
  };
}

/** Puts a mention of `page` in place of `from`–`to`, with a space after it, as Notion does. */
export function insertMention(view: EditorView, from: number, to: number, page: PageId): void {
  const mention = schema.nodes.mention!.create({ page });
  const tr = view.state.tr.replaceWith(from, to, [mention, schema.text(" ")]);
  view.dispatch(tr.setSelection(TextSelection.create(tr.doc, from + 2)).scrollIntoView());
  view.focus();
}

// ---- Previews ----

/** How long the pointer rests on a link before its preview shows, as in Notion. */
const PREVIEW_DELAY = 450;

class Preview {
  private dom: HTMLDivElement;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** The link shown, by its target (`<page>` or `<page>#<block>`), and where. */
  private shown: { target: string; anchor: Element } | null = null;
  private over = false;
  private onOver: (e: MouseEvent) => void;
  private onOut: (e: MouseEvent) => void;
  private onScroll: () => void;

  constructor(
    private readonly view: EditorView,
    private readonly host: PageHost,
  ) {
    this.dom = document.createElement("div");
    this.dom.className = "popover page-preview";
    this.dom.setAttribute("role", "tooltip");
    this.dom.hidden = true;
    this.dom.addEventListener("mouseenter", () => (this.over = true));
    this.dom.addEventListener("mouseleave", () => {
      this.over = false;
      this.later(() => this.hide());
    });
    document.body.append(this.dom);
    this.onOver = (e) => {
      const anchor = (e.target as Element | null)?.closest?.("[data-page-link], a[href^='drusite:page/']");
      if (!anchor || !view.dom.contains(anchor)) return;
      // A link to one block of a page is `drusite:page/<page>#<block>`: its preview is the
      // page's, from that block on.
      const href = anchor.getAttribute("href") ?? "";
      const page = anchor.getAttribute("data-page-link") ?? linkedPage(href);
      if (!page) return;
      const block = anchor.hasAttribute("data-page-link") ? undefined : linkedBlock(href)?.block;
      const target = block ? `${page}#${block}` : page;
      if (this.shown?.target === target && this.shown.anchor === anchor) {
        clearTimeout(this.timer);
        return;
      }
      this.later(() => void this.show(page, block, anchor));
    };
    this.onOut = (e) => {
      const from = (e.target as Element | null)?.closest?.("[data-page-link], a[href^='drusite:page/']");
      if (!from) return;
      const to = e.relatedTarget as globalThis.Node | null;
      if (to && (from.contains(to) || this.dom.contains(to))) return;
      this.later(() => {
        if (!this.over) this.hide();
      });
    };
    this.onScroll = () => this.hide();
    // Only with a pointer that hovers: on a touch screen a tap opens the page instead.
    if (window.matchMedia?.("(hover: hover)").matches ?? true) {
      view.dom.addEventListener("mouseover", this.onOver);
      view.dom.addEventListener("mouseout", this.onOut);
      window.addEventListener("scroll", this.onScroll, true);
    }
  }

  private later(fn: () => void) {
    clearTimeout(this.timer);
    this.timer = setTimeout(fn, PREVIEW_DELAY);
  }

  private hide() {
    clearTimeout(this.timer);
    this.dom.hidden = true;
    this.shown = null;
  }

  private async show(page: string, block: string | undefined, anchor: Element) {
    if (!anchor.isConnected) return;
    const info = pageInfo(page);
    const target = block ? `${page}#${block}` : page;
    this.shown = { target, anchor };
    const head = document.createElement("div");
    head.className = "page-preview-head";
    const path = pathOf(page);
    if (path.length) {
      const crumbs = document.createElement("div");
      crumbs.className = "page-preview-path";
      crumbs.textContent = path.join(" / ");
      head.append(crumbs);
    }
    const title = document.createElement("div");
    title.className = "page-preview-title";
    title.append(pageIconEl(page, 20), nameOf(page));
    head.append(title);
    const body = document.createElement("div");
    body.className = "page-preview-body";
    if (info?.description && !block) {
      const d = document.createElement("p");
      d.className = "page-preview-description";
      d.textContent = info.description;
      body.append(d);
    }
    this.dom.replaceChildren(head, body);
    if (!info) {
      const note = document.createElement("p");
      note.className = "page-preview-empty";
      note.textContent = pageState(page) === "trash" ? t("This page is in the Trash.") : t("This page was deleted.");
      body.append(note);
    }
    this.place(anchor);
    this.dom.hidden = false;
    if (!info || info.kind === "database" || info.kind === "canvas") return;
    try {
      const blocks = await this.host.client.peekPage(page as PageId, block as BlockId | undefined);
      if (this.shown?.target !== target) return;
      // The linked block was deleted: the preview is the page's top, and says so.
      if (block && blocks[0]?.id !== block) {
        const p = document.createElement("p");
        p.className = "page-preview-empty";
        p.textContent = t("This block no longer exists.");
        body.append(p);
      }
      const lines = blocks.map((b) => b.spans.map((s) => s.text).join("")).filter((t) => t.trim() !== "");
      for (const line of lines.slice(0, 5)) {
        const p = document.createElement("p");
        p.textContent = line.length > 140 ? `${line.slice(0, 140)}…` : line;
        body.append(p);
      }
      if (lines.length === 0 && (block || !info.description)) {
        const p = document.createElement("p");
        p.className = "page-preview-empty";
        p.textContent = t("Nothing written yet.");
        body.append(p);
      }
      this.place(anchor);
    } catch {
      // A page still on its way from the server: the title is preview enough.
    }
  }

  private place(anchor: Element) {
    const rect = anchor.getBoundingClientRect();
    const { top, left } = placeBelow(rect, { width: this.dom.offsetWidth, height: this.dom.offsetHeight });
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  destroy() {
    clearTimeout(this.timer);
    this.view.dom.removeEventListener("mouseover", this.onOver);
    this.view.dom.removeEventListener("mouseout", this.onOut);
    window.removeEventListener("scroll", this.onScroll, true);
    this.dom.remove();
  }
}

// ---- Making subpages ----

/** Set on a transaction to make a subpage ("page") or full-page database in the block the cursor is in. */
export const MAKE_SUBPAGE = "drusite.makeSubpage";
/** Set on a transaction to turn the block the cursor is in into a subpage. */
export const TURN_INTO_PAGE = "drusite.turnIntoPage";

/**
 * Makes a subpage of `page` (or a full-page database in it), leaves an `@` mention of it where the
 * cursor is, as Notion's `/page` leaves a line for it, and opens it once the mention is saved.
 * Made from the sidebar, a page adds nothing to its parent's text.
 */
export async function makeSubpage(
  view: EditorView,
  client: CoreClient,
  page: PageId,
  what: "page" | "database",
  flush: () => Promise<void>,
  open?: (id: PageId) => void,
): Promise<void> {
  const made = what === "page" ? await client.createPage(page, "") : (await client.createDatabase(page, "", false, "empty")).page;
  if (!view.isDestroyed) {
    const { from, to } = view.state.selection;
    insertMention(view, from, to, made.id);
    await flush();
  }
  open?.(made.id);
}

/** Turns the block the cursor is in into a subpage, once the core has every edit before it. */
export async function turnIntoPage(view: EditorView, client: CoreClient, page: PageId, flush: () => Promise<void>): Promise<void> {
  await flush();
  const at = blockAround(view.state.selection.$from)?.pos;
  if (at === undefined) return;
  const id = attrsOf(view.state.doc.nodeAt(at)!).id;
  if (!id || id.startsWith("tmp-")) return;
  // The core changes the page; the editor hears of it and shows the block as a link to the page.
  await client.turnIntoPage(page, id);
}

// ---- Keeping them from going by accident ----

/** Whether a top-level block shows another page (and has no text you can see). */
function showsPage(node: Node | null | undefined): boolean {
  return !!node && node.type === blockType && shownPage(attrsOf(node).kind) !== null;
}

/** The block one press of Backspace or Delete has marked for the next press to delete. */
const armedKey = new PluginKey<number | null>("page-line-armed");

/**
 * Backspace at the start of a line just after a block showing a page (a line linking to one, an
 * inline database, a canvas), or Delete at the end of one just before it, marks that block (it's
 * highlighted) rather than deleting it; a second press deletes it. ProseMirror would otherwise
 * treat the block, which shows no text, as an empty line and delete it at once, unseen.
 *
 * The cursor stays where it is meanwhile. Selecting the block instead (a node selection, as
 * before) left the keyboard nowhere in the Mac app's WebKit: the next Backspace never reached the
 * page, and WebKit took it as Back.
 */
function guardKey(state: EditorState, dispatch: (tr: Transaction) => void, key: "Backspace" | "Delete"): boolean {
  const { selection } = state;
  if (!(selection instanceof TextSelection) || !selection.empty || selection.$from.parent.type !== blockType) return false;
  const $pos = selection.$from;
  const block = $pos.parent;
  // The blocks beside it: the page's, or its column's.
  const holder = $pos.node($pos.depth - 1);
  const index = $pos.index($pos.depth - 1);
  let target: number;
  if (key === "Backspace") {
    if ($pos.parentOffset !== 0 || index === 0) return false;
    const prev = holder.child(index - 1);
    if (!showsPage(prev) || showsPage(block)) return false;
    target = $pos.before() - prev.nodeSize;
  } else {
    if ($pos.parentOffset !== block.content.size || index + 1 >= holder.childCount) return false;
    const next = holder.child(index + 1);
    if (!showsPage(next) || showsPage(block)) return false;
    target = $pos.after();
  }
  if (armedKey.getState(state) !== target) {
    dispatch(state.tr.setMeta(armedKey, target).scrollIntoView());
    return true;
  }
  const node = state.doc.nodeAt(target)!;
  dispatch(state.tr.delete(target, target + node.nodeSize).scrollIntoView());
  return true;
}

// ---- The plugin ----

/** The inline databases and canvases the top-level blocks are: lines linking to pages don't count. */
function embeddedIn(doc: Node): Set<PageId> {
  const out = new Set<PageId>();
  forEachBlock(doc, (n) => {
    const k = attrsOf(n).kind;
    if (k.type === "database" || k.type === "canvas") out.add(shownPage(k)!);
  });
  return out;
}

/**
 * Pages in the text: a click on a mention opens it, typing on a page block carries on below
 * it, previews on hover, and an inline database or canvas of this page whose block is deleted
 * goes to the trash (and comes back when the block does). Deleting a line linking to a page
 * deletes only the link.
 */
export function pagesPlugin(host: PageHost): Plugin {
  return new Plugin<number | null>({
    key: armedKey,
    // The block marked by a first Backspace or Delete, until anything else happens.
    state: {
      init: (): number | null => null,
      apply: (tr, prev, oldState): number | null => {
        const meta = tr.getMeta(armedKey) as number | undefined;
        if (meta !== undefined) return meta;
        if (prev === null) return null;
        // WebKit reports the selection again when the highlight is drawn, and the core answers
        // edits with bookkeeping of its own: only a cursor that moves, or text that does, ends it.
        let moves = false;
        for (const step of tr.steps) step.getMap().forEach(() => (moves = true));
        if (moves || !tr.selection.eq(oldState.selection)) return null;
        return prev;
      },
    },
    view: (view) => new Preview(view, host),
    appendTransaction(trs, oldState, newState) {
      // Only what this person did here: never the core's own changes (another device's, a reload).
      const local = trs.filter((t: Transaction) => t.docChanged && !t.getMeta(FROM_CORE));
      if (local.length === 0) return null;
      const page = host.page();
      if (!page) return null;
      const before = embeddedIn(oldState.doc);
      const after = embeddedIn(newState.doc);
      for (const gone of before) {
        if (after.has(gone)) continue;
        // An inline database or canvas of this page loses its place: it goes to the trash.
        if (pageInfo(gone)?.parent === page) void host.client.deletePage(gone).catch(() => {});
      }
      for (const back of after) {
        if (before.has(back)) continue;
        // Its block came back (undo, a paste): so does the page, where it was.
        if (pageState(back) === "trash") void host.client.restorePage(back).catch(() => {});
      }
      return null;
    },
    props: {
      // A page block shows no text: typing on it, or Enter, starts a new line below it.
      handleTextInput(view, from, to, text) {
        const $from = view.state.doc.resolve(from);
        if ($from.parent.type !== blockType || attrsOf($from.parent).kind.type !== "page" || to !== from) return false;
        const after = $from.after();
        const para = blockType.create({ id: null, kind: { type: "paragraph" }, indent: attrsOf($from.parent).indent }, schema.text(text));
        const tr = view.state.tr.insert(after, para);
        view.dispatch(tr.setSelection(TextSelection.create(tr.doc, after + 1 + text.length)).scrollIntoView());
        return true;
      },
      // A page block with the cursor in it (the arrow keys can put it there) shows it's selected.
      decorations(state) {
        const decos: Decoration[] = [];
        const armed = armedKey.getState(state);
        const node = armed !== null && armed !== undefined ? state.doc.nodeAt(armed) : null;
        if (node) decos.push(Decoration.node(armed!, armed! + node.nodeSize, { class: "page-block-armed" }));
        const { $from } = state.selection;
        const around = blockAround($from);
        if (around && showsPage(around.node) && !(state.selection instanceof NodeSelection)) {
          decos.push(Decoration.node(around.pos, around.pos + around.node.nodeSize, { class: "page-block-current" }));
        }
        return decos.length ? DecorationSet.create(state.doc, decos) : null;
      },
      handleKeyDown(view, event) {
        if ((event.key === "Backspace" || event.key === "Delete") && !event.metaKey && !event.ctrlKey && !event.altKey)
          return guardKey(view.state, view.dispatch, event.key);
        if (event.key !== "Enter" || event.shiftKey || event.metaKey || event.ctrlKey || event.altKey) return false;
        const { $from, empty } = view.state.selection;
        if (!empty || $from.parent.type !== blockType || attrsOf($from.parent).kind.type !== "page") return false;
        const after = $from.after();
        const tr = view.state.tr.insert(after, blockType.create({ id: null, kind: { type: "paragraph" }, indent: attrsOf($from.parent).indent }));
        view.dispatch(tr.setSelection(TextSelection.create(tr.doc, after + 1)).scrollIntoView());
        return true;
      },
    },
  });
}
