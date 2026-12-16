<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A cell's value as it shows: chips for options and people, a checkbox, links to rows, and web,
  email and phone links that open where the person reads them (the system's browser, mail app or
  dialler, in the apps) rather than starting an edit. On a touch screen, where there's no pointer
  to bring up Edit, a link in a cell that can be edited opens the cell's editor instead, which
  has the link's Open in it.
-->
<script lang="ts">
  import type { Cell, FileRef, PageId, Person, PropertyDef } from "../../core/types";
  import { attachmentUrl } from "../../editor/attachments";
  import type { IconName } from "../icons/icons";
  import Icon from "../ui/Icon.svelte";
  import { isEmail, option, phoneLink, webAddress } from "./util";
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

  /** A touch screen: nothing hovers, so a cell's Edit button never shows. */
  const touch = window.matchMedia?.("(hover: none)").matches ?? false;

  /** A link's click opens it, and only it: the cell around it doesn't start an edit. On a touch
   *  screen, in a cell that edits (the table's and the row page's are buttons), the tap is the
   *  cell's instead: its editor opens, with the link's Open in it. */
  function follow(e: MouseEvent, href: string, named = false) {
    if (touch && !named && (e.currentTarget as HTMLElement).closest('.cell-btn[role="button"]')) return e.preventDefault();
    e.stopPropagation();
    if (!onweb || e.button !== 0) return;
    e.preventDefault();
    onweb(href);
  }

  /** A phone number's click dials it (the system asks first): `tel:` isn't the app's to open, so
   *  the link is followed as it is. */
  function dial(e: MouseEvent) {
    if (touch && (e.currentTarget as HTMLElement).closest('.cell-btn[role="button"]')) return e.preventDefault();
    e.stopPropagation();
  }

  /** A date worked out (Created time, a date formula or rollup), when it's one date. */
  const computedDate = $derived(!v && cell?.computed?.type === "date" ? cell.computed.value : null);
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

{#snippet dateText(text: string)}
  <!-- A range wraps only before its arrow, which leads its second line ("→ December 18, 2026"),
       so the two lines read as one range, not as a dangling arrow and a second date: each end, a
       time with its AM or PM, stays on one line. One date wraps where it must, but never between
       a time and its AM or PM. -->
  {@const ends = text.split(" → ")}
  <span class="cell-text" class:wrap
    >{#if wrap && ends.length === 2}<span class="date-end">{ends[0]}</span>{" "}<span class="date-end">→ {ends[1]}</span
      >{:else if wrap}{text.replace(/ (?=[AP]M\b)/g, " ")}{:else}{text}{/if}</span
  >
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
    {#each list.slice(0, max) as p, i (p.id)}
      {#if wrap && list.length > max && i === max - 1}
        <!-- Wrapping, "+N" goes to a new line with the last name, never on its own. -->
        <span class="person-tail">{@render person(p)}<span class="person-more">+{list.length - max}</span></span>
      {:else}
        {@render person(p)}
      {/if}
    {/each}
    <!-- How many more, always in sight: the names give up their room first. -->
    {#if !wrap && list.length > max}<span class="person-more">+{list.length - max}</span>{/if}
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
{:else if v && v.type === "url" && link && webAddress(v.value)}
  {@const href = webAddress(v.value)!}
  <a class="cell-link cell-link-named" {href} target="_blank" rel="noopener noreferrer" title={v.value} onclick={(e) => follow(e, href, true)}
    ><Icon name={link.icon} size={14} /><span>{link.label}</span></a
  >
{:else if v && v.type === "url" && webAddress(v.value)}
  <!-- An address kept without its scheme (typed before they were checked) still opens. -->
  {@const href = webAddress(v.value)!}
  <a class="cell-link" class:wrap {href} target="_blank" rel="noopener noreferrer" title={v.value} onclick={(e) => follow(e, href)}>{v.value}</a>
{:else if v && v.type === "email" && isEmail(v.value)}
  <a class="cell-link" class:wrap href="mailto:{v.value.trim()}" title={v.value} onclick={(e) => follow(e, `mailto:${v.value.trim()}`)}>{v.value}</a>
{:else if v && v.type === "phone" && phoneLink(v.value)}
  <a class="cell-link" class:wrap href={phoneLink(v.value)} title={v.value} onclick={dial}>{v.value}</a>
{:else if cell?.computed?.type === "bool"}
  <input type="checkbox" class="checkbox" aria-label={prop.name} checked={cell.computed.value} disabled />
{:else if v && v.type === "date"}
  <!-- The core writes a date's text in English; in another language it's written here. -->
  {@render dateText(language() !== "en" ? showDate(v.value) : (cell?.text ?? ""))}
{:else if computedDate}
  <!-- As a Date cell beside it: Created time and a date formula read the same way. -->
  {@render dateText(language() !== "en" ? showDate(computedDate) : (cell?.text ?? ""))}
{:else}
  <!-- Anything else is its text: an address that isn't one too, so its click edits it. -->
  <span class="cell-text" class:wrap class:number={v?.type === "number" || cell?.computed?.type === "number"}>{cell?.text ?? ""}</span>
{/if}
