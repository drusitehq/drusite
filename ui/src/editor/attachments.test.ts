// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { pastedFiles } from "./attachments";

/** A clipboard as a webview gives it: its files, and its items. */
function clipboard(files: File[], items: File[] = []): DataTransfer {
  return {
    files: files as unknown as FileList,
    items: items.map((f) => ({ kind: "file", type: f.type, getAsFile: () => f })) as unknown as DataTransferItemList,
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
