<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Share › Invite: who has this page. Everyone in the workspace, or only the people listed;
     adding someone (a member gets it at once, anyone else becomes a guest with a link); their
     roles; and taking it away. The server keeps all of it, so this needs a connection. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";

  let { client, page, title, workspace }: { client: CoreClient; page: PageId; title: string; workspace: string } = $props();

  interface Person {
    user: string;
    name: string;
    email: string;
    role: string;
    guest: boolean;
    you: boolean;
  }
  interface Access {
    tree: string | null;
    everyone: string | null;
    people: Person[];
    private: boolean;
    canShare: boolean;
    guestsAllowed: boolean;
  }
  interface Invited {
    email: string;
    link: string | null;
    sent: boolean;
    added: boolean;
  }

  const ROLES = [
    { value: "editor", label: "Can edit" },
    { value: "viewer", label: "Can view" },
  ];

  let access = $state<Access | null>(null);
  let problem = $state<string | null>(null);
  let emails = $state("");
  let role = $state("editor");
  let sent = $state<Invited[]>([]);
  let copied = $state<string | null>(null);

  const words = (e: unknown) => (reportError(e));

  async function load() {
    try {
      access = await client.api<Access>("GET", `ws/pages/${page}/access`);
      problem = null;
    } catch (e) {
      problem = words(e);
    }
  }

  async function invite(e: Event) {
    e.preventDefault();
    const list = emails
      .split(/[\s,;]+/)
      .map((x) => x.trim())
      .filter(Boolean);
    if (list.length === 0) return;
    try {
      await encryptedMove("shared", "editor");
      sent = await client.api<Invited[]>("POST", "ws/invites", { emails: list, role, page });
      emails = "";
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  /**
   * In an end-to-end encrypted workspace, a workspace page goes into a tree of its own before it's
   * restricted or shared beyond the workspace, and this device makes that move (§5.3); the server
   * does it otherwise.
   */
  async function encryptedMove(to: "private" | "shared", how: "editor" | "viewer" | null) {
    if (access?.tree !== null) return;
    const flow = await import("../security/flow");
    if (await flow.openIsEncrypted(client)) await flow.movePage(client, page, to, how);
  }

  async function everyone(value: string) {
    try {
      if (value === "none") await encryptedMove("private", null);
      access = await client.api<Access>("PATCH", `ws/pages/${page}/access`, { everyone: value === "none" ? null : value });
    } catch (err) {
      problem = words(err);
    }
  }

  async function setRole(p: Person, r: string) {
    try {
      access = await client.api<Access>("PATCH", `ws/pages/${page}/access/${p.user}`, { role: r });
    } catch (err) {
      problem = words(err);
    }
  }

  async function remove(p: Person) {
    try {
      await client.api("DELETE", `ws/pages/${page}/access/${p.user}`);
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = text;
      setTimeout(() => (copied = null), 2000);
    } catch {
      // The field is selectable instead.
    }
  }

  onMount(() => {
    void load();
  });
</script>

<div class="share page-invite">
  {#if problem}<p class="share-problem" role="status"><Icon name="info" size={14} />{problem}</p>{/if}
  {#if access}
    {#if access.canShare}
      <form class="share-invite" onsubmit={invite}>
        <input class="input" aria-label="Email addresses to share with" placeholder="sam@example.com" bind:value={emails} />
        <Select value={role} options={ROLES} onchange={(r) => (role = r)} label="Their access" boxed />
        <button class="btn primary small" type="submit" disabled={!emails.trim()}>Invite</button>
      </form>
      {#if !access.guestsAllowed}
        <p class="share-note">This workspace doesn't allow guests: only its members can be added.</p>
      {/if}
      {#each sent.filter((s) => s.link && !s.sent) as s (s.email)}
        <div class="share-link">
          <input class="input share-url" readonly value={s.link} aria-label="Link for {s.email}" onfocus={(e) => e.currentTarget.select()} />
          <button class="btn small" onclick={() => copy(s.link!)}>{copied === s.link ? "Copied" : "Copy"}</button>
        </div>
        <p class="share-note">Send {s.email} this link. It works once, for that address, for 7 days.</p>
      {/each}
    {/if}

    <div class="share-row">
      <span class="share-globe" class:on={access.everyone !== null} aria-hidden="true"><Icon name="users" size={18} /></span>
      <div class="share-row-text">
        <span class="share-label">Everyone in {workspace}</span>
        <span class="share-desc">{access.everyone === null ? "Only the people listed below have it." : "Every member has it."}</span>
      </div>
      {#if access.canShare}
        <Select
          value={access.everyone ?? "none"}
          options={[
            { value: "editor", label: "Can edit" },
            { value: "viewer", label: "Can view" },
            { value: "none", label: "No access" },
          ]}
          onchange={everyone}
          label="Everyone in {workspace}"
        />
      {/if}
    </div>

    {#each access.people as p (p.user)}
      <div class="share-row share-person">
        <span class="member-avatar" aria-hidden="true">{(p.name[0] ?? "?").toUpperCase()}</span>
        <div class="share-row-text">
          <span class="share-label">{p.name}{p.you ? " (you)" : ""}{p.guest ? " · Guest" : ""}</span>
          <span class="share-desc">{p.email}</span>
        </div>
        {#if access.canShare && !p.you}
          <Select value={p.role} options={ROLES} onchange={(r) => setRole(p, r)} label="Access of {p.name}" />
          <button class="icon-btn" aria-label="Remove {p.name}" title="Remove" onclick={() => remove(p)}><Icon name="user-x" size={16} /></button>
        {:else}
          <span class="share-desc">{ROLES.find((r) => r.value === p.role)?.label}</span>
        {/if}
      </div>
    {/each}
    <p class="share-note">
      {#if access.private}
        Only you can see “{title || "Untitled"}”.
      {:else}
        Pages inside it go with it. Someone removed loses it on their devices the next time they connect.
      {/if}
    </p>
  {:else if !problem}
    <p class="share-note">Loading…</p>
  {/if}
</div>
