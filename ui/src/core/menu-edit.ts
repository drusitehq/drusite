// SPDX-License-Identifier: AGPL-3.0-or-later

// The Mac menu bar's Edit → Undo and Redo (crates/drusite-app/src/shell.rs, `app_menu`): what ⌘Z
// or ⇧⌘Z would do where the focus is. The key goes to what has the focus, so the editor and the
// canvas run their own undo, as for the key itself; a field that doesn't take it (a search box,
// a form) gets the browser's own undo.

export type MenuEdit = "undo" | "redo";

export function menuEdit(action: MenuEdit, doc: Document = document): void {
  const target = doc.activeElement ?? doc.body;
  const key = new KeyboardEvent("keydown", { key: "z", code: "KeyZ", metaKey: true, shiftKey: action === "redo", bubbles: true, cancelable: true });
  // Not taken (no preventDefault): the browser's own undo, for text in a plain field.
  if (target.dispatchEvent(key)) doc.execCommand(action);
}
