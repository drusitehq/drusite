<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- AI in Settings: the model each feature starts with, the server's own models, and the
     providers this person keeps (in their account, keys kept on the server, or on this device
     only), each with its models, Test connection, Edit and Remove. -->
<script lang="ts">
  import { reportError } from "../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import { checkAddress, unencryptedWarning } from "../core/address";
  import type { AiCheckStep, AiKind, AiModel, AiProvider, AiTask, AskStatus } from "../core/types";
  import ModelMenu from "./ai/ModelMenu.svelte";
  import ProviderModels from "./ai/ProviderModels.svelte";
  import { type Catalog, defaultRef, findModel, firstShown, forUse, KINDS, loadCatalog, PLACE_LABEL, unavailable } from "./ai/catalog";
  import Icon from "./ui/Icon.svelte";
  import Select from "./ui/Select.svelte";

  let {
    client,
    onerror,
  }: {
    client: CoreClient;
    onerror: (e: unknown) => void;
  } = $props();

  let catalog = $state<Catalog | null>(null);
  let status = $state<AskStatus | null>(null);
  /** Extra instructions for meeting summaries, synced with the workspace. */
  let instructions = $state("");

  async function load() {
    catalog = await loadCatalog(client);
    try {
      instructions = (await client.settings()).meetingInstructions ?? "";
    } catch {
      // Shown empty.
    }
    try {
      status = await client.askStatus();
    } catch {
      status = null;
    }
  }

  onMount(() => {
    const stop = client.subscribe((event) => {
      if (event.type === "aiChanged" || event.type === "accountChanged") void load();
    });
    void load();
    return stop;
  });

  const info = (kind: AiKind) => KINDS.find((k) => k.kind === kind);
  const label = (kind: AiKind) => info(kind)?.label ?? kind;

  type Kept = { place: "account" | "device"; provider: AiProvider };
  const kept = $derived<Kept[]>(
    catalog
      ? [
          ...catalog.account.account.map((provider) => ({ place: "account" as const, provider })),
          ...catalog.device.map((provider) => ({ place: "device" as const, provider })),
        ]
      : [],
  );
  const canAccount = $derived(!!catalog?.account.signedIn && catalog.account.accountsEnabled);
  const canDevice = $derived(!!catalog?.deviceAvailable);

  // ---- Default models ----

  const FEATURES: { feature: AiTask; title: string; hint: string }[] = [
    { feature: "chat", title: "Chat", hint: "What a new Ask chat starts with. Each chat can switch." },
    { feature: "summaries", title: "Summaries", hint: "Writes meeting summaries." },
    { feature: "transcription", title: "Transcription", hint: "Turns meeting audio into text." },
  ];

  async function choose(feature: AiTask, ref: string | null) {
    try {
      await client.setAiChoice(feature, ref);
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  function defaultNote(feature: AiTask): string | null {
    if (!catalog) return null;
    const chosen = catalog.account.choices[feature];
    const why = unavailable(catalog, chosen);
    if (!chosen || !why) return null;
    const using = findModel(catalog.groups, defaultRef(catalog, feature))?.model.name;
    const name = chosen.slice(chosen.indexOf("/") + 1);
    return `Your default, ${name}, isn't available here (${why.toLowerCase()}).${using ? ` Using ${using}.` : ""}`;
  }

  // ---- Adding or changing a provider ----

  let editing = $state<{
    id: string | null;
    place: "account" | "device";
    kind: AiKind;
    name: string;
    baseUrl: string;
    apiKey: string;
    keyHint: string | null;
  } | null>(null);
  let formError = $state<string | null>(null);
  let formNote = $state<string | null>(null);
  let busy = $state(false);

  function add() {
    editing = {
      id: null,
      place: canAccount ? "account" : "device",
      kind: "openAiCompatible",
      name: "",
      baseUrl: "",
      apiKey: "",
      keyHint: null,
    };
    formError = null;
    formNote = null;
  }

  function edit(k: Kept) {
    const p = k.provider;
    editing = { id: p.id, place: k.place, kind: p.kind, name: p.name, baseUrl: p.baseUrl ?? "", apiKey: "", keyHint: p.keyHint };
    formError = null;
    formNote = null;
  }

  const editingInfo = $derived(editing ? info(editing.kind) : undefined);
  /** What's wrong with the address as typed, said as you type. */
  const addressProblem = $derived(editing && editing.baseUrl.trim() ? checkAddress(editing.baseUrl) : null);
  const addressWarning = $derived(editing && !addressProblem && editing.baseUrl.trim() ? unencryptedWarning(editing.baseUrl) : null);

  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!editing || addressProblem) return;
    busy = true;
    formError = null;
    const e = editing;
    const fields = {
      id: e.id,
      kind: e.kind,
      name: e.name,
      baseUrl: e.baseUrl.trim() || null,
      // Left empty when changing one: keep the saved key.
      apiKey: e.id && e.apiKey === "" ? null : e.apiKey,
    };
    try {
      let saved: AiProvider;
      if (e.place === "account") {
        const r = await client.saveAccountAiProvider(fields);
        saved = r.provider;
        if (r.keyDropped) formNote = "The address changed, so the saved key was removed: a key goes only to the address it was saved for. Type it again if this provider needs one.";
      } else {
        saved = await client.saveAiProvider(fields);
      }
      editing = null;
      if (!e.id) await showFirst(e.place, saved);
      await load();
      opened = { ...opened, [saved.id]: true };
      void test({ place: e.place, provider: saved });
    } catch (err) {
      formError = reportError(err);
    } finally {
      busy = false;
    }
  }

  /** A new provider shows its chat and transcription models at first, when there are few. */
  async function showFirst(place: "account" | "device", p: AiProvider) {
    try {
      const listed: AiModel[] = place === "account" ? await client.accountAiModels(p.id) : await client.aiModels(p.id);
      const first = firstShown(listed);
      if (first.length === 0) return;
      if (place === "account") await client.setAccountAiModels(p.id, first);
      else await client.setAiModels(p.id, first);
    } catch {
      // Not every endpoint lists its models; they can be added by hand.
    }
  }

  async function remove(k: Kept) {
    try {
      if (k.place === "account") await client.deleteAccountAiProvider(k.provider.id);
      else await client.deleteAiProvider(k.provider.id);
      delete results[k.provider.id];
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  // ---- Test connection, per provider: it tries the chat model it would answer with ----

  let results = $state<Record<string, { running: boolean; steps: AiCheckStep[] }>>({});
  let opened = $state<Record<string, boolean>>({});

  async function test(k: Kept) {
    const p = k.provider;
    results[p.id] = { running: true, steps: [] };
    const chat = (p.models ?? []).find((m) => m.usedFor === "chat")?.id ?? null;
    try {
      const steps =
        k.place === "account" ? await client.testAccountAiProvider(p.id, chat, null) : await client.testAiProvider(p.id, chat, null);
      results[p.id] = { running: false, steps };
    } catch (e) {
      results[p.id] = { running: false, steps: [] };
      onerror(e);
    }
  }

  function seconds(ms: number): string {
    return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
  }

  const count = (p: AiProvider) => {
    const n = (p.models ?? []).length;
    return n === 0 ? "No models shown" : n === 1 ? "1 model shown" : `${n} models shown`;
  };
</script>

<div class="set-group" role="group" aria-label="Default models">
  <h3 class="set-title">Default models</h3>
  {#if catalog}
    {#each FEATURES as { feature, title, hint } (feature)}
      {@const use = feature === "transcription" ? "transcription" : "chat"}
      {@const groups = forUse(catalog.groups, use)}
      {@const note = defaultNote(feature)}
      <div class="set-row ai-default-row">
        <div class="set-row-text">
          <span class="set-label">{title}</span>
          <span class="set-desc">{note ?? hint}</span>
        </div>
        <div class="ai-default">
          {#if groups.length === 0}
            <span class="set-desc" data-testid="ai-none-{feature}">
              {feature === "transcription"
                ? "No provider here transcribes audio. OpenAI, Mistral, Google and most self-hosted Whisper servers do."
                : "No chat models yet. Add a provider below."}
            </span>
          {:else}
            <ModelMenu
              {groups}
              boxed
              label={title}
              value={feature === "summaries" && !catalog.account.choices.summaries ? null : defaultRef(catalog, feature)}
              valueName={feature === "summaries" && !catalog.account.choices.summaries ? "Same as chat" : null}
              defaultRef={null}
              onpick={(ref) => choose(feature, ref)}
            />
            {#if feature === "summaries" && catalog.account.choices.summaries}
              <button class="btn small ghost" onclick={() => choose("summaries", null)}>Same as chat</button>
            {/if}
          {/if}
        </div>
      </div>
    {/each}
    <div class="set-row ai-default-row">
      <div class="set-row-text">
        <label class="set-label" for="ai-instructions">Extra instructions for summaries</label>
        <span class="set-desc">Added to what the summary model is asked, for every meeting.</span>
      </div>
      <textarea
        id="ai-instructions"
        class="input ai-instructions"
        rows="2"
        maxlength="1000"
        placeholder="Use British spelling"
        bind:value={instructions}
        onblur={() => client.setSetting({ type: "meetingInstructions", value: instructions.trim() || null }).catch(onerror)}
      ></textarea>
    </div>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">Search by meaning</span>
        <span class="set-desc" data-testid="ai-server-embeddings">
          {#if !status}Checking…{:else if !status.signedIn}{status.message}{:else if status.semantic}{status.embeddingModel ??
              "On"}. Set by your server's owner; changing it re-indexes every page.{:else}Off: this server has no embedding model, so
            search matches words only.{/if}
        </span>
      </div>
    </div>
  {:else}
    <p class="set-desc">Checking…</p>
  {/if}
</div>

<div class="set-group" role="group" aria-label="Your server">
  <h3 class="set-title">Your server</h3>
  {#if catalog}
    {#if !catalog.account.signedIn || catalog.account.message}
      <p class="set-desc">{catalog.account.message}</p>
    {:else if catalog.account.server.length === 0}
      <p class="set-desc">Your server has no AI models set up. You can still add your own below.</p>
    {:else}
      <ul class="list ai-providers" aria-label="The server's models">
        {#each catalog.account.server as p (p.id)}
          <li class="ai-provider">
            <div class="list-row">
              <Icon name="cloud" class="list-row-icon" />
              <div class="list-row-text">
                <span>{p.name} <small class="ai-place">{PLACE_LABEL.server}</small></span>
                <small>{label(p.kind)} · Set in the server's config</small>
                <small class="ai-server-models" data-testid="ai-server-models-{p.id}">
                  {p.models.length ? p.models.map((m) => m.name ?? m.id).join(", ") : "No models listed yet"}
                </small>
              </div>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</div>

<div class="set-group" role="group" aria-label="Your providers">
  <h3 class="set-title">Your providers</h3>
  <p class="set-desc">
    A vendor's API, or your own models through an OpenAI-compatible endpoint (LiteLLM, Ollama, vLLM, LM Studio and others).
    {#if canAccount}Kept in your account, a provider works on every device and its key is kept on your server, encrypted.{/if}
    {#if canDevice}Kept on this device, its key stays here and never syncs, and only this device can use it.{:else}A browser
      can't keep providers of its own: add one to your account instead.{/if}
  </p>
  {#if kept.length}
    <ul class="ai-cards ai-providers" aria-label="AI providers">
      {#each kept as k (k.provider.id)}
        {@const p = k.provider}
        {@const r = results[p.id]}
        <li class="ai-card ai-provider" data-testid="ai-provider">
          <div class="ai-card-top">
            <Icon name={k.place === "account" ? "user-round" : "plug"} size={16} class="ai-card-icon" />
            <span class="ai-card-name">{p.name}</span>
            <span class="badge ai-card-badge">{PLACE_LABEL[k.place]}</span>
          </div>
          <p class="ai-card-summary">{label(p.kind)}{p.baseUrl ? ` · ${p.baseUrl}` : ""}</p>
          <p class="ai-card-meta">
            {#if p.keyHint}<span>Key ending {p.keyHint.replace(/^[.…]+/, "")}</span><span aria-hidden="true">{" · "}</span>{/if}
            <button class="link-btn ai-models-toggle" aria-expanded={!!opened[p.id]} onclick={() => (opened = { ...opened, [p.id]: !opened[p.id] })}>
              {count(p)}
            </button>
          </p>
          <div class="ai-card-actions">
            <button class="btn small ghost" disabled={r?.running} onclick={() => test(k)}>
              {#if r?.running}<Icon name="loader-circle" size={14} class="spin" />Testing…{:else}<Icon name="activity" size={14} />Test connection{/if}
            </button>
            <button class="btn small ghost" onclick={() => edit(k)}><Icon name="sliders-horizontal" size={14} />Edit</button>
            <button class="btn small ghost danger" onclick={() => remove(k)}>Remove</button>
          </div>
          {#if r && r.steps.length}
            <ul class="ai-check" aria-label="Test connection: {p.name}">
              {#each r.steps as s (s.what)}
                <li class:ai-ok={s.ok} class:ai-fail={!s.ok}>
                  <Icon name={s.ok ? "circle-check" : "circle-x"} size={15} />
                  <span><strong>{s.what}</strong>: {s.detail} <small>({seconds(s.millis)})</small></span>
                </li>
              {/each}
            </ul>
          {/if}
          {#if opened[p.id]}
            <ProviderModels {client} provider={p} place={k.place} {onerror} />
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if formNote}<p class="set-desc" role="status">{formNote}</p>{/if}

  {#if editing}
    <form class="form-card ai-form" onsubmit={save} aria-label={editing.id ? "Change provider" : "Add a provider"}>
      {#if !editing.id && canAccount && canDevice}
        <fieldset class="field ai-keep">
          <legend>Keep it</legend>
          <label><input type="radio" bind:group={editing.place} value="account" /> In your account: every device, key kept on your server</label>
          <label><input type="radio" bind:group={editing.place} value="device" /> On this device only</label>
        </fieldset>
      {/if}
      <div class="field">
        <label for="ai-kind">Provider</label>
        <Select
          id="ai-kind"
          boxed
          value={editing.kind}
          disabled={!!editing.id}
          options={KINDS.map((k) => ({ value: k.kind, label: k.label }))}
          onchange={(k) => editing && (editing.kind = k)}
        />
      </div>
      <div class="field">
        <label for="ai-name">Name</label>
        <input id="ai-name" class="input" bind:value={editing.name} maxlength="80" placeholder={editingInfo?.label} />
      </div>
      <div class="field">
        <label for="ai-url">{editingInfo?.defaultBaseUrl ? "Address (optional)" : "Address"}</label>
        <input
          id="ai-url"
          class="input"
          bind:value={editing.baseUrl}
          inputmode="url"
          autocapitalize="off"
          autocomplete="off"
          spellcheck="false"
          required={!editingInfo?.defaultBaseUrl}
          aria-invalid={!!addressProblem}
          aria-describedby="ai-url-note"
          placeholder={editingInfo?.defaultBaseUrl ?? "https://example.com/v1"}
        />
        <p id="ai-url-note" class="field-note" class:field-error={!!addressProblem} aria-live="polite">
          {#if addressProblem}
            {addressProblem.message}
            {#if addressProblem.suggestion}
              <button type="button" class="link-btn" onclick={() => editing && addressProblem?.suggestion && (editing.baseUrl = addressProblem.suggestion)}>
                Use {addressProblem.suggestion}
              </button>
            {/if}
          {:else if addressWarning}
            {addressWarning}
          {/if}
        </p>
      </div>
      <div class="field">
        <label for="ai-key">{editingInfo?.needsKey ? "API key" : "API key (if it needs one)"}</label>
        <input
          id="ai-key"
          class="input"
          type="password"
          bind:value={editing.apiKey}
          autocomplete="off"
          spellcheck="false"
          required={!!editingInfo?.needsKey && !editing.keyHint}
          placeholder={editing.keyHint ? `Saved (${editing.keyHint}); type to replace` : ""}
        />
      </div>
      {#if formError}<p class="field-error" role="alert">{formError}</p>{/if}
      <div class="button-row form-actions">
        <button class="btn ghost" type="button" onclick={() => (editing = null)}>Cancel</button>
        <button class="btn primary" type="submit" disabled={busy || !!addressProblem}>Save</button>
      </div>
    </form>
  {:else if canAccount || canDevice}
    <button class="btn" onclick={add}><Icon name="plus" size={15} />Add a provider…</button>
  {:else if catalog}
    <p class="set-desc">Sign in to a Drusite server to add providers to your account.</p>
  {/if}
</div>
