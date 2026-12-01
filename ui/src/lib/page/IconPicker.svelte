<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Choosing a page's icon: an emoji (searched by name, recent ones first), or a picture of one's own.
  On a phone it's a sheet from the bottom, as every popover is.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageIcon } from "../../core/types";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { keepPicture } from "./covers";
  import { EMOJI } from "./emoji";

  let {
    client,
    anchor,
    icon,
    onpick,
    onclose,
    onerror,
  }: {
    client: CoreClient;
    anchor: HTMLElement;
    icon: PageIcon | null;
    onpick: (icon: PageIcon | null) => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  const RECENT_KEY = "drusite.recentEmoji";
  const RECENT_MAX = 16;

  let tab = $state<"emoji" | "upload">("emoji");
  let query = $state("");
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let fileInput = $state<HTMLInputElement>(null!);
  let search = $state<HTMLInputElement | null>(null);
  // Typing searches at once, except on a touch screen, where the keyboard would cover the emoji.
  const touch = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  $effect(() => {
    if (search && !touch) setTimeout(() => search?.focus({ preventScroll: true }), 0);
  });

  function recent(): string[] {
    try {
      const list = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
      return Array.isArray(list) ? list.filter((e): e is string => typeof e === "string").slice(0, RECENT_MAX) : [];
    } catch {
      return [];
    }
  }

  const names = new Map(EMOJI.flatMap((g) => g.emoji));
  const recents = recent().filter((e) => names.has(e));

  const found = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length === 0) return null;
    const out: [string, string][] = [];
    for (const g of EMOJI)
      for (const e of g.emoji) {
        const name = e[1].toLowerCase();
        if (words.every((w) => name.includes(w) || g.name.toLowerCase().startsWith(w))) out.push(e);
        if (out.length >= 240) return out;
      }
    return out;
  });

  function pick(emoji: string) {
    try {
      localStorage.setItem(RECENT_KEY, JSON.stringify([emoji, ...recent().filter((e) => e !== emoji)].slice(0, RECENT_MAX)));
    } catch {
      // Private browsing: no recents, nothing else lost.
    }
    onpick({ type: "emoji", emoji });
  }

  function random() {
    const all = EMOJI.filter((g) => g.name !== "Flags" && g.name !== "Symbols").flatMap((g) => g.emoji);
    pick(all[Math.floor(Math.random() * all.length)]![0]);
  }

  async function upload(e: Event) {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    (e.currentTarget as HTMLInputElement).value = "";
    if (!file) return;
    busy = true;
    problem = null;
    try {
      onpick({ type: "image", file: await keepPicture(client, file, "icon") });
    } catch (err) {
      if (err instanceof Error && !("code" in err)) problem = err.message;
      else onerror(err);
    } finally {
      busy = false;
    }
  }
</script>

{#snippet grid(list: [string, string][], label: string)}
  <div class="emoji-grid" role="group" aria-label={label}>
    {#each list as [e, name] (e)}
      <button class="emoji-cell" title={name} aria-label={name} onclick={() => pick(e)}>{e}</button>
    {/each}
  </div>
{/snippet}

<Popover {anchor} label="Page icon" width={372} {onclose}>
  <div class="icon-picker">
    <div class="picker-tabs" role="tablist" aria-label="Kind of icon">
      <button role="tab" class="picker-tab" aria-selected={tab === "emoji"} onclick={() => (tab = "emoji")}>Emoji</button>
      <button role="tab" class="picker-tab" aria-selected={tab === "upload"} onclick={() => (tab = "upload")}>Upload</button>
      <span class="picker-tabs-end">
        {#if tab === "emoji"}<button class="btn small ghost" onclick={random}>Random</button>{/if}
        {#if icon}<button class="btn small ghost danger" onclick={() => onpick(null)}>Remove</button>{/if}
      </span>
    </div>
    {#if tab === "emoji"}
      <div class="picker-search">
        <Icon name="search" size={14} />
        <input bind:this={search} class="picker-search-input" type="search" placeholder="Search emoji" aria-label="Search emoji" bind:value={query} />
      </div>
      <div class="emoji-scroll">
        {#if found}
          {#if found.length}
            {@render grid(found, "Matching emoji")}
          {:else}
            <p class="picker-empty">No emoji called that.</p>
          {/if}
        {:else}
          {#if recents.length}
            <h4 class="emoji-group">Recent</h4>
            {@render grid(recents.map((e) => [e, names.get(e) ?? e]), "Recent")}
          {/if}
          {#each EMOJI as g (g.name)}
            <h4 class="emoji-group">{g.name}</h4>
            {@render grid(g.emoji, g.name)}
          {/each}
        {/if}
      </div>
    {:else}
      <div class="picker-upload">
        <input bind:this={fileInput} type="file" accept="image/*" hidden onchange={upload} />
        <button class="btn" disabled={busy} onclick={() => fileInput.click()}>
          {#if busy}<Icon name="loader-circle" size={14} class="spin" />Adding…{:else}<Icon name="upload" size={14} />Upload a picture{/if}
        </button>
        <p class="picker-hint">A square picture works best; it's shown up to 280 pixels across.</p>
        {#if problem}<p class="picker-problem" role="alert">{problem}</p>{/if}
      </div>
    {/if}
  </div>
</Popover>
