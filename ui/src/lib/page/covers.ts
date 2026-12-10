// SPDX-License-Identifier: AGPL-3.0-or-later

// The app's own cover gradients, by the name a page's cover keeps (`CoverImage.gradient`), and the
// pictures people upload for icons and covers, made a sensible size first.

import type { CoreClient } from "../../core/client";
import type { BlockKind, PageFile } from "../../core/types";
import { t } from "../i18n/i18n";

/** Gradients a cover can be, drawn by CSS so they need no files. The first is the fallback for a
 *  name this build doesn't know. */
export const GRADIENTS: { name: string; label: string; css: string }[] = [
  { name: "amethyst", get label() { return t("Amethyst"); }, css: "linear-gradient(135deg, #3b1f8f 0%, #6d45e0 55%, #b49cf5 100%)" },
  { name: "dusk", get label() { return t("Dusk"); }, css: "linear-gradient(160deg, #1f2a5c 0%, #6a3d8f 50%, #e07a7a 100%)" },
  { name: "sea", get label() { return t("Sea"); }, css: "linear-gradient(135deg, #0f4c75 0%, #1b8a9e 55%, #8fd6c9 100%)" },
  { name: "moss", get label() { return t("Moss"); }, css: "linear-gradient(135deg, #1f3d2b 0%, #3f7d4e 55%, #b7d69a 100%)" },
  { name: "sand", get label() { return t("Sand"); }, css: "linear-gradient(135deg, #c9a27a 0%, #e8cfa8 50%, #f6ead6 100%)" },
  { name: "ember", get label() { return t("Ember"); }, css: "linear-gradient(135deg, #5c1a1b 0%, #c2452d 55%, #f2a65a 100%)" },
  { name: "slate", get label() { return t("Slate"); }, css: "linear-gradient(135deg, #22262e 0%, #4a5160 55%, #9aa3b2 100%)" },
  { name: "blush", get label() { return t("Blush"); }, css: "linear-gradient(135deg, #f6d5e5 0%, #e9b8d8 45%, #c8b6f2 100%)" },
  { name: "sky", get label() { return t("Sky"); }, css: "linear-gradient(180deg, #8ec5fc 0%, #c4dcf8 55%, #f3f6fb 100%)" },
  { name: "night", get label() { return t("Night"); }, css: "radial-gradient(120% 140% at 20% 0%, #3a2d7a 0%, #141430 60%, #07070f 100%)" },
];

export function gradientCss(name: string): string {
  return (GRADIENTS.find((g) => g.name === name) ?? GRADIENTS[0]!).css;
}

/** The largest an uploaded icon is kept, in pixels across, and a cover's width. */
const ICON_PX = 280;
const COVER_PX = 2400;
/** The largest file kept as it is, for kinds that can't be redrawn (GIF, SVG). */
const MAX_BYTES = 8 * 1024 * 1024;

function toBase64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

/** A picture redrawn to at most `max` pixels on its longer side (an icon) or across (a cover). */
async function shrink(file: File, max: number, square: boolean): Promise<Blob | null> {
  if (!/^image\/(png|jpeg|webp|avif|heic)$/.test(file.type)) return null;
  let bitmap: ImageBitmap;
  try {
    bitmap = await createImageBitmap(file);
  } catch {
    return null;
  }
  const long = square ? Math.max(bitmap.width, bitmap.height) : bitmap.width;
  if (long <= max && file.size <= MAX_BYTES) {
    bitmap.close();
    return null;
  }
  const scale = Math.min(1, max / long);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(bitmap.width * scale));
  canvas.height = Math.max(1, Math.round(bitmap.height * scale));
  canvas.getContext("2d")?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  const type = file.type === "image/png" ? "image/png" : "image/jpeg";
  return new Promise((resolve) => canvas.toBlob((b) => resolve(b), type, 0.88));
}

/** Keeps a picture someone chose for an icon or a cover on the device, as an attachment, and
 *  returns it as a page's file. Fails with a sentence for the person. */
export async function keepPicture(client: CoreClient, file: File, use: "icon" | "cover"): Promise<PageFile> {
  if (!file.type.startsWith("image/")) throw new Error(t("Choose a picture: a PNG, JPEG, GIF, WebP or SVG file."));
  const smaller = await shrink(file, use === "icon" ? ICON_PX : COVER_PX, use === "icon");
  const blob = smaller ?? file;
  if (blob.size > MAX_BYTES) throw new Error(t("That picture is over 8 MB. Choose a smaller one."));
  const mime = smaller ? smaller.type : file.type;
  const kind: BlockKind = await client.addAttachment(file.name, mime, toBase64(new Uint8Array(await blob.arrayBuffer())));
  if (kind.type !== "attachment") throw new Error(t("The picture couldn't be kept."));
  return { blob: kind.blob, mime: kind.mime, sealed: kind.sealed };
}
