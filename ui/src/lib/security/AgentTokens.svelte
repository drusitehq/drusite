<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Agents → Tokens: agents that reach your notes through your server's own /mcp, by a
  token made here (for one that can't sign in with a browser, such as a bot on a server) or by
  signing in. For an end-to-end encrypted workspace, this device makes the token carry the
  workspace's key (docs/security/e2ee.md §6.9): the server opens it only while the agent uses it,
  and keeps no readable copy.

  Each one is a short card; what it may do is changed in a dialog, and its token can be rotated:
  a new secret for the same entry, the old one refused at once.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
  import TokenReveal from "../TokenReveal.svelte";
  import Icon from "../ui/Icon.svelte";
  import Modal from "../ui/Modal.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  interface Access {
    write: boolean;
    journal: boolean;
    publish: boolean;
    delete: boolean;
    workspaces: string[] | null;
  }
  interface ServerAgent {
    id: string;
    name: string;
    kind: "token" | "oauth";
    access: Access;
    encryptedWorkspaces: string[];
    tokenHint?: string;
    createdAt: number;
    lastUsedAt: number | null;
    expiresAt: number;
    expired?: boolean;
  }
  /** What a token may do, as the create and edit dialogs set it. */
  interface Perms {
    write: boolean;
    journal: boolean;
    delete: boolean;
    publish: boolean;
  }

  let agents = $state<ServerAgent[] | null>(null);
  let workspaces = $state<WorkspaceInfo[]>([]);
  let busy = $state(false);
  /** The dialog open, if any. */
  let dialog = $state<
    | { kind: "create" }
    | { kind: "edit"; agent: ServerAgent }
    | { kind: "rotate"; agent: ServerAgent }
    | { kind: "revoke"; agent: ServerAgent }
    | null
  >(null);
  let revealed = $state<{ title: string; token: string; url: string; summary: string } | null>(null);
  let problem = $state<string | null>(null);

  // The create dialog's fields.
  let name = $state("");
  let chosen = $state<string[]>([]);
  let days = $state(90);
  let perms = $state<Perms>({ write: false, journal: false, delete: false, publish: false });

  const named = (id: string) => workspaces.find((w) => w.id === id)?.name ?? "a workspace";
  const isEncrypted = (id: string) => workspaces.some((w) => w.id === id && w.encrypted);

  async function load() {
    try {
      agents = await client.api<ServerAgent[]>("GET", "api/v1/agent-tokens");
    } catch (e) {
      agents = [];
      onerror(e);
    }
  }

  onMount(() => {
    void client
      .listWorkspaces()
      // Not guest workspaces (a token reads whole workspaces). One made here a moment ago may
      // have no role yet: it is the person's, and the server checks membership anyway.
      .then((list) => (workspaces = list.filter((w) => w.role !== "guest")))
      .catch(() => {});
    void load();
  });

  function accessText(a: { write: boolean; journal: boolean; delete: boolean; publish: boolean }): string {
    if (!a.write) return "Read only";
    const more = [a.journal && "journal", a.delete && "trash", a.publish && "publish"].filter(Boolean);
    return more.length ? `Read and edit (+ ${more.join(", ")})` : "Read and edit";
  }

  function day(ms: number): string {
    return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  }

  function ago(ms: number): string {
    const minutes = Math.round((Date.now() - ms) / 60000);
    if (minutes < 1) return "just now";
    if (minutes < 60) return `${minutes} min ago`;
    const hours = Math.round(minutes / 60);
    if (hours < 24) return `${hours} h ago`;
    return day(ms);
  }

  const spaces = (a: ServerAgent) => (a.access.workspaces ?? []).map(named).join(", ") || "Every workspace";

  /** The line under a token's name: access · workspace · last characters · expiry. */
  function summaryOf(a: ServerAgent): string {
    const parts = [accessText(a.access), spaces(a)];
    if (a.kind === "token") parts.push(a.tokenHint ? `••••${a.tokenHint}` : "••••");
    else parts.push("Signed in through a browser");
    parts.push(`${a.expired ? "Expired" : "Expires"} ${day(a.expiresAt)}`);
    return parts.join(" · ");
  }

  function openCreate() {
    problem = null;
    name = "";
    days = 90;
    perms = { write: false, journal: false, delete: false, publish: false };
    const current = workspaces.find((w) => w.current);
    chosen = current ? [current.id] : [];
    dialog = { kind: "create" };
  }

  async function create(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    problem = null;
    try {
      // This device makes the token, and its key for encrypted workspaces: the server gets only
      // its hash, its certificate and the wrapped keys.
      const keys = await client.e2ee({ type: "makeAgentToken", workspaces: chosen }, "agentTokenMade");
      const p = $state.snapshot(perms);
      const body = {
        ...JSON.parse(keys.body),
        name: name.trim(),
        days,
        write: p.write,
        journal: p.write && p.journal,
        delete: p.write && p.delete,
        publish: p.write && p.publish,
        workspaces: chosen,
      };
      const r = await client.api<{ id: string; mcpUrl: string; expiresAt: number }>("POST", "api/v1/agent-tokens", body);
      const where = chosen.map(named).join(", ");
      revealed = {
        title: "Token created",
        token: keys.token,
        url: r.mcpUrl,
        summary: [name.trim(), where, accessText(p), `Expires ${day(r.expiresAt)}`].join(" · "),
      };
      dialog = null;
      await load();
    } catch (e) {
      problem = e instanceof Error ? e.message : ((e as { message?: string }).message ?? String(e));
    } finally {
      busy = false;
    }
  }

  function openEdit(a: ServerAgent) {
    problem = null;
    perms = { write: a.access.write, journal: a.access.journal, delete: a.access.delete, publish: a.access.publish };
    dialog = { kind: "edit", agent: a };
  }

  async function save(a: ServerAgent, event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    problem = null;
    const p = $state.snapshot(perms);
    const access = { write: p.write, journal: p.write && p.journal, delete: p.write && p.delete, publish: p.write && p.publish };
    try {
      const saved = await client.api<Access>("PATCH", `api/v1/agent-tokens/${a.id}`, access);
      agents = (agents ?? []).map((x) => (x.id === a.id ? { ...x, access: saved } : x));
      dialog = null;
    } catch (e) {
      problem = (e as { message?: string }).message ?? String(e);
    } finally {
      busy = false;
    }
  }

  async function rotate(a: ServerAgent) {
    busy = true;
    problem = null;
    try {
      // New key pairs, certificate and wraps for the encrypted workspaces the old one held keys
      // of; for the others, a new secret only.
      const keys = await client.e2ee({ type: "makeAgentToken", workspaces: a.encryptedWorkspaces }, "agentTokenMade");
      const r = await client.api<{ id: string; mcpUrl: string; expiresAt: number }>(
        "POST",
        `api/v1/agent-tokens/${a.id}/rotate`,
        JSON.parse(keys.body),
      );
      revealed = {
        title: `New token for ${a.name || "this agent"}`,
        token: keys.token,
        url: r.mcpUrl,
        summary: [a.name, spaces(a), accessText(a.access), `Expires ${day(r.expiresAt)}`].join(" · "),
      };
      dialog = null;
      await load();
    } catch (e) {
      problem = (e as { message?: string }).message ?? String(e);
    } finally {
      busy = false;
    }
  }

  async function revoke(a: ServerAgent) {
    busy = true;
    try {
      await client.api("DELETE", `api/v1/agent-tokens/${a.id}`);
      dialog = null;
      await load();
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet permissions(encrypted: boolean)}
  <fieldset class="token-perms">
    <legend class="set-label">What it may do</legend>
    <label class="choice"
      ><input type="radio" name="token-access" checked={!perms.write} onchange={() => (perms.write = false)} /> Read only</label
    >
    <label class="choice"
      ><input type="radio" name="token-access" checked={perms.write} onchange={() => (perms.write = true)} /> Read and edit, up to your own
      role</label
    >
    {#if perms.write}
      <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={perms.journal} /> Edit journal entries</label>
      <label class="choice choice-nested"
        ><input class="checkbox" type="checkbox" bind:checked={perms.delete} /> Move pages to the trash (you can restore them)</label
      >
      <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={perms.publish} /> Publish pages to the web</label>
      {#if perms.publish && encrypted}
        <p class="hint choice-nested">
          Publishing a page of an end-to-end encrypted workspace puts a readable copy of that page on your server: that's what publishing
          means.
        </p>
      {/if}
    {/if}
  </fieldset>
{/snippet}

<div class="set-group" data-testid="agent-tokens">
  <div class="set-title tokens-head">
    <h3>Tokens</h3>
    <button class="btn primary small" onclick={openCreate} data-testid="create-token"><Icon name="plus" size={14} />Create token</button>
  </div>
  <p class="set-desc">
    For an agent that can't sign in with a browser, such as a bot on a server: it sends the token to your server's
    <code>/mcp</code>. For an end-to-end encrypted workspace, the token carries the workspace's key. Your server opens the workspace only
    while the agent uses it, and keeps no readable copy.
  </p>

  {#if agents && agents.length}
    <ul class="token-list" aria-label="Agents through your server">
      {#each agents as a (a.id)}
        <li class="token-card" data-testid="server-agent">
          <div class="token-top">
            <Icon name={a.encryptedWorkspaces.length ? "lock-keyhole" : "bot"} size={16} class="token-icon" />
            <span class="token-name">{a.name || "An agent"}</span>
            {#if a.expired}
              <span class="badge token-badge expired">Expired</span>
            {:else}
              <span class="badge token-badge active">Active</span>
            {/if}
          </div>
          <p class="token-summary" data-testid="token-line">{summaryOf(a)}</p>
          <p class="token-meta">
            Created {day(a.createdAt)} · {a.lastUsedAt ? `Last used ${ago(a.lastUsedAt)}` : "Never used"}
          </p>
          <div class="token-actions">
            {#if !a.expired}
              <button class="btn small ghost" onclick={() => openEdit(a)}><Icon name="sliders-horizontal" size={14} />Edit permissions</button>
              {#if a.kind === "token"}
                <button class="btn small ghost" onclick={() => ((problem = null), (dialog = { kind: "rotate", agent: a }))}
                  ><Icon name="refresh-cw" size={14} />Rotate</button
                >
              {/if}
            {/if}
            <button class="btn small ghost danger" onclick={() => (dialog = { kind: "revoke", agent: a })}
              >{a.expired ? "Remove" : a.kind === "token" ? "Revoke" : "Disconnect"}</button
            >
          </div>
        </li>
      {/each}
    </ul>
  {:else if agents}
    <p class="hint">No tokens yet.</p>
  {/if}
</div>

{#if dialog?.kind === "create"}
  <Modal title="Create token" onclose={() => (dialog = null)}>
    <form class="token-form" onsubmit={create}>
      <div class="modal-body">
        <div class="field">
          <label for="token-name">Name</label>
          <input id="token-name" class="input" data-autofocus bind:value={name} maxlength="100" required placeholder="Research assistant" />
        </div>
        <fieldset class="token-spaces">
          <legend class="set-label">Workspaces it may use</legend>
          {#each workspaces as w (w.id)}
            <label class="choice"
              ><input class="checkbox" type="checkbox" value={w.id} bind:group={chosen} />
              <span class="choice-text">{w.name}</span>{#if w.encrypted}<span class="badge muted">Encrypted</span>{/if}</label
            >
          {/each}
        </fieldset>
        {@render permissions(chosen.some(isEncrypted))}
        <div class="field">
          <label for="token-days">Expires after (days)</label>
          <input id="token-days" class="input token-days" type="number" min="1" max="365" bind:value={days} required />
        </div>
        {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
      </div>
      <div class="modal-foot">
        <button class="btn ghost" type="button" onclick={() => (dialog = null)}>Cancel</button>
        <button class="btn primary" type="submit" disabled={busy || !name.trim() || !chosen.length || !(days >= 1)}>Create token</button>
      </div>
    </form>
  </Modal>
{:else if dialog?.kind === "edit"}
  {@const a = dialog.agent}
  <Modal title="Edit permissions" onclose={() => (dialog = null)}>
    <form class="token-form" onsubmit={(e) => save(a, e)}>
      <div class="modal-body">
        <p class="set-desc token-edit-who"><strong>{a.name || "An agent"}</strong> · {spaces(a)}</p>
        {@render permissions(a.encryptedWorkspaces.length > 0)}
        <p class="hint">It takes effect on the agent's next call. To change its workspaces or expiry, create a new token.</p>
        {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
      </div>
      <div class="modal-foot">
        <button class="btn ghost" type="button" onclick={() => (dialog = null)}>Cancel</button>
        <button class="btn primary" type="submit" disabled={busy}>Save</button>
      </div>
    </form>
  </Modal>
{:else if dialog?.kind === "rotate"}
  {@const a = dialog.agent}
  <Modal title={`Rotate the token for ${a.name || "this agent"}?`} size="sm" onclose={() => (dialog = null)}>
    <div class="modal-body">
      <p class="set-desc">
        A new token replaces this one, with the same name and permissions. The old one stops working at once{a.encryptedWorkspaces.length
          ? ", and the workspace keys it could open are replaced"
          : ""}, so give the agent the new one.
      </p>
      {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
    </div>
    <div class="modal-foot">
      <button class="btn ghost" onclick={() => (dialog = null)}>Cancel</button>
      <button class="btn primary" disabled={busy} onclick={() => rotate(a)}>Rotate token</button>
    </div>
  </Modal>
{:else if dialog?.kind === "revoke"}
  {@const a = dialog.agent}
  <Modal title={a.expired ? `Remove ${a.name || "this agent"}?` : `Revoke ${a.name || "this agent"}?`} size="sm" onclose={() => (dialog = null)}>
    <div class="modal-body">
      <p class="set-desc">
        {#if a.expired}
          It has run out already; this takes it off the list.
        {:else}
          It stops working at once{a.encryptedWorkspaces.length ? ", and the workspace keys it could open are replaced" : ""}.
        {/if}
      </p>
    </div>
    <div class="modal-foot">
      <button class="btn ghost" onclick={() => (dialog = null)}>Cancel</button>
      <button class="btn danger" disabled={busy} onclick={() => revoke(a)}>{a.expired ? "Remove" : "Revoke"}</button>
    </div>
  </Modal>
{/if}

{#if revealed}
  <TokenReveal title={revealed.title} token={revealed.token} url={revealed.url} summary={revealed.summary} onclose={() => (revealed = null)} />
{/if}

<style>
  .tokens-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    /* The button is taller than the title's line: keep the rule where other sections have it. */
    padding-bottom: var(--space-2);
  }

  .tokens-head h3 {
    margin: 0;
    font: inherit;
    min-width: 0;
  }

  .tokens-head > .btn {
    flex: none;
  }

  .token-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin: var(--space-3) 0 0;
    padding: 0;
    list-style: none;
  }

  .token-card {
    padding: var(--space-3) var(--space-3) var(--space-2);
    border-radius: var(--radius-md, 8px);
    box-shadow: inset 0 0 0 1px var(--border);
    min-width: 0;
  }

  .token-top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }

  .token-top :global(.token-icon) {
    flex: none;
    color: var(--text-3);
  }

  .token-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: var(--weight-semibold);
    color: var(--text);
  }

  .token-badge {
    flex: none;
  }

  .token-badge.active {
    color: var(--success);
    background: color-mix(in srgb, var(--success) 14%, transparent);
  }

  .token-badge.expired {
    color: var(--text-2);
    background: var(--bg-subtle);
  }

  .token-summary,
  .token-meta {
    margin: var(--space-1) 0 0;
    font-size: var(--text-sm);
    line-height: var(--leading-ui);
    overflow-wrap: anywhere;
  }

  .token-summary {
    color: var(--text);
  }

  .token-meta {
    color: var(--text-2);
  }

  .token-actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin-top: var(--space-2);
    margin-left: calc(-1 * var(--space-2));
  }

  .token-actions .danger {
    color: var(--danger);
  }

  .token-form {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
  }

  .token-form .modal-body {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .token-form .field {
    margin: 0;
  }

  .token-spaces,
  .token-perms {
    display: flex;
    flex-direction: column;
    gap: var(--space-0);
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  .token-spaces legend,
  .token-perms legend {
    margin-bottom: var(--space-1);
    padding: 0;
  }

  .token-spaces .choice {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-width: 0;
  }

  .choice-text {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .token-days {
    max-width: 120px;
  }

  .token-edit-who {
    margin: 0;
    overflow-wrap: anywhere;
  }
</style>
