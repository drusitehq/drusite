// SPDX-License-Identifier: AGPL-3.0-or-later

// Opening the links in a page. A page can come from anyone (an import, a shared workspace, an
// agent), so a link opens only on the person's own click, they can see where it goes first, and
// only web pages and email addresses open at all. The core checks the same in the apps
// (`drusite_core::links`).
//
// - ⌘- or Ctrl-click on a link opens it.
// - With the cursor in a link (a click or a tap puts it there; so do the arrow keys), a small
//   popover under the line shows the address and an Open button. On a phone, that's how a link
//   opens: a tap still places the cursor for editing, as anywhere else. Escape closes it until
//   the next click or the next link.
// - The address also shows as the link's tooltip.

import { Plugin, PluginKey, type EditorState } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { PageId } from "../core/types";
import { placeBelow } from "../lib/ui/floating";
import { nameOf, pageState } from "./names";

/** How a link to another page is written: the page's ID after this. */
export const PAGE_LINK = "drusite:page/";

/** How a person put in with `@` is linked: their user ID after this. Nothing opens it. */
export const PERSON_LINK = "drusite:person/";

const WEB_SCHEMES = new Set(["http:", "https:", "mailto:"]);

/**
 * Whether Drusite opens `href` outside the app: an `http`, `https` or `mailto` address, with a
 * host for the web ones and no user name or password in front of it (which makes
 * `https://bank.example@evil.example/` read as one site and go to another).
 */
export function isWebLink(href: string): boolean {
  let url: URL;
  try {
    url = new URL(href.trim());
  } catch {
    return false;
  }
  if (!WEB_SCHEMES.has(url.protocol)) return false;
  if (url.protocol === "mailto:") return url.pathname.length > 0;
  return url.hostname.length > 0 && url.username === "" && url.password === "";
}

/** The page a link goes to, if it's a link to a page. */
export function linkedPage(href: string): PageId | null {
  return href.startsWith(PAGE_LINK) && href.length > PAGE_LINK.length ? (href.slice(PAGE_LINK.length) as PageId) : null;
}

/**
 * Opens a web or email link: in the system's browser or mail app in the Drusite apps, in a new
 * tab elsewhere (the web app, whose core can't open anything itself). Anything else is ignored.
 * The new tab opens before anything is awaited, so the browser still counts it as the click's.
 */
export async function openWebLink(client: CoreClient, href: string): Promise<void> {
  if (!isWebLink(href)) return;
  const url = href.trim();
  if (!("__TAURI_INTERNALS__" in window)) {
    window.open(url, "_blank", "noopener,noreferrer");
    return;
  }
  await client.openWebLink(url);
}

/** What following a link does, for the editor's clicks and the popover's Open. */
export interface LinkOpener {
  web: (href: string) => void;
  page?: (id: PageId) => void;
}

/** Follows `href`, if it's a link Drusite follows. Whether it did. */
export function follow(opener: LinkOpener, href: string): boolean {
  const page = linkedPage(href);
  if (page) {
    if (!opener.page) return false;
    opener.page(page);
    return true;
  }
  if (!isWebLink(href)) return false;
  opener.web(href);
  return true;
}

/** The link the cursor is in: its address and where it starts. */
function linkAtCursor(state: EditorState): { href: string; from: number } | null {
  const sel = state.selection;
  if (!sel.empty) return null;
  const $pos = sel.$from;
  const mark = $pos.marks().find((m) => m.type.name === "link");
  if (!mark) return null;
  // Walk back over the text the link covers, for where to put the popover.
  const parent = $pos.parent;
  let from = $pos.pos;
  let index = $pos.index();
  let offset = $pos.textOffset;
  if (offset === 0 && index > 0) {
    index -= 1;
    offset = parent.child(index).nodeSize;
  }
  from -= offset;
  while (index > 0 && mark.isInSet(parent.child(index - 1).marks)) {
    index -= 1;
    from -= parent.child(index).nodeSize;
  }
  return { href: String(mark.attrs.href), from };
}

const key = new PluginKey("link-popover");
const popovers = new WeakMap<EditorView, LinkPopover>();

class LinkPopover {
  private dom: HTMLDivElement;
  private address: HTMLSpanElement;
  private open: HTMLButtonElement;
  private href: string | null = null;
  private pressed = false;
  /** The link Escape closed the popover on, until the cursor leaves it. */
  private dismissed: string | null = null;
  private onFocus: () => void;
  private onBlur: () => void;
  private onMove: () => void;

  constructor(
    private view: EditorView,
    private opener: LinkOpener,
  ) {
    this.dom = document.createElement("div");
    this.dom.className = "popover link-popover";
    this.dom.setAttribute("role", "group");
    this.dom.setAttribute("aria-label", "Link");
    this.dom.hidden = true;
    this.address = document.createElement("span");
    this.address.className = "link-address";
    this.open = document.createElement("button");
    this.open.type = "button";
    this.open.className = "btn link-open";
    this.open.textContent = "Open";
    this.dom.append(this.address, this.open);
    // Keep the editor's focus and cursor while the popover is used.
    this.dom.addEventListener("mousedown", (e) => e.preventDefault());
    this.dom.addEventListener("pointerdown", () => (this.pressed = true));
    const release = () => setTimeout(() => (this.pressed = false), 400);
    this.dom.addEventListener("pointerup", release);
    this.dom.addEventListener("pointercancel", release);
    this.open.addEventListener("click", () => {
      this.pressed = false;
      if (this.href) follow(this.opener, this.href);
    });
    document.body.append(this.dom);
    this.onFocus = () => this.update(this.view);
    this.onBlur = () => {
      if (!this.pressed) this.dom.hidden = true;
    };
    this.onMove = () => {
      if (!this.dom.hidden) this.update(this.view);
    };
    view.dom.addEventListener("focus", this.onFocus);
    view.dom.addEventListener("blur", this.onBlur);
    window.addEventListener("scroll", this.onMove, true);
    window.addEventListener("resize", this.onMove);
    window.visualViewport?.addEventListener("resize", this.onMove);
  }

  update(view: EditorView) {
    const link = view.hasFocus() || this.pressed ? linkAtCursor(view.state) : null;
    const at = link ? `${link.from} ${link.href}` : null;
    if (at !== this.dismissed) this.dismissed = null;
    if (!link || this.dismissed) {
      this.href = null;
      this.dom.hidden = true;
      return;
    }
    if (link.href !== this.href) {
      this.href = link.href;
      const page = linkedPage(link.href);
      const person = link.href.startsWith(PERSON_LINK);
      const opens = page ? !!this.opener.page && pageState(page) === "here" : isWebLink(link.href);
      this.address.textContent = page ? `Page: ${nameOf(page)}` : person ? "A person in this workspace" : link.href.trim() || "(no address)";
      this.address.title = page || person ? "" : link.href;
      this.open.hidden = !opens;
      this.dom.classList.toggle("refused", !opens && !page && !person);
      if (!opens && !page && !person) this.address.textContent += " · Drusite doesn't open this kind of link";
    }
    this.dom.hidden = false;
    const start = view.coordsAtPos(link.from, 1);
    const caret = view.coordsAtPos(view.state.selection.from);
    const anchor = new DOMRect(start.left, caret.top, 0, caret.bottom - caret.top);
    const { top, left } = placeBelow(anchor, { width: this.dom.offsetWidth, height: this.dom.offsetHeight });
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  /** A click or tap in the page shows it again. */
  undismiss() {
    if (this.dismissed === null) return;
    this.dismissed = null;
    // The click may leave the cursor where it was, which updates nothing: look again after it.
    setTimeout(() => this.update(this.view));
  }

  /** Escape: closes the popover, if it's open, until the cursor goes to another link. */
  dismiss(): boolean {
    if (this.dom.hidden) return false;
    const link = linkAtCursor(this.view.state);
    this.dismissed = link ? `${link.from} ${link.href}` : null;
    this.dom.hidden = true;
    return true;
  }

  destroy() {
    popovers.delete(this.view);
    this.view.dom.removeEventListener("focus", this.onFocus);
    this.view.dom.removeEventListener("blur", this.onBlur);
    window.removeEventListener("scroll", this.onMove, true);
    window.removeEventListener("resize", this.onMove);
    window.visualViewport?.removeEventListener("resize", this.onMove);
    this.dom.remove();
  }
}

/**
 * Following links: ⌘/Ctrl-click, and the popover with the address and Open while the cursor is
 * in a link. A plain click never follows one, so a click still edits the link's text.
 */
export function linkPlugin(opener: LinkOpener): Plugin {
  return new Plugin({
    key,
    view: (view) => {
      const popover = new LinkPopover(view, opener);
      popovers.set(view, popover);
      return popover;
    },
    props: {
      handleKeyDown(view, event) {
        return event.key === "Escape" && !!popovers.get(view)?.dismiss();
      },
      handleClick(view, pos, event) {
        if (!(event.metaKey || event.ctrlKey)) return false;
        const a = (event.target as Element | null)?.closest?.("a[href]");
        const href =
          a && view.dom.contains(a)
            ? a.getAttribute("href")
            : (view.state.doc
                .resolve(pos)
                .marks()
                .find((m) => m.type.name === "link")?.attrs.href as string | undefined);
        return href ? follow(opener, href) : false;
      },
      handleDOMEvents: {
        pointerdown(view) {
          popovers.get(view)?.undismiss();
          return false;
        },
        // The browser never follows a link in the page by itself (the webview in the apps would
        // try to): only the handlers above do, after their checks.
        click(view, event) {
          const a = (event.target as Element | null)?.closest?.("a[href]");
          if (a && view.dom.contains(a) && !a.hasAttribute("download")) event.preventDefault();
          return false;
        },
        auxclick(view, event) {
          const a = (event.target as Element | null)?.closest?.("a[href]");
          if (a && view.dom.contains(a) && !a.hasAttribute("download")) event.preventDefault();
          return false;
        },
      },
    },
  });
}
