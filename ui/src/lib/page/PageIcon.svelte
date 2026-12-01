<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A page's icon wherever the page is named (the sidebar, breadcrumbs, links, search): its emoji, its
  uploaded picture, or else the icon for its kind. Decorative: the page's title carries the name.
-->
<script lang="ts">
  import type { PageIcon, PageKind } from "../../core/types";
  import { attachmentUrl } from "../../editor/attachments";
  import type { IconName } from "../icons/icons";
  import Icon from "../ui/Icon.svelte";

  let {
    icon,
    kind = "page",
    size = 16,
    fallback = undefined,
    class: cls = "",
  }: {
    icon: PageIcon | null | undefined;
    kind?: PageKind;
    size?: number;
    /** The icon without one of its own; `null` shows nothing. The kind's icon by default. */
    fallback?: IconName | null;
    class?: string;
  } = $props();

  const KIND: Record<PageKind, IconName> = {
    page: "file-text",
    journal: "calendar-days",
    database: "table-properties",
    canvas: "presentation",
  };

  let url = $state<string | null>(null);
  $effect(() => {
    url = null;
    if (icon?.type !== "image") return;
    let gone = false;
    attachmentUrl(icon.file.blob, icon.file.mime).then(
      (u) => !gone && (url = u),
      () => {},
    );
    return () => (gone = true);
  });

  const shown = $derived(fallback === undefined ? KIND[kind] : fallback);
</script>

{#if icon?.type === "emoji"}
  <span class="page-icon page-icon-emoji {cls}" style:--size="{size}px" aria-hidden="true">{icon.emoji}</span>
{:else if icon?.type === "image"}
  <span class="page-icon page-icon-image {cls}" style:--size="{size}px" aria-hidden="true">
    {#if url}<img src={url} alt="" draggable="false" />{/if}
  </span>
{:else if shown}
  <Icon name={shown} {size} class={cls} />
{/if}
