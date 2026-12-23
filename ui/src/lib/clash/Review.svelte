<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The lines of a page that two devices answered differently, each with its answers side by side.
  Every choice counts at once, on all devices, and can be taken back here. Closing it leaves the rest
  as it is: the page has all the answers, as lines of their own.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { Clash, PageId } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Modal from "../ui/Modal.svelte";
  import Line from "./Line.svelte";
  import { writtenBy } from "./words";

  let { client, page, onclose, onerror }: { client: CoreClient; page: PageId; onclose: () => void; onerror: (e: unknown) => void } = $props();

  type Item = {
    clash: Clash;
    /** Settled here: the answer kept (null for all), and what takes that back. */
    done: { keep: string | null; undo: string } | null;
    /** Settled on another device, or in the page, meanwhile: also where this device chose another. */
    gone: boolean;
    /** Then the answer that counts, if one was chosen. */
    kept: string | null;
  };
  let items = $state<Item[] | null>(null);
  let busy = $state(false);

  const open = $derived(items?.filter((i) => !i.done && !i.gone).length ?? 0);

  /** The ones shown stay where they are; what's new goes at the end. */
  async function load() {
    try {
      const { clashes: now, settled } = await client.pageClashes(page);
      const old = items ?? [];
      const shown = old.map((i): Item => {
        const same = now.find((c) => c.id === i.clash.id);
        if (same) return { clash: same, done: null, gone: false, kept: null };
        const kept = settled.get(i.clash.id) ?? null;
        // Another device may have chosen another, and that counts.
        return i.done?.keep === kept ? i : { clash: i.clash, done: null, gone: true, kept };
      });
      const known = new Set(old.map((i) => i.clash.id));
      items = [...shown, ...now.filter((c) => !known.has(c.id)).map((clash) => ({ clash, done: null, gone: false, kept: null }))];
    } catch (e) {
      onerror(e);
    }
  }

  onMount(() => {
    void load();
    return client.subscribe((event) => {
      if (!busy && (event.type === "clashesChanged" || event.type === "pageChanged") && event.page === page) void load();
    });
  });

  async function act(f: () => Promise<void>) {
    if (busy) return;
    busy = true;
    try {
      await f();
    } catch (e) {
      onerror(e);
    } finally {
      busy = false;
    }
    await load();
  }

  const settle = (item: Item, keep: string | null) =>
    act(async () => {
      const undo = await client.settleClash(page, item.clash.id, keep);
      item.done = { keep, undo };
    });

  const undo = (item: Item) =>
    act(async () => {
      await client.unsettleClash(page, item.done!.undo);
      item.done = null;
    });
</script>

<Modal title={t("More than one version")} phone="full" class="clash-review" {onclose}>
  <div class="modal-body">
    {#if items}
      <p class="clash-intro">
        {open > 0
          ? t("These lines were written in two places at once, so the page has every version. Keep the one that's right, or all of them.")
          : t("That was all of them.")}
      </p>
      {#each items as item, i (item.clash.id)}
        {@const { clash, done, gone } = item}
        <section class="clash" class:settled={!!done || gone} aria-label={clash.under ?? t("A line")}>
          {#if clash.under && clash.under !== items[i - 1]?.clash.under}<h3 class="clash-under">{clash.under}</h3>{/if}
          <div class="clash-answers">
            {#each clash.answers as answer (answer.id)}
              {@const kept = done ? done.keep === null || done.keep === answer.id : item.kept === answer.id}
              <div class="clash-answer" class:kept class:dropped={!kept && (!!done || gone)}>
                <span class="clash-who">{writtenBy(answer)}</span>
                <Line kind={answer.kind} spans={answer.spans} />
                <!-- The button keeps its place once it's settled, so nothing below moves. -->
                <div class="clash-act">
                  <button class="btn small" class:away={!!done || gone} disabled={busy || !!done || gone} onclick={() => settle(item, answer.id)}>{t("Keep this")}</button>
                  {#if kept}<span class="clash-kept"><Icon name="check" size={14} />{t("Kept")}</span>{/if}
                </div>
              </div>
            {/each}
          </div>
          <div class="clash-foot">
            {#if done}
              <button class="btn small ghost" disabled={busy} onclick={() => undo(item)}>{t("Undo")}</button>
            {:else if gone}
              <span class="clash-gone">{t("Settled on the page or on another device.")}</span>
            {:else}
              <button class="btn small ghost" disabled={busy} onclick={() => settle(item, null)}
                >{plural(clash.answers.length - 1, "Keep both", "Keep all")}</button
              >
            {/if}
          </div>
        </section>
      {/each}
    {/if}
  </div>
  <div class="modal-foot">
    <span class="modal-foot-text">{open > 0 ? plural(open, "{n} line left", "{n} lines left") : ""}</span>
    <button class="btn {open === 0 ? 'primary' : ''}" onclick={onclose}>{t("Done")}</button>
  </div>
</Modal>
