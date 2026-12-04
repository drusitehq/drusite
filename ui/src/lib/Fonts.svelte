<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Appearance → Fonts: the font the interface, pages and code show in, and fonts the
  person installs. Both are kept in the account on the server (core/fonts.ts), so every device
  signed in to it shows the same; this needs a server to be signed in to.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import {
    ACCEPT,
    BUILT_IN,
    choiceOf,
    install,
    refresh,
    remove,
    setChoices,
    stack,
    use,
    type FontChoices,
    type FontsOverview,
    type InstalledFont,
  } from "../core/fonts";
  import type { AccountStatus } from "../core/types";
  import Icon from "./ui/Icon.svelte";
  import Select from "./ui/Select.svelte";

  let { client, account, onerror }: { client: CoreClient; account: AccountStatus; onerror: (e: unknown) => void } = $props();

  let overview = $state<FontsOverview | null>(null);
  let problem = $state<string | null>(null);
  let note = $state<string | null>(null);
  let busy = $state(false);
  let fileInput = $state<HTMLInputElement>();

  const signedIn = $derived(account.phase !== "signedOut" && account.phase !== "signingIn");

  async function load() {
    try {
      overview = await refresh(client);
      problem = null;
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e);
    }
  }

  onMount(() => {
    if (signedIn) void load();
  });

  /** The installed families, each once, in order. */
  const families = $derived([...new Set((overview?.fonts ?? []).map((f) => f.family))]);

  type Family = { name: string; files: InstalledFont[]; bytes: number };

  /** Installed fonts by family, A to Z, each family's files by weight with upright before italic. */
  const grouped = $derived.by((): Family[] => {
    const by = new Map<string, InstalledFont[]>();
    for (const f of overview?.fonts ?? []) by.set(f.family, [...(by.get(f.family) ?? []), f]);
    return [...by]
      .map(([name, files]) => ({
        name,
        files: [...files].sort((a, b) => a.weight - b.weight || Number(a.italic) - Number(b.italic) || a.fileName.localeCompare(b.fileName)),
        bytes: files.reduce((n, f) => n + f.size, 0),
      }))
      .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  });

  /** A filter shows once the list is long enough to need one. */
  const FILTER_FROM = 6;
  let filter = $state("");
  const shown = $derived.by(() => {
    const q = filter.trim().toLowerCase();
    if (!q || grouped.length < FILTER_FROM) return grouped;
    return grouped.filter((g) => g.name.toLowerCase().includes(q) || g.files.some((f) => f.fileName.toLowerCase().includes(q)));
  });

  /** Families shown open, and the one whose "Remove family" waits for a second click. */
  let open = $state<Record<string, boolean>>({});
  let confirming = $state<string | null>(null);

  const options = $derived([
    ...BUILT_IN,
    ...families.map((f) => ({ value: choiceOf(f), label: f })),
  ]);

  async function choose(kind: keyof FontChoices, value: string) {
    if (!overview) return;
    const choices = { ...overview.choices, [kind]: value };
    const before = overview;
    overview = { ...overview, choices };
    try {
      await setChoices(client, choices);
      await use(overview, client);
    } catch (e) {
      overview = before;
      onerror(e);
    }
  }

  function size(bytes: number): string {
    return bytes < 1024 * 1024 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${Number((bytes / (1024 * 1024)).toFixed(1))} MB`;
  }

  function style(f: InstalledFont): string {
    const weight = f.weight === 400 ? "Regular" : f.weight === 700 ? "Bold" : String(f.weight);
    return `${weight}${f.italic ? " italic" : ""}`;
  }

  function describe(f: InstalledFont): string {
    return `${style(f)} · ${f.format.toUpperCase()} · ${size(f.size)}`;
  }

  function summary(g: Family): string {
    return `${g.files.length} styles · ${size(g.bytes)}`;
  }

  async function filesChosen() {
    if (!fileInput) return;
    const files = [...(fileInput.files ?? [])];
    fileInput.value = "";
    if (!files.length || !overview) return;
    busy = true;
    note = null;
    const refused: string[] = [];
    const added: string[] = [];
    for (const file of files) {
      if (file.size > overview.limits.maxBytes) {
        refused.push(`${file.name}: it's larger than ${size(overview.limits.maxBytes)}.`);
        continue;
      }
      try {
        const font = await install(client, file);
        added.push(font.family);
      } catch (e) {
        refused.push(`${file.name}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    await load();
    busy = false;
    const parts = [];
    if (added.length) parts.push(`Installed ${[...new Set(added)].join(", ")}.`);
    if (refused.length) parts.push(`Not installed: ${refused.join(" ")}`);
    note = parts.join(" ") || null;
  }

  /** Removes files of one family: one of them, or all of them. */
  async function uninstall(family: string, files: InstalledFont[]) {
    busy = true;
    note = null;
    confirming = null;
    try {
      for (const f of files) await remove(client, f.id);
    } catch (e) {
      onerror(e);
    }
    await load();
    busy = false;
    const fell = overview && !overview.fonts.some((g) => g.family === family);
    if (fell) note = `Removed ${family}. Text that used it is back to the default.`;
  }

  const KINDS: { kind: keyof FontChoices; label: string; desc: string; sample: string }[] = [
    { kind: "interface", label: "Interface", desc: "The sidebar and page list, settings, menus and dialogs.", sample: "Settings · Journal · New page" },
    { kind: "pages", label: "Pages", desc: "Everything in a page: its title, headings, text, tables and canvases.", sample: "The quick brown fox jumps over the lazy dog." },
    { kind: "code", label: "Code", desc: "Code blocks and inline code. Default is a monospace font.", sample: "let answer = 42;" },
  ];
</script>

<div class="set-group" role="group" aria-label="Fonts" data-testid="fonts">
  <h3 class="set-title">Fonts</h3>
  {#if !signedIn}
    <p class="set-desc">Fonts are kept in your account, so every device you sign in on shows the same. Sign in to a Drusite server to choose them.</p>
  {:else if problem}
    <p class="hint" role="alert">Your fonts couldn't be loaded: {problem}</p>
  {:else if overview}
    <p class="set-desc">Kept in your account: every device you sign in on shows the same.</p>
    {#each KINDS as k (k.kind)}
      {@const choice = overview.choices[k.kind]}
      <div class="set-row">
        <div class="set-row-text">
          <label class="set-label" for="font-{k.kind}">{k.label}</label>
          <span class="set-desc">{k.desc}</span>
          <span class="font-sample" style:font-family={stack(choice, k.kind)}>{k.sample}</span>
        </div>
        <Select id="font-{k.kind}" value={choice} {options} onchange={(v) => choose(k.kind, v)} />
      </div>
    {/each}

    <div class="fonts-head">
      <h4 class="set-label" id="fonts-installed">Installed fonts</h4>
      {#if grouped.length}
        <span class="fonts-count">{grouped.length} {grouped.length === 1 ? "family" : "families"} · {overview.fonts.length}
          {overview.fonts.length === 1 ? "file" : "files"}</span>
      {/if}
      <input bind:this={fileInput} class="file-picker" type="file" accept={ACCEPT} multiple onchange={filesChosen} />
      <button class="btn small fonts-add" disabled={busy} onclick={() => fileInput?.click()}>
        {#if busy}<Icon name="loader-circle" size={14} class="spin" />Working…{:else}<Icon name="plus" size={14} />Install a font…{/if}
      </button>
    </div>
    {#if note}<p class="set-desc fonts-note" role="status">{note}</p>{/if}
    {#if grouped.length >= FILTER_FROM}
      <div class="fonts-filter">
        <Icon name="search" size={15} />
        <input class="input" type="search" bind:value={filter} placeholder="Filter fonts" aria-label="Filter installed fonts" autocomplete="off" spellcheck="false" />
      </div>
    {/if}
    {#if grouped.length}
      <ul class="font-families" aria-labelledby="fonts-installed">
        {#each shown as g (g.name)}
          {@const one = g.files.length === 1 ? g.files[0] : null}
          <li class="font-family" data-testid="installed-family">
            {#if one}
              <div class="font-family-row" data-testid="installed-font">
                <Icon name="type" size={18} class="font-family-icon" />
                <div class="font-family-text">
                  <span class="font-family-name">{g.name}</span>
                  <small>{describe(one)} · <span class="font-file-name">{one.fileName}</span></small>
                </div>
                <button class="btn small ghost danger" disabled={busy} onclick={() => uninstall(g.name, [one])} aria-label="Remove {g.name}">Remove</button>
              </div>
            {:else}
              <button class="font-family-row font-family-toggle" aria-expanded={!!open[g.name]} onclick={() => (open = { ...open, [g.name]: !open[g.name] })}>
                <Icon name="type" size={18} class="font-family-icon" />
                <span class="font-family-text">
                  <span class="font-family-name">{g.name}</span>
                  <small>{summary(g)}</small>
                </span>
                <Icon name="chevron-right" size={16} class="font-family-chevron" />
              </button>
              {#if open[g.name]}
                <ul class="font-files" aria-label="{g.name} files">
                  {#each g.files as f (f.id)}
                    <li class="font-file" data-testid="installed-font">
                      <div class="font-family-text">
                        <span>{style(f)}</span>
                        <small>{f.format.toUpperCase()} · {size(f.size)} · <span class="font-file-name">{f.fileName}</span></small>
                      </div>
                      <button class="btn small ghost danger" disabled={busy} onclick={() => uninstall(g.name, [f])} aria-label="Remove {g.name} {style(f)}">Remove</button>
                    </li>
                  {/each}
                  <li class="font-family-actions">
                    {#if confirming === g.name}
                      <button class="btn small ghost" onclick={() => (confirming = null)}>Cancel</button>
                      <button class="btn small danger" disabled={busy} onclick={() => uninstall(g.name, g.files)}>Remove all {g.files.length} files</button>
                    {:else}
                      <button class="btn small ghost danger" disabled={busy} onclick={() => (confirming = g.name)}>Remove family…</button>
                    {/if}
                  </li>
                </ul>
              {/if}
            {/if}
          </li>
        {:else}
          <li class="hint font-families-none">No installed font matches “{filter.trim()}”.</li>
        {/each}
      </ul>
    {:else}
      <p class="hint">None yet. Add .woff2, .woff, .ttf or .otf files, up to {size(overview.limits.maxBytes)} each; add a family's bold and italic files too.</p>
    {/if}
  {:else}
    <p class="hint">Loading your fonts…</p>
  {/if}
</div>
