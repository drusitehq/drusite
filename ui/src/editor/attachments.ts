// SPDX-License-Identifier: AGPL-3.0-or-later

// Attachment blocks: a file on the page, shown inline when it's an image and as a card
// otherwise, with the block's text as its caption. Files come in by pasting, dropping, or
// `/file`.

import type { Node } from "prosemirror-model";
import { TextSelection } from "prosemirror-state";
import type { EditorView, NodeView } from "prosemirror-view";

import { CoreError, type CoreClient } from "../core/client";
import type { BlockKind } from "../core/types";
import { locale, t } from "../lib/i18n/i18n";
import { iconSvg } from "../lib/icons/icons";
import { attrsOf } from "./convert";
import { blockType } from "./schema";
import { blockDepth } from "./tree";

type Attachment = Extract<BlockKind, { type: "attachment" }>;

let client: CoreClient | null = null;
/** Object URLs of files already read, by attachment ID. */
const urls = new Map<string, Promise<string>>();

export function setAttachmentClient(c: CoreClient | null): void {
  client = c;
  for (const url of urls.values()) void url.then((u) => URL.revokeObjectURL(u), () => {});
  urls.clear();
}

function toBase64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

function fromBase64(data: string): Uint8Array<ArrayBuffer> {
  const s = atob(data);
  const out = new Uint8Array(s.length);
  for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
  return out;
}

/**
 * Pictures not every screen shows (a Mac's screenshots and an iPhone's photos are HEIC: WebKit
 * shows them, Android and most browsers don't), which the core turns into JPEG to show.
 */
function needsTurning(mime: string): boolean {
  return /^image\/hei[cf](-sequence)?$/i.test(mime);
}

/** A file's bytes as an object URL, waiting for it if it's still coming from the server. */
export function attachmentUrl(blob: string, mime: string): Promise<string> {
  // A HEIC picture is shown as a JPEG; a download (asked for with no type) is the file itself.
  const key = needsTurning(mime) ? `${blob}/picture` : blob;
  let url = urls.get(key);
  if (!url) {
    url = load(blob, mime);
    urls.set(key, url);
    url.catch(() => urls.delete(key));
  }
  return url;
}

async function load(blob: string, mime: string): Promise<string> {
  const c = client;
  if (!c) throw new Error("no core for attachments");
  for (;;) {
    try {
      if (needsTurning(mime)) {
        // WebKit (the Mac and iPhone apps, Safari) shows HEIC itself, a Mac's 10-bit HDR
        // screenshots too: there the file is shown as it is. Elsewhere the core makes a JPEG.
        if (heicShown !== false) {
          const original = new Blob([fromBase64(await c.readAttachment(blob))], { type: mime });
          heicShown ??= await shows(original);
          if (heicShown) return URL.createObjectURL(original);
        }
        const picture = await c.readPicture(blob);
        return URL.createObjectURL(new Blob([fromBase64(picture.data)], { type: picture.mime ?? mime }));
      }
      const data = await c.readAttachment(blob);
      return URL.createObjectURL(new Blob([fromBase64(data)], { type: mime || "application/octet-stream" }));
    } catch (e) {
      if (!(e instanceof CoreError) || e.code !== "notHere") throw e;
      await new Promise<void>((resolve) => {
        const stop = c.subscribe((event) => {
          if (event.type === "attachmentArrived" && event.blob === blob) {
            stop();
            resolve();
          }
        });
      });
    }
  }
}

/** Whether this webview shows HEIC pictures, once one has been tried. */
let heicShown: boolean | null = null;

/** Whether this webview can draw a picture. */
async function shows(picture: Blob): Promise<boolean> {
  const url = URL.createObjectURL(picture);
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    return img.naturalWidth > 0;
  } catch {
    return false;
  } finally {
    URL.revokeObjectURL(url);
  }
}

export function formatSize(bytes: number): string {
  const n = (x: number, digits: number) => x.toLocaleString(locale(), { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false });
  if (bytes < 1024) return t("{n} B", { n: n(bytes, 0) });
  if (bytes < 1024 * 1024) return t("{n} KB", { n: n(bytes / 1024, 0) });
  return t("{n} MB", { n: n(bytes / 1024 / 1024, 1) });
}

/**
 * The files a paste (or, `pasted` false, a drop) carries: its files, or, where a webview lists a
 * picture copied to the clipboard (a screenshot, "Copy image") only among its items, those. A
 * pasted picture without a name of its own ("image.png", or none) is named for when it was
 * pasted, as "Pasted image 2026-12-15 at 15.44.png".
 */
export function pastedFiles(data: DataTransfer | null | undefined, pasted = true, now = new Date()): File[] {
  if (!data) return [];
  let files = [...data.files];
  if (files.length === 0) {
    files = [...(data.items ?? [])].filter((i) => i.kind === "file").flatMap((i) => i.getAsFile() ?? []);
  }
  if (!pasted) return files;
  return files.map((f) => {
    if (!f.type.startsWith("image/") || (f.name && !/^image\.\w+$/i.test(f.name))) return f;
    return new File([f], pastedName(f.type, now), { type: f.type, lastModified: f.lastModified });
  });
}

/** A pasted picture's name, for when it was pasted: "Pasted image 2026-12-15 at 15.44.png". */
function pastedName(type: string, now: Date): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  const when = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} at ${pad(now.getHours())}.${pad(now.getMinutes())}`;
  const ext = type.split("/")[1]?.replace("jpeg", "jpg").replace("svg+xml", "svg") ?? "png";
  return `Pasted image ${when}.${ext}`;
}

/**
 * Whether a paste carries nothing a page takes (no file, no text). The clipboard may still hold a
 * picture the webview left out of it: ask `clipboardPicture`.
 */
export function pastesNothing(data: DataTransfer | null | undefined): boolean {
  if (!data) return true;
  if (data.files.length > 0 || [...(data.items ?? [])].some((i) => i.kind === "file")) return false;
  return !data.getData("text/plain") && !data.getData("text/html");
}

/**
 * The clipboard's picture when the paste left it out, from the app: a Mac's screenshot copied
 * while it takes HDR shots is HEIC alone, which WebKit doesn't hand a page. Made a PNG, as a
 * copied TIFF is (`portable`), so every screen shows it, and named for when it was pasted. Null
 * when there's none, or outside the Mac app.
 */
export async function clipboardPicture(now = new Date()): Promise<File | null> {
  const got = await client?.shell?.clipboardPicture?.().catch(() => null);
  if (!got) return null;
  const file = new File([fromBase64(got.data)], pastedName(got.mime, now), { type: got.mime });
  return (await asPng(file)) ?? file;
}

/**
 * A picture in a format only some screens show, made a PNG as it's added: a Mac's clipboard
 * gives a copied picture as TIFF, which Android, Windows and most browsers can't show (and
 * which is many times a PNG's size). Done where it's pasted, which can read it. A HEIC file is
 * kept as it is and shown as JPEG (`needsTurning`), as it's a photo's original.
 */
export async function portable(file: File): Promise<File> {
  if (!/^image\/(tiff|bmp|x-ms-bmp)$/i.test(file.type)) return file;
  return (await asPng(file)) ?? file;
}

/** A picture drawn again as a PNG, or null where this webview can't read it. */
async function asPng(file: File): Promise<File | null> {
  try {
    const bitmap = await createImageBitmap(file);
    const canvas = document.createElement("canvas");
    canvas.width = bitmap.width;
    canvas.height = bitmap.height;
    canvas.getContext("2d")!.drawImage(bitmap, 0, 0);
    bitmap.close();
    const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
    if (!png) return null;
    return new File([png], file.name.replace(/\.(tiff?|bmp|heic|heif)$/i, "") + ".png", { type: "image/png" });
  } catch {
    return null;
  }
}

/** Keeps files on the device and puts an attachment block for each after `pos`'s block. */
export async function insertFiles(view: EditorView, files: File[], pos?: number): Promise<void> {
  const c = client;
  if (!c || files.length === 0) return;
  const kinds: BlockKind[] = [];
  for (const picked of files) {
    const file = await portable(picked);
    const data = toBase64(new Uint8Array(await file.arrayBuffer()));
    kinds.push(await c.addAttachment(file.name, file.type, data));
  }
  const state = view.state;
  const $at = state.doc.resolve(Math.min(pos ?? state.selection.from, state.doc.content.size));
  const depth = blockDepth($at);
  const block = depth >= 1 ? $at.node(depth) : state.doc.firstChild!;
  const after = depth >= 1 ? $at.after(depth) : state.doc.content.size;
  const indent = attrsOf(block).indent;
  const empty = block.content.size === 0 && attrsOf(block).kind.type === "paragraph";
  let tr = state.tr;
  // An empty paragraph becomes the first attachment rather than staying above it.
  let at = after;
  let first = 0;
  if (empty) {
    tr = tr.setNodeAttribute($at.before(depth), "kind", kinds[0]!);
    first = 1;
  }
  for (const kind of kinds.slice(first)) {
    const node = blockType.create({ id: null, kind, indent });
    tr = tr.insert(at, node);
    at += node.nodeSize;
  }
  const para = blockType.create({ id: null, kind: { type: "paragraph" }, indent });
  tr = tr.insert(at, para);
  tr = tr.setSelection(TextSelection.create(tr.doc, at + 1));
  view.dispatch(tr.scrollIntoView());
}

/** Transaction meta asking the editor to open the file picker (`/file`). */
export const PICK_FILES = "drusite.pickFiles";

/** Opens the file picker and inserts what's chosen. */
export function pickFiles(view: EditorView): void {
  const input = document.createElement("input");
  input.type = "file";
  input.multiple = true;
  input.className = "file-picker";
  input.addEventListener("change", () => {
    void insertFiles(view, [...(input.files ?? [])]);
    input.remove();
  });
  document.body.append(input);
  input.click();
}

function control(tag: string, className: string): HTMLElement {
  const e = document.createElement(tag);
  e.className = className;
  e.contentEditable = "false";
  return e;
}

export function attachmentView(node: Node, setAttrs: (n: Node) => void, dom: HTMLElement, contentDOM: HTMLElement): NodeView {
  const shown = control("div", "attachment-file");
  contentDOM.classList.add("attachment-caption");
  contentDOM.dataset.placeholder = t("Add a caption");
  let current = "";

  const render = (kind: Attachment) => {
    const key = `${kind.blob}/${kind.mime}/${kind.name}`;
    if (key === current) return;
    current = key;
    shown.replaceChildren();
    if (kind.mime.startsWith("audio/") || (kind.mime.startsWith("video/") && /\.(mp4|mov|m4v|webm)$/i.test(kind.name))) {
      // A recording (a meeting's, say): a player, and its name.
      const audio = document.createElement("audio");
      audio.className = "attachment-audio";
      audio.controls = true;
      audio.preload = "metadata";
      const name = document.createElement("span");
      name.className = "attachment-audio-name";
      name.textContent = kind.name;
      shown.append(audio, name);
      attachmentUrl(kind.blob, kind.mime).then(
        (url) => (audio.src = url),
        () => shown.classList.add("attachment-missing"),
      );
    } else if (kind.mime.startsWith("image/")) {
      const img = document.createElement("img");
      img.alt = kind.name;
      img.className = "attachment-image";
      shown.append(img);
      attachmentUrl(kind.blob, kind.mime).then(
        (url) => (img.src = url),
        () => shown.classList.add("attachment-missing"),
      );
    } else {
      const link = document.createElement("a");
      link.className = "attachment-card";
      link.download = kind.name;
      link.innerHTML = iconSvg("paperclip");
      const name = document.createElement("span");
      name.className = "attachment-name";
      name.textContent = kind.name;
      link.append(name);
      const size = document.createElement("span");
      size.className = "attachment-size";
      size.textContent = formatSize(kind.size);
      link.append(size);
      shown.append(link);
      attachmentUrl(kind.blob, kind.mime).then(
        (url) => (link.href = url),
        () => shown.classList.add("attachment-missing"),
      );
    }
  };
  const kind = attrsOf(node).kind;
  if (kind.type === "attachment") render(kind);
  dom.append(shown, contentDOM);
  return {
    dom,
    contentDOM,
    update(next) {
      const k = attrsOf(next).kind;
      if (k.type !== "attachment") return false;
      node = next;
      render(k);
      setAttrs(next);
      return true;
    },
    stopEvent: (e) => shown.contains(e.target as globalThis.Node),
    ignoreMutation: (m) => shown.contains(m.target as globalThis.Node),
  };
}
