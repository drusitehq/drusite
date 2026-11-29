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
  /** Whether page views are counted here: metadata, so off by default in an encrypted workspace. */
  let counting = $state<boolean | null>(null);
  /** Whether members may add agent devices for this workspace (§6.4). */
  let agents = $state<boolean | null>(null);

  const pick = (list: WorkspaceInfo[]) => (here = list.find((w) => w.current && w.encrypted) ?? null);

  onMount(() => {
    void client.listWorkspaces().then(pick).catch(() => {});
    void client
      .api<{ enabled: boolean }>("GET", "ws/analytics")
      .then((a) => (counting = a.enabled))
      .catch(() => {});
    void client
      .api<{ enabled: boolean }>("GET", "ws/agent-devices")
      .then((a) => (agents = a.enabled))
      .catch(() => {});
  });

  async function allowAgents(enabled: boolean) {
    busy = true;
    try {
      agents = (await client.api<{ enabled: boolean }>("PUT", "ws/agent-devices", { enabled })).enabled;
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function count(enabled: boolean) {
    busy = true;
    try {
      counting = (await client.api<{ enabled: boolean }>("PUT", "ws/analytics", { enabled })).enabled;
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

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
    {#if agents !== null}
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="allow-agents">Allow agent devices</label>
          <span class="set-desc">Members may add agent devices that hold this workspace's keys, for their agents. Off takes their keys away.</span>
        </div>
        <Switch id="allow-agents" checked={agents} disabled={busy || here.role !== "owner"} onchange={allowAgents} />
      </div>
    {/if}
    {#if counting !== null}
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="count-views">Count page views</label>
          <span class="set-desc">The server can't read this workspace, but it can see which pages are opened, and when. Off unless an owner turns it on.</span>
        </div>
        <Switch id="count-views" checked={counting} disabled={busy || here.role !== "owner"} onchange={count} />
      </div>
    {/if}
  </div>
{/if}
