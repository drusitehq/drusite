// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { pastedFiles, pastesNothing } from "./attachments";

/** A clipboard as a webview gives it: its files, its items, and its text. */
function clipboard(files: File[], items: File[] = [], text: Record<string, string> = {}): DataTransfer {
  return {
    files: files as unknown as FileList,
    items: items.map((f) => ({ kind: "file", type: f.type, getAsFile: () => f })) as unknown as DataTransferItemList,
    getData: (type: string) => text[type] ?? "",
  } as DataTransfer;
}

describe("pasted pictures", () => {
  const at = new Date(2026, 11, 15, 15, 44);

  it("a copied picture without a name of its own is named for when it was pasted", () => {
    const [f] = pastedFiles(clipboard([new File(["x"], "image.png", { type: "image/png" })]), true, at);
    expect(f!.name).toBe("Pasted image 2026-12-15 at 15.44.png");
    expect(f!.type).toBe("image/png");
    const [g] = pastedFiles(clipboard([new File(["x"], "", { type: "image/jpeg" })]), true, at);
    expect(g!.name).toBe("Pasted image 2026-12-15 at 15.44.jpg");
  });

  it("a file keeps its own name, and a dropped one is as it came", () => {
    const named = new File(["x"], "Screenshot 2026-12-15.png", { type: "image/png" });
    expect(pastedFiles(clipboard([named]), true, at)[0]!.name).toBe("Screenshot 2026-12-15.png");
    const plain = new File(["x"], "image.png", { type: "image/png" });
    expect(pastedFiles(clipboard([plain]), false, at)[0]!.name).toBe("image.png");
    const pdf = new File(["x"], "", { type: "application/pdf" });
    expect(pastedFiles(clipboard([pdf]), true, at)[0]!.name).toBe("");
  });

  it("a picture only among the clipboard's items is found there", () => {
    const shot = new File(["x"], "image.png", { type: "image/png" });
    const files = pastedFiles(clipboard([], [shot]), true, at);
    expect(files).toHaveLength(1);
    expect(files[0]!.name).toBe("Pasted image 2026-12-15 at 15.44.png");
    expect(pastedFiles(clipboard([]))).toEqual([]);
    expect(pastedFiles(null)).toEqual([]);
  });
});

describe("a paste that carries nothing", () => {
  // WebKit leaves a HEIC picture (a Mac's HDR screenshot) out of a paste: the app is asked for it.
  it("is one with no file and no text", () => {
    expect(pastesNothing(clipboard([]))).toBe(true);
    expect(pastesNothing(null)).toBe(true);
  });

  it("isn't one with a file, an item or text", () => {
    const shot = new File(["x"], "image.png", { type: "image/png" });
    expect(pastesNothing(clipboard([shot]))).toBe(false);
    expect(pastesNothing(clipboard([], [shot]))).toBe(false);
    expect(pastesNothing(clipboard([], [], { "text/plain": "hello" }))).toBe(false);
    expect(pastesNothing(clipboard([], [], { "text/html": "<b>hi</b>" }))).toBe(false);
  });
});
