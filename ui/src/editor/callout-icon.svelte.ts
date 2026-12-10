// SPDX-License-Identifier: AGPL-3.0-or-later

// A callout's icon, as Notion's: clicking it opens the icon picker pages use (emoji, the
// workspace's icon library, or a picture of one's own).

import { mount, unmount } from "svelte";

import type { BlockKind, PageIcon } from "../core/types";
import { t } from "../lib/i18n/i18n";
import { attachmentUrl } from "./attachments";
import { queryHost } from "./query";

type Callout = Extract<BlockKind, { type: "callout" }>;

/** The icon a callout shows: its picture, else its emoji, else the default. */
export function calloutIcon(kind: Callout): PageIcon {
  return kind.image ? { type: "image", file: kind.image } : { type: "emoji", emoji: kind.icon || "💡" };
}

/** The callout's kind with `icon` as its icon. */
export function withIcon(kind: Callout, icon: PageIcon): Callout {
  return icon.type === "image" ? { type: "callout", icon: "", image: icon.file } : { type: "callout", icon: icon.emoji };
}

/** Draws a callout's icon into `el`: the emoji as text, a picture as an image. */
export function drawCalloutIcon(el: HTMLElement, kind: Callout): void {
  const icon = calloutIcon(kind);
  const key = icon.type === "image" ? `image:${icon.file.blob}` : `emoji:${icon.emoji}`;
  if (el.dataset.icon === key) return;
  el.dataset.icon = key;
  el.replaceChildren();
  if (icon.type === "emoji") {
    const span = document.createElement("span");
    span.className = "callout-emoji";
    span.textContent = icon.emoji;
    el.append(span);
    return;
  }
  const img = document.createElement("img");
  img.alt = "";
  img.draggable = false;
  el.append(img);
  attachmentUrl(icon.file.blob, icon.file.mime).then(
    (url) => {
      if (el.dataset.icon === key) img.src = url;
    },
    () => {},
  );
}

let open: (() => void) | null = null;

/** Opens the icon picker by a callout's icon; `onpick` gets the icon chosen. */
export async function pickCalloutIcon(anchor: HTMLElement, kind: Callout, onpick: (icon: PageIcon) => void): Promise<void> {
  const host = queryHost();
  if (!host) return;
  open?.();
  const { default: IconPicker } = await import("../lib/page/IconPicker.svelte");
  const target = document.createElement("div");
  document.body.append(target);
  anchor.setAttribute("aria-expanded", "true");
  const close = () => {
    if (open !== close) return;
    open = null;
    anchor.setAttribute("aria-expanded", "false");
    void unmount(app);
    target.remove();
  };
  const app = mount(IconPicker, {
    target,
    props: {
      client: host.client,
      anchor,
      icon: calloutIcon(kind),
      label: t("Callout icon"),
      removable: false,
      onpick: (icon: PageIcon | null) => {
        if (icon) onpick(icon);
        close();
      },
      onclose: close,
      onerror: (e: unknown) => console.error(e),
    },
  });
  open = close;
}
