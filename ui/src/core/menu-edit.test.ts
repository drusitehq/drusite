// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it, vi } from "vitest";

import { menuEdit } from "./menu-edit";

/** The browser's own undo (jsdom has none): a stand-in that records what it was asked. */
function nativeUndo() {
  const native = vi.fn((_: string) => true);
  Object.defineProperty(document, "execCommand", { value: native, configurable: true });
  return native;
}

describe("the menu bar's Undo and Redo", () => {
  it("send ⌘Z or ⇧⌘Z to what has the focus, which undoes itself", () => {
    const editor = document.createElement("div");
    editor.tabIndex = 0;
    document.body.append(editor);
    editor.focus();
    const keys: string[] = [];
    editor.addEventListener("keydown", (e) => {
      keys.push(`${e.metaKey ? "Meta-" : ""}${e.shiftKey ? "Shift-" : ""}${e.key}`);
      e.preventDefault();
    });
    const native = nativeUndo();
    menuEdit("undo");
    menuEdit("redo");
    expect(keys).toEqual(["Meta-z", "Meta-Shift-z"]);
    // Taken: the browser's own undo stays out of it.
    expect(native).not.toHaveBeenCalled();
    editor.remove();
  });

  it("give a field that doesn't take the key the browser's own undo", () => {
    const input = document.createElement("input");
    document.body.append(input);
    input.focus();
    const native = nativeUndo();
    menuEdit("undo");
    menuEdit("redo");
    expect(native.mock.calls).toEqual([["undo"], ["redo"]]);
    input.remove();
  });
});
