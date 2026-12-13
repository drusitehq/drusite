<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Share › Invite: who has this page. Everyone in the workspace, or only the people listed;
     adding someone (a member gets it at once, anyone else becomes a guest with a link); groups
     it's shared with (DRU-16: everyone in one who's a member has it, joining or leaving the
     group follows); their roles; and taking it away. The server keeps all of it, so this needs a
     connection. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import { plural, t } from "../i18n/i18n";
  import { moving } from "./moving";

  let { client, page, title, workspace }: { client: CoreClient; page: PageId; title: string; workspace: string } = $props();

  interface Person {
    user: string;
    name: string;
    email: string;
    role: string;
    guest: boolean;
    you: boolean;
    /** Shared with them directly; otherwise only through `through`. */
    direct: boolean;
    through: string[];
  }
  interface GroupShare {
    id: string;
    name: string;
    kind: string;
    role: string;
    members: number;
    providerName: string | null;
  }
  /** A group this workspace's pages can be shared with. */
  interface Offered {
    id: string | null;
    kind: string;
    provider: string | null;
    group: string | null;
    providerName: string | null;
    name: string;
    members: number;
  }
  interface Member {
    user: string;
    name: string;
    email: string;
  }
  interface Access {
    tree: string | null;
    everyone: string | null;
    people: Person[];
    groups: GroupShare[];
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
    { value: "editor", label: t("Can edit") },
    { value: "viewer", label: t("Can view") },
  ];

  let access = $state<Access | null>(null);
  let problem = $state<string | null>(null);
  let emails = $state("");
  let role = $state("editor");
  let sent = $state<Invited[]>([]);
  let copied = $state<string | null>(null);
  let offered = $state<Offered[]>([]);
  let groupChoice = $state("");
  let groupRole = $state("viewer");
  /** The group whose people are showing, and who they are. */
  let opened = $state<string | null>(null);
  let inGroup = $state<Member[]>([]);

  const offerKey = (o: Offered) => o.id ?? `${o.provider}\n${o.group}`;
  const addable = $derived(offered.filter((o) => !access?.groups.some((g) => g.id === o.id)));

  const words = (e: unknown) => (reportError(e));

  /** A server older than group shares sends neither: everyone listed was shared with directly. */
  function filled(a: Access): Access {
    return { ...a, groups: a.groups ?? [], people: a.people.map((p) => ({ ...p, direct: p.direct ?? true, through: p.through ?? [] })) };
  }

  async function load() {
    try {
      access = filled(await client.api<Access>("GET", `ws/pages/${page}/access`));
      problem = null;
      if (access.canShare && access.tree !== null && offered.length === 0) {
        // A server older than group shares has no groups to offer: sharing with people still works.
        offered = await client.api<Offered[]>("GET", "ws/share-groups").catch(() => []);
      }
    } catch (e) {
      problem = words(e);
    }
  }

  async function shareWithGroup(e: Event) {
    e.preventDefault();
    const o = offered.find((x) => offerKey(x) === groupChoice);
    if (!o) return;
    try {
      await client.api("PUT", `ws/pages/${page}/access/groups`, o.id ? { id: o.id, role: groupRole } : { provider: o.provider, group: o.group, role: groupRole });
      groupChoice = "";
      offered = await client.api<Offered[]>("GET", "ws/share-groups");
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function setGroupRole(g: GroupShare, r: string) {
    try {
      await client.api("PUT", `ws/pages/${page}/access/groups`, { id: g.id, role: r });
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function unshareGroup(g: GroupShare) {
    try {
      await client.api("DELETE", `ws/pages/${page}/access/groups/${g.id}`);
      if (opened === g.id) opened = null;
      await load();
    } catch (err) {
      problem = words(err);
    }
  }

  async function showPeople(g: GroupShare) {
    if (opened === g.id) {
      opened = null;
      return;
    }
    try {
      inGroup = await client.api<Member[]>("GET", `ws/share-groups/${g.id}/members`);
      opened = g.id;
    } catch (err) {
      problem = words(err);
    }
  }

  async function invite(e: Event) {
    e.preventDefault();
    const list = emails
      .split(/[\s,;]+/)
      .map((x) => x.trim())
      .filter(Boolean);
    if (list.length === 0) return;
    moving(page);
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
    moving(page);
    try {
      if (value === "none") await encryptedMove("private", null);
      access = filled(await client.api<Access>("PATCH", `ws/pages/${page}/access`, { everyone: value === "none" ? null : value }));
    } catch (err) {
      problem = words(err);
    }
  }

  async function setRole(p: Person, r: string) {
    try {
      access = filled(await client.api<Access>("PATCH", `ws/pages/${page}/access/${p.user}`, { role: r }));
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
        <input class="input" aria-label={t("Email addresses to share with")} placeholder="sam@example.com" bind:value={emails} />
        <Select value={role} options={ROLES} onchange={(r) => (role = r)} label={t("Their access")} boxed />
        <button class="btn primary small" type="submit" disabled={!emails.trim()}>{t("Invite")}</button>
      </form>
      {#if !access.guestsAllowed}
        <p class="share-note">{t("This workspace doesn't allow guests: only its members can be added.")}</p>
      {/if}
      {#each sent.filter((s) => s.link && !s.sent) as s (s.email)}
        <div class="share-link">
          <input class="input share-url" readonly value={s.link} aria-label={t("Link for {email}", { email: s.email })} onfocus={(e) => e.currentTarget.select()} />
          <button class="btn small" onclick={() => copy(s.link!)}>{copied === s.link ? t("Copied") : t("Copy")}</button>
        </div>
        <p class="share-note">{t("Send {email} this link. It works once, for that address, for 7 days.", { email: s.email })}</p>
      {/each}
    {/if}

    <div class="share-row">
      <span class="share-globe" class:on={access.everyone !== null} aria-hidden="true"><Icon name="users" size={18} /></span>
      <div class="share-row-text">
        <span class="share-label">{t("Everyone in {workspace}", { workspace })}</span>
        <span class="share-desc">{access.everyone === null ? t("Only the people listed below have it.") : t("Every member has it.")}</span>
      </div>
      {#if access.canShare}
        <Select
          value={access.everyone ?? "none"}
          options={[
            { value: "editor", label: t("Can edit") },
            { value: "viewer", label: t("Can view") },
            { value: "none", label: t("No access") },
          ]}
          onchange={everyone}
          label={t("Everyone in {workspace}", { workspace })}
        />
      {/if}
    </div>

    {#each access.groups as g (g.id)}
      <div class="share-row share-group">
        <span class="share-globe on" aria-hidden="true"><Icon name="users" size={18} /></span>
        <div class="share-row-text">
          <span class="share-label">{g.name}</span>
          <button class="share-desc share-group-people" aria-expanded={opened === g.id} onclick={() => showPeople(g)}>
            {plural(g.members, "{n} person", "{n} people")}{" · "}{g.providerName ?? t("A group of this workspace")}
          </button>
        </div>
        {#if access.canShare}
          <Select value={g.role} options={ROLES} onchange={(r) => setGroupRole(g, r)} label={t("Access of {name}", { name: g.name })} />
          <button class="icon-btn" aria-label={t("Remove the group {group}", { group: g.name })} title={t("Remove")} onclick={() => unshareGroup(g)}><Icon name="user-x" size={16} /></button>
        {:else}
          <span class="share-desc">{ROLES.find((r) => r.value === g.role)?.label}</span>
        {/if}
      </div>
      {#if opened === g.id}
        <ul class="share-group-list">
          {#each inGroup as m (m.user)}<li>{m.name || m.email} <span class="share-desc">{m.email}</span></li>{:else}<li class="share-desc">{t("Nobody in it is a member of this workspace yet.")}</li>{/each}
        </ul>
      {/if}
    {/each}
    {#if access.canShare && access.tree !== null && addable.length > 0}
      <form class="share-invite share-group-pick" onsubmit={shareWithGroup}>
        <Select
          value={groupChoice}
          options={[{ value: "", label: t("Share with a group…") }, ...addable.map((o) => ({ value: offerKey(o), label: o.providerName ? `${o.name} · ${o.providerName}` : o.name }))]}
          onchange={(v) => (groupChoice = v)}
          label={t("Share with a group")}
          boxed
        />
        <Select value={groupRole} options={ROLES} onchange={(r) => (groupRole = r)} label={t("The group's access")} boxed />
        <button class="btn primary small" type="submit" disabled={!groupChoice}>{t("Share")}</button>
      </form>
    {/if}

    {#each access.people as p (p.user)}
      <div class="share-row share-person">
        <span class="member-avatar" aria-hidden="true">{(p.name[0] ?? "?").toUpperCase()}</span>
        <div class="share-row-text">
          <span class="share-label">{p.you ? t("{name} (you)", { name: p.name }) : p.name}{p.guest ? ` · ${t("Guest")}` : ""}</span>
          <span class="share-desc">{p.email}{#if !p.direct && p.through.length > 0}{" · "}{t("through {groups}", { groups: p.through.join(", ") })}{/if}</span>
        </div>
        {#if access.canShare && !p.you && p.direct}
          <Select value={p.role} options={ROLES} onchange={(r) => setRole(p, r)} label={t("Access of {name}", { name: p.name })} />
          <button class="icon-btn" aria-label={t("Remove {name}", { name: p.name })} title={t("Remove")} onclick={() => remove(p)}><Icon name="user-x" size={16} /></button>
        {:else}
          <span class="share-desc">{ROLES.find((r) => r.value === p.role)?.label}</span>
        {/if}
      </div>
    {/each}
    <p class="share-note">
      {#if access.private}
        {t("Only you can see “{title}”.", { title: title || t("Untitled") })}
      {:else}
        {t("Pages inside it go with it. Someone removed loses it on their devices the next time they connect.")}
      {/if}
    </p>
  {:else if !problem}
    <p class="share-note">{t("Loading…")}</p>
  {/if}
</div>

<style>
  .share-group-people {
    padding: 0;
    border: 0;
    background: none;
    text-align: start;
    cursor: pointer;
  }
  .share-group-people:hover {
    color: var(--text-1);
    text-decoration: underline;
  }
  .share-group-list {
    margin: 0 0 var(--space-2) calc(32px + var(--space-3));
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
    line-height: 1.8;
  }
</style>
