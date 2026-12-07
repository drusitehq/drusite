<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A people cell's popover, as Notion's "Event participants": the property's name and how many,
  Copy (everyone's emails, or names where there's no email), a field to add a person or an
  email, and one row per person with their name and email, which scrolls when there are many.
-->
<script lang="ts">
  import type { Person } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import { hint, showHint } from "../ui/hint";

  let {
    name,
    current,
    people = [],
    onset,
  }: {
    /** The property's name. */
    name: string;
    current: Person[];
    /** People seen in this database, to pick from. */
    people?: Person[];
    onset: (people: Person[]) => void;
  } = $props();

  let query = $state("");
  let copyButton = $state<HTMLButtonElement | null>(null);

  const candidates = $derived(
    query.trim()
      ? people.filter(
          (p) =>
            !current.some((c) => c.id === p.id) &&
            (p.name.toLowerCase().includes(query.trim().toLowerCase()) || (p.email ?? "").toLowerCase().includes(query.trim().toLowerCase())),
        )
      : [],
  );

  function tip(node: HTMLElement, label: string) {
    hint(node, label);
    return { update: (l: string) => hint(node, l) };
  }

  const initial = (p: Person) => (p.name || p.email || "?").trim()[0]!.toUpperCase();
  /** The email under the name, unless the name is the email. */
  const second = (p: Person) => (p.email && p.email !== p.name ? p.email : null);

  function add(p: Person) {
    query = "";
    if (!current.some((c) => c.id.toLowerCase() === p.id.toLowerCase())) onset([...current, p]);
  }

  function addTyped() {
    const t = query.trim();
    if (!t) return;
    if (candidates[0]) return add(candidates[0]);
    // "Ada <ada@example.org>", an address, or a name.
    const m = /^(.*?)\s*<([^>\s]+@[^>\s]+)>$/.exec(t);
    const email = m ? m[2]! : t.includes("@") && !/\s/.test(t) ? t : null;
    const label = m ? m[1]!.trim() || email! : t;
    add({ id: email ?? label, name: label, email });
  }

  async function copy() {
    const text = current.map((p) => p.email ?? p.name).join(", ");
    try {
      await navigator.clipboard.writeText(text);
      if (copyButton) {
        hint(copyButton, "Copied");
        showHint(copyButton);
        setTimeout(() => copyButton && hint(copyButton, "Copy all"), 1200);
      }
    } catch {
      // No clipboard here (an old browser, or not allowed): nothing to say.
    }
  }
</script>

<div class="people-pop">
  <div class="people-head">
    <span class="people-title">{name}{#if current.length}<span class="people-count">{current.length}</span>{/if}</span>
    {#if current.length}
      <button class="icon-btn" bind:this={copyButton} use:tip={"Copy all"} onclick={copy}><Icon name="copy" size={15} /></button>
    {/if}
  </div>
  <input
    class="input cell-input people-input"
    placeholder="Add a person or an email…"
    bind:value={query}
    autocomplete="off"
    autocorrect="off"
    autocapitalize="off"
    spellcheck="false"
    onkeydown={(e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        addTyped();
      }
    }}
  />
  {#if query.trim()}
    <div class="option-list">
      {#each candidates as p (p.id)}
        <button class="option-row" onclick={() => add(p)}><span class="person-avatar" aria-hidden="true">{initial(p)}</span>{p.name}</button>
      {/each}
      {#if !candidates.length}<button class="option-row create" onclick={addTyped}>Add “{query.trim()}”</button>{/if}
    </div>
  {/if}
  {#if current.length}
    <ul class="people-list" aria-label={name}>
      {#each current as p (p.id)}
        <li class="people-row">
          <span class="person-avatar people-avatar" aria-hidden="true">{initial(p)}</span>
          <span class="people-who">
            <span class="people-name">{p.name}</span>
            {#if second(p)}<span class="people-email">{second(p)}</span>{/if}
          </span>
          <button class="icon-btn people-remove" aria-label="Remove {p.name}" onclick={() => onset(current.filter((c) => c.id !== p.id))}>
            <Icon name="x" size={14} />
          </button>
        </li>
      {/each}
    </ul>
  {:else if !query.trim()}
    <p class="people-empty">No one yet.</p>
  {/if}
</div>
