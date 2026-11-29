<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Workspace settings → AI, in an end-to-end encrypted workspace (docs/phase11.md §6): whether its
  owner lets the server's AI read the pages one request needs. Off unless an owner turns it on;
  everyone else sees how it stands.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import Switch from "../ui/Switch.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  let here = $state<WorkspaceInfo | null>(null);
  let busy = $state(false);

  const pick = (list: WorkspaceInfo[]) => (here = list.find((w) => w.current && w.encrypted) ?? null);

  onMount(() => void client.listWorkspaces().then(pick).catch(() => {}));

  async function change(enabled: boolean) {
    busy = true;
    try {
      pick((await client.e2ee({ type: "setServerAi", enabled }, "workspaces")).workspaces);
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if here}
  <div class="set-group" data-testid="server-ai">
    <div class="set-row">
      <div class="set-row-text">
        <label class="set-label" for="server-ai">Let your server's AI read pages when asked</label>
        <span class="set-desc">
          {#if here.serverAi}
            Your server reads the pages it needs for Ask, search by meaning and meeting notes, when you use them. It keeps nothing
            afterwards.
          {:else}
            This workspace is end-to-end encrypted, so Ask and search by meaning use the models on this device.
          {/if}
          {#if here.role !== "owner"}Only its owners can change this.{/if}
        </span>
      </div>
      <Switch id="server-ai" checked={here.serverAi} disabled={busy || here.role !== "owner"} onchange={change} />
    </div>
  </div>
{/if}
