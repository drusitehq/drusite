<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A cell's value as it shows: chips for options and people, a checkbox, links to rows, and web
  and email links that open where the person reads them (the system's browser or mail app, in the
  apps) rather than starting an edit.
-->
<script lang="ts">
  import type { Cell, FileRef, PageId, Person, PropertyDef } from "../../core/types";
  import { attachmentUrl } from "../../editor/attachments";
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
    who = (p) => p,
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
    /** A person as the workspace knows them (their name as a member, not as they were kept). */
    who?: (p: Person) => Person;
  } = $props();

  const v = $derived(cell?.value ?? null);

  /** A file's click opens it: a link where the person reads it, a kept file as a download. */
  async function openFile(e: MouseEvent, f: FileRef) {
    e.stopPropagation();
    e.preventDefault();
    if (f.url) return onweb ? onweb(f.url) : void window.open(f.url, "_blank", "noopener,noreferrer");
    if (!f.blob) return;
    const a = document.createElement("a");
    a.href = await attachmentUrl(f.blob, "");
    a.download = f.name;
    a.click();
  }

  /** A link's click opens it, and only it: the cell around it doesn't start an edit. */
  function follow(e: MouseEvent, href: string) {
    e.stopPropagation();
    if (!onweb || e.button !== 0) return;
    e.preventDefault();
    onweb(href);
  }
</script>

{#snippet person(p: Person)}
  {#if p.agent}
    <!-- An agent (Created by, Last edited by): its name, with the agent's icon, as Members shows it. -->
    <span class="person agent" title={t("{name} (agent)", { name: p.name })}
      ><span class="person-avatar agent-avatar" aria-hidden="true"><Icon name="bot" size={12} /></span><span class="person-name">{p.name}</span></span
    >
  {:else}
    <span class="person" title={p.email && p.email !== p.name ? p.email : undefined}
      ><span class="person-avatar" aria-hidden="true">{(p.name || p.email || "?").trim()[0]!.toUpperCase()}</span><span class="person-name">{p.name}</span></span
    >
  {/if}
{/snippet}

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
{:else if (v && v.type === "people") || cell?.computed?.type === "person"}
  {@const list = (v?.type === "people" ? v.value : cell?.computed?.type === "person" ? [cell.computed.value] : []).map(who)}
  <span class="chips people-chips" class:wrap title={list.length > max ? list.map((p) => p.name).join(", ") : undefined}>
    {#each list.slice(0, max) as p (p.id)}
      {@render person(p)}
    {/each}
    <!-- How many more, always in sight: the names give up their room first. -->
    {#if list.length > max}<span class="person-more">+{list.length - max}</span>{/if}
  </span>
{:else if cell && cell.pages.length}
  <span class="chips" class:wrap>
    {#each cell.pages as p (p.id)}
      <button
        class="row-link"
        onclick={(e) => {
          e.stopPropagation();
          onopen?.(p.id);
        }}><Icon name="file-text" size={14} /><span class="row-link-title">{p.title || t("Untitled")}</span></button
      >
    {/each}
  </span>
{:else if v && v.type === "files"}
  <span class="chips" class:wrap>
    {#each v.value as f, i (i)}
      <a class="file-chip" href={f.url ?? "#"} title={f.name} rel="noopener noreferrer" onclick={(e) => openFile(e, f)}><Icon name="paperclip" size={12} /><span>{f.name}</span></a>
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
