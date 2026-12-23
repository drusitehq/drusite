<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  On a journal entry whose day has another one: says so, and makes one of them. Two devices writing
  in the same day make one entry, but older apps each made their own, and a Date can be changed to a
  day that has one already. Only one of them shows as Today, so the other would seem lost.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo } from "../../core/types";
  import { sameDay } from "../../journal/entries";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";

  let {
    client,
    page,
    pages,
    readOnly = false,
    onselect,
    onerror,
    ondelete,
  }: {
    client: CoreClient;
    page: PageInfo;
    pages: PageInfo[];
    readOnly?: boolean;
    onselect: (id: PageId) => void;
    onerror: (e: unknown) => void;
    /** Moves a page to the trash, with the app's Undo. */
    ondelete?: (pages: PageId | PageId[]) => void | Promise<void>;
  } = $props();

  const others = $derived(sameDay(page, pages));

  let busy = $state(false);
  let comparing = $state(false);

  /** One of the two is enough. */
  async function keep(id: PageId, drop: PageId) {
    comparing = false;
    if (id !== page.id) onselect(id);
    await ondelete?.(drop);
  }

  /** Into the one Today shows: the oldest. */
  async function join() {
    const all = [page, ...others].map((p) => p.id).sort();
    const into = all[0]!;
    busy = true;
    comparing = false;
    try {
      for (const from of all.slice(1)) await client.joinJournalEntries(into, from);
      if (into !== page.id) onselect(into);
      window.dispatchEvent(new CustomEvent("drusite:notice", { detail: t("They're one entry now. The other one is in the trash.") }));
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
  }
</script>

{#if others.length > 0}
  <div class="same-day" role="note">
    <Icon name="info" size={16} />
    <span class="same-day-text">{plural(others.length, "There's another entry for this day.", "There are {n} other entries for this day.")}</span>
    <span class="same-day-actions">
      <button class="btn small ghost" onclick={() => onselect(others[0]!.id)}>{t("Open it")}</button>
      {#if !readOnly}
        <button class="btn small ghost" onclick={() => (comparing = true)}>{t("Compare")}</button>
      {/if}
      {#if !readOnly}
        <button class="btn small" disabled={busy} onclick={join}>{t("Bring them together")}</button>
      {/if}
    </span>
  </div>
{/if}
{#if comparing && others.length > 0}
  {#await import("../clash/Compare.svelte") then { default: Compare }}
    <Compare {client} left={page.id} right={others[0]!.id} title={page.title} onkeep={keep} onjoin={join} onclose={() => (comparing = false)} {onerror} />
  {/await}
{/if}
