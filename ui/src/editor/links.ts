// SPDX-License-Identifier: AGPL-3.0-or-later

// Opening the links in a page. A page can come from anyone (an import, a shared workspace, an
// agent), so a link opens only on the person's own click, they can see where it goes first, and
// only web pages and email addresses open at all. The core checks the same in the apps
// (`drusite_core::links`).
//
// - Hovering a link shows a small popover under it, as in Notion: the address (a click on it
//   opens it), Copy, Edit and Remove. So does putting the cursor in one (the arrow keys, or a tap
//   on a touch screen, where a tap still places the cursor for editing and the popover's address
//   is how a link opens). Escape closes it until the next click or the next link.
// - A click on a link opens it, as in Notion, with a mouse or a trackpad (the popover has shown
//   where it goes). ⌘- or Ctrl-click does too. Edit changes the address and the text in place
//   (`linkedit.ts`).
// - The address also shows as the link's tooltip.

import { Plugin, PluginKey } from "prosemirror-state";
import type { EditorView } from "prosemirror-view";

import type { CoreClient } from "../core/client";
import type { PageId } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { queryHost } from "./query";
import { type IconName, iconSvg } from "../lib/icons/icons";
import { placeBelow } from "../lib/ui/floating";
import { hideHint, hint, showHint } from "../lib/ui/hint";
import { type LinkRange, linkAround, linkEditorOpen, openLinkEditor, removeLink } from "./linkedit";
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
  if (!href.startsWith(PAGE_LINK) || href.length <= PAGE_LINK.length) return null;
  const rest = href.slice(PAGE_LINK.length);
  const hash = rest.indexOf("#");
  return (hash < 0 ? rest : rest.slice(0, hash)) as PageId;
}

/** The block a link to a block goes to (`drusite:page/<page>#<block>`), with its page. */
export function linkedBlock(href: string): { page: PageId; block: string } | null {
  const page = linkedPage(href);
  const hash = href.indexOf("#");
  if (!page || hash < 0 || hash === href.length - 1) return null;
  return { page, block: href.slice(hash + 1) };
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

/**
 * Whether `page` is missing: in the Trash, or deleted (or not on this device). A link to it
 * doesn't open a page that isn't there; this says why instead, as its preview does.
 */
export function missingPage(page: string): boolean {
  const state = pageState(page);
  if (state === "here") return false;
  const detail = state === "trash" ? t("This page is in the Trash.") : t("This page was deleted.");
  window.dispatchEvent(new CustomEvent("drusite:notice", { detail }));
  return true;
}

/** Follows `href`, if it's a link Drusite follows. Whether it did. */
export function follow(opener: LinkOpener, href: string): boolean {
  const target = linkedPage(href);
  // A link to a page, or one of its blocks, that's gone opens nothing and says so.
  if (target && opener.page && missingPage(target)) return true;
  const block = linkedBlock(href);
  const openBlock = queryHost()?.openBlock;
  if (block && openBlock) {
    openBlock(block.page, block.block);
    return true;
  }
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

/** The kind of pointer that last pressed in each editor: a tap edits, a click opens. */
const lastPointer = new WeakMap<EditorView, string>();

/** Whether the pointer hovers and is precise (a mouse, a trackpad): there, a click opens a link. */
function finePointer(): boolean {
  return window.matchMedia?.("(hover: hover) and (pointer: fine)").matches ?? true;
}

/** Copies `text`, by the Clipboard API where there is one, else the old way. */
export async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    return;
  } catch {
    // A webview without the permission: the selection way still works on a click.
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.append(area);
  area.select();
  document.execCommand("copy");
  area.remove();
}

const key = new PluginKey("link-popover");
const popovers = new WeakMap<EditorView, LinkPopover>();

/** How long the pointer rests on a link before its popover shows, and lingers after it leaves. */
const HOVER_DELAY = 300;

function iconButton(icon: IconName, label: string): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "icon-btn link-action";
  hint(b, label);
  b.innerHTML = iconSvg(icon, 15);
  return b;
}

class LinkPopover {
  private dom: HTMLDivElement;
  private open: HTMLButtonElement;
  private address: HTMLSpanElement;
  private copy: HTMLButtonElement;
  private edit: HTMLButtonElement;
  private unlink: HTMLButtonElement;
  /** The link shown, and what it's shown for: the cursor in it, or the pointer on it. */
  private shown: (LinkRange & { by: "cursor" | "hover"; anchor: Element | null }) | null = null;
  private pressed = false;
  private over = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** The link Escape closed the popover on, until the cursor leaves it. */
  private dismissed: string | null = null;
  private onFocus: () => void;
  private onBlur: () => void;
  private onMove: () => void;
  private onOver: (e: MouseEvent) => void;
  private onOut: (e: MouseEvent) => void;

  constructor(
    private view: EditorView,
    private opener: LinkOpener,
  ) {
    this.dom = document.createElement("div");
    this.dom.className = "popover link-popover";
    this.dom.setAttribute("role", "group");
    this.dom.setAttribute("aria-label", t("Link"));
    this.dom.hidden = true;
    this.open = document.createElement("button");
    this.open.type = "button";
    this.open.className = "link-open";
    this.address = document.createElement("span");
    this.address.className = "link-address";
    this.copy = iconButton("copy", t("Copy link"));
    this.edit = iconButton("pencil", t("Edit link"));
    this.unlink = iconButton("unlink", t("Remove link"));
    this.dom.append(this.open, this.copy, this.edit, this.unlink);
    // Keep the editor's focus and cursor while the popover is used.
    this.dom.addEventListener("mousedown", (e) => e.preventDefault());
    this.dom.addEventListener("pointerdown", () => (this.pressed = true));
    const release = () => setTimeout(() => (this.pressed = false), 400);
    this.dom.addEventListener("pointerup", release);
    this.dom.addEventListener("pointercancel", release);
    this.dom.addEventListener("mouseenter", () => {
      this.over = true;
      clearTimeout(this.timer);
    });
    this.dom.addEventListener("mouseleave", () => {
      this.over = false;
      if (this.shown?.by === "hover") this.later(() => this.hide());
    });
    this.open.addEventListener("click", () => {
      this.pressed = false;
      if (this.shown) follow(this.opener, this.shown.href);
    });
    this.copy.addEventListener("click", () => {
      const s = this.shown;
      if (!s) return;
      const page = linkedPage(s.href);
      void copyText(page ? nameOf(page) : s.href.trim()).then(() => {
        this.copy.innerHTML = iconSvg("check", 15);
        hint(this.copy, t("Copied"));
        if (this.copy.matches(":hover, :focus-visible")) showHint(this.copy);
        setTimeout(() => {
          this.copy.innerHTML = iconSvg("copy", 15);
          hint(this.copy, t("Copy link"));
        }, 1200);
      });
    });
    this.edit.addEventListener("click", () => {
      const s = this.current();
      this.pressed = false;
      this.hide();
      if (s) openLinkEditor(this.view, s);
    });
    this.unlink.addEventListener("click", () => {
      const s = this.current();
      this.pressed = false;
      this.hide();
      if (s) removeLink(this.view, s.from, s.to);
      this.view.focus();
    });
    document.body.append(this.dom);
    this.onFocus = () => this.update(this.view);
    this.onBlur = () => {
      if (!this.pressed && this.shown?.by === "cursor") this.hide();
    };
    this.onMove = () => {
      if (this.dom.hidden) return;
      if (this.shown?.by === "hover") this.hide();
      else this.update(this.view);
    };
    this.onOver = (e) => {
      const a = (e.target as Element | null)?.closest?.("a[href]");
      // A mention, or a link to a page, has the page's preview instead (`pages.ts`).
      if (!a || !view.dom.contains(a) || a.classList.contains("mention") || a.getAttribute("href")!.startsWith(PAGE_LINK)) return;
      clearTimeout(this.timer);
      if (this.shown?.anchor === a) return;
      this.later(() => this.showHover(a));
    };
    this.onOut = (e) => {
      const a = (e.target as Element | null)?.closest?.("a[href]");
      if (!a) return;
      const to = e.relatedTarget as Node | null;
      if (to && (a.contains(to) || this.dom.contains(to))) return;
      this.later(() => {
        if (!this.over && this.shown?.by !== "cursor") this.hide();
      });
    };
    view.dom.addEventListener("focus", this.onFocus);
    view.dom.addEventListener("blur", this.onBlur);
    if (finePointer()) {
      view.dom.addEventListener("mouseover", this.onOver);
      view.dom.addEventListener("mouseout", this.onOut);
    }
    window.addEventListener("scroll", this.onMove, true);
    window.addEventListener("resize", this.onMove);
    window.visualViewport?.addEventListener("resize", this.onMove);
  }

  private later(fn: () => void) {
    clearTimeout(this.timer);
    this.timer = setTimeout(fn, HOVER_DELAY);
  }

  /** The link shown, as it is now in the text (it may have moved since it was shown). */
  private current(): LinkRange | null {
    const s = this.shown;
    if (!s) return null;
    if (s.anchor?.isConnected) {
      const pos = this.view.posAtDOM(s.anchor, 0);
      return linkAround(this.view.state, pos);
    }
    return linkAround(this.view.state, Math.min(s.from, this.view.state.doc.content.size));
  }

  private hide() {
    clearTimeout(this.timer);
    this.shown = null;
    this.dom.hidden = true;
    hideHint(this.dom);
  }

  private showHover(a: Element) {
    if (!a.isConnected || linkEditorOpen(this.view)) return;
    const range = linkAround(this.view.state, this.view.posAtDOM(a, 0));
    if (!range) return;
    this.draw({ ...range, by: "hover", anchor: a });
    const r = a.getBoundingClientRect();
    this.place(new DOMRect(r.left, r.top, r.width, r.height));
  }

  private draw(s: NonNullable<LinkPopover["shown"]>) {
    this.shown = s;
    const page = linkedPage(s.href);
    const person = s.href.startsWith(PERSON_LINK);
    const opens = page ? !!this.opener.page && pageState(page) === "here" : isWebLink(s.href);
    const label = page ? nameOf(page) : person ? t("A person in this workspace") : s.href.trim() || t("(no address)");
    this.address.textContent = label;
    this.open.replaceChildren();
    this.open.insertAdjacentHTML("afterbegin", iconSvg(page ? "file-text" : person ? "user" : "globe", 14));
    this.open.append(this.address);
    this.open.title = page || person ? "" : s.href;
    this.open.disabled = !opens;
    this.open.setAttribute("aria-label", opens ? t("Open {name}", { name: label }) : label);
    const refused = !opens && !page && !person;
    this.dom.classList.toggle("refused", refused);
    if (refused) this.address.textContent = t("{link} · Drusite doesn't open this kind of link", { link: label });
    this.copy.hidden = person;
    this.dom.hidden = false;
  }

  private place(anchor: DOMRect) {
    const { top, left } = placeBelow(anchor, { width: this.dom.offsetWidth, height: this.dom.offsetHeight });
    this.dom.style.top = `${top}px`;
    this.dom.style.left = `${left}px`;
  }

  update(view: EditorView) {
    if (this.shown?.by === "hover" && !view.hasFocus()) return;
    const sel = view.state.selection;
    const link = (view.hasFocus() || this.pressed) && sel.empty && !linkEditorOpen(view) ? linkAround(view.state, sel.from) : null;
    // Only inside the link, or at its end: not just before it.
    const inside = link && sel.from > link.from ? link : null;
    const at = inside ? `${inside.from} ${inside.href}` : null;
    if (at !== this.dismissed) this.dismissed = null;
    if (!inside || this.dismissed) {
      if (this.shown?.by === "cursor") this.hide();
      return;
    }
    this.draw({ ...inside, by: "cursor", anchor: null });
    const start = view.coordsAtPos(inside.from, 1);
    const caret = view.coordsAtPos(sel.from);
    this.place(new DOMRect(start.left, caret.top, 0, caret.bottom - caret.top));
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
    const s = this.shown;
    this.dismissed = s && s.by === "cursor" ? `${s.from} ${s.href}` : null;
    this.hide();
    return true;
  }

  destroy() {
    clearTimeout(this.timer);
    popovers.delete(this.view);
    this.view.dom.removeEventListener("focus", this.onFocus);
    this.view.dom.removeEventListener("blur", this.onBlur);
    this.view.dom.removeEventListener("mouseover", this.onOver);
    this.view.dom.removeEventListener("mouseout", this.onOut);
    window.removeEventListener("scroll", this.onMove, true);
    window.removeEventListener("resize", this.onMove);
    window.visualViewport?.removeEventListener("resize", this.onMove);
    this.dom.remove();
  }
}

/** The link under a click: its address, from the element clicked or the text at `pos`. */
function hrefAt(view: EditorView, pos: number, event: MouseEvent): string | undefined {
  const a = (event.target as Element | null)?.closest?.("a[href]");
  if (a && view.dom.contains(a)) return a.getAttribute("href") ?? undefined;
  return view.state.doc
    .resolve(pos)
    .marks()
    .find((m) => m.type.name === "link")?.attrs.href as string | undefined;
}

/**
 * Following links: a click with a mouse or a trackpad, ⌘/Ctrl-click anywhere, and the popover's
 * address. On a touch screen a tap places the cursor, so a link's text can be edited there.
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
        const modified = event.metaKey || event.ctrlKey;
        const touch = lastPointer.get(view) === "touch" || !finePointer();
        if (!modified && (event.shiftKey || event.altKey || event.button !== 0 || touch)) return false;
        const href = hrefAt(view, pos, event);
        return href ? follow(opener, href) : false;
      },
      handleDOMEvents: {
        pointerdown(view, event) {
          lastPointer.set(view, event.pointerType);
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
