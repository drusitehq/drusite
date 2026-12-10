<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A provider's models: what it lists, each with "Show in Ask" and what it's for (guessed from
  what the provider says or the model's name, and changeable), a search box once there are more
  than 10, Refresh list, and models added by hand for endpoints that don't list them all.
  Every change is saved at once.
-->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { AiModel, AiProvider, AiUse } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import { type Place, USE_LABEL } from "./catalog";

  let {
    client,
    provider,
    place,
    onerror,
  }: {
    client: CoreClient;
    provider: AiProvider;
    place: Exclude<Place, "server">;
    onerror: (e: unknown) => void;
  } = $props();

  let listed = $state<AiModel[]>([]);
  let listing = $state(false);
  let listProblem = $state<string | null>(null);
  let query = $state("");
  let adding = $state<{ id: string; name: string; usedFor: AiUse } | null>(null);

  /** What shows in Ask, as saved. */
  const shown = $derived(provider.models ?? []);
  const shownIds = $derived(new Set(shown.map((m) => m.id)));

  /** Everything to list: what the provider lists, and what's saved that it doesn't (hand-added). */
  const all = $derived.by(() => {
    const out = new Map<string, AiModel>();
    for (const m of listed) out.set(m.id, m);
    // A saved model's own name and use win: they may have been changed here.
    for (const m of shown) out.set(m.id, { ...(out.get(m.id) ?? m), ...m });
    return [...out.values()].sort((a, b) => Number(shownIds.has(b.id)) - Number(shownIds.has(a.id)) || a.id.localeCompare(b.id));
  });
  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return q ? all.filter((m) => m.id.toLowerCase().includes(q) || (m.name ?? "").toLowerCase().includes(q)) : all;
  });

  async function refresh() {
    listing = true;
    listProblem = null;
    try {
      listed = place === "account" ? await client.accountAiModels(provider.id) : await client.aiModels(provider.id);
    } catch (e) {
      listProblem = reportError(e);
    } finally {
      listing = false;
    }
  }

  onMount(() => void refresh());

  async function save(next: AiModel[]) {
    try {
      if (place === "account") await client.setAccountAiModels(provider.id, next);
      else await client.setAiModels(provider.id, next);
    } catch (e) {
      onerror(e);
    }
  }

  function toggle(m: AiModel, on: boolean) {
    void save(on ? [...shown, m] : shown.filter((x) => x.id !== m.id));
  }

  function setUse(m: AiModel, usedFor: AiUse) {
    const changed = { ...m, usedFor, embeddings: usedFor === "embeddings" };
    if (shownIds.has(m.id)) void save(shown.map((x) => (x.id === m.id ? changed : x)));
    else listed = listed.map((x) => (x.id === m.id ? changed : x));
  }

  function addByHand(e: SubmitEvent) {
    e.preventDefault();
    if (!adding) return;
    const id = adding.id.trim();
    if (!id) return;
    const m: AiModel = { id, name: adding.name.trim() || null, usedFor: adding.usedFor, embeddings: adding.usedFor === "embeddings", manual: true };
    adding = null;
    void save([...shown.filter((x) => x.id !== id), m]);
  }

  const USES: { value: AiUse; label: string }[] = (["chat", "transcription", "embeddings", "other"] as const).map((u) => ({
    value: u,
    label: USE_LABEL[u],
  }));
</script>

<div class="ai-models" role="group" aria-label={t("Models: {provider}", { provider: provider.name })}>
  <div class="ai-models-bar">
    {#if all.length > 10}
      <input class="input ai-models-search" type="search" bind:value={query} placeholder={plural(all.length, "Search {n} model", "Search {n} models")} aria-label={t("Search models")} autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" />
    {/if}
    <span class="ai-models-gap"></span>
    <button class="btn small ghost" type="button" disabled={listing} onclick={refresh}>
      {#if listing}<Icon name="loader-circle" size={14} class="spin" />{t("Listing…")}{:else}<Icon name="refresh-cw" size={14} />{t("Refresh list")}{/if}
    </button>
    <button class="btn small ghost" type="button" onclick={() => (adding = { id: "", name: "", usedFor: "chat" })}>
      <Icon name="plus" size={14} />{t("Add a model by ID")}
    </button>
  </div>
  {#if listProblem}
    <p class="field-error" role="alert">{t("{problem} You can still add models by their ID.", { problem: listProblem })}</p>
  {:else if !listing && listed.length === 0 && shown.length === 0}
    <p class="set-desc">{t("This provider didn't list any models. Add them by their ID.")}</p>
  {:else if shown.length === 0 && listed.filter((m) => m.usedFor === "chat").length > 12}
    <p class="set-desc">{t("Choose which models appear in Ask.")}</p>
  {/if}

  {#if adding}
    <form class="ai-models-add" onsubmit={addByHand} aria-label={t("Add a model by ID")}>
      <input class="input" bind:value={adding.id} placeholder={t("Model ID, e.g. {example}", { example: "llama3.2:3b" })} aria-label={t("Model ID")} required maxlength="300" />
      <input class="input" bind:value={adding.name} placeholder={t("Name (optional)")} aria-label={t("Model name")} maxlength="200" />
      <Select label={t("Use for")} boxed value={adding.usedFor} options={USES} onchange={(v) => adding && (adding.usedFor = v)} />
      <button class="btn small primary" type="submit">{t("Add")}</button>
      <button class="btn small ghost" type="button" onclick={() => (adding = null)}>{t("Cancel")}</button>
    </form>
  {/if}

  {#if filtered.length}
    <ul class="ai-models-list" aria-label={t("Models of {provider}", { provider: provider.name })}>
      {#each filtered as m (m.id)}
        <li class="ai-model-row">
          <label class="ai-model-show">
            <input type="checkbox" checked={shownIds.has(m.id)} onchange={(e) => toggle(m, e.currentTarget.checked)} />
            <span class="ai-model-name">{m.name ?? m.id}</span>
            {#if m.name}<small class="ai-model-id">{m.id}</small>{/if}
            {#if m.manual}<small class="ai-model-id">{t("added by hand")}</small>{/if}
          </label>
          <Select label={t("{model}: use for", { model: m.name ?? m.id })} value={m.usedFor ?? "chat"} options={USES} onchange={(v) => setUse(m, v)} />
        </li>
      {/each}
    </ul>
  {:else if query}
    <p class="set-desc">{t("No model matches “{query}”.", { query })}</p>
  {/if}
</div>
