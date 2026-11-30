<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Agents → Tokens: agents that reach your notes through your server's own /mcp, by a
  token made here (for one that can't sign in with a browser, such as a bot on a server) or by
  signing in. For an end-to-end encrypted workspace, this device makes the token carry the
  workspace's key (docs/security/e2ee.md §6.9): the server opens it only while the agent uses it,
  and keeps no readable copy. What each one may do can be changed here at any time, without a new
  token.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { WorkspaceInfo } from "../../core/types";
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
    createdAt: number;
    lastUsedAt: number | null;
    expiresAt: number;
  }

  let agents = $state<ServerAgent[]>([]);
  let workspaces = $state<WorkspaceInfo[]>([]);
  let making = $state(false);
  let busy = $state(false);
  let name = $state("");
  let chosen = $state<string[]>([]);
  let write = $state(false);
  let journal = $state(false);
  let del = $state(false);
  let publish = $state(false);
  let days = $state(90);
  let made = $state<{ token: string; url: string; name: string } | null>(null);
  let copied = $state(false);
  /** A change waiting on the person's yes in a dialog of the app's own (the phone apps' web views
   *  don't all show the browser's `confirm()`). */
  let asking = $state<{ kind: "publish"; agent: ServerAgent; next: Partial<Access> } | { kind: "revoke"; agent: ServerAgent } | null>(
    null,
  );

  const named = (id: string) => workspaces.find((w) => w.id === id)?.name ?? "a workspace";
  const isEncrypted = (id: string) => workspaces.some((w) => w.id === id && w.encrypted);
  const anyEncrypted = $derived(chosen.some(isEncrypted));

  async function load() {
    try {
      agents = await client.api<ServerAgent[]>("GET", "api/v1/agent-tokens");
    } catch (e) {
      onerror(e);
    }
  }

  onMount(() => {
    void client
      .listWorkspaces()
      .then((list) => {
        workspaces = list.filter((w) => w.role);
        const current = workspaces.find((w) => w.current);
        if (current) chosen = [current.id];
      })
      .catch(() => {});
    void load();
  });

  async function make(event: SubmitEvent) {
    event.preventDefault();
    busy = true;
    try {
      // This device makes the token, and its key for encrypted workspaces: the server gets only
      // its hash, its certificate and the wrapped keys.
      const keys = await client.e2ee({ type: "makeAgentToken", workspaces: chosen }, "agentTokenMade");
      const body = {
        ...JSON.parse(keys.body),
        name: name.trim(),
        days,
        write,
        journal: write && journal,
        delete: write && del,
        publish: write && publish,
        workspaces: chosen,
      };
      const r = await client.api<{ id: string; mcpUrl: string; expiresAt: number }>("POST", "api/v1/agent-tokens", body);
      made = { token: keys.token, url: r.mcpUrl, name: name.trim() };
      copied = false;
      making = false;
      await load();
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  async function change(a: ServerAgent, next: Partial<Access>, sure = false) {
    const access = { ...a.access, ...next };
    if (!access.write) Object.assign(access, { journal: false, delete: false, publish: false });
    if (next.publish && a.encryptedWorkspaces.length && !sure) {
      asking = { kind: "publish", agent: a, next };
      return;
    }
    asking = null;
    try {
      const saved = await client.api<Access>("PATCH", `api/v1/agent-tokens/${a.id}`, access);
      agents = agents.map((x) => (x.id === a.id ? { ...x, access: saved } : x));
    } catch (e) {
      onerror(e);
    }
  }

  async function revoke(a: ServerAgent) {
    asking = null;
    try {
      await client.api("DELETE", `api/v1/agent-tokens/${a.id}`);
      await load();
    } catch (e) {
      onerror(e);
    }
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = true;
    } catch (e) {
      onerror(e);
    }
  }

  function command(m: { token: string; url: string; name: string }): string {
    const id = m.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "drusite";
    return `claude mcp add --transport http drusite-${id} ${m.url} --header "Authorization: Bearer ${m.token}"`;
  }

  function when(ms: number): string {
    return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
  }
</script>

<div class="set-group" data-testid="agent-tokens">
  <h3 class="set-title">Tokens</h3>
  <p class="set-desc">
    For an agent that can't sign in with a browser, such as a bot on a server: it sends the token to your server's
    <code>/mcp</code>. For an end-to-end encrypted workspace, this device puts the workspace's key in the token. Your server opens
    the workspace only while the agent uses it, and keeps no readable copy. Whoever holds the token, or runs your server while
    the agent uses it, could read that workspace.
  </p>

  {#each agents as a (a.id)}
    <div class="set-row agent-row" data-testid="server-agent">
      <Icon name="bot" class="list-row-icon" />
      <div class="set-row-text">
        <span class="set-label">{a.name || "An agent"}</span>
        <span class="set-desc">
          {a.kind === "token" ? "Token" : "Signed in"} · {(a.access.workspaces ?? []).map(named).join(", ") || "every workspace"}{a
            .encryptedWorkspaces.length
            ? ` · holds the key of ${a.encryptedWorkspaces.map(named).join(", ")}`
            : ""} · {a.lastUsedAt ? `last used ${when(a.lastUsedAt)}` : "not used yet"} · until {when(a.expiresAt)}
        </span>
        <div class="choices">
          <label class="choice"><input type="radio" checked={!a.access.write} onchange={() => change(a, { write: false })} /> Read only</label>
          <label class="choice"><input type="radio" checked={a.access.write} onchange={() => change(a, { write: true })} /> Read and edit</label>
          {#if a.access.write}
            <label class="choice choice-nested"
              ><input class="checkbox" type="checkbox" checked={a.access.journal} onchange={(e) => change(a, { journal: e.currentTarget.checked })} /> Edit
              journal entries</label
            >
            <label class="choice choice-nested"
              ><input class="checkbox" type="checkbox" checked={a.access.delete} onchange={(e) => change(a, { delete: e.currentTarget.checked })} /> Move
              pages to the trash</label
            >
            <label class="choice choice-nested"
              ><input class="checkbox" type="checkbox" checked={a.access.publish} onchange={(e) => change(a, { publish: e.currentTarget.checked })} /> Publish
              pages to the web</label
            >
          {/if}
        </div>
      </div>
      <button class="btn small danger" onclick={() => (asking = { kind: "revoke", agent: a })}>Disconnect</button>
    </div>
  {/each}

  {#if made}
    <div class="form-card agent-made" data-testid="agent-token-made">
      <p class="set-label">Give {made.name} this address and token. The token is shown only now.</p>
      <pre class="agent-command"><code>{command(made)}</code></pre>
      <div class="button-row form-actions">
        <button class="btn ghost" onclick={() => (made = null)}>Done</button>
        <button class="btn primary" onclick={() => made && copy(command(made))}>
          <Icon name={copied ? "check" : "copy"} size={15} />{copied ? "Copied" : "Copy"}
        </button>
      </div>
    </div>
  {:else if making}
    <form class="form-card agent-form" onsubmit={make}>
      <div class="field">
        <label for="token-name">The agent's name</label>
        <input id="token-name" class="input" bind:value={name} maxlength="100" required placeholder="Research assistant" />
      </div>
      <div class="choices" role="group" aria-label="Workspaces it may use">
        {#each workspaces as w (w.id)}
          <label class="choice"
            ><input class="checkbox" type="checkbox" value={w.id} bind:group={chosen} /> {w.name}{w.encrypted ? " (end-to-end encrypted)" : ""}</label
          >
        {/each}
      </div>
      <div class="choices" role="radiogroup" aria-label="What it may do">
        <label class="choice"><input type="radio" name="token-access" checked={!write} onchange={() => (write = false)} /> Read only</label>
        <label class="choice"><input type="radio" name="token-access" checked={write} onchange={() => (write = true)} /> Read and edit, up to your own role</label>
        {#if write}
          <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={journal} /> Edit journal entries too</label>
          <label class="choice choice-nested"
            ><input class="checkbox" type="checkbox" bind:checked={del} /> Move pages to the trash (you can restore them, or undo it)</label
          >
          <label class="choice choice-nested"><input class="checkbox" type="checkbox" bind:checked={publish} /> Publish pages to the web</label>
          {#if publish && anyEncrypted}
            <p class="hint">
              Publishing a page of an end-to-end encrypted workspace puts a readable copy of that page on your server: that's what
              publishing means.
            </p>
          {/if}
        {/if}
      </div>
      <div class="field">
        <label for="token-days">Lasts this many days</label>
        <input id="token-days" class="input" type="number" min="1" max="365" bind:value={days} required />
      </div>
      <div class="button-row form-actions">
        <button class="btn ghost" type="button" onclick={() => (making = false)}>Cancel</button>
        <button class="btn primary" type="submit" disabled={busy || !name.trim() || !chosen.length}>Make a token</button>
      </div>
    </form>
  {:else}
    <button class="btn" onclick={() => ((making = true), (made = null))}>Make a token</button>
  {/if}
</div>

{#if asking}
  {@const q = asking}
  <Modal
    title={q.kind === "revoke" ? `Disconnect ${q.agent.name || "this agent"}?` : "Let it publish pages?"}
    size="sm"
    onclose={() => {
      asking = null;
      void load();
    }}
  >
    <div class="modal-body">
      <p class="set-desc">
        {#if q.kind === "revoke"}
          It stops working at once{q.agent.encryptedWorkspaces.length ? ", and the keys it could open are replaced" : ""}.
        {:else}
          Publishing a page of an end-to-end encrypted workspace puts a readable copy of that page on your server, as publishing it
          from the app does.
        {/if}
      </p>
      <div class="button-row form-actions">
        <button
          class="btn ghost"
          onclick={() => {
            asking = null;
            void load();
          }}>Cancel</button
        >
        {#if q.kind === "revoke"}
          <button class="btn danger" onclick={() => revoke(q.agent)}>Disconnect</button>
        {:else}
          <button class="btn primary" onclick={() => change(q.agent, q.next, true)}>Allow</button>
        {/if}
      </div>
    </div>
  </Modal>
{/if}

<style>
  .agent-command {
    user-select: all;
    word-break: break-all;
    white-space: pre-wrap;
  }
</style>
