<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Members: who's in the workspace and their roles, inviting people by email or by
     link, pending invitations, and the owners' settings. Everything here is the server's: it
     needs a connection. -->
<script lang="ts">
  import { onMount } from "svelte";

  import { CoreError, type CoreClient } from "../../core/client";
  import type { AccountStatus } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";

  let { client, account, name }: { client: CoreClient; account: AccountStatus; name: string } = $props();

  interface Member {
    user: string;
    name: string;
    email: string;
    role: string;
    addedAt: number;
    you: boolean;
  }
  interface Invite {
    id: string;
    email: string;
    role: string;
    page: string | null;
    expiresAt: number;
  }
  interface AgentMember {
    id: string;
    name: string;
    user: string;
    write: boolean;
    private: boolean;
  }
  interface View {
    members: Member[];
    agentDevices?: AgentMember[];
    /** Agent tokens that can read this encrypted workspace through the server, and whose. */
    agentTokens?: { id: string; name: string; user: string; write: boolean }[];
    invites: Invite[];
    editorsCanInvite: boolean;
    allowGuests: boolean;
    inviteLink: string | null;
    inviteLinkDomains: string;
    role: string;
    canEmail: boolean;
    invitesCreateAccounts: boolean;
  }
  interface Invited {
    email: string;
    link: string | null;
    sent: boolean;
    added: boolean;
  }

  const ROLES = [
    { value: "owner", label: "Owner" },
    { value: "editor", label: "Editor" },
    { value: "viewer", label: "Viewer" },
  ];

  let view = $state<View | null>(null);
  let problem = $state<string | null>(null);
  let emails = $state("");
  let role = $state("editor");
  let sentTo = $state<Invited[]>([]);
  let link = $state<string | null>(null);
  let linkRole = $state("off");
  let domains = $state("");
  let confirmRemove = $state<string | null>(null);
  let copied = $state<string | null>(null);

  const signedIn = $derived(account.phase !== "signedOut" && !!account.server);
  const owner = $derived(view?.role === "owner");
  const mayInvite = $derived(owner || (view?.role === "editor" && view.editorsCanInvite));

  const words = (e: unknown) => (e instanceof CoreError ? e.message : String(e));

  async function load() {
    try {
      view = await client.api<View>("GET", "ws/members");
      linkRole = view.inviteLink ?? "off";
      domains = view.inviteLinkDomains;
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
      sentTo = await client.api<Invited[]>("POST", "ws/invites", { emails: list, role });
      emails = "";
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function setRole(m: Member, r: string) {
    try {
      await client.api("PATCH", `ws/members/${m.user}`, { role: r });
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function remove(m: Member) {
    try {
      await client.api("DELETE", `ws/members/${m.user}`);
      confirmRemove = null;
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function renew(i: Invite) {
    try {
      const made = await client.api<Invited>("POST", `ws/invites/${i.id}/renew`);
      sentTo = [made];
    } catch (err) {
      problem = words(err);
    }
  }

  async function revoke(i: Invite) {
    try {
      await client.api("DELETE", `ws/invites/${i.id}`);
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function setting(change: { editorsCanInvite?: boolean; allowGuests?: boolean }) {
    try {
      await client.api("PATCH", "ws/settings", change);
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function setLink(r: string) {
    linkRole = r;
    try {
      const made = await client.api<{ link: string | null }>("POST", "ws/invite-link", { role: r === "off" ? null : r, domains });
      link = made.link;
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
    if (signedIn) void load();
  });
</script>

{#if !signedIn}
  <div class="empty settings-empty">
    <Icon name="users" size={28} />
    <span>Sign in to a Drusite server to share {name} with other people.</span>
  </div>
{:else if !view}
  {#if problem}
    <p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>
  {:else}
    <p class="muted">Loading…</p>
  {/if}
{:else}
  {#if problem}<p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>{/if}

  {#if mayInvite}
    <form class="set-group invite-form" onsubmit={invite}>
      <h3 class="set-title">Invite people</h3>
      <p class="set-desc">
        Everyone in {name} sees every page in its Workspace section. Pages in Private, and pages shared only with some
        people, stay with them.
      </p>
      <div class="invite-row">
        <input class="input" aria-label="Email addresses" placeholder="sam@example.com, kai@example.com" bind:value={emails} />
        <Select value={role} options={owner ? ROLES : ROLES.slice(1)} onchange={(r) => (role = r)} label="Role" boxed />
        <button class="btn primary" type="submit" disabled={!emails.trim()}>Invite</button>
      </div>
      {#if sentTo.length > 0}
        <ul class="invite-results">
          {#each sentTo as s (s.email)}
            <li>
              <strong>{s.email}</strong>:
              {#if s.added}already a member{:else if s.sent}invitation sent{:else}send them this link (it works once, for 7 days){/if}
              {#if s.link && !s.sent}
                <span class="invite-link">
                  <input class="input mono" readonly value={s.link} aria-label="Invitation link for {s.email}" onfocus={(e) => e.currentTarget.select()} />
                  <button class="btn small" type="button" onclick={() => copy(s.link!)}>{copied === s.link ? "Copied" : "Copy"}</button>
                </span>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </form>
  {/if}

  <div class="set-group">
    <h3 class="set-title">Members</h3>
    {#each view.members as m (m.user)}
      <div class="set-row member-row">
        <span class="member-avatar" aria-hidden="true">{(m.name[0] ?? "?").toUpperCase()}</span>
        <div class="set-row-text">
          <span class="set-label">{m.name}{m.you ? " (you)" : ""}</span>
          <span class="set-desc">{m.email} · joined {new Date(m.addedAt).toLocaleDateString()}</span>
        </div>
        {#if owner && !m.you}
          <Select value={m.role} options={ROLES} onchange={(r) => setRole(m, r)} label="Role of {m.name}" />
          {#if confirmRemove === m.user}
            <span class="inline-confirm">
              <button class="btn small ghost" onclick={() => (confirmRemove = null)}>Cancel</button>
              <button class="btn small danger solid" onclick={() => remove(m)}>Remove</button>
            </span>
          {:else}
            <button class="icon-btn" aria-label="Remove {m.name}" title="Remove" onclick={() => (confirmRemove = m.user)}>
              <Icon name="user-x" size={16} />
            </button>
          {/if}
        {:else}
          <span class="member-role">{ROLES.find((r) => r.value === m.role)?.label}</span>
        {/if}
      </div>
    {/each}
    {#each view.agentDevices ?? [] as a (a.id)}
      <div class="set-row member-row" data-testid="agent-member">
        <span class="member-avatar" aria-hidden="true"><Icon name="bot" size={14} /></span>
        <div class="set-row-text">
          <span class="set-label">{a.name}</span>
          <span class="set-desc">
            {view.members.find((m) => m.user === a.user)?.name ?? "A member"}'s agent device · {a.write ? "can edit" : "reads only"}{a.private
              ? " · also their private pages"
              : ""}
          </span>
        </div>
        <span class="member-role">Agent device</span>
      </div>
    {/each}
    {#each view.agentTokens ?? [] as t (t.id)}
      <div class="set-row member-row" data-testid="agent-token-member">
        <span class="member-avatar" aria-hidden="true"><Icon name="bot" size={14} /></span>
        <div class="set-row-text">
          <span class="set-label">{t.name}</span>
          <span class="set-desc">
            {view.members.find((m) => m.user === t.user)?.name ?? "A member"}'s agent token · {t.write ? "can edit" : "reads only"} · through
            the server, which opens this workspace only while the agent uses it
          </span>
        </div>
        <span class="member-role">Agent token</span>
      </div>
    {/each}
    {#if confirmRemove}
      <p class="set-desc">Their devices delete their copy the next time they connect. A device that stays offline keeps what it already had.</p>
    {/if}
  </div>
  {#await import("../security/SafetyCodes.svelte") then { default: SafetyCodes }}
    <SafetyCodes {client} members={view.members} />
  {/await}

  {#if view.invites.length > 0}
    <div class="set-group">
      <h3 class="set-title">Waiting to join</h3>
      {#each view.invites as i (i.id)}
        <div class="set-row">
          <div class="set-row-text">
            <span class="set-label">{i.email}</span>
            <span class="set-desc">
              {ROLES.find((r) => r.value === i.role)?.label}{i.page ? " of one page" : ""} · until {new Date(i.expiresAt).toLocaleDateString()}
            </span>
          </div>
          <button class="btn small ghost" onclick={() => renew(i)}><Icon name="refresh-cw" size={14} />New link</button>
          <button class="btn small ghost danger" onclick={() => revoke(i)}>Revoke</button>
        </div>
      {/each}
    </div>
  {/if}

  {#if owner}
    <div class="set-group">
      <h3 class="set-title">Invite link</h3>
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="invite-link-role">Anyone with the link can join</label>
          <span class="set-desc">Off unless you turn it on. Choosing again makes a new link; the old one stops working.</span>
        </div>
        <Select
          id="invite-link-role"
          value={linkRole}
          options={[
            { value: "off", label: "Off" },
            { value: "editor", label: "As editors" },
            { value: "viewer", label: "As viewers" },
          ]}
          onchange={setLink}
        />
      </div>
      {#if linkRole !== "off"}
        <div class="set-row">
          <div class="set-row-text">
            <label class="set-label" for="invite-domains">Only these email domains</label>
            <span class="set-desc">Empty for any address. Applies when you next choose a role.</span>
          </div>
          <input id="invite-domains" class="input" placeholder="example.com" bind:value={domains} />
        </div>
        {#if link}
          <span class="invite-link">
            <input class="input mono" readonly value={link} aria-label="Invite link" onfocus={(e) => e.currentTarget.select()} />
            <button class="btn small" onclick={() => copy(link!)}>{copied === link ? "Copied" : "Copy"}</button>
          </span>
        {:else}
          <p class="set-desc">The link is shown once, when it's made. Choose the role again for a new one.</p>
        {/if}
      {/if}
    </div>

    <div class="set-group">
      <h3 class="set-title">Who may share</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Editors can invite people</span>
          <span class="set-desc">Otherwise only owners can.</span>
        </div>
        <Switch checked={view.editorsCanInvite} label="Editors can invite people" onchange={(on) => setting({ editorsCanInvite: on })} />
      </div>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Allow guests</span>
          <span class="set-desc">People outside {name} can be given single pages.</span>
        </div>
        <Switch checked={view.allowGuests} label="Allow guests" onchange={(on) => setting({ allowGuests: on })} />
      </div>
    </div>
  {/if}
{/if}
