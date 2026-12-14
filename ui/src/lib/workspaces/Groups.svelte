<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Members › Groups (owners): groups at the server's sign-in provider that give a
     role in this workspace (DRU-13). Everyone in a group has its role, and loses it when they
     leave the group; the server applies a change to everyone it concerns in the background. In
     an encrypted workspace a group adds nobody by itself: whoever it would add waits here for an
     owner to approve them, by group or one by one (DRU-15). -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { reportError } from "../../core/errors";
  import { formatDateTime } from "../../core/time";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";

  let { client, onchange }: { client: CoreClient; onchange: () => void } = $props();

  interface Mapping {
    id: string;
    provider: string;
    providerName: string;
    group: string;
    /** Its name (a SCIM group's `group` is its ID). */
    label: string;
    role: string;
    members: number;
    pending: boolean;
    /** People it would add to this encrypted workspace, waiting for approval. */
    waiting: number;
  }
  interface Mappable {
    provider: string;
    providerName: string;
    group: string;
    label: string;
  }
  interface View {
    mappings: Mapping[];
    groups: Mappable[];
    providers: Mappable[];
    admin: boolean;
    encrypted: boolean;
    waiting: Waiting[];
  }
  interface Waiting {
    user: string;
    name: string;
    email: string;
    role: string;
    groups: string[];
    mappings: string[];
    since: number;
  }
  interface Change {
    at: number;
    name: string;
    change: string;
    role: string | null;
    providerName: string;
    group: string;
    by: string;
  }

  const ROLES = [
    { value: "owner", label: t("Owner") },
    { value: "editor", label: t("Editor") },
    { value: "viewer", label: t("Viewer") },
  ];
  const roleName = (r: string | null) => ROLES.find((x) => x.value === r)?.label ?? "";

  let view = $state<View | null>(null);
  let problem = $state<string | null>(null);
  let provider = $state("");
  let group = $state("");
  let role = $state("viewer");
  let events = $state<Change[] | null>(null);
  let confirmRemove = $state<string | null>(null);
  let approving = $state(false);

  const listId = `groups-${Math.random().toString(36).slice(2, 9)}`;
  // An admin's suggestions are every group people have: offered once they type, not as one long list.
  const known = $derived(view?.groups.filter((g) => g.provider === provider && (!view?.admin || group.trim())) ?? []);

  // One look-again at a time, and none once the panel is gone.
  let again: ReturnType<typeof setTimeout> | undefined;
  let gone = false;
  $effect(() => () => {
    gone = true;
    clearTimeout(again);
  });

  async function load() {
    try {
      view = await client.api<View>("GET", "ws/group-mappings");
      if (!view.providers.some((p) => p.provider === provider)) provider = view.providers[0]?.provider ?? "";
      problem = null;
      // Still being applied: look again shortly, and the member list with it.
      clearTimeout(again);
      if (!gone && view.mappings.some((m) => m.pending)) {
        again = setTimeout(() => void load().then(onchange), 1500);
      }
    } catch (e) {
      problem = reportError(e);
    }
  }

  async function add(e: SubmitEvent) {
    e.preventDefault();
    if (!group.trim()) return;
    try {
      await client.api("POST", "ws/group-mappings", { provider, group: group.trim(), role });
      group = "";
      await load();
      onchange();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function setRole(m: Mapping, r: string) {
    try {
      await client.api("PATCH", `ws/group-mappings/${m.id}`, { role: r });
      await load();
      onchange();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function remove(m: Mapping) {
    try {
      await client.api("DELETE", `ws/group-mappings/${m.id}`);
      confirmRemove = null;
      await load();
      onchange();
    } catch (err) {
      problem = reportError(err);
    }
  }

  /** Approves everyone a mapping would add, or one person. */
  async function approve(what: { mapping: string } | { users: string[] }) {
    approving = true;
    try {
      await client.api("POST", "ws/group-mappings/approve", what);
      await load();
      onchange();
      if (events !== null) await showEvents();
    } catch (err) {
      problem = reportError(err);
    } finally {
      approving = false;
    }
  }

  async function showEvents() {
    try {
      events = await client.api<Change[]>("GET", "ws/membership-events");
    } catch (err) {
      problem = reportError(err);
    }
  }

  /** One change, said as a sentence. */
  function said(e: Change): string {
    const name = e.name || t("Someone");
    const r = roleName(e.role);
    switch (e.change) {
      case "added":
        return t("{name} joined as {role} through {group}", { name, role: r, group: e.group });
      case "role":
        return e.group ? t("{name} became {role} through {group}", { name, role: r, group: e.group }) : t("{name} became {role}", { name, role: r });
      case "removed":
        return e.group ? t("{name} left with the group {group}", { name, group: e.group }) : t("{name} left", { name });
      case "waiting":
        return t("{name} is waiting for approval through {group}", { name, group: e.group });
      case "approved":
        return e.by
          ? t("{name} joined as {role} through {group}, approved by {by}", { name, role: r, group: e.group, by: e.by })
          : t("{name} joined as {role} through {group}", { name, role: r, group: e.group });
      default:
        return t("{name} stayed an owner: a workspace needs one", { name });
    }
  }

  onMount(() => void load());
</script>

{#if view && (view.providers.length > 0 || view.mappings.length > 0)}
  <div class="set-group">
    <h3 class="set-title">{t("Groups")}</h3>
    <p class="set-desc">{t("Everyone in a group at your sign-in provider gets its role here, and loses it when they leave the group.")}</p>
    {#if problem}<p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>{/if}

    {#each view.mappings as m (m.id)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{m.label}</span>
          <span class="set-desc">
            {m.providerName} · {plural(m.members, "{n} member", "{n} members")}{#if m.waiting > 0}{" · "}{plural(m.waiting, "{n} waiting", "{n} waiting")}{/if}{#if m.pending}{" · "}{t("Applying…")}{/if}
          </span>
        </div>
        <Select value={m.role} options={ROLES} onchange={(r) => setRole(m, r)} label={t("Role from {group}", { group: m.label })} />
        {#if confirmRemove === m.id}
          <span class="inline-confirm">
            <button class="btn small ghost" onclick={() => (confirmRemove = null)}>{t("Cancel")}</button>
            <button class="btn small danger solid" onclick={() => remove(m)}>{t("Remove")}</button>
          </span>
        {:else}
          <button class="icon-btn" aria-label={t("Remove the group {group}", { group: m.label })} title={t("Remove")} onclick={() => (confirmRemove = m.id)}>
            <Icon name="trash-2" size={16} />
          </button>
        {/if}
      </div>
    {/each}
    {#if confirmRemove}
      <p class="set-desc">{t("Members who are here only through this group leave the workspace.")}</p>
    {/if}

    {#if view.waiting.length > 0}
      <div class="group-waiting" data-testid="group-waiting">
        <span class="set-label">{t("Waiting for approval")}</span>
        <span class="set-desc">{t("Their groups would add them. Only after you approve them can members' devices give them this workspace's keys.")}</span>
        <div class="group-chips">
          {#each view.mappings.filter((m) => m.waiting > 0) as m (m.id)}
            <button class="btn small" disabled={approving} onclick={() => approve({ mapping: m.id })}>
              <Icon name="check" size={14} />{plural(m.waiting, "Approve {n} from {group}", "Approve {n} from {group}", { group: m.label })}
            </button>
          {/each}
        </div>
        {#each view.waiting as w (w.user)}
          <div class="set-row">
            <div class="set-row-text">
              <span class="set-label">{w.name || w.email}</span>
              <span class="set-desc">{w.email} · {roleName(w.role)} · {t("through {groups}", { groups: w.groups.join(", ") })}</span>
            </div>
            <button class="btn small ghost" disabled={approving} onclick={() => approve({ users: [w.user] })}>{t("Approve")}</button>
          </div>
        {/each}
      </div>
    {/if}

    {#if view.encrypted}
      <p class="set-desc">{t("This workspace is end-to-end encrypted: people a group adds wait for an owner's approval before they join. Removals still happen at once, and replace the keys.")}</p>
    {/if}
    {#if view.admin || view.groups.length > 0}
      <form class="group-add" onsubmit={add}>
        {#if view.providers.length > 1}
          <Select value={provider} options={view.providers.map((p) => ({ value: p.provider, label: p.providerName }))} onchange={(p) => (provider = p)} label={t("Sign-in provider")} boxed />
        {/if}
        <input class="input" list={listId} autocapitalize="off" autocomplete="off" spellcheck="false" placeholder={t("Group name")} aria-label={t("Group name")} bind:value={group} />
        <datalist id={listId}>
          {#each known as g (g.group)}<option value={g.label}></option>{/each}
        </datalist>
        <Select value={role} options={ROLES} onchange={(r) => (role = r)} label={t("Role")} boxed />
        <button class="btn primary" type="submit" disabled={!group.trim()}><Icon name="plus" size={15} />{t("Add group")}</button>
      </form>
      {#if !view.admin}
        <p class="set-desc">{t("You can add the groups a server admin opened to you.")}</p>
      {/if}
    {:else}
      <p class="set-desc">{t("A server admin opens groups to you before you can add them here.")}</p>
    {/if}

    {#if events === null}
      <button class="btn small ghost groups-events" onclick={showEvents}>{t("Recent changes from groups")}</button>
    {:else if events.length === 0}
      <p class="set-desc">{t("Groups haven't changed anyone's role here yet.")}</p>
    {:else}
      <ul class="group-events">
        {#each events as e (`${e.at}-${e.name}-${e.change}`)}
          <li>{said(e)} · {formatDateTime(e.at)}</li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}

<style>
  /* A link-like button: its text lines up with the panel's, its padding outside the column. */
  .groups-events {
    align-self: flex-start;
    margin-inline-start: calc(-1 * var(--space-2));
  }
  .group-waiting {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    margin: var(--space-2) 0;
  }
  .group-waiting .group-chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin: var(--space-1) 0;
  }
</style>
