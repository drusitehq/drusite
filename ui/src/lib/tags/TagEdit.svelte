<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- A tag's name and colour, and taking it off every page: from its "…" on the Tags screen. -->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageInfo } from "../../core/types";
  import { COLORS, colorName } from "../database/util";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { MAX_TAG, allTags, cleanTag, tagKey, type TagCount } from "./tags";

  let {
    client,
    anchor,
    tag,
    pages,
    onrenamed,
    onclose,
    onerror,
  }: {
    client: CoreClient;
    anchor: HTMLElement;
    tag: TagCount;
    pages: PageInfo[];
    /** It goes by another name now, or is gone (null). */
    onrenamed: (name: string | null) => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let name = $state(tag.name);
  let removing = $state(false);
  const typed = $derived(cleanTag(name));
  /** Another tag of the name typed: the two would become one. */
  const other = $derived(tagKey(name) === tagKey(tag.name) ? undefined : allTags(pages).find((x) => tagKey(x.name) === tagKey(name)));

  async function rename(e: SubmitEvent) {
    e.preventDefault();
    if (!typed || typed === tag.name) return onclose();
    try {
      await client.renameTag(tag.name, typed);
      onrenamed(other?.name ?? typed);
      onclose();
    } catch (e) {
      onerror(e);
    }
  }

  async function remove() {
    try {
      await client.removeTag(tag.name);
      onrenamed(null);
      onclose();
    } catch (e) {
      onerror(e);
    }
  }
</script>

<Popover {anchor} label={t("Edit tag")} {onclose}>
  <form class="tag-edit" onsubmit={rename}>
    <input class="input" data-autofocus aria-label={t("Name")} maxlength={MAX_TAG} bind:value={name} autocomplete="off" autocapitalize="off" spellcheck="false" />
    {#if other}
      <p class="tag-edit-note">{t("There's a tag “{tag}” already. The two will become one.", { tag: other.name })}</p>
    {/if}
    {#if typed && typed !== tag.name}
      <button class="btn primary small" type="submit">{other ? t("Merge") : t("Rename")}</button>
    {/if}
    <div class="tag-colors" role="group" aria-label={t("Colour")}>
      {#each COLORS as c (c)}
        <button
          type="button"
          class="tag-color tag-{c}"
          aria-label={colorName(c)}
          title={colorName(c)}
          aria-pressed={tag.color === c}
          onclick={() => client.setTagColor(tag.name, c).catch(onerror)}>{#if tag.color === c}<Icon name="check" size={14} />{/if}</button
        >
      {/each}
    </div>
    {#if removing}
      <p class="tag-edit-note">{plural(tag.count, "{n} page loses this tag. The page stays.", "{n} pages lose this tag. The pages stay.")}</p>
      <div class="form-actions">
        <button class="btn ghost small" type="button" onclick={() => (removing = false)}>{t("Cancel")}</button>
        <button class="btn danger small" type="button" onclick={remove}>{t("Remove")}</button>
      </div>
    {:else}
      <button class="option-row tag-remove" type="button" onclick={() => (removing = true)}><Icon name="trash-2" size={16} />{t("Remove from every page")}</button>
    {/if}
  </form>
</Popover>
