<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- The workspace switcher, at the top of the sidebar: the open workspace, and a menu of the
     others, New workspace and Workspace settings. ⌘⇧1 to 9 open the first nine. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Menu, { type MenuItem } from "../ui/Menu.svelte";
  import WorkspaceMark from "./WorkspaceMark.svelte";
  import { t } from "../i18n/i18n";

  let {
    client,
    workspaces,
    onnew,
    onsettings,
    onerror,
  }: {
    client: CoreClient;
    workspaces: WorkspaceInfo[];
    onnew: () => void;
    onsettings: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  let anchor = $state<HTMLElement | null>(null);
  /** A workspace being fetched from the server. */
  let opening = $state<string | null>(null);

  const current = $derived(workspaces.find((w) => w.current) ?? null);
  /** Signed in, so a workspace that isn't in the account's list is on this device and nowhere else. */
  const signedIn = $derived(workspaces.some((w) => w.role));
  const ROLES: Record<string, string> = { owner: "", editor: t("Editor"), viewer: t("Viewer") };

  async function open(w: WorkspaceInfo) {
    if (w.current) return;
    if (!w.here) opening = w.id;
    try {
      await client.switchWorkspace(w.id);
    } catch (e) {
      opening = null;
      onerror(e);
    }
  }

  $effect(() => {
    if (opening && workspaces.find((w) => w.id === opening)?.current) opening = null;
  });

  function items(): MenuItem[] {
    return [
      ...workspaces.map((w, i) => ({
        label: w.id === opening ? t("{name} (opening…)", { name: w.name }) : w.name,
        // A lock for an end-to-end encrypted workspace (docs/phase11.md §2), with a dot while its
        // owner lets the server's AI read pages when asked (§6).
        icon: w.current ? ("check" as const) : w.encrypted ? (w.serverAi ? ("lock-keyhole" as const) : ("lock" as const)) : ("building-2" as const),
        hint: [w.role ? (ROLES[w.role] ?? "") : signedIn && w.here ? t("Only on this device") : "", i < 9 ? `⌘⇧${i + 1}` : ""].filter(Boolean).join("  "),
        run: () => void open(w),
      })),
      { label: t("New workspace"), icon: "plus" as const, group: true, run: onnew },
      { label: t("Workspace settings"), icon: "settings" as const, run: onsettings },
    ];
  }

  onMount(() => {
    const key = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || !e.shiftKey || e.altKey) return;
      const n = Number(e.code.replace("Digit", ""));
      if (!Number.isInteger(n) || n < 1 || n > 9) return;
      const w = workspaces[n - 1];
      if (!w) return;
      e.preventDefault();
      void open(w);
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });
</script>

<button
  class="workspace workspace-switcher"
  aria-haspopup="menu"
  aria-expanded={anchor !== null}
  aria-label={t("Workspace: {name}", { name: current?.name ?? "Drusite" })}
  onclick={(e) => (anchor = anchor ? null : e.currentTarget)}
>
  <WorkspaceMark name={current?.name ?? "Drusite"} icon={current?.icon ?? ""} />
  <span class="workspace-name">{current?.name ?? "Drusite"}</span>
  <Icon name="chevrons-up-down" size={14} />
</button>
{#if anchor}
  <Menu {anchor} label={t("Workspaces")} wide items={items()} onclose={() => (anchor = null)} />
{/if}
