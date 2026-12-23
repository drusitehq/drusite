<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Account → Delete account (docs/phase11.md §14): what goes and what stays, then the
  email typed again. Refused while you're the last owner of a workspace others are in.
-->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import { t } from "../i18n/i18n";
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
      problem = reportError(e);
    }
  }

  const named = (ids: string[]) => ids.map((id) => names.get(id) || t("a workspace")).join(", ");

  async function go() {
    busy = true;
    problem = null;
    try {
      await client.api("DELETE", "api/v1/account/deletion", { email: typed.trim() });
      plan = null;
      // The server forgot this device's sign-in; forget it here too.
      await client.signOut(true).catch(() => {});
    } catch (e) {
      problem = reportError(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="set-row">
  <div class="set-row-text">
    <span class="set-label">{t("Delete account")}</span>
    <span class="set-desc">{t("Deletes your account on this server, your keys, and the workspaces only you are in.")}</span>
  </div>
  <button class="btn danger" onclick={open} data-testid="delete-account">{t("Delete account…")}</button>
</div>
{#if problem && !plan}<p class="field-error" role="status">{problem}</p>{/if}

{#if plan}
  <Modal title={t("Delete your account?")} size="sm" onclose={() => (plan = null)}>
    <div class="modal-body approval">
      {#if plan.lastOwner.length}
        <p class="set-desc">
          {t("You're the last owner of {workspaces}, and other people are in it.", { workspaces: named(plan.lastOwner) })}
          {t("Make someone else an owner (Workspace settings → Members), or delete the workspace, first.")}
        </p>
        <div class="button-row form-actions"><button class="btn" onclick={() => (plan = null)}>{t("Close")}</button></div>
      {:else}
        <p class="set-desc">{t("This can't be undone.")}</p>
        <ul class="set-desc">
          {#if plan.deleted.length}<li>{t("Deleted for good: {workspaces}, with every page, file and version in it.", { workspaces: named(plan.deleted) })}</li>{/if}
          {#if plan.left.length}
            <li>
              {t("You leave {workspaces}.", { workspaces: named(plan.left) })}
              {t("What you wrote there stays with its other members.")}
              {t("Encrypted ones get new keys, so nothing written after can be read with yours.")}
            </li>
          {/if}
          <li>
            {t("Signed out everywhere, with your agents and their tokens.")}
            {t("Your AI providers, Ask chats and keys are deleted.")}
          </li>
          <li>
            {t("Notes in the apps on your devices stay there until you remove the app. Browsers delete their copy.")}
            {t("Export anything you want first.")}
          </li>
        </ul>
        <label class="set-label" for="confirm-email">{t("Type {email} to confirm", { email })}</label>
        <input id="confirm-email" class="input" type="email" autocomplete="off" bind:value={typed} />
        {#if problem}<p class="field-error" role="status">{problem}</p>{/if}
        <div class="button-row form-actions">
          <button class="btn ghost" onclick={() => (plan = null)}>{t("Cancel")}</button>
          <button
            class="btn danger solid"
            disabled={busy || typed.trim().toLowerCase() !== email.toLowerCase()}
            onclick={go}>{t("Delete my account")}</button
          >
        </div>
      {/if}
    </div>
  </Modal>
{/if}
