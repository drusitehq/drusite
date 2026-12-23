<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  On a page with lines that two devices answered differently: says how many, and opens them side by
  side. Nothing waits for it. It goes once they're settled, there or by editing the page.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId } from "../../core/types";
  import { plural, t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";

  let { client, page, readOnly = false, onerror }: { client: CoreClient; page: PageId; readOnly?: boolean; onerror: (e: unknown) => void } = $props();

  let count = $state(0);
  let reviewing = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  async function look() {
    try {
      count = (await client.pageClashes(page)).clashes.length;
    } catch {
      // The page is gone, or on its way: there's nothing to say about it.
      count = 0;
    }
  }

  function soon(ms: number) {
    clearTimeout(timer);
    timer = setTimeout(look, ms);
  }

  onMount(() => {
    void look();
    const stop = client.subscribe((event) => {
      if ((event.type === "clashesChanged" || event.type === "pageChanged") && event.page === page) soon(50);
    });
    // Settled by hand: a line deleted, or made the same.
    const edited = () => {
      if (count > 0) soon(600);
    };
    window.addEventListener("keyup", edited);
    window.addEventListener("pointerup", edited);
    return () => {
      clearTimeout(timer);
      stop();
      window.removeEventListener("keyup", edited);
      window.removeEventListener("pointerup", edited);
    };
  });
</script>

{#if count > 0}
  <div class="same-day clashes-note" role="note">
    <Icon name="info" size={16} />
    <span class="same-day-text">{plural(count, "A line has more than one version.", "{n} lines have more than one version.")}</span>
    {#if !readOnly}
      <span class="same-day-actions">
        <button class="btn small" onclick={() => (reviewing = true)}>{t("Review")}</button>
      </span>
    {/if}
  </div>
{/if}
{#if reviewing}
  {#await import("./Review.svelte") then { default: Review }}
    <Review {client} {page} {onerror} onclose={() => ((reviewing = false), void look())} />
  {/await}
{/if}
