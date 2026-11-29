<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- New workspace: a name and an icon. It's made on this device and opened at once; it goes to
     the server the next time the device syncs. -->
<script lang="ts">
  import { CoreError, type CoreClient } from "../../core/client";
  import Modal from "../ui/Modal.svelte";

  let { client, onclose }: { client: CoreClient; onclose: () => void } = $props();

  let name = $state("");
  let icon = $state("");
  let problem = $state<string | null>(null);
  let busy = $state(false);

  async function make(e: Event) {
    e.preventDefault();
    busy = true;
    problem = null;
    try {
      await client.createWorkspace(name, icon);
      onclose();
    } catch (err) {
      problem = err instanceof CoreError ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title="New workspace" size="sm" {onclose}>
  <form class="workspace-form" onsubmit={make}>
    <label class="field">
      <span>Name</span>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input" bind:value={name} maxlength="80" placeholder="Work" required autofocus />
    </label>
    <label class="field">
      <span>Icon <span class="muted">(an emoji, optional)</span></span>
      <input class="input workspace-icon-input" bind:value={icon} maxlength="8" placeholder="🗂️" />
    </label>
    <p class="form-note">It starts empty. Pages you make in it stay in it, with their own search, journal and Markdown folder.</p>
    {#if problem}<p class="form-error" role="alert">{problem}</p>{/if}
    <div class="form-actions">
      <button type="button" class="btn ghost" onclick={onclose}>Cancel</button>
      <button type="submit" class="btn primary" disabled={busy || !name.trim()}>Make workspace</button>
    </div>
  </form>
</Modal>
