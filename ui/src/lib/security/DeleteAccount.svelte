<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Account → Delete account (docs/phase11.md §14): what goes and what stays, then the
  email typed again. Refused while you're the last owner of a workspace others are in.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import Modal from "../ui/Modal.svelte";

  let { client, email }: { client: CoreClient; email: string } = $props();

  interface Plan {
    deleted: string[];
    left: string[];
    lastOwner: string[];
  }

  let plan = $state<Plan | null>(null);
  let names = $state<Map<string, string>>(new Map());
  let typed = $state("");
  let busy = $state(false);
  let problem = $state<string | null>(null);

  async function open() {
    problem = null;
    typed = "";
    try {
      const [p, list] = await Promise.all([
        client.api<Plan>("GET", "api/v1/account/deletion"),
        client.listWorkspaces().catch(() => [] as WorkspaceInfo[]),
      ]);
      names = new Map(list.map((w) => [w.id, w.name]));
      plan = p;
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e);
    }
  }

  const named = (ids: string[]) => ids.map((id) => names.get(id) || "a workspace").join(", ");

  async function go() {
    busy = true;
    problem = null;
    try {
      await client.api("DELETE", "api/v1/account/deletion", { email: typed.trim() });
      plan = null;
      // The server forgot this device's sign-in; forget it here too.
      await client.signOut().catch(() => {});
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="set-row">
  <div class="set-row-text">
    <span class="set-label">Delete account</span>
    <span class="set-desc">Deletes your account on this server, your keys, and the workspaces only you are in.</span>
  </div>
  <button class="btn danger" onclick={open} data-testid="delete-account">Delete account…</button>
</div>
{#if problem && !plan}<p class="field-error" role="status">{problem}</p>{/if}

{#if plan}
  <Modal title="Delete your account?" size="sm" onclose={() => (plan = null)}>
    <div class="modal-body approval">
      {#if plan.lastOwner.length}
        <p class="set-desc">
          You're the last owner of {named(plan.lastOwner)}, and other people are in it. Make someone else an owner (Workspace
          settings → Members), or delete the workspace, first.
        </p>
        <div class="button-row form-actions"><button class="btn" onclick={() => (plan = null)}>Close</button></div>
      {:else}
        <p class="set-desc">This can't be undone.</p>
        <ul class="set-desc">
          {#if plan.deleted.length}<li>Deleted for good: {named(plan.deleted)}, with every page, file and version in it.</li>{/if}
          {#if plan.left.length}
            <li>
              You leave {named(plan.left)}. What you wrote there stays with its other members. Encrypted ones get new keys, so
              nothing written after can be read with yours.
            </li>
          {/if}
          <li>Signed out everywhere, with your agents and agent devices. Your AI providers, Ask chats and keys are deleted.</li>
          <li>Notes already on your devices stay there until you sign out or remove the app. Export anything you want first.</li>
        </ul>
        <label class="set-label" for="confirm-email">Type {email} to confirm</label>
        <input id="confirm-email" class="input" type="email" autocomplete="off" bind:value={typed} />
        {#if problem}<p class="field-error" role="status">{problem}</p>{/if}
        <div class="button-row form-actions">
          <button class="btn ghost" onclick={() => (plan = null)}>Cancel</button>
          <button
            class="btn danger solid"
            disabled={busy || typed.trim().toLowerCase() !== email.toLowerCase()}
            onclick={go}>Delete my account</button
          >
        </div>
      {/if}
    </div>
  </Modal>
{/if}
