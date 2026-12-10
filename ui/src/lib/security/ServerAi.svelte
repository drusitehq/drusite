<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Workspace settings → AI, in an end-to-end encrypted workspace (docs/phase11.md §6): whether its
  owner lets the server's AI read the pages one request needs. On unless an owner turns it off
  (1.2.1); everyone else sees how it stands. The server keeps the choice; every device reads it
  from the server's list of workspaces.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Switch from "../ui/Switch.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  let here = $state<WorkspaceInfo | null>(null);
  let busy = $state(false);
  /** Whether page views are counted here: metadata, so off by default in an encrypted workspace. */
  let counting = $state<boolean | null>(null);

  const pick = (list: WorkspaceInfo[]) => (here = list.find((w) => w.current && w.encrypted) ?? null);

  onMount(() => {
    void client.listWorkspaces().then(pick).catch(() => {});
    void client
      .api<{ enabled: boolean }>("GET", "ws/analytics")
      .then((a) => (counting = a.enabled))
      .catch(() => {});
  });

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
        <label class="set-label" for="server-ai">{t("Let your server's AI read pages when asked")}</label>
        <span class="set-desc">
          {#if here.serverAi}
            {t("Your server reads the pages it needs for Ask, search by meaning and meeting notes, when you use them.")}
            {t("It keeps nothing afterwards.")}
          {:else}
            {t("This workspace is end-to-end encrypted, so Ask and search by meaning use the models on this device.")}
          {/if}
          {#if here.role !== "owner"}{t("Only its owners can change this.")}{/if}
        </span>
      </div>
      <Switch id="server-ai" checked={here.serverAi} disabled={busy || here.role !== "owner"} onchange={change} />
    </div>
    {#if counting !== null}
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="count-views">{t("Count page views")}</label>
          <span class="set-desc">
            {t("The server can't read this workspace, but it can see which pages are opened, and when.")}
            {t("Off unless an owner turns it on.")}
          </span>
        </div>
        <Switch id="count-views" checked={counting} disabled={busy || here.role !== "owner"} onchange={count} />
      </div>
    {/if}
  </div>
{/if}
