<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- New workspace: a name, an icon, and whether it's end-to-end encrypted (docs/phase11.md §2).
     It's made on this device and opened at once; it goes to the server the next time the device
     syncs. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import type { CoreClient } from "../../core/client";
  import Modal from "../ui/Modal.svelte";
  import { t } from "../i18n/i18n";

  import { onMount } from "svelte";

  let { client, onclose }: { client: CoreClient; onclose: () => void } = $props();

  let name = $state("");
  let icon = $state("");
  let encrypted = $state(false);
  /** This device holds the account's encryption keys, so it can make an encrypted workspace. */
  let canEncrypt = $state<boolean | null>(null);

  onMount(async () => {
    try {
      const r = await client.e2ee({ type: "e2eeLocal" }, "e2ee");
      canEncrypt = r.status.state === "ready";
    } catch {
      canEncrypt = false;
    }
  });
  let problem = $state<string | null>(null);
  let busy = $state(false);

  async function make(e: Event) {
    e.preventDefault();
    busy = true;
    problem = null;
    try {
      await client.createWorkspace(name, icon, encrypted);
      onclose();
    } catch (err) {
      problem = reportError(err);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={t("New workspace")} size="sm" {onclose}>
  <form class="workspace-form" onsubmit={make}>
    <label class="field">
      <span>{t("Name")}</span>
      <!-- svelte-ignore a11y_autofocus -->
      <input class="input" bind:value={name} maxlength="80" placeholder={t("Work")} required autofocus />
    </label>
    <label class="field">
      <span>{t("Icon")} <span class="muted">{t("(an emoji, optional)")}</span></span>
      <input class="input workspace-icon-input" bind:value={icon} maxlength="8" placeholder="🗂️" />
    </label>
    <div class="choices" role="radiogroup" aria-label={t("Who can read it")}>
      <label class="choice">
        <input type="radio" name="workspace-kind" checked={!encrypted} onchange={() => (encrypted = false)} />
        <span><strong>{t("Standard")}</strong><br /><span class="muted">{t("Your server can read it, so its AI, agents and meeting jobs work.")}</span></span>
      </label>
      <label class="choice">
        <input type="radio" name="workspace-kind" checked={encrypted} disabled={!canEncrypt} onchange={() => (encrypted = true)} />
        <span>
          <strong>{t("End-to-end encrypted")}</strong><br />
          <span class="muted">
            {canEncrypt === false
              ? t("Set up encryption in Settings → Security first.")
              : t("Only your devices and the people you share with can read it. Your server's AI can't.")}
          </span>
        </span>
      </label>
    </div>
    <p class="form-note">{t("It starts empty. Pages you make in it stay in it, with their own search, journal and Markdown folder.")}</p>
    {#if problem}<p class="form-error" role="alert">{problem}</p>{/if}
    <div class="form-actions">
      <button type="button" class="btn ghost" onclick={onclose}>{t("Cancel")}</button>
      <button type="submit" class="btn primary" disabled={busy || !name.trim()}>{t("Make workspace")}</button>
    </div>
  </form>
</Modal>
