<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Settings › Icons: the workspace's icon library. Each icon can be renamed or removed; a page
     or callout that uses a removed icon keeps showing it. Icons are added from an icon picker's
     Upload tab, or here. -->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import { CoreError, type CoreClient } from "../../core/client";
  import type { WorkspaceIcon } from "../../core/types";
  import { keepPicture } from "../page/covers";
  import PageIcon from "../page/PageIcon.svelte";
  import { library, nameFromFile, setLibrary } from "../page/workspace-icons.svelte";
  import Icon from "../ui/Icon.svelte";
  import { t } from "../i18n/i18n";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  /** The icon being renamed, and the name typed so far. */
  let editing = $state<{ id: string; name: string } | null>(null);
  let problem = $state<{ id: string | null; message: string } | null>(null);
  let adding = $state(false);
  let fileInput = $state<HTMLInputElement>(null!);

  const words = reportError;

  async function rename(icon: WorkspaceIcon) {
    if (!editing || editing.id !== icon.id) return;
    const name = editing.name.trim();
    if (name === icon.name || name === "") {
      editing = null;
      return;
    }
    try {
      setLibrary(await client.renameWorkspaceIcon(icon.id, name));
      editing = null;
      problem = null;
    } catch (e) {
      if (e instanceof CoreError && e.code === "invalid") problem = { id: icon.id, message: words(e) };
      else onerror(e);
    }
  }

  async function remove(icon: WorkspaceIcon) {
    try {
      setLibrary(await client.removeWorkspaceIcon(icon.id));
    } catch (e) {
      onerror(e);
    }
  }

  async function add(e: Event) {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    (e.currentTarget as HTMLInputElement).value = "";
    if (!file) return;
    adding = true;
    problem = null;
    try {
      const kept = await keepPicture(client, file, "icon");
      let name = nameFromFile(file.name);
      for (let i = 2; library.named(name); i++) name = `${nameFromFile(file.name).slice(0, 37)}_${i}`;
      setLibrary(await client.addWorkspaceIcon(name, kept));
    } catch (err) {
      if ((err instanceof CoreError && err.code === "invalid") || (err instanceof Error && !("code" in err))) problem = { id: null, message: words(err) };
      else onerror(err);
    } finally {
      adding = false;
    }
  }

  function keys(e: KeyboardEvent, icon: WorkspaceIcon) {
    if (e.key === "Enter") {
      e.preventDefault();
      void rename(icon);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      editing = null;
      problem = null;
    }
  }
</script>

<div class="set-group">
  <h3 class="set-title">{t("Library")}</h3>
  <div class="set-row">
    <div class="set-row-text">
      <span class="set-label">{t("Add an icon")}</span>
      <span class="set-desc">{t("A picture, named, for every device in the workspace. Find it by its name in any icon picker.")}</span>
    </div>
    <input bind:this={fileInput} type="file" accept="image/*" hidden onchange={add} />
    <button class="btn small" disabled={adding} onclick={() => fileInput.click()}>
      {#if adding}<Icon name="loader-circle" size={14} class="spin" />{t("Adding…")}{:else}<Icon name="upload" size={14} />{t("Upload…")}{/if}
    </button>
  </div>
  {#if problem && problem.id === null}<p class="form-error" role="alert">{problem.message}</p>{/if}
  {#if library.icons.length === 0}
    <p class="set-desc icon-library-empty">{t("No icons yet. Upload one here, or in any icon picker's Upload tab with “Add to workspace icon library” ticked.")}</p>
  {:else}
    <ul class="icon-library" aria-label={t("Icons")}>
      {#each library.icons as icon (icon.id)}
        <li class="icon-library-row">
          <span class="icon-library-pic"><PageIcon icon={{ type: "image", file: icon.file }} size={24} /></span>
          {#if editing?.id === icon.id}
            <span class="icon-library-name editing">
              <span aria-hidden="true">:</span>
              <!-- svelte-ignore a11y_autofocus -->
              <input
                class="input"
                aria-label={t("Name of {icon}", { icon: `:${icon.name}:` })}
                bind:value={editing.name}
                maxlength="40"
                autofocus
                autocomplete="off"
                autocorrect="off"
                autocapitalize="off"
                spellcheck="false"
                onkeydown={(e) => keys(e, icon)}
                onblur={() => void rename(icon)}
              />
              <span aria-hidden="true">:</span>
            </span>
          {:else}
            <span class="icon-library-name">:{icon.name}:</span>
          {/if}
          <span class="icon-library-actions">
            <button class="btn small ghost" aria-label={t("Rename {icon}", { icon: `:${icon.name}:` })} onclick={() => ((editing = { id: icon.id, name: icon.name }), (problem = null))}>
              <Icon name="pencil" size={14} />{t("Rename")}
            </button>
            <button class="btn small ghost danger" aria-label={t("Remove {icon}", { icon: `:${icon.name}:` })} onclick={() => void remove(icon)}>
              <Icon name="trash-2" size={14} />{t("Remove")}
            </button>
          </span>
          {#if problem?.id === icon.id}<p class="form-error icon-library-problem" role="alert">{problem.message}</p>{/if}
        </li>
      {/each}
    </ul>
    <p class="set-desc">{t("Removing an icon takes it out of the library only: pages and callouts that use it keep it.")}</p>
  {/if}
</div>

<style>
  .icon-library {
    display: flex;
    flex-direction: column;
    margin: var(--space-2) 0;
    padding: 0;
    list-style: none;
  }

  .icon-library-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    min-height: 40px;
    padding: var(--space-1) var(--space-1);
    border-radius: var(--radius-sm);
  }

  @media (hover: hover) {
    .icon-library-row:hover {
      background: var(--bg-hover);
    }
  }

  .icon-library-pic {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
  }

  .icon-library-name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: var(--font-mono);
    font-size: var(--text-sm);
  }

  .icon-library-name.editing {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    color: var(--text-3);
  }

  .icon-library-name.editing .input {
    flex: 1;
    min-width: 0;
    font-family: var(--font-mono);
  }

  .icon-library-actions {
    display: flex;
    gap: var(--space-1);
  }

  .icon-library-problem {
    flex-basis: 100%;
    margin: 0 0 0 36px;
  }

  .icon-library-empty {
    margin-top: var(--space-2);
  }
</style>
