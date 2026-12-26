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
  import { reportError } from "../../core/errors";
  import type { WorkspaceInfo } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Modal from "../ui/Modal.svelte";

  let { client }: { client: CoreClient } = $props();

  interface Status {
    encryption: "standard" | "encrypted";
    converting: "encrypting" | "decrypting" | null;
    documents: number;
    documentsLeft: number;
    treesLeft: number;
    filesLeft: number;
    withoutKeys: { user: string; name: string }[];
    agents: { user: string; name: string }[];
    /** Shows the other devices that an owner turned it off (servers from 0.14). */
    proof?: string | null;
    passesProofs?: boolean;
  }

  let here = $state<WorkspaceInfo | null>(null);
  let status = $state<Status | null>(null);
  let asking = $state<"on" | "off" | null>(null);
  let busy = $state(false);
  const stop = new AbortController();

  async function load() {
    here = (await client.listWorkspaces()).find((w) => w.current) ?? null;
    if (here?.role) status = await client.api<Status>("GET", "ws/encryption?checks=files");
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

  /** Why it couldn't be changed, in the dialog: Settings covers the page, where errors show. */
  let problem = $state<string | null>(null);

  function ask(way: "on" | "off") {
    problem = null;
    asking = way;
  }

  async function go() {
    busy = true;
    problem = null;
    try {
      await client.e2ee({ type: "setEncryption", on: asking === "on" }, "done");
      asking = null;
      await load();
    } catch (e) {
      problem = reportError(e);
    } finally {
      busy = false;
    }
  }

  const done = $derived(status ? status.documents - status.documentsLeft : 0);
  // Converting needs a device that keeps the workspace whole and runs in the background.
  const browserOnly = t("To change this, use the Drusite app on a computer or phone. The browser can't convert a workspace.");

  /** How far converting has got, in a sentence. */
  const progressText = $derived.by(() => {
    if (!status?.converting) return "";
    const n = status.documents;
    if (status.filesLeft) {
      const files = plural(status.filesLeft, "{n} file to go", "{n} files to go");
      return status.converting === "encrypting"
        ? plural(n, "Encrypting: {done} of {n} page · {files}.", "Encrypting: {done} of {n} pages · {files}.", { done, files })
        : plural(n, "Decrypting: {done} of {n} page · {files}.", "Decrypting: {done} of {n} pages · {files}.", { done, files });
    }
    return status.converting === "encrypting"
      ? plural(n, "Encrypting: {done} of {n} page.", "Encrypting: {done} of {n} pages.", { done })
      : plural(n, "Decrypting: {done} of {n} page.", "Decrypting: {done} of {n} pages.", { done });
  });
</script>

{#if here?.role && status}
  <div class="set-group" data-testid="encryption">
    <h3 class="set-title">{t("End-to-end encryption")}</h3>
    {#if status.converting}
      <p class="set-desc">
        {progressText}
        {t("Your devices do it while they're open, and nothing you write meanwhile is lost.")}
      </p>
      {#if status.treesLeft}
        <p class="set-desc">
          {plural(
            status.treesLeft,
            "{n} private or shared page is waiting for its people's devices.",
            "{n} private or shared pages are waiting for their people's devices.",
          )}
        </p>
      {/if}
      {#if status.converting === "decrypting" && status.passesProofs && !status.proof && here.role === "owner" && !client.web}
        <!-- Started by an older app: the others go along once this one shows an owner wants it. -->
        <div class="set-actions">
          <button class="btn danger" onclick={() => ask("off")}>{t("Turn off end-to-end encryption")}</button>
        </div>
      {/if}
    {:else if status.encryption === "encrypted"}
      <p class="set-desc">{t("On. Only your devices, the people you share with, and agent tokens you make can read this workspace.")}</p>
      {#if here.role === "owner" && client.web}<p class="set-desc">{browserOnly}</p>
      {:else if here.role === "owner"}<div class="set-actions">
          <button class="btn danger" onclick={() => ask("off")}>{t("Turn off end-to-end encryption")}</button>
        </div>{/if}
    {:else}
      <p class="set-desc">{t("Off. Your server can read this workspace, so its AI, agents and meeting jobs work here.")}</p>
      {#if here.role === "owner" && client.web}<p class="set-desc">{browserOnly}</p>
      {:else if here.role === "owner"}<div class="set-actions">
          <button class="btn" onclick={() => ask("on")}>{t("Turn on end-to-end encryption")}</button>
        </div>{/if}
    {/if}
  </div>
{/if}

{#if asking && status}
  <Modal title={asking === "on" ? t("Turn on end-to-end encryption?") : t("Turn off end-to-end encryption?")} size="sm" onclose={() => (asking = null)}>
    <div class="modal-body approval">
      {#if asking === "on"}
        <p class="set-desc">
          {here?.name
            ? t("Your server will no longer be able to read {workspace}.", { workspace: here.name })
            : t("Your server will no longer be able to read this workspace.")}
          {t("Its AI, agents and meeting jobs will stop working here, unless you let its AI read pages when asked.")}
        </p>
        {#if status.agents.length}
          <p class="set-desc">
            {plural(status.agents.length, "{n} agent is connected through your server: {names}.", "{n} agents are connected through your server: {names}.", {
              names: status.agents.map((a) => a.name).join(", "),
            })}
          </p>
          <p class="set-desc">
            {t("They lose access to it.")}
            {t("To give one access again, create a token for it in Settings → Agents once encryption is on: the token carries the workspace's key.")}
          </p>
        {/if}
        {#if status.withoutKeys.length}
          <p class="set-desc">
            {plural(status.withoutKeys.length, "{names} hasn't set up encryption.", "{names} haven't set up encryption.", {
              names: status.withoutKeys.map((p) => p.name).join(", "),
            })}
            {t("They'll be asked the next time they open it.")}
          </p>
        {/if}
        <p class="set-desc">{t("Backups your server made before today can still be read with its master key until they expire.")}</p>
      {:else}
        <p class="set-desc">
          {here?.name
            ? t("Your server will be able to read {workspace} again, with its AI, search and meeting jobs.", { workspace: here.name })
            : t("Your server will be able to read this workspace again, with its AI, search and meeting jobs.")}
        </p>
      {/if}
      {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
      <div class="button-row form-actions">
        <button class="btn ghost" onclick={() => (asking = null)}>{t("Cancel")}</button>
        <button class="btn {asking === 'on' ? 'primary' : 'danger solid'}" disabled={busy} onclick={go}>{asking === "on" ? t("Turn on") : t("Turn off")}</button>
      </div>
    </div>
  </Modal>
{/if}
