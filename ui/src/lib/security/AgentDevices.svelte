<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Agents → Agent devices (docs/phase11.md §6.4): headless Drusites that serve MCP for
  end-to-end encrypted workspaces from wherever an agent runs. Adding one shows a one-time
  enrollment command; approving it happens like a new phone's, by comparing six digits; it
  holds only the keys of what it was given. Removing one revokes every grant through it and
  replaces the keys it held.
-->
<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import Modal from "../ui/Modal.svelte";
  import Switch from "../ui/Switch.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  interface AgentDevice {
    id: string;
    name: string;
    workspaces: string[];
    private: boolean;
    write: boolean;
    enrolled: boolean;
    approved: boolean;
    address: string | null;
    lastSeen: number | null;
  }

  let devices = $state<AgentDevice[]>([]);
  let encrypted = $state<WorkspaceInfo[]>([]);
  let adding = $state(false);
  let name = $state("");
  let chosen = $state<string[]>([]);
  let privatePages = $state(false);
  let write = $state(false);
  let made = $state<{ command: string; expiresAt: number } | null>(null);
  let busy = $state(false);
  /** The device whose Remove was pressed, while its confirm is open. */
  let removing = $state<AgentDevice | null>(null);
  const stop = new AbortController();

  const named = (id: string) => encrypted.find((w) => w.id === id)?.name ?? "a workspace";

  async function load() {
    devices = await client.api<AgentDevice[]>("GET", "api/v1/account/agent-devices");
  }

  onMount(() => {
    void client
      .listWorkspaces()
      .then((list) => (encrypted = list.filter((w) => w.encrypted && w.role)))
      .catch(() => {});
    void (async () => {
      while (!stop.signal.aborted) {
        await load().catch(() => {});
        await new Promise((r) => setTimeout(r, made ? 3000 : 20000));
      }
    })();
  });
  onDestroy(() => stop.abort());

  async function add() {
    busy = true;
    try {
      made = await client.api<{ command: string; expiresAt: number }>("POST", "api/v1/account/agent-devices", {
        name: name.trim(),
        workspaces: chosen,
        private: privatePages,
        write,
      });
      adding = false;
      await load();
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  // A dialog of the app's own rather than the browser's `confirm()`, which the phone apps' web views
  // don't all show.
  async function remove(d: AgentDevice) {
    removing = null;
    try {
      await client.api("DELETE", `api/v1/account/agent-devices/${d.id}`);
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  function standing(d: AgentDevice): string {
    if (!d.enrolled) return "Waiting for its enrollment command to run";
    if (!d.approved) return "Waiting for you to approve it (compare its six digits)";
    if (!d.address) return "Approved; not running yet";
    return `Serves agents at ${d.address}`;
  }
</script>

{#if encrypted.length}
  <div class="set-group" data-testid="agent-devices">
    <h3 class="set-title">Agent devices</h3>
    <p class="set-desc">
      Agents reach end-to-end encrypted workspaces through your server with a token made above, or through an agent device:
      Drusite without a screen, running wherever the agent runs, with a synced copy of what you give it. It holds the keys of only
      that. Whoever controls its computer can read that.
    </p>
    {#each devices as d (d.id)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{d.name}</span>
          <span class="set-desc">
            Reads {d.workspaces.map(named).join(", ")}{d.private ? ", with your private and shared pages" : ""} · {d.write
              ? "can edit"
              : "read only"} · {standing(d)}
          </span>
        </div>
        <button class="btn ghost danger" onclick={() => (removing = d)}>Remove</button>
      </div>
    {/each}
    {#if made}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Run this where the agent device will live</span>
          <code class="agent-command">{made.command}</code>
          <span class="set-desc">It works once, for 15 minutes. Then approve it here when it asks.</span>
        </div>
      </div>
    {/if}
    {#if adding}
      <div class="set-row agent-form">
        <div class="set-row-text">
          <label class="set-label" for="agent-name">Name</label>
          <input id="agent-name" class="input" bind:value={name} placeholder="Cluster agents" />
          <span class="set-label">What it may read</span>
          {#each encrypted as w (w.id)}
            <label class="check"><input type="checkbox" value={w.id} bind:group={chosen} /> {w.name}</label>
          {/each}
          <label class="check"><input type="checkbox" bind:checked={privatePages} /> Also your private pages, and pages shared with you</label>
          <div class="set-row">
            <span class="set-label">It may edit, up to your own role</span>
            <Switch checked={write} onchange={(v) => (write = v)} />
          </div>
          <div class="button-row form-actions">
            <button class="btn ghost" onclick={() => (adding = false)}>Cancel</button>
            <button class="btn primary" disabled={busy || !name.trim() || !chosen.length} onclick={add}>Add</button>
          </div>
        </div>
      </div>
    {:else}
      <button class="btn" onclick={() => ((adding = true), (made = null))}>Add an agent device</button>
    {/if}
  </div>
{/if}

<style>
  .agent-command {
    display: block;
    user-select: all;
    word-break: break-all;
    font-size: var(--font-sm, 13px);
  }
</style>

{#if removing}
  <Modal title="Remove {removing.name}?" size="sm" onclose={() => (removing = null)}>
    <div class="modal-body approval">
      <p class="set-desc">Every agent that uses it loses access, and the keys it held are replaced.</p>
      <div class="button-row form-actions">
        <button class="btn ghost" onclick={() => (removing = null)}>Cancel</button>
        <button class="btn danger" onclick={() => removing && remove(removing)}>Remove</button>
      </div>
    </div>
  </Modal>
{/if}
