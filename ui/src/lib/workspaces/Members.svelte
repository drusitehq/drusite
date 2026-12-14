<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Members: who's in the workspace and their roles, inviting people by email or by
     link, pending invitations, and the owners' settings. Everything here is the server's: it
     needs a connection. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { formatDate } from "../../core/time";
  import type { AccountStatus } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { t } from "../i18n/i18n";

  let { client, account, name }: { client: CoreClient; account: AccountStatus; name: string } = $props();

  interface Member {
    user: string;
    name: string;
    email: string;
    role: string;
    addedAt: number;
    you: boolean;
    /** Their role given directly (an invitation, a link, an owner's choice), if any. */
    direct: string | null;
    /** The groups at the sign-in provider that give them a role here, highest first. */
    groups: { providerName: string; group: string; role: string }[];
  }
  interface Invite {
    id: string;
    email: string;
    role: string;
    page: string | null;
    expiresAt: number;
  }
  interface View {
    members: Member[];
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
    { value: "owner", label: t("Owner") },
    { value: "editor", label: t("Editor") },
    { value: "viewer", label: t("Viewer") },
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

  const words = (e: unknown) => (reportError(e));

  const RANK: Record<string, number> = { owner: 3, editor: 2, viewer: 1 };
  /** The roles an owner may give: none below what a member's groups give them. */
  const rolesFor = (m: Member) => ROLES.filter((r) => (RANK[r.value] ?? 0) >= (RANK[m.groups[0]?.role ?? ""] ?? 0));

  async function keep(m: Member, on: boolean) {
    try {
      await client.api("PUT", `ws/members/${m.user}/keep`, { keep: on });
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function load() {
    try {
      const got = await client.api<View>("GET", "ws/members");
      // A server older than roles from groups sends neither: everyone is a direct member.
      got.members = got.members.map((m) => ({ ...m, direct: m.direct ?? null, groups: m.groups ?? [] }));
      view = got;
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
    <span>{t("Sign in to a Drusite server to share {name} with other people.", { name })}</span>
  </div>
{:else if !view}
  {#if problem}
    <p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>
  {:else}
    <p class="muted">{t("Loading…")}</p>
  {/if}
{:else}
  {#if problem}<p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>{/if}

  {#if mayInvite}
    <form class="set-group invite-form" onsubmit={invite}>
      <h3 class="set-title">{t("Invite people")}</h3>
      <p class="set-desc">
        {t("Everyone in {name} sees every page in its Workspace section. Pages in Private, and pages shared only with some people, stay with them.", { name })}
      </p>
      <div class="invite-row">
        <input class="input" aria-label={t("Email addresses")} placeholder="sam@example.com, kai@example.com" bind:value={emails} />
        <Select value={role} options={owner ? ROLES : ROLES.slice(1)} onchange={(r) => (role = r)} label={t("Role")} boxed />
        <button class="btn primary" type="submit" disabled={!emails.trim()}>{t("Invite")}</button>
      </div>
      {#if sentTo.length > 0}
        <ul class="invite-results">
          {#each sentTo as s (s.email)}
            <li>
              <strong>{s.email}</strong>:
              {#if s.added}{t("already a member")}{:else if s.sent}{t("invitation sent")}{:else}{t("send them this link (it works once, for 7 days)")}{/if}
              {#if s.link && !s.sent}
                <span class="invite-link">
                  <input class="input mono" readonly value={s.link} aria-label={t("Invitation link for {email}", { email: s.email })} onfocus={(e) => e.currentTarget.select()} />
                  <button class="btn small" type="button" onclick={() => copy(s.link!)}>{copied === s.link ? t("Copied") : t("Copy")}</button>
                </span>
              {/if}
            </li>
          {/each}
        </ul>
      {/if}
    </form>
  {/if}

  <div class="set-group">
    <h3 class="set-title">{t("Members")}</h3>
    {#each view.members as m (m.user)}
      <div class="set-row member-row">
        <span class="member-avatar" aria-hidden="true">{(m.name[0] ?? "?").toUpperCase()}</span>
        <div class="set-row-text">
          <span class="set-label">{m.you ? t("{name} (you)", { name: m.name }) : m.name}</span>
          <span class="set-desc">
            {m.email} · {t("joined {date}", { date: formatDate(m.addedAt) })}{#if m.groups.length > 0}{" · "}{t("through {groups}", { groups: m.groups.map((g) => g.group).join(", ") })}{/if}{#if m.groups.length > 0 && m.direct}{" · "}{t("kept if they leave")}{/if}
          </span>
        </div>
        {#if owner && !m.you}
          <Select value={m.role} options={rolesFor(m)} onchange={(r) => setRole(m, r)} label={t("Role of {name}", { name: m.name })} />
          {#if m.groups.length > 0}
            <!-- A member through a group leaves with the group; an owner can keep them anyway. -->
            <button
              class="icon-btn"
              class:on={!!m.direct}
              aria-pressed={!!m.direct}
              aria-label={m.direct ? t("Let their groups decide for {name}", { name: m.name }) : t("Keep {name} if they leave their groups", { name: m.name })}
              title={m.direct ? t("Let their groups decide") : t("Keep if they leave their groups")}
              onclick={() => keep(m, !m.direct)}
            >
              <Icon name="lock" size={16} />
            </button>
          {:else if confirmRemove === m.user}
            <span class="inline-confirm">
              <button class="btn small ghost" onclick={() => (confirmRemove = null)}>{t("Cancel")}</button>
              <button class="btn small danger solid" onclick={() => remove(m)}>{t("Remove")}</button>
            </span>
          {:else}
            <button class="icon-btn" aria-label={t("Remove {name}", { name: m.name })} title={t("Remove")} onclick={() => (confirmRemove = m.user)}>
              <Icon name="user-x" size={16} />
            </button>
          {/if}
        {:else}
          <span class="member-role">{ROLES.find((r) => r.value === m.role)?.label}</span>
        {/if}
      </div>
    {/each}
    {#each view.agentTokens ?? [] as token (token.id)}
      {@const whose = view.members.find((m) => m.user === token.user)?.name}
      <div class="set-row member-row" data-testid="agent-token-member">
        <span class="member-avatar" aria-hidden="true"><Icon name="bot" size={14} /></span>
        <div class="set-row-text">
          <span class="set-label">{token.name}</span>
          <span class="set-desc">
            {whose ? t("{name}'s agent token", { name: whose }) : t("A member's agent token")} · {token.write ? t("can edit") : t("reads only")} · {t(
              "through the server, which opens this workspace only while the agent uses it",
            )}
          </span>
        </div>
        <span class="member-role">{t("Agent token")}</span>
      </div>
    {/each}
    {#if confirmRemove}
      <p class="set-desc">{t("Their devices delete their copy the next time they connect. A device that stays offline keeps what it already had.")}</p>
    {/if}
  </div>
  {#await import("../security/SafetyCodes.svelte") then { default: SafetyCodes }}
    <SafetyCodes {client} members={view.members} />
  {/await}
  {#if owner}
    {#await import("./Groups.svelte") then { default: Groups }}
      <Groups {client} onchange={load} />
    {/await}
    {#await import("./LocalGroups.svelte") then { default: LocalGroups }}
      <LocalGroups {client} members={view.members} />
    {/await}
  {/if}

  {#if view.invites.length > 0}
    <div class="set-group">
      <h3 class="set-title">{t("Waiting to join")}</h3>
      {#each view.invites as i (i.id)}
        <div class="set-row">
          <div class="set-row-text">
            <span class="set-label">{i.email}</span>
            <span class="set-desc">
              {i.page ? t("{role} of one page", { role: ROLES.find((r) => r.value === i.role)?.label ?? "" }) : ROLES.find((r) => r.value === i.role)?.label} · {t(
                "until {date}",
                { date: formatDate(i.expiresAt) },
              )}
            </span>
          </div>
          <button class="btn small ghost" onclick={() => renew(i)}><Icon name="refresh-cw" size={14} />{t("New link")}</button>
          <button class="btn small ghost danger" onclick={() => revoke(i)}>{t("Revoke")}</button>
        </div>
      {/each}
    </div>
  {/if}

  {#if owner}
    <div class="set-group">
      <h3 class="set-title">{t("Invite link")}</h3>
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="invite-link-role">{t("Anyone with the link can join")}</label>
          <span class="set-desc">{t("Off unless you turn it on. Choosing again makes a new link; the old one stops working.")}</span>
        </div>
        <Select
          id="invite-link-role"
          value={linkRole}
          options={[
            { value: "off", label: t("Off") },
            { value: "editor", label: t("As editors") },
            { value: "viewer", label: t("As viewers") },
          ]}
          onchange={setLink}
        />
      </div>
      {#if linkRole !== "off"}
        <div class="set-row">
          <div class="set-row-text">
            <label class="set-label" for="invite-domains">{t("Only these email domains")}</label>
            <span class="set-desc">{t("Empty for any address. Applies when you next choose a role.")}</span>
          </div>
          <input id="invite-domains" class="input" placeholder="example.com" bind:value={domains} />
        </div>
        {#if link}
          <span class="invite-link">
            <input class="input mono" readonly value={link} aria-label={t("Invite link")} onfocus={(e) => e.currentTarget.select()} />
            <button class="btn small" onclick={() => copy(link!)}>{copied === link ? t("Copied") : t("Copy")}</button>
          </span>
        {:else}
          <p class="set-desc">{t("The link is shown once, when it's made. Choose the role again for a new one.")}</p>
        {/if}
      {/if}
    </div>

    <div class="set-group">
      <h3 class="set-title">{t("Who may share")}</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{t("Editors can invite people")}</span>
          <span class="set-desc">{t("Otherwise only owners can.")}</span>
        </div>
        <Switch checked={view.editorsCanInvite} label={t("Editors can invite people")} onchange={(on) => setting({ editorsCanInvite: on })} />
      </div>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{t("Allow guests")}</span>
          <span class="set-desc">{t("People outside {name} can be given single pages.", { name })}</span>
        </div>
        <Switch checked={view.allowGuests} label={t("Allow guests")} onchange={(on) => setting({ allowGuests: on })} />
      </div>
    </div>
  {/if}
{/if}
