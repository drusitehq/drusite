<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!-- Choosing a page's cover: one of the app's gradients, or a picture of one's own. -->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import type { PageCover } from "../../core/types";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Popover from "../ui/Popover.svelte";
  import { GRADIENTS, keepPicture } from "./covers";

  let {
    client,
    anchor,
    cover,
    onpick,
    onclose,
    onerror,
  }: {
    client: CoreClient;
    anchor: HTMLElement;
    cover: PageCover | null;
    onpick: (cover: PageCover | null) => void;
    onclose: () => void;
    onerror: (e: unknown) => void;
  } = $props();

  let busy = $state(false);
  let problem = $state<string | null>(null);
  let fileInput = $state<HTMLInputElement>(null!);

  async function upload(e: Event) {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    (e.currentTarget as HTMLInputElement).value = "";
    if (!file) return;
    busy = true;
    problem = null;
    try {
      onpick({ image: { type: "image", file: await keepPicture(client, file, "cover") }, position: 50 });
    } catch (err) {
      if (err instanceof Error && !("code" in err)) problem = err.message;
      else onerror(err);
    } finally {
      busy = false;
    }
  }

  const current = $derived(cover?.image.type === "gradient" ? cover.image.name : null);
</script>

<Popover {anchor} label={t("Page cover")} width={372} {onclose}>
  <div class="cover-picker">
    <div class="cover-picker-head">
      <h4 class="emoji-group">{t("Gradients")}</h4>
      {#if cover}<button class="btn small ghost danger" onclick={() => onpick(null)}>{t("Remove")}</button>{/if}
    </div>
    <div class="cover-swatches" role="group" aria-label={t("Gradients")}>
      {#each GRADIENTS as g (g.name)}
        <button
          class="cover-swatch"
          class:current={current === g.name}
          style:background={g.css}
          aria-label={g.label}
          aria-pressed={current === g.name}
          title={g.label}
          onclick={() => onpick({ image: { type: "gradient", name: g.name }, position: 50 })}
        ></button>
      {/each}
    </div>
    <h4 class="emoji-group">{t("Your own")}</h4>
    <div class="picker-upload">
      <input bind:this={fileInput} type="file" accept="image/*" hidden onchange={upload} />
      <button class="btn" disabled={busy} onclick={() => fileInput.click()}>
        {#if busy}<Icon name="loader-circle" size={14} class="spin" />{t("Adding…")}{:else}<Icon name="upload" size={14} />{t("Upload a picture")}{/if}
      </button>
      <p class="picker-hint">{t("Wider than 1500 pixels works best. You can move it to show the part you want.")}</p>
      {#if problem}<p class="picker-problem" role="alert">{problem}</p>{/if}
    </div>
  </div>
</Popover>
