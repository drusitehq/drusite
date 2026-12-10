<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Choosing an icon, for a page or a callout: an emoji (searched by name, recent ones first), an
  icon of the workspace's library, or a picture of one's own. An uploaded picture is shown on a
  light and a dark background before it's used, and can be saved to the library under a name, as
  Notion's workspace emoji are. On a phone it's a sheet from the bottom, as every popover is.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageIcon } from "../../core/types";
  import { t } from "../i18n/i18n";
  import { CoreError } from "../../core/client";
  import { friendlyError } from "../../core/errors";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { keepPicture } from "./covers";
  import { EMOJI } from "./emoji";
  import PageIconView from "./PageIcon.svelte";
  import { library, nameFromFile, setLibrary } from "./workspace-icons.svelte";

  let {
    client,
    anchor,
    icon,
    onpick,
    onclose,
    onerror,
    label = t("Page icon"),
    removable = true,
  }: {
    client: CoreClient;
    anchor: HTMLElement;
    icon: PageIcon | null;
    onpick: (icon: PageIcon | null) => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
    /** What the picker is for, as screen readers hear it. */
    label?: string;
    /** Whether the icon can be taken away (a callout always has one). */
    removable?: boolean;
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

  /** The emoji groups' names (`emoji.ts` has them in English), as they're shown. */
  const GROUPS: Record<string, string> = {
    Smileys: t("Smileys"),
    People: t("People"),
    Nature: t("Nature"),
    Food: t("Food"),
    Places: t("Places"),
    Activities: t("Activities"),
    Objects: t("Objects"),
    Symbols: t("Symbols"),
    Flags: t("Flags"),
  };

  const names = new Map(EMOJI.flatMap((g) => g.emoji));
  const recents = recent().filter((e) => names.has(e));

  /** The library's icons matching the search: by name, colons or not. */
  const foundIcons = $derived.by(() => {
    const q = query.trim().toLowerCase().replace(/^:+|:+$/g, "");
    return q === "" ? library.icons : library.icons.filter((i) => i.name.includes(q.replace(/\s+/g, "_")));
  });

  const found = $derived.by(() => {
    const words = query.trim().toLowerCase().replace(/^:+|:+$/g, "").split(/[\s_]+/).filter(Boolean);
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

  // ---- Uploading: choose a picture, see it, maybe save it to the library, then use it ----

  /** The picture chosen, shown before it's used. */
  let chosen = $state<{ file: File; url: string } | null>(null);
  let toLibrary = $state(true);
  let iconName = $state("");
  let nameInput = $state<HTMLInputElement | null>(null);

  function choose(e: Event) {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    (e.currentTarget as HTMLInputElement).value = "";
    if (!file) return;
    problem = null;
    if (!file.type.startsWith("image/")) {
      problem = t("Choose a picture: a PNG, JPEG, GIF, WebP or SVG file.");
      return;
    }
    if (chosen) URL.revokeObjectURL(chosen.url);
    chosen = { file, url: URL.createObjectURL(file) };
    iconName = uniqueName(nameFromFile(file.name));
    if (!touch) setTimeout(() => nameInput?.select(), 0);
  }

  /** `name`, or `name_2` …, so a suggested name is free. */
  function uniqueName(name: string): string {
    let n = name;
    for (let i = 2; library.named(n); i++) n = `${name.slice(0, 37)}_${i}`;
    return n;
  }

  function back() {
    if (chosen) URL.revokeObjectURL(chosen.url);
    chosen = null;
    problem = null;
  }

  $effect(() => () => {
    if (chosen) URL.revokeObjectURL(chosen.url);
  });

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!chosen || busy) return;
    busy = true;
    problem = null;
    try {
      const file = await keepPicture(client, chosen.file, "icon");
      if (toLibrary) setLibrary(await client.addWorkspaceIcon(iconName, file));
      onpick({ type: "image", file });
    } catch (err) {
      // A name taken, a file that isn't a picture: said here, by the name field.
      if ((err instanceof CoreError && err.code === "invalid") || (err instanceof Error && !(err instanceof CoreError))) problem = friendlyError(err);
      else onerror(err);
    } finally {
      busy = false;
    }
  }

  function openLibrarySettings() {
    onclose();
    window.dispatchEvent(new CustomEvent("drusite:settings", { detail: "icons" }));
  }
</script>

{#snippet grid(list: [string, string][], label: string)}
  <div class="emoji-grid" role="group" aria-label={label}>
    {#each list as [e, name] (e)}
      <button class="emoji-cell" title={name} aria-label={name} onclick={() => pick(e)}>{e}</button>
    {/each}
  </div>
{/snippet}

<Popover {anchor} {label} width={372} {onclose}>
  <div class="icon-picker">
    <div class="picker-tabs" role="tablist" aria-label={t("Kind of icon")}>
      <button role="tab" class="picker-tab" aria-selected={tab === "emoji"} onclick={() => (tab = "emoji")}>{t("Emoji")}</button>
      <button role="tab" class="picker-tab" aria-selected={tab === "upload"} onclick={() => (tab = "upload")}>{t("Upload")}</button>
      <span class="picker-tabs-end">
        {#if tab === "emoji"}<button class="btn small ghost" onclick={random}>{t("Random")}</button>{/if}
        {#if icon && removable}<button class="btn small ghost danger" onclick={() => onpick(null)}>{t("Remove")}</button>{/if}
      </span>
    </div>
    {#if tab === "emoji"}
      <div class="picker-search">
        <Icon name="search" size={14} />
        <input bind:this={search} class="picker-search-input" type="search" placeholder={t("Search emoji")} aria-label={t("Search emoji")} bind:value={query} autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" />
      </div>
      <div class="emoji-scroll">
        {#if foundIcons.length}
          <div class="emoji-group emoji-group-row">
            <h4 class="emoji-group-name">{t("Workspace")}</h4>
            {#if !found}<button class="emoji-group-action" onclick={openLibrarySettings}>{t("Manage")}</button>{/if}
          </div>
          <div class="emoji-grid" role="group" aria-label={t("Workspace icons")}>
            {#each foundIcons as i (i.id)}
              <button class="emoji-cell custom-cell" title=":{i.name}:" aria-label=":{i.name}:" onclick={() => onpick({ type: "image", file: i.file })}>
                <PageIconView icon={{ type: "image", file: i.file }} size={26} />
              </button>
            {/each}
          </div>
        {/if}
        {#if found}
          {#if found.length}
            {@render grid(found, t("Matching emoji"))}
          {:else if !foundIcons.length}
            <p class="picker-empty">{t("No emoji or icon called that.")}</p>
          {/if}
        {:else}
          {#if recents.length}
            <h4 class="emoji-group">{t("Recent")}</h4>
            {@render grid(recents.map((e) => [e, names.get(e) ?? e]), t("Recent"))}
          {/if}
          {#each EMOJI as g (g.name)}
            <h4 class="emoji-group">{GROUPS[g.name] ?? g.name}</h4>
            {@render grid(g.emoji, GROUPS[g.name] ?? g.name)}
          {/each}
        {/if}
      </div>
    {:else if chosen}
      <form class="picker-upload icon-upload" onsubmit={save}>
        <div class="icon-preview" aria-label={t("Preview")}>
          <span class="icon-preview-label">{t("Preview")}</span>
          <div class="icon-preview-pair">
            <span class="icon-preview-tile light"><img src={chosen.url} alt={t("On a light background")} /></span>
            <span class="icon-preview-tile dark"><img src={chosen.url} alt={t("On a dark background")} /></span>
          </div>
        </div>
        <label class="icon-upload-check">
          <input type="checkbox" class="checkbox" bind:checked={toLibrary} />
          {t("Add to workspace icon library")}
        </label>
        {#if toLibrary}
          <label class="icon-upload-name">
            <span class="icon-upload-name-label">{t("Icon name")}</span>
            <span class="icon-upload-name-field">
              <span aria-hidden="true">:</span>
              <input
                bind:this={nameInput}
                class="input"
                bind:value={iconName}
                maxlength="40"
                required
                autocomplete="off"
                autocorrect="off"
                autocapitalize="off"
                spellcheck="false"
                aria-describedby="icon-name-hint"
              />
              <span aria-hidden="true">:</span>
            </span>
            <span id="icon-name-hint" class="picker-hint">{t("Everyone in the workspace can use it, on every page.")}</span>
          </label>
        {/if}
        {#if problem}<p class="picker-problem" role="alert">{problem}</p>{/if}
        <div class="icon-upload-actions">
          <button type="button" class="btn small ghost" onclick={back}>{t("Back")}</button>
          <button type="submit" class="btn small primary" disabled={busy || (toLibrary && !iconName.trim())}>
            {#if busy}<Icon name="loader-circle" size={14} class="spin" />{t("Saving…")}{:else}{t("Save")}{/if}
          </button>
        </div>
      </form>
    {:else}
      <div class="picker-upload">
        <input bind:this={fileInput} type="file" accept="image/*" hidden onchange={choose} />
        <button class="btn" onclick={() => fileInput.click()}><Icon name="upload" size={14} />{t("Upload a picture")}</button>
        <p class="picker-hint">{t("A square picture works best; it's shown up to 280 pixels across.")}</p>
        {#if problem}<p class="picker-problem" role="alert">{problem}</p>{/if}
      </div>
    {/if}
  </div>
</Popover>
