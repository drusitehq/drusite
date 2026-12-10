<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Appearance → Fonts: the font the interface, pages and code show in, and fonts the
  person installs. Both are kept in the account on the server (core/fonts.ts), so every device
  signed in to it shows the same; this needs a server to be signed in to.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../core/client";
  import { reportError } from "../core/errors";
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
  import { locale, plural, t } from "./i18n/i18n";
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
      problem = reportError(e);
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

  /** The built-in choices' names, in the app's language. */
  const BUILT_IN_LABEL: Record<string, string> = {
    default: t("Default"),
    system: t("System UI"),
    serif: t("Serif"),
    mono: t("Monospace"),
  };
  const options = $derived([
    ...BUILT_IN.map((b) => ({ ...b, label: BUILT_IN_LABEL[b.value] ?? b.label })),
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
    return bytes < 1024 * 1024
      ? `${Math.max(1, Math.round(bytes / 1024)).toLocaleString(locale())} KB`
      : `${(bytes / (1024 * 1024)).toLocaleString(locale(), { maximumFractionDigits: 1 })} MB`;
  }

  function style(f: InstalledFont): string {
    const weight = f.weight === 400 ? t("Regular") : f.weight === 700 ? t("Bold") : f.weight.toLocaleString(locale());
    return f.italic ? t("{weight} italic", { weight }) : weight;
  }

  function describe(f: InstalledFont): string {
    return `${style(f)} · ${f.format.toUpperCase()} · ${size(f.size)}`;
  }

  function summary(g: Family): string {
    return `${plural(g.files.length, "{n} style", "{n} styles")} · ${size(g.bytes)}`;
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
        refused.push(t("{file}: it's larger than {size}.", { file: file.name, size: size(overview.limits.maxBytes) }));
        continue;
      }
      try {
        const font = await install(client, file);
        added.push(font.family);
      } catch (e) {
        refused.push(`${file.name}: ${reportError(e)}`);
      }
    }
    await load();
    busy = false;
    const parts = [];
    if (added.length) parts.push(t("Installed {fonts}.", { fonts: [...new Set(added)].join(", ") }));
    if (refused.length) parts.push(t("Not installed: {reasons}", { reasons: refused.join(" ") }));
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
    if (fell) note = t("Removed {font}. Text that used it is back to the default.", { font: family });
  }

  const KINDS: { kind: keyof FontChoices; label: string; desc: string; sample: string }[] = [
    {
      kind: "interface",
      label: t("Interface"),
      desc: t("The sidebar and page list, settings, menus and dialogs."),
      sample: t("Settings · Journal · New page"),
    },
    {
      kind: "pages",
      label: t("Pages"),
      desc: t("Everything in a page: its title, headings, text, tables and canvases."),
      sample: t("The quick brown fox jumps over the lazy dog."),
    },
    { kind: "code", label: t("Code"), desc: t("Code blocks and inline code. Default is a monospace font."), sample: "let answer = 42;" },
  ];
</script>

<div class="set-group" role="group" aria-label={t("Fonts")} data-testid="fonts">
  <h3 class="set-title">{t("Fonts")}</h3>
  {#if !signedIn}
    <p class="set-desc">{t("Fonts are kept in your account, so every device you sign in on shows the same. Sign in to a Drusite server to choose them.")}</p>
  {:else if problem}
    <p class="hint" role="alert">{t("Your fonts couldn't be loaded: {problem}", { problem })}</p>
  {:else if overview}
    <p class="set-desc">{t("Kept in your account: every device you sign in on shows the same.")}</p>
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
      <h4 class="set-label" id="fonts-installed">{t("Installed fonts")}</h4>
      {#if grouped.length}
        <span class="fonts-count"
          >{plural(grouped.length, "{n} family", "{n} families")} · {plural(overview.fonts.length, "{n} file", "{n} files")}</span
        >
      {/if}
      <input bind:this={fileInput} class="file-picker" type="file" accept={ACCEPT} multiple onchange={filesChosen} />
      <button class="btn small fonts-add" disabled={busy} onclick={() => fileInput?.click()}>
        {#if busy}<Icon name="loader-circle" size={14} class="spin" />{t("Working…")}{:else}<Icon name="plus" size={14} />{t("Install a font…")}{/if}
      </button>
    </div>
    {#if note}<p class="set-desc fonts-note" role="status">{note}</p>{/if}
    {#if grouped.length >= FILTER_FROM}
      <div class="fonts-filter">
        <Icon name="search" size={15} />
        <input class="input" type="search" bind:value={filter} placeholder={t("Filter fonts")} aria-label={t("Filter installed fonts")} autocomplete="off" spellcheck="false" />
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
                <button class="btn small ghost danger" disabled={busy} onclick={() => uninstall(g.name, [one])} aria-label={t("Remove {font}", { font: g.name })}>{t("Remove")}</button>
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
                <ul class="font-files" aria-label={t("{font} files", { font: g.name })}>
                  {#each g.files as f (f.id)}
                    <li class="font-file" data-testid="installed-font">
                      <div class="font-family-text">
                        <span>{style(f)}</span>
                        <small>{f.format.toUpperCase()} · {size(f.size)} · <span class="font-file-name">{f.fileName}</span></small>
                      </div>
                      <button class="btn small ghost danger" disabled={busy} onclick={() => uninstall(g.name, [f])} aria-label={t("Remove {font} {style}", { font: g.name, style: style(f) })}>{t("Remove")}</button>
                    </li>
                  {/each}
                  <li class="font-family-actions">
                    {#if confirming === g.name}
                      <button class="btn small ghost" onclick={() => (confirming = null)}>{t("Cancel")}</button>
                      <button class="btn small danger" disabled={busy} onclick={() => uninstall(g.name, g.files)}>{plural(g.files.length, "Remove {n} file", "Remove all {n} files")}</button>
                    {:else}
                      <button class="btn small ghost danger" disabled={busy} onclick={() => (confirming = g.name)}>{t("Remove family…")}</button>
                    {/if}
                  </li>
                </ul>
              {/if}
            {/if}
          </li>
        {:else}
          <li class="hint font-families-none">{t("No installed font matches “{filter}”.", { filter: filter.trim() })}</li>
        {/each}
      </ul>
    {:else}
      <p class="hint">
        {t("None yet. Add .woff2, .woff, .ttf or .otf files, up to {size} each; add a family's bold and italic files too.", { size: size(overview.limits.maxBytes) })}
      </p>
    {/if}
  {:else}
    <p class="hint">{t("Loading your fonts…")}</p>
  {/if}
</div>
