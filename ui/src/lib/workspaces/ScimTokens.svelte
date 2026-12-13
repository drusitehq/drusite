<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Server › Groups, per provider with `scim = true` (DRU-14): the address its SCIM
     client pushes to, how many accounts and groups it has pushed, and the tokens it uses. A new
     token is shown once; revoking one stops it at once. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { reportError } from "../../core/errors";
  import { formatDateTime } from "../../core/time";
  import { plural, t } from "../i18n/i18n";
  import TokenReveal from "../TokenReveal.svelte";
  import Icon from "../ui/Icon.svelte";

  let { client, provider, name }: { client: CoreClient; provider: string; name: string } = $props();

  interface Token {
    id: string;
    name: string;
    createdAt: number;
    lastUsedAt: number | null;
    createdBy: string | null;
  }
  interface View {
    url: string;
    tokens: Token[];
    users: number;
    groups: number;
  }

  let view = $state<View | null>(null);
  let problem = $state<string | null>(null);
  let making = $state(false);
  let label = $state("");
  let made = $state<string | null>(null);
  let confirmRevoke = $state<string | null>(null);

  const path = $derived(`api/v1/admin/scim/${encodeURIComponent(provider)}/tokens`);

  async function load() {
    try {
      view = await client.api<View>("GET", path);
      problem = null;
    } catch (e) {
      problem = reportError(e);
    }
  }

  async function make(e: SubmitEvent) {
    e.preventDefault();
    try {
      const got = await client.api<{ id: string; token: string }>("POST", path, { name: label.trim() || name });
      made = got.token;
      label = "";
      making = false;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function revoke(id: string) {
    try {
      await client.api("DELETE", `${path}/${id}`);
      confirmRevoke = null;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  onMount(() => void load());
</script>

<div class="scim" data-testid="scim-{provider}">
  <span class="set-label">{t("Provisioning (SCIM)")}</span>
  {#if view}
    <span class="set-desc">
      {plural(view.users, "{n} account", "{n} accounts")} · {plural(view.groups, "{n} group", "{n} groups")}
      · <code class="scim-url">{view.url}</code>
    </span>
    {#each view.tokens as tok (tok.id)}
      <div class="scim-token">
        <Icon name="key-round" size={14} />
        <span class="scim-token-text">
          <span>{tok.name || t("Token")}</span>
          <span class="set-desc">
            {t("made {date}", { date: formatDateTime(tok.createdAt) })}{tok.createdBy ? ` · ${tok.createdBy}` : ""}
            · {tok.lastUsedAt ? t("last used {date}", { date: formatDateTime(tok.lastUsedAt) }) : t("never used")}
          </span>
        </span>
        {#if confirmRevoke === tok.id}
          <span class="inline-confirm">
            <button class="btn small ghost" type="button" onclick={() => (confirmRevoke = null)}>{t("Cancel")}</button>
            <button class="btn small danger solid" type="button" onclick={() => revoke(tok.id)}>{t("Revoke")}</button>
          </span>
        {:else}
          <button class="btn small ghost danger" type="button" onclick={() => (confirmRevoke = tok.id)}>{t("Revoke")}</button>
        {/if}
      </div>
    {:else}
      <span class="set-desc">{t("No token yet: make one for {provider}'s SCIM client.", { provider: name })}</span>
    {/each}
    <form class="group-add" onsubmit={make}>
      {#if making}
        <!-- svelte-ignore a11y_autofocus -->
        <input class="input" autofocus placeholder={name} aria-label={t("Token name")} bind:value={label} />
        <button class="btn small" type="submit">{t("Make token")}</button>
        <button class="btn small ghost" type="button" onclick={() => (making = false)}>{t("Cancel")}</button>
      {:else}
        <button class="btn small ghost" type="button" onclick={() => (making = true)}><Icon name="plus" size={14} />{t("New SCIM token…")}</button>
      {/if}
    </form>
  {/if}
  {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
</div>

{#if made && view}
  <TokenReveal
    title={t("SCIM token made")}
    token={made}
    url={view.url}
    urlLabel={t("SCIM address")}
    summary={t("Give both to {provider}'s SCIM client (its tenant URL and secret token).", { provider: name })}
    mcp={false}
    onclose={() => (made = null)}
  />
{/if}

<style>
  .scim {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin-top: var(--space-2);
  }
  .scim-url {
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .scim-token {
    display: flex;
    align-items: flex-start;
    gap: var(--space-2);
    min-height: 36px;
  }
  /* The key beside the token's name, not the middle of its wrapped details. */
  .scim-token > :global(.icon) {
    flex: none;
    margin-top: 0.2em;
  }
  .scim-token > :global(.btn),
  .scim-token > :global(.inline-confirm) {
    align-self: center;
  }
  .scim-token-text {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }
</style>
