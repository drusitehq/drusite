// SPDX-License-Identifier: AGPL-3.0-or-later

// The workspace's icon library, as the icon pickers and Settings › Icons show it: kept up to date
// from the core's events, so an icon saved on another device appears here as it syncs.

import type { CoreClient } from "../../core/client";
import type { WorkspaceIcon } from "../../core/types";

let icons = $state<WorkspaceIcon[]>([]);

/** The library, in name order. */
export const library = {
  get icons(): WorkspaceIcon[] {
    return icons;
  },
  /** The icon called `name` (with or without its colons), if there is one. */
  named(name: string): WorkspaceIcon | null {
    const n = name.trim().replace(/^:+|:+$/g, "").toLowerCase();
    return icons.find((i) => i.name === n) ?? null;
  },
};

/** Shows the library of the open workspace from now on; returns the function that stops. */
export function watchLibrary(client: CoreClient): () => void {
  const load = () =>
    client.workspaceIcons().then(
      (list) => (icons = list),
      () => (icons = []),
    );
  void load();
  return client.subscribe((e) => {
    if (e.type === "workspaceIconsChanged") icons = e.icons;
    else if (e.type === "workspaceChanged") void load();
  });
}

/** The answer to a change, shown at once (the event follows). */
export function setLibrary(list: WorkspaceIcon[]): void {
  icons = list;
}

/** A name for an icon from a file's name: `FreshRSS logo.png` is `freshrss_logo`. */
export function nameFromFile(file: string): string {
  return (
    file
      .replace(/\.[a-z0-9]+$/i, "")
      .toLowerCase()
      .replace(/[^a-z0-9_-]+/g, "_")
      .replace(/^_+|_+$/g, "")
      .slice(0, 40) || "icon"
  );
}
