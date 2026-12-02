<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Appearance → Fonts: the font body text, headings and code show in, and fonts the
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

  function describe(f: InstalledFont): string {
    const weight = f.weight === 400 ? "Regular" : f.weight === 700 ? "Bold" : String(f.weight);
    return `${weight}${f.italic ? " italic" : ""} · ${f.format.toUpperCase()} · ${size(f.size)}`;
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

  async function uninstall(f: InstalledFont) {
    busy = true;
    note = null;
    try {
      await remove(client, f.id);
      await load();
      const fell = overview && !overview.fonts.some((g) => g.family === f.family);
      if (fell) note = `Removed ${f.family}. Text that used it is back to the default.`;
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }

  const KINDS: { kind: keyof FontChoices; label: string; desc: string; sample: string }[] = [
    { kind: "body", label: "Body text", desc: "Pages, and the rest of the app.", sample: "The quick brown fox jumps over the lazy dog." },
    { kind: "heading", label: "Headings", desc: "Page titles and headings. Default is the body text's font.", sample: "A heading" },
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
          <span class="font-sample" style:font-family={choice === "default" && k.kind === "heading" ? stack(overview.choices.body, "body") : stack(choice, k.kind)}>{k.sample}</span>
        </div>
        <Select id="font-{k.kind}" value={choice} {options} onchange={(v) => choose(k.kind, v)} />
      </div>
    {/each}

    <h4 class="set-label fonts-installed">Installed fonts</h4>
    {#if overview.fonts.length}
      <ul class="list" aria-label="Installed fonts">
        {#each overview.fonts as f (f.id)}
          <li class="list-row" data-testid="installed-font">
            <Icon name="type" class="list-row-icon" />
            <div class="list-row-text">
              <span>{f.family}</span>
              <small>{describe(f)} · {f.fileName}</small>
            </div>
            <button class="btn small ghost danger" disabled={busy} onclick={() => uninstall(f)}>Remove</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="hint">None yet. Add .woff2, .woff, .ttf or .otf files, up to {size(overview.limits.maxBytes)} each; add a family's bold and italic files too.</p>
    {/if}
    {#if note}<p class="set-desc" role="status">{note}</p>{/if}
    <input bind:this={fileInput} class="file-picker" type="file" accept={ACCEPT} multiple onchange={filesChosen} />
    <button class="btn fonts-add" disabled={busy || overview.fonts.length >= overview.limits.maxFonts} onclick={() => fileInput?.click()}>
      {#if busy}<Icon name="loader-circle" size={15} class="spin" />Installing…{:else}<Icon name="plus" size={15} />Install a font…{/if}
    </button>
  {:else}
    <p class="hint">Loading your fonts…</p>
  {/if}
</div>
