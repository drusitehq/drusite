<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Agents in Settings: connecting one (to the server, or to this computer), the ones connected
     here, and what agents changed, each with an undo. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import { formatDateTime } from "../core/time";
  import type { AgentAccess, AgentCall, AgentToken, LocalAgents } from "../core/types";
  import { plural, t } from "./i18n/i18n";
  import TokenReveal from "./TokenReveal.svelte";
  import Icon from "./ui/Icon.svelte";
  import Switch from "./ui/Switch.svelte";

  let {
    client,
    server,
    onerror,
  }: {
    client: CoreClient;
    /** The server this device syncs with, if it's signed in. */
    server: string | null;
    onerror: (e: unknown) => void;
  } = $props();

  let local = $state<LocalAgents | null>(null);
  let tokens = $state<AgentToken[]>([]);
  let activity = $state<AgentCall[]>([]);
  let serverProblem = $state<string | null>(null);
  let busy = $state(false);

  // Only the latest load's answer is shown, so a slow one can't put back an older list.
  let loads = 0;
  async function load(quiet = false) {
    const mine = ++loads;
    try {
      const a = await client.agents();
      if (mine !== loads) return;
      local = a.local;
      tokens = a.tokens;
      activity = a.activity;
      serverProblem = a.serverProblem;
    } catch (e) {
      // A background refresh that fails (offline, say) keeps what's shown and says nothing.
      if (!quiet) onerror(e);
    }
  }

  // What agents do through the server reaches this device only as synced pages, and a change to
  // a page that isn't open raises no event. So the list reloads on the events there are, when
  // the app comes back into view, and every LIVE_MS while it's on screen.
  const LIVE_MS = 15_000;
  onMount(() => {
    let soon: ReturnType<typeof setTimeout> | undefined;
    const reloadSoon = () => {
      clearTimeout(soon);
      soon = setTimeout(() => void load(true), 300);
    };
    const stop = client.subscribe((event) => {
      if (event.type === "agentsChanged") void load();
      else if (
        event.type === "pagesChanged" ||
        event.type === "pageChanged" ||
        event.type === "trashChanged" ||
        event.type === "workspaceChanged"
      )
        reloadSoon();
    });
    const onVisible = () => {
      if (document.visibilityState === "visible") reloadSoon();
    };
    document.addEventListener("visibilitychange", onVisible);
    const live = setInterval(() => {
      if (document.visibilityState === "visible") void load(true);
    }, LIVE_MS);
    void load();
    return () => {
      stop();
      clearTimeout(soon);
      clearInterval(live);
      document.removeEventListener("visibilitychange", onVisible);
    };
  });

  const serverMcp = $derived(server ? `${server.replace(/\/+$/, "")}/mcp` : null);

  // Connecting an agent on this computer: the form shows only after "Connect an agent…".
  let adding = $state(false);
  let name = $state("Claude Code");
  let write = $state(false);
  let journal = $state(false);
  let made = $state<{ token: string; url: string; summary: string } | null>(null);
  let copied = $state(false);

  async function setEnabled(enabled: boolean) {
    if (!local) return;
    busy = true;
    try {
      await client.setLocalAgents(enabled, local.port);
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function connect(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    try {
      const access: AgentAccess = { write, journal: write && journal };
      const r = await client.createAgentToken(name, access);
      made = { ...r, summary: [name.trim(), t("This computer"), accessText(access)].join(" · ") };
      adding = false;
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  function startAdding() {
    name = "Claude Code";
    write = false;
    journal = false;
    adding = true;
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
      setTimeout(() => (copied = false), 2000);
    } catch (e) {
      onerror(e);
    }
  }

  async function disconnect(token: AgentToken) {
    try {
      await client.revokeAgentToken(token.id);
    } catch (e) {
      onerror(e);
    }
  }

  async function undo(call: AgentCall) {
    try {
      await client.undoAgentCall(call.id, call.source);
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  function accessText(a: AgentAccess): string {
    if (!a.write) return t("Read only");
    return a.journal ? t("Read and edit (+ journal)") : t("Read and edit");
  }

  function when(ms: number): string {
    const minutes = Math.round((Date.now() - ms) / 60000);
    if (minutes < 1) return t("just now");
    if (minutes < 60) return plural(minutes, "{n} min ago", "{n} min ago");
    return formatDateTime(ms, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
  }
</script>

<div class="set-group">
  <p class="set-desc">
    {t("Agents that speak MCP can read your notes and, if you allow it, add to and edit them. They never delete anything for good, and journal entries stay read-only to them unless you allow more. Everything they change is listed below, where you can undo it.")}
  </p>
</div>

{#if serverMcp}
  <div class="set-group">
    <h3 class="set-title">{t("Through your server")}</h3>
    <p class="set-desc">
      {t("Your server's MCP address, for an agent on any computer. One that can sign in through a browser (OAuth) needs only this, and asks you what it may do. One that can't uses a token from below.")}
    </p>
    <div class="server-address">
      <code data-testid="server-mcp">{serverMcp}</code>
      <button class="btn small" onclick={() => serverMcp && copy(serverMcp)}>
        <Icon name={copied ? "check" : "copy"} size={14} />{copied ? t("Copied") : t("Copy address")}
      </button>
    </div>
  </div>
  <!-- Loaded with the encryption screens: it makes tokens that carry a workspace's key. -->
  {#await import("./security/AgentTokens.svelte") then { default: AgentTokens }}<AgentTokens {client} {onerror} />{/await}
{/if}

{#if local?.available}
  {@const [before, after] = t("At {address}, while Drusite is open, with a token from here. Agents can also connect through your server.").split("{address}")}
  <div class="set-group">
    <h3 class="set-title">{t("On this computer")}</h3>
    <div class="set-row">
      <div class="set-row-text">
        <label class="set-label" for="agents-local">{t("Let agents on this computer connect")}</label>
        <span class="set-desc">{before}<code>{local.url}</code>{after}</span>
      </div>
      <Switch id="agents-local" checked={local.enabled} disabled={busy} onchange={setEnabled} />
    </div>
    {#if local.problem}<p class="field-error">{local.problem}</p>{/if}
    {#if made}
      <TokenReveal token={made.token} url={made.url} summary={made.summary} onclose={() => (made = null)} />
    {/if}
    {#if tokens.length}
      <ul class="list agent-list" aria-label={t("Agents on this computer")}>
        {#each tokens as token (token.id)}
          <li class="list-row">
            <Icon name="bot" class="list-row-icon" />
            <div class="list-row-text">
              <span>{token.name}</span>
              <small>{accessText(token.access)} · {token.lastUsedAt ? t("last used {when}", { when: when(token.lastUsedAt) }) : t("not used yet")}</small>
            </div>
            <button class="btn small danger" onclick={() => disconnect(token)}>{t("Disconnect")}</button>
          </li>
        {/each}
      </ul>
    {:else if local.enabled && !adding}
      <p class="hint agent-empty">{t("No agents connected yet.")}</p>
    {/if}
    {#if local.enabled}
      {#if adding}
        <form class="form-card agent-form" onsubmit={connect} aria-label={t("Connect an agent")}>
          <div class="field">
            <label for="agent-name">{t("Name")}</label>
            <!-- svelte-ignore a11y_autofocus -->
            <input id="agent-name" class="input" bind:value={name} maxlength="100" required autofocus />
          </div>
          <div class="choices" role="radiogroup" aria-label={t("What it may do")}>
            <label class="choice"><input type="radio" name="agent-access" checked={!write} onchange={() => (write = false)} /> {t("Read only")}</label>
            <label class="choice"><input type="radio" name="agent-access" checked={write} onchange={() => (write = true)} /> {t("Read, add and edit pages")}</label>
            {#if write}
              <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={journal} /> {t("Edit journal entries too")}</label>
            {/if}
          </div>
          <div class="button-row form-actions">
            <button class="btn ghost" type="button" onclick={() => (adding = false)}>{t("Cancel")}</button>
            <button class="btn primary" type="submit" disabled={busy || !name.trim()}>{t("Connect")}</button>
          </div>
        </form>
      {:else}
        <button class="btn agent-add" onclick={startAdding}><Icon name="plus" size={15} />{t("Connect an agent…")}</button>
      {/if}
    {/if}
  </div>
{/if}

<div class="set-group">
  <h3 class="set-title">{t("What agents changed")}</h3>
  {#if serverProblem}<p class="hint">{t("The server's list couldn't be read: {problem}", { problem: serverProblem })}</p>{/if}
  {#if activity.length}
    <ul class="list agent-activity" aria-label={t("What agents changed")}>
      {#each activity as call (call.source + call.id)}
        <li class="list-row">
          <Icon name="history" class="list-row-icon" />
          <div class="list-row-text">
            <span>{call.summary}</span>
            <small>{call.agent} · {when(call.at)}{call.source === "server" ? ` · ${t("through the server")}` : ""}</small>
          </div>
          {#if call.undoneAt}
            <span class="badge muted">{t("Undone")}</span>
          {:else}
            <button class="btn small" onclick={() => undo(call)}><Icon name="undo-2" size={14} />{t("Undo")}</button>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="hint">{t("Nothing yet.")}</p>
  {/if}
</div>

<style>
  .server-address {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
    padding: var(--space-1) var(--space-1) var(--space-1) var(--space-3);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    box-shadow: inset 0 0 0 1px var(--border);
  }

  .server-address code {
    flex: 1;
    min-width: 0;
    padding: var(--space-1) 0;
    background: none;
    color: var(--text);
    font: 12.5px/1.5 var(--font-mono);
    overflow-wrap: anywhere;
    user-select: all;
  }

  .server-address .btn {
    flex: none;
    white-space: nowrap;
  }

  .agent-empty {
    margin-top: var(--space-3);
  }

  .agent-add {
    margin-top: var(--space-3);
  }
</style>
