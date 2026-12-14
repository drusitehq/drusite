<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Members › Groups of this workspace (owners, DRU-16): groups made here to share
     pages with, "Can edit: Design", next to the sign-in provider's. A page shared with one is
     everyone's in it; adding someone gives them its pages, taking them out takes them away.
     Renaming one changes nothing about who has what; deleting one takes away only what it gave. -->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { reportError } from "../../core/errors";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";

  let { client, members }: { client: CoreClient; members: { user: string; name: string; email: string }[] } = $props();

  interface Group {
    id: string | null;
    kind: string;
    name: string;
    members: number;
  }
  interface Member {
    user: string;
    name: string;
    email: string;
  }

  let groups = $state<Group[]>([]);
  /** The server shares with groups (one older than that, or none, doesn't: nothing shows). */
  let supported = $state<boolean | null>(null);
  let problem = $state<string | null>(null);
  let name = $state("");
  let open = $state<string | null>(null);
  let people = $state<Member[]>([]);
  let adding = $state("");
  let renaming = $state<string | null>(null);
  let newName = $state("");
  let confirmDelete = $state<string | null>(null);

  const local = $derived(groups.filter((g) => g.kind === "local" && g.id));
  const outside = $derived(members.filter((m) => !people.some((p) => p.user === m.user)));

  async function load() {
    try {
      groups = await client.api<Group[]>("GET", "ws/share-groups");
      supported = true;
      problem = null;
    } catch (e) {
      if (supported) problem = reportError(e);
      else supported = false;
    }
  }

  async function make(e: SubmitEvent) {
    e.preventDefault();
    if (!name.trim()) return;
    try {
      const made = await client.api<{ id: string }>("POST", "ws/share-groups", { name: name.trim() });
      name = "";
      await load();
      await show(made.id);
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function show(id: string) {
    try {
      people = await client.api<Member[]>("GET", `ws/share-groups/${id}/members`);
      open = id;
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function toggle(id: string) {
    if (open === id) open = null;
    else await show(id);
  }

  async function add(id: string, user: string) {
    if (!user) return;
    try {
      await client.api("PUT", `ws/share-groups/${id}/members/${user}`);
      adding = "";
      await show(id);
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function takeOut(id: string, user: string) {
    try {
      await client.api("DELETE", `ws/share-groups/${id}/members/${user}`);
      await show(id);
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function rename(id: string, e: SubmitEvent) {
    e.preventDefault();
    if (!newName.trim()) return;
    try {
      await client.api("PATCH", `ws/share-groups/${id}`, { name: newName.trim() });
      renaming = null;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  async function remove(id: string) {
    try {
      await client.api("DELETE", `ws/share-groups/${id}`);
      confirmDelete = null;
      if (open === id) open = null;
      await load();
    } catch (err) {
      problem = reportError(err);
    }
  }

  onMount(() => void load());
</script>

{#if supported}
<div class="set-group" data-testid="local-groups">
  <h3 class="set-title">{t("Groups of this workspace")}</h3>
  <p class="set-desc">{t("Share pages with a group as with a person: everyone in it has them, and whoever joins later gets them too.")}</p>
  {#if problem}<p class="settings-problem" role="alert"><Icon name="info" size={14} />{problem}</p>{/if}

  {#each local as g (g.id)}
    <div class="set-row">
      <div class="set-row-text">
        {#if renaming === g.id}
          <form class="group-add" onsubmit={(e) => rename(g.id!, e)}>
            <!-- svelte-ignore a11y_autofocus -->
            <input class="input" autofocus aria-label={t("Group name")} bind:value={newName} />
            <button class="btn small" type="submit">{t("Rename")}</button>
            <button class="btn small ghost" type="button" onclick={() => (renaming = null)}>{t("Cancel")}</button>
          </form>
        {:else}
          <span class="set-label">{g.name}</span>
          <button class="set-desc local-group-people" aria-expanded={open === g.id} onclick={() => toggle(g.id!)}>
            {plural(g.members, "{n} member", "{n} members")}
          </button>
        {/if}
      </div>
      {#if renaming !== g.id}
        {#if confirmDelete === g.id}
          <span class="inline-confirm">
            <button class="btn small ghost" onclick={() => (confirmDelete = null)}>{t("Cancel")}</button>
            <button class="btn small danger solid" onclick={() => remove(g.id!)}>{t("Delete")}</button>
          </span>
        {:else}
          <button class="icon-btn" aria-label={t("Rename {group}", { group: g.name })} title={t("Rename")} onclick={() => { renaming = g.id; newName = g.name; }}>
            <Icon name="pencil" size={16} />
          </button>
          <button class="icon-btn" aria-label={t("Delete the group {group}", { group: g.name })} title={t("Delete")} onclick={() => (confirmDelete = g.id)}>
            <Icon name="trash-2" size={16} />
          </button>
        {/if}
      {/if}
    </div>
    {#if confirmDelete === g.id}
      <p class="set-desc">{t("Its pages are taken away from whoever had them only through it.")}</p>
    {/if}
    {#if open === g.id}
      <div class="local-group-members">
        {#each people as p (p.user)}
          <div class="set-row">
            <div class="set-row-text">
              <span>{p.name || p.email}</span>
              <span class="set-desc">{p.email}</span>
            </div>
            <button class="icon-btn" aria-label={t("Take {name} out of {group}", { name: p.name || p.email, group: g.name })} title={t("Remove")} onclick={() => takeOut(g.id!, p.user)}>
              <Icon name="user-x" size={16} />
            </button>
          </div>
        {/each}
        {#if outside.length > 0}
          <Select
            value={adding}
            options={[{ value: "", label: t("Add a member…") }, ...outside.map((m) => ({ value: m.user, label: m.name ? `${m.name} · ${m.email}` : m.email }))]}
            onchange={(u) => add(g.id!, u)}
            label={t("Add a member to {group}", { group: g.name })}
            boxed
          />
        {/if}
      </div>
    {/if}
  {/each}

  <form class="group-add" onsubmit={make}>
    <input class="input" autocomplete="off" placeholder={t("New group, e.g. Design")} aria-label={t("Group name")} bind:value={name} />
    <button class="btn primary" type="submit" disabled={!name.trim()}><Icon name="plus" size={15} />{t("Make group")}</button>
  </form>
</div>
{/if}

<style>
  .local-group-people {
    padding: 0;
    border: 0;
    background: none;
    text-align: start;
    cursor: pointer;
  }
  .local-group-people:hover {
    color: var(--text-1);
    text-decoration: underline;
  }
  .local-group-members {
    margin: 0 0 var(--space-3) var(--space-4);
    padding-left: var(--space-3);
    border-left: 2px solid var(--border);
  }
</style>
