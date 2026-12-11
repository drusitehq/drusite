<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A cell's value as it shows: chips for options and people, a checkbox, links to rows, and web
  and email links that open where the person reads them (the system's browser or mail app, in the
  apps) rather than starting an edit.
-->
<script lang="ts">
  import type { Cell, PageId, PropertyDef } from "../../core/types";
  import type { IconName } from "../icons/icons";
  import Icon from "../ui/Icon.svelte";
  import { option } from "./util";
  import { language, t } from "../i18n/i18n";
  import { showDate } from "./dates";

  let {
    prop,
    cell,
    onopen,
    ontoggle,
    wrap = false,
    max = Infinity,
    link = null,
    onweb,
  }: {
    prop: PropertyDef;
    cell: Cell | undefined;
    onopen?: (page: PageId) => void;
    /** A checkbox was clicked. */
    ontoggle?: (checked: boolean) => void;
    wrap?: boolean;
    /** At most this many people show; the rest are "+N". */
    max?: number;
    /** How a link shows, instead of its address (a meeting's event, its call). */
    link?: { label: string; icon: IconName } | null;
    /** Opens a web or email link (the apps hand it to the system); a plain link without it. */
    onweb?: (href: string) => void;
  } = $props();

  const v = $derived(cell?.value ?? null);

  /** A link's click opens it, and only it: the cell around it doesn't start an edit. */
  function follow(e: MouseEvent, href: string) {
    e.stopPropagation();
    if (!onweb || e.button !== 0) return;
    e.preventDefault();
    onweb(href);
  }
</script>

{#if cell?.error}
  <span class="cell-error" title={cell.error}><Icon name="circle-alert" size={14} /> {t("Error")}</span>
{:else if prop.kind.type === "checkbox"}
  <input
    type="checkbox"
    class="checkbox"
    aria-label={prop.name}
    checked={v?.type === "checkbox" && v.value}
    disabled={!ontoggle}
    onclick={(e) => {
      e.stopPropagation();
      ontoggle?.((e.currentTarget as HTMLInputElement).checked);
    }}
  />
{:else if v && (v.type === "select" || v.type === "status")}
  {@const o = option(prop, v.value)}
  {#if o}<span class="chip tag-{o.color}" class:status-chip={v.type === "status"}>{#if v.type === "status"}<span class="status-dot"></span>{/if}{o.name}</span>{/if}
{:else if v && v.type === "multiSelect"}
  <span class="chips" class:wrap>
    {#each v.value as id (id)}
      {@const o = option(prop, id)}
      {#if o}<span class="chip tag-{o.color}">{o.name}</span>{/if}
    {/each}
  </span>
{:else if v && v.type === "people"}
  <span class="chips people-chips" class:wrap title={v.value.length > max ? v.value.map((p) => p.name).join(", ") : undefined}>
    {#each v.value.slice(0, max) as p (p.id)}
      <span class="person"><span class="person-avatar" aria-hidden="true">{(p.name || p.email || "?").trim()[0]!.toUpperCase()}</span><span class="person-name">{p.name}</span></span>
    {/each}
    {#if v.value.length > max}<span class="person-more">+{v.value.length - max}</span>{/if}
  </span>
{:else if cell && cell.pages.length}
  <span class="chips" class:wrap>
    {#each cell.pages as p (p.id)}
      <button
        class="row-link"
        onclick={(e) => {
          e.stopPropagation();
          onopen?.(p.id);
        }}><Icon name="file-text" size={14} />{p.title || t("Untitled")}</button
      >
    {/each}
  </span>
{:else if v && v.type === "url" && link}
  <a class="cell-link cell-link-named" href={v.value} target="_blank" rel="noopener noreferrer" title={v.value} onclick={(e) => follow(e, v.value)}
    ><Icon name={link.icon} size={14} /><span>{link.label}</span></a
  >
{:else if v && v.type === "url"}
  <a class="cell-link" class:wrap href={v.value} target="_blank" rel="noopener noreferrer" title={v.value} onclick={(e) => follow(e, v.value)}>{v.value}</a>
{:else if v && v.type === "email"}
  <a class="cell-link" class:wrap href="mailto:{v.value}" title={v.value} onclick={(e) => follow(e, `mailto:${v.value}`)}>{v.value}</a>
{:else if cell?.computed?.type === "bool"}
  <input type="checkbox" class="checkbox" aria-label={prop.name} checked={cell.computed.value} disabled />
{:else if v && v.type === "date" && language() !== "en"}
  <!-- The core writes a date's text in English; in another language it's written here. -->
  <span class="cell-text" class:wrap>{showDate(v.value)}</span>
{:else}
  <span class="cell-text" class:wrap class:number={v?.type === "number" || cell?.computed?.type === "number"}>{cell?.text ?? ""}</span>
{/if}
