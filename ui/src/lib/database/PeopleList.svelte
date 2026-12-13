<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A people cell's popover, as Notion's person picker: the property's name and how many, Copy
  (everyone's emails, or names where there's no email), a search field, the people chosen (each
  with remove), then everyone else who can open the database to pick from, you first. The list is
  the server's (people.ts), so nobody can be made up; with no server to ask, an email can be typed.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, Person } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import { hint, showHint } from "../ui/hint";
  import { t } from "../i18n/i18n";
  import { type Candidate, type Directory, known, noted, samePerson, whoCanOpen } from "./people";

  let {
    client,
    database,
    name,
    current: given,
    onset,
    ondone,
  }: {
    client: CoreClient;
    /** The database the cell is in: who can open it can be picked. */
    database: PageId;
    /** The property's name. */
    name: string;
    current: Person[];
    onset: (people: Person[]) => void;
    /** On a phone's sheet, its Done: the sheet has no other head to close it from. */
    ondone?: () => void;
  } = $props();

  // The cell's people as they stand here: the row the popover opened on isn't read again until
  // it closes.
  // svelte-ignore state_referenced_locally
  let current = $state<Person[]>(given);
  // svelte-ignore state_referenced_locally
  let directory = $state<Directory | null>(known(database));
  let query = $state("");
  /** The offered person the keys have lit, by index; none until the keys or typing light one. */
  let lit = $state(-1);
  let copyButton = $state<HTMLButtonElement | null>(null);
  const uid = `people-${Math.random().toString(36).slice(2, 8)}`;

  onMount(() => {
    // The last answer shows at once; a fresh one replaces it.
    void whoCanOpen(client, database).then(
      (d) => (directory = d),
      () => {},
    );
  });

  const q = $derived(query.trim().toLowerCase());
  const offered = $derived(
    (directory?.people ?? []).filter(
      (c) =>
        !current.some((p) => samePerson(p.id, c.person.id)) &&
        (!q || c.person.name.toLowerCase().includes(q) || (c.person.email ?? "").toLowerCase().includes(q)),
    ),
  );
  /** With no server to ask, an email typed in: "Ada <ada@example.org>", or the address. */
  const typed = $derived.by((): Person | null => {
    if (!directory || directory.server) return null;
    const text = query.trim();
    const m = /^(.*?)\s*<([^<>\s]+@[^<>\s]+\.[^<>\s]+)>$/.exec(text);
    const email = m ? m[2]! : /^[^<>\s]+@[^<>\s]+\.[^<>\s]+$/.test(text) ? text : null;
    if (!email || offered.some((c) => samePerson(c.person.id, email)) || current.some((p) => samePerson(p.id, email))) return null;
    return { id: email, name: m?.[1]?.trim() || email.split("@")[0]!, email };
  });

  $effect(() => {
    // Typing lights the first match, so Enter picks it.
    void q;
    lit = q ? 0 : -1;
  });

  function tip(node: HTMLElement, label: string) {
    hint(node, label);
    return { update: (l: string) => hint(node, l) };
  }

  const initial = (p: Person) => (p.name || p.email || "?").trim()[0]!.toUpperCase();
  /** The email under the name, unless the name is the email. */
  const second = (p: Person) => (p.email && p.email !== p.name ? p.email : null);

  function add(p: Person) {
    query = "";
    lit = -1;
    if (!current.some((c) => samePerson(c.id, p.id))) set([...current, p]);
  }

  function set(list: Person[]) {
    current = list;
    // With no server's list, whoever is typed in here is offered on the other rows from now on.
    if (directory && !directory.server) noted(database, list);
    onset(list);
  }

  function keys(e: KeyboardEvent) {
    const count = offered.length + (typed ? 1 : 0);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!count) return;
      lit = e.key === "ArrowDown" ? (lit + 1) % count : lit <= 0 ? count - 1 : lit - 1;
      document.getElementById(`${uid}-${lit}`)?.scrollIntoView({ block: "nearest" });
    } else if (e.key === "Enter") {
      e.preventDefault();
      const c = offered[lit];
      if (c) add(c.person);
      else if (typed && (lit === offered.length || lit < 0)) add(typed);
    }
  }

  async function copy() {
    const text = current.map((p) => p.email ?? p.name).join(", ");
    try {
      await navigator.clipboard.writeText(text);
      if (copyButton) {
        hint(copyButton, t("Copied"));
        showHint(copyButton);
        setTimeout(() => copyButton && hint(copyButton, t("Copy all")), 1200);
      }
    } catch {
      // No clipboard here (an old browser, or not allowed): nothing to say.
    }
  }
</script>

{#snippet who(c: Candidate)}
  <span class="person-avatar people-avatar" aria-hidden="true">{initial(c.person)}</span>
  <span class="people-who">
    <span class="people-name">{c.person.name}{#if c.you}{" "}<span class="people-tag">{t("(you)")}</span>{/if}{#if c.guest}{" "}<span class="people-tag">· {t("Guest")}</span>{/if}</span>
    {#if second(c.person)}<span class="people-email">{second(c.person)}</span>{/if}
  </span>
{/snippet}

<div class="people-pop">
  <div class="people-head">
    <span class="people-title editor-title"><Icon name="users" size={14} /><span>{name}</span>{#if current.length}<span class="people-count">{current.length}</span>{/if}</span>
    {#if current.length}
      <button class="icon-btn" bind:this={copyButton} use:tip={t("Copy all")} onclick={copy}><Icon name="copy" size={15} /></button>
    {/if}
    {#if ondone}<button class="btn small primary" onclick={ondone}>{t("Done")}</button>{/if}
  </div>
  <input
    class="input cell-input people-input"
    data-autofocus
    placeholder={directory && !directory.server ? t("Search, or type an email…") : t("Search for a person…")}
    aria-label={t("Search for a person")}
    role="combobox"
    aria-expanded={offered.length > 0 || !!typed}
    aria-controls="{uid}-list"
    aria-activedescendant={lit >= 0 ? `${uid}-${lit}` : undefined}
    bind:value={query}
    autocomplete="off"
    autocorrect="off"
    autocapitalize="off"
    spellcheck="false"
    onkeydown={keys}
  />
  <div class="people-body">
    {#if current.length}
      <ul class="people-list" aria-label={name}>
        {#each current as p (p.id)}
          {@const c = directory?.people.find((x) => samePerson(x.person.id, p.id))}
          <li class="people-row">
            {@render who({ person: p, you: !!c?.you, guest: !!c?.guest })}
            <button class="icon-btn people-remove" aria-label={t("Remove {name}", { name: p.name })} onclick={() => set(current.filter((x) => x.id !== p.id))}>
              <Icon name="x" size={14} />
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if offered.length || typed}
      <p class="people-label" id="{uid}-label">{directory?.server ? t("People with access") : t("People")}</p>
      <div class="people-list" role="listbox" id="{uid}-list" aria-labelledby="{uid}-label">
        {#each offered as c, i (c.person.id)}
          <button class="people-row people-pick" class:lit={lit === i} role="option" id="{uid}-{i}" aria-selected="false" tabindex="-1" onclick={() => add(c.person)} onpointermove={() => (lit = i)}>
            {@render who(c)}
          </button>
        {/each}
        {#if typed}
          {@const person = typed}
          <button class="people-row people-pick" class:lit={lit === offered.length} role="option" id="{uid}-{offered.length}" aria-selected="false" tabindex="-1" onclick={() => add(person)} onpointermove={() => (lit = offered.length)}>
            <span class="person-avatar people-avatar" aria-hidden="true"><Icon name="plus" size={14} /></span>
            <span class="people-who"><span class="people-name">{t("Add {email}", { email: person.email ?? "" })}</span></span>
          </button>
        {/if}
      </div>
    {/if}
    {#if !directory}
      <p class="people-empty">{t("Loading…")}</p>
    {:else if q && !offered.length && !typed}
      <p class="people-empty">
        {#if directory.server}{t("No one with access matches “{query}”.", { query: query.trim() })}{:else}{t("No one matches. Type an email to add someone.")}{/if}
      </p>
    {:else if !q && !offered.length && !current.length}
      <p class="people-empty">{directory.server ? t("No one yet.") : t("No one yet. Type an email to add someone.")}</p>
    {/if}
  </div>
</div>
