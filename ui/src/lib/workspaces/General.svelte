<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › General: the open workspace's name and icon, leaving or deleting it, the other
     workspaces this device holds, and deleted workspaces an owner can still restore. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { formatDate } from "../../core/time";
  import type { AccountStatus, WorkspaceInfo } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import WorkspaceMark from "./WorkspaceMark.svelte";
  import { plural, t } from "../i18n/i18n";

  let {
    client,
    account,
    workspaces,
    onerror,
  }: { client: CoreClient; account: AccountStatus; workspaces: WorkspaceInfo[]; onerror: (e: unknown) => void } = $props();

  const current = $derived(workspaces.find((w) => w.current) ?? null);
  const signedIn = $derived(account.phase !== "signedOut" && !!account.server);
  const owner = $derived(!current?.role || current.role === "owner");

  // svelte-ignore state_referenced_locally
  let name = $state(current?.name ?? "");
  // svelte-ignore state_referenced_locally
  let icon = $state(current?.icon ?? "");
  let saved = $state(false);
  let confirmDelete = $state("");
  let deleting = $state(false);
  let leaving = $state(false);
  let problem = $state<string | null>(null);
  let deleted = $state<{ id: string; name: string; deletedForGoodAt: number }[]>([]);
  let removing = $state<{ id: string; message: string } | null>(null);

  let exporting = $state(false);
  let exported = $state<string | null>(null);

  async function exportZip() {
    exporting = true;
    exported = null;
    try {
      const out = await client.exportWorkspace();
      const bytes = Uint8Array.from(atob(out.data), (c) => c.charCodeAt(0));
      const a = document.createElement("a");
      a.href = URL.createObjectURL(new Blob([bytes], { type: "application/zip" }));
      a.download = out.name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      const r = out.report;
      exported =
        t("{pages}, {databases}, {files}.", {
          pages: plural(r.pages, "{n} page", "{n} pages"),
          databases: plural(r.databases, "{n} database", "{n} databases"),
          files: plural(r.files, "{n} file", "{n} files"),
        }) +
        (r.missing.length
          ? ` ${plural(r.missing.length, "{n} file wasn't on this device yet: export again in a moment to include it.", "{n} files weren't on this device yet: export again in a moment to include them.")}`
          : "");
    } catch (e) {
      onerror(e);
    } finally {
      exporting = false;
    }
  }

  const words = (e: unknown) => (reportError(e));

  async function save(e: Event) {
    e.preventDefault();
    try {
      await client.updateWorkspace(name, icon);
      saved = true;
      setTimeout(() => (saved = false), 2000);
    } catch (err) {
      problem = words(err);
    }
  }

  async function removeHere(w: WorkspaceInfo, force: boolean) {
    try {
      await client.removeWorkspace(w.id, force);
      removing = null;
    } catch (err) {
      removing = { id: w.id, message: words(err) };
    }
  }

  async function deleteWorkspace() {
    try {
      await client.api("DELETE", "ws");
      deleting = false;
    } catch (err) {
      problem = words(err);
    }
  }

  async function leave() {
    try {
      const me = await client.api<{ members: { user: string; you: boolean }[] }>("GET", "ws/members");
      const mine = me.members.find((m) => m.you);
      if (mine) await client.api("DELETE", `ws/members/${mine.user}`);
      leaving = false;
    } catch (err) {
      problem = words(err);
    }
  }

  async function restore(id: string) {
    try {
      await client.api("POST", `api/v1/workspaces/${id}/restore`);
      deleted = deleted.filter((d) => d.id !== id);
    } catch (err) {
      onerror(err);
    }
  }

  onMount(() => {
    if (signedIn) {
      client
        .api<typeof deleted>("GET", "api/v1/workspaces/deleted")
        .then((d) => (deleted = d ?? []))
        .catch(() => {});
    }
  });
</script>

<div class="set-group">
  <h3 class="set-title">{t("This workspace")}</h3>
  <form class="set-row workspace-name-row" onsubmit={save}>
    <div class="set-row-text">
      <label class="set-label" for="ws-name">{t("Name and icon")}</label>
      <span class="set-desc">{t("Everyone in the workspace sees them, on every device.")}</span>
    </div>
    <div class="workspace-name-controls">
      <WorkspaceMark name={name || "?"} {icon} size={28} />
      <input id="ws-icon" class="input workspace-icon-input" aria-label={t("Icon")} bind:value={icon} maxlength="8" placeholder="🗂️" />
      <input id="ws-name" class="input" bind:value={name} maxlength="80" required disabled={!owner} />
      <button class="btn small" type="submit" disabled={!owner || !name.trim()}>{saved ? t("Saved") : t("Save")}</button>
    </div>
  </form>
  {#if problem}<p class="form-error" role="alert">{problem}</p>{/if}
  <div class="set-row">
    <div class="set-row-text">
      <span class="set-label">{t("Export")}</span>
      <span class="set-desc">
        {current?.encrypted
          ? t("Every page you can read here, as Markdown and CSV in Notion's layout, made on this device, so it works for encrypted workspaces too. Notion and Drusite can import it.")
          : t("Every page you can read here, as Markdown and CSV in Notion's layout, made on this device. Notion and Drusite can import it.")}
      </span>
      {#if exported}<span class="set-desc" role="status">{exported}</span>{/if}
    </div>
    <button class="btn small" disabled={exporting} onclick={exportZip} data-testid="export-workspace">
      <Icon name="download" size={15} />{exporting ? t("Exporting…") : t("Export…")}
    </button>
  </div>
  {#if signedIn && current?.role && current.role !== "owner"}
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Leave {name}", { name: current.name })}</span>
        <span class="set-desc">{t("Your devices delete their copy the next time they sync. An owner can invite you again.")}</span>
      </div>
      {#if leaving}
        <span class="inline-confirm">
          <button class="btn small ghost" onclick={() => (leaving = false)}>{t("Cancel")}</button>
          <button class="btn small danger solid" onclick={leave}>{t("Leave")}</button>
        </span>
      {:else}
        <button class="btn small danger" onclick={() => (leaving = true)}>{t("Leave workspace")}</button>
      {/if}
    </div>
  {/if}
  {#if signedIn && owner && current?.role}
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Delete {name}", { name: current.name })}</span>
        <span class="set-desc">{t("It goes from everyone's list at once. You can restore it for 30 days; after that it's gone for good.")}</span>
      </div>
      {#if deleting}
        <span class="inline-confirm">
          <input class="input" aria-label={t("Type the workspace's name to delete it")} placeholder={current.name} bind:value={confirmDelete} />
          <button class="btn small ghost" onclick={() => ((deleting = false), (confirmDelete = ""))}>{t("Cancel")}</button>
          <button class="btn small danger solid" disabled={confirmDelete !== current.name} onclick={deleteWorkspace}>{t("Delete")}</button>
        </span>
      {:else}
        <button class="btn small danger" disabled={workspaces.filter((w) => w.here).length < 2} title={workspaces.filter((w) => w.here).length < 2 ? t("Make or open another workspace first.") : ""} onclick={() => (deleting = true)}>{t("Delete workspace")}</button>
      {/if}
    </div>
  {/if}
</div>

{#if workspaces.some((w) => w.here && !w.current)}
  <div class="set-group">
    <h3 class="set-title">{t("Also on this device")}</h3>
    {#each workspaces.filter((w) => w.here && !w.current) as w (w.id)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label"><WorkspaceMark name={w.name} icon={w.icon} size={16} /> {w.name}</span>
          <span class="set-desc">{w.role ? t("Remove this device's copy. It stays on your server.") : t("Remove this device's copy. It stays nowhere else: it isn't on a server.")}</span>
          {#if removing?.id === w.id}<span class="form-error">{removing.message}</span>{/if}
        </div>
        {#if removing?.id === w.id}
          <button class="btn small danger solid" onclick={() => removeHere(w, true)}>{t("Remove anyway")}</button>
        {:else}
          <button class="btn small" onclick={() => removeHere(w, false)}>{t("Remove from this device")}</button>
        {/if}
      </div>
    {/each}
  </div>
{/if}

{#if deleted.length > 0}
  <div class="set-group">
    <h3 class="set-title">{t("Deleted workspaces")}</h3>
    {#each deleted as d (d.id)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{d.name}</span>
          <span class="set-desc">{t("Deleted for good on {date}.", { date: formatDate(d.deletedForGoodAt) })}</span>
        </div>
        <button class="btn small" onclick={() => restore(d.id)}><Icon name="rotate-ccw" size={14} />{t("Restore")}</button>
      </div>
    {/each}
  </div>
{/if}
