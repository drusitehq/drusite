// SPDX-License-Identifier: AGPL-3.0-or-later

// Putting the editor together for one open page.

import { history } from "prosemirror-history";
import { EditorState, Plugin } from "prosemirror-state";
import { EditorView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { PageId, PageView, Template } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { PICK_FILES, clipboardPicture, insertFiles, pastedFiles, pastesNothing, pickFiles } from "./attachments";
import { blockView, displayPlugin } from "./blocks";
import { drawnCaret } from "./caret";
import { codeBlocks } from "./codeblock";
import { columnView, columnsPlugin, columnsView } from "./columns";
import { formulaPlugin, formulaView } from "./formula";
import { blockHandles } from "./handle";
import { MAKE_CANVAS, makeCanvas } from "./canvas.svelte";
import { MAKE_DATABASE, makeDatabase } from "./database.svelte";
import { baseKeys, editorKeymap, keepTyping, lastShortcut, markdownShortcuts } from "./commands";
import { docNode } from "./convert";
import { clipboardParser, schema } from "./schema";
import { findBlock } from "./tree";
import { destroyLinkEditor, normalizeHref, setLink } from "./linkedit";
import { isWebLink, linkPlugin, linkedBlock, linkedPage, openWebLink } from "./links";
import { nameOf } from "./names";
import { pasteMarkdown } from "./markdown";
import { fitPaste } from "./paste";
import { autoPairs } from "./pairs";
import { mentionPicker } from "./mention";
import { MAKE_SUBPAGE, TURN_INTO_PAGE, makeSubpage, mentionView, pagesPlugin, turnIntoPage } from "./pages";
import { selectionToolbar } from "./selection-toolbar";
import { slashMenu } from "./slash";
import { tablePlugin, tableView } from "./table";
import { FROM_CORE, type Materialize, PageSync, idPlugin } from "./sync";

export { PAGE_LINK } from "./links";

export interface Editor {
  view: EditorView;
  sync: PageSync;
  /** Calls `fn` after every change to the editor's state (text, folding, tabs). */
  onupdate(fn: () => void): () => void;
  /** Sends anything still queued to the core, then tears the editor down. */
  close(): Promise<void>;
}

export function createEditor(
  mount: HTMLElement,
  client: CoreClient,
  page: PageView,
  onError?: (error: unknown) => void,
  openPage?: (id: PageId) => void,
  /** For a draft (`page` doesn't exist yet): makes it, on the first change. */
  materialize?: Materialize,
  /** Whether the page is locked (⋯ → Lock page): read as it changes. */
  locked: () => boolean = () => false,
): Editor {
  const sync = new PageSync(client, page.id, onError, materialize ?? null, page.blocks);
  const listeners = new Set<() => void>();
  const links = linkPlugin({
    web: (href) => void openWebLink(client, href).catch((e: unknown) => onError?.(e)),
    page: openPage,
  });
  const state = EditorState.create({
    doc: docNode(page.blocks),
    // Auto-closing pairs goes before the Markdown shortcuts: stepping over a closer must still fire them.
    plugins: [
      // First: with blocks selected, the keys are theirs.
      blockHandles({ page: () => sync.page || null }),
      slashMenu(),
      mentionPicker({ client, page: () => (sync.page || null) as PageId | null }),
      links,
      selectionToolbar(),
      tablePlugin(),
      columnsPlugin(),
      formulaPlugin(),
      pagesPlugin({ client, open: openPage, page: () => (sync.page || null) as PageId | null }),
      autoPairs(),
      markdownShortcuts(),
      lastShortcut,
      keepTyping,
      editorKeymap(),
      baseKeys(),
      history(),
      idPlugin,
      displayPlugin,
      codeBlocks(),
      drawnCaret(),
      lockGuard(locked),
    ],
  });
  const view = new EditorView(mount, {
    state,
    nodeViews: { block: blockView, mention: mentionView, table: tableView, columns: columnsView, column: columnView, formula: formulaView },
    clipboardParser,
    // Plain text pasted from elsewhere is read as Markdown.
    clipboardTextParser: (text, $context, plain) => pasteMarkdown(text, $context, plain),
    // Pasted blocks go into the block where they're pasted, not over it (`paste.ts`).
    transformPasted: (slice, v) => fitPaste(slice, v.state),
    // A locked page reads as text: no caret, no typing. Toggles still fold (that's the view's).
    editable: () => !locked(),
    dispatchTransaction: (tr) => {
      sync.dispatch(tr);
      for (const fn of listeners) fn();
      if (tr.getMeta(PICK_FILES)) pickFiles(view);
      const template = tr.getMeta(MAKE_DATABASE) as Template | undefined;
      // In a draft, these make the page first: they go inside it.
      if (template)
        sync
          .ready()
          .then((id) => makeDatabase(view, id as PageId, template))
          .catch((e: unknown) => onError?.(e));
      const subpage = tr.getMeta(MAKE_SUBPAGE) as "page" | "database" | undefined;
      if (subpage)
        sync
          .ready()
          .then((id) => makeSubpage(view, client, id as PageId, subpage, () => sync.flush(), openPage))
          .catch((e: unknown) => onError?.(e));
      if (tr.getMeta(TURN_INTO_PAGE))
        sync
          .ready()
          .then((id) => turnIntoPage(view, client, id as PageId, () => sync.flush()))
          .catch((e: unknown) => onError?.(e));
      if (tr.getMeta(MAKE_CANVAS))
        sync
          .ready()
          .then((id) => makeCanvas(view, id as PageId))
          .catch((e: unknown) => onError?.(e));
    },
    // Files pasted or dropped become attachments. A web address pasted over selected text links it.
    handlePaste: (v, event) => {
      const files = pastedFiles(event.clipboardData);
      // A picture the webview left out of the paste (a Mac's HEIC screenshot), from the app.
      if (pastesNothing(event.clipboardData) && client.shell?.clipboardPicture) {
        void clipboardPicture()
          .then((file) => (file ? insertFiles(v, [file]) : undefined))
          .catch((e: unknown) => onError?.(e));
        return true;
      }
      if (files.length === 0) {
        const text = event.clipboardData?.getData("text/plain").trim() ?? "";
        const { from, to, $from, $to, empty } = v.state.selection;
        // A link to a block, pasted on its own: a link reading "Page › the block's first words".
        const block = linkedBlock(text);
        if (block && empty && !/\s/.test(text) && $from.parent.isTextblock && $from.parent.attrs.kind?.type !== "code") {
          void blockLinkLabel(client, sync.page, block.page, block.block, v).then((label) => {
            const at = v.state.selection.from;
            const mark = schema.marks.link!.create({ href: text });
            v.dispatch(v.state.tr.insert(at, schema.text(label, [mark])).scrollIntoView());
          });
          return true;
        }
        if (empty || !text || /\s/.test(text) || !$from.sameParent($to) || !$from.parent.isTextblock) return false;
        if ($from.parent.attrs.kind?.type === "code") return false;
        if (!isWebLink(text) && !linkedPage(text)) return false;
        const got = normalizeHref(text);
        if ("error" in got) return false;
        setLink(v, from, to, got.href);
        return true;
      }
      insertFiles(v, files).catch((e: unknown) => onError?.(e));
      return true;
    },
    handleDrop: (v, event) => {
      const files = pastedFiles(event.dataTransfer, false);
      if (files.length === 0) return false;
      const pos = v.posAtCoords({ left: event.clientX, top: event.clientY })?.pos;
      insertFiles(v, files, pos).catch((e: unknown) => onError?.(e));
      return true;
    },
    attributes: { class: "editor", spellcheck: "true", "aria-label": t("Page content") },
  });
  hintWords(view.dom);
  sync.attach(view);
  return {
    view,
    sync,
    onupdate(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    async close() {
      listeners.clear();
      await sync.flush();
      destroyLinkEditor(view);
      view.destroy();
    },
  };
}

/**
 * The hints editor.css draws in empty blocks, in the app's language: custom properties on the
 * editor, which its rules read (`content: var(--hint-h1, "Heading 1")`).
 */
function hintWords(dom: HTMLElement): void {
  const words: Record<string, string> = {
    "--hint-page": t("Write something, or press / to insert blocks"),
    "--hint-line": t("Press / to insert blocks"),
    "--hint-h1": t("Heading 1"),
    "--hint-h2": t("Heading 2"),
    "--hint-h3": t("Heading 3"),
    "--hint-list": t("List"),
    "--hint-todo": t("To-do"),
    "--hint-toggle": t("Toggle"),
    "--hint-quote": t("Empty quote"),
    "--hint-file-missing": t("This file isn't available."),
    "--hint-summary": t("Press Summarize for a summary of the notes and transcript"),
    "--hint-notes": t("Write notes, or press / to insert blocks"),
    "--hint-transcript": t("Start transcribing, and the transcript appears here"),
  };
  // As CSS strings: JSON's quoting is CSS's for these.
  for (const [name, text] of Object.entries(words)) dom.style.setProperty(name, JSON.stringify(text));
}

/**
 * Keeps a locked page as it is: no change of its own goes through (a to-do's box, a pasted file,
 * a menu's command), while changes from the core (another device, an agent, an undo there) still
 * show.
 */
function lockGuard(locked: () => boolean): Plugin {
  return new Plugin({
    filterTransaction: (tr) => !tr.docChanged || tr.getMeta(FROM_CORE) === true || !locked(),
  });
}

/** What a pasted link to a block reads as: its page's title, and the block's first words. */
async function blockLinkLabel(client: CoreClient, here: string, page: PageId, block: string, view: EditorView): Promise<string> {
  let words = "";
  if (page === here) {
    const at = findBlock(view.state.doc, block);
    words = at === null ? "" : (view.state.doc.nodeAt(at)?.textContent ?? "");
  } else {
    try {
      const opened = await client.openPage(page);
      await client.closePage(page);
      const b = opened.blocks.find((x) => x.id === block);
      words = b ? b.spans.map((s) => s.text).join("") : "";
    } catch {
      words = "";
    }
  }
  words = words.replace(/\uFFFC/g, "").replace(/\s+/g, " ").trim();
  if (words.length > 40) words = `${words.slice(0, 40).trimEnd()}…`;
  const title = nameOf(page);
  return words ? `${title} › ${words}` : title;
}
