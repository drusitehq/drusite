// SPDX-License-Identifier: AGPL-3.0-or-later

// Two items may read the same: two workspaces can share a name, and the switcher lists both.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, expect, it } from "vitest";

import Menu from "./Menu.svelte";

let view: ReturnType<typeof mount> | null = null;
afterEach(() => {
  if (view) unmount(view);
  view = null;
  document.body.innerHTML = "";
});

it("lists items that share a label", () => {
  const anchor = document.createElement("button");
  const target = document.createElement("div");
  document.body.append(anchor, target);
  const run = () => {};
  view = mount(Menu, {
    target,
    props: {
      anchor,
      label: "Workspaces",
      onclose: () => {},
      items: [
        { label: "Personal", run },
        { label: "Personal", run },
        { label: "Team", run },
      ],
    },
  });
  flushSync();
  const labels = [...document.querySelectorAll("[role=menuitem]")].map((b) => b.textContent?.trim());
  expect(labels.filter((l) => l?.startsWith("Personal"))).toHaveLength(2);
});
