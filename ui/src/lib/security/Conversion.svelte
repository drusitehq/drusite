<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Workspace settings → General → End-to-end encryption (docs/phase11.md §8): an owner turns it on
  for a standard workspace, or off again. Before, what changes: agents connected through the
  server (a token made in Settings → Agents brings them back), members without keys, backups. After, the
  progress, as every device converts its part.
-->
<script lang="ts">
  import { onDestroy, onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import Modal from "../ui/Modal.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  interface Status {
    encryption: "standard" | "encrypted";
    converting: "encrypting" | "decrypting" | null;
    documents: number;
    documentsLeft: number;
    treesLeft: number;
    filesLeft: number;
    withoutKeys: { user: string; name: string }[];
    agents: { user: string; name: string }[];
  }

  let here = $state<WorkspaceInfo | null>(null);
  let status = $state<Status | null>(null);
  let asking = $state<"on" | "off" | null>(null);
  let busy = $state(false);
  const stop = new AbortController();

  async function load() {
    here = (await client.listWorkspaces()).find((w) => w.current) ?? null;
    if (here?.role) status = await client.api<Status>("GET", "ws/encryption");
  }

  onMount(() => {
    void (async () => {
      while (!stop.signal.aborted) {
        await load().catch(() => {});
        await new Promise((r) => setTimeout(r, status?.converting ? 3000 : 30000));
      }
    })();
  });
  onDestroy(() => stop.abort());

  function ask(way: "on" | "off") {
    asking = way;
  }

  async function go() {
    busy = true;
    try {
      await client.e2ee({ type: "setEncryption", on: asking === "on" }, "done");
      asking = null;
      await load();
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  const done = $derived(status ? status.documents - status.documentsLeft : 0);
  // Converting needs a device that keeps the workspace whole and runs in the background.
  const browserOnly = "To change this, use the Drusite app on a computer or phone. The browser can't convert a workspace.";
</script>

{#if here?.role && status}
  <div class="set-group" data-testid="encryption">
    <h3 class="set-title">End-to-end encryption</h3>
    {#if status.converting}
      <p class="set-desc">
        {status.converting === "encrypting" ? "Encrypting" : "Decrypting"}: {done} of {status.documents} pages
        {#if status.filesLeft}· {status.filesLeft} files to go{/if}. Your devices do it while they're open, and nothing you write
        meanwhile is lost.
      </p>
      {#if status.treesLeft}
        <p class="set-desc">{status.treesLeft} private or shared pages are waiting for their people's devices.</p>
      {/if}
    {:else if status.encryption === "encrypted"}
      <p class="set-desc">On. Only your devices, the people you share with, and agent tokens you make can read this workspace.</p>
      {#if here.role === "owner" && client.web}<p class="set-desc">{browserOnly}</p>
      {:else if here.role === "owner"}<div class="set-actions">
          <button class="btn danger" onclick={() => ask("off")}>Turn off end-to-end encryption</button>
        </div>{/if}
    {:else}
      <p class="set-desc">Off. Your server can read this workspace, so its AI, agents and meeting jobs work here.</p>
      {#if here.role === "owner" && client.web}<p class="set-desc">{browserOnly}</p>
      {:else if here.role === "owner"}<div class="set-actions">
          <button class="btn" onclick={() => ask("on")}>Turn on end-to-end encryption</button>
        </div>{/if}
    {/if}
  </div>
{/if}

{#if asking && status}
  <Modal title={asking === "on" ? "Turn on end-to-end encryption?" : "Turn off end-to-end encryption?"} size="sm" onclose={() => (asking = null)}>
    <div class="modal-body approval">
      {#if asking === "on"}
        <p class="set-desc">
          Your server will no longer be able to read {here?.name ?? "this workspace"}. Its AI, agents and meeting jobs will stop working
          here, unless you let its AI read pages when asked.
        </p>
        {#if status.agents.length}
          <p class="set-desc">
            {status.agents.length === 1 ? "1 agent is" : `${status.agents.length} agents are`} connected through your server: {status.agents
              .map((a) => a.name)
              .join(", ")}.
          </p>
          <p class="set-desc">
            They lose access to it. To give one access again, create a token for it in Settings → Agents once encryption is on: the
            token carries the workspace's key.
          </p>
        {/if}
        {#if status.withoutKeys.length}
          <p class="set-desc">
            {status.withoutKeys.map((p) => p.name).join(", ")}
            {status.withoutKeys.length === 1 ? "hasn't" : "haven't"} set up encryption. They'll be asked the next time they open it.
          </p>
        {/if}
        <p class="set-desc">Backups your server made before today can still be read with its master key until they expire.</p>
      {:else}
        <p class="set-desc">Your server will be able to read {here?.name ?? "this workspace"} again, with its AI, search and meeting jobs.</p>
      {/if}
      <div class="button-row form-actions">
        <button class="btn ghost" onclick={() => (asking = null)}>Cancel</button>
        <button class="btn {asking === 'on' ? 'primary' : 'danger solid'}" disabled={busy} onclick={go}>{asking === "on" ? "Turn on" : "Turn off"}</button>
      </div>
    </div>
  </Modal>
{/if}
