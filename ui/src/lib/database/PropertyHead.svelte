<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The top of a property's form, a database's (PropertyForm) and a page's (Properties): the type's
  icon in a square button beside the name, then the type as a row. Either opens the type list.
-->
<script lang="ts" generics="T extends string">
  import { t } from "../i18n/i18n";
  import type { IconName } from "../icons/icons";
  import Icon from "../ui/Icon.svelte";
  import PickList from "../ui/PickList.svelte";

  let {
    name = $bindable(),
    types,
    type,
    icon,
    typeLabel,
    locked = false,
    ontype,
  }: {
    name: string;
    /** The types to pick from, in groups. */
    types: { label?: string; options: { value: T; label: string; icon: IconName }[] }[];
    type: T;
    icon: IconName;
    typeLabel: string;
    /** The type can't change (a database's title): no type row, and the icon is only an icon. */
    locked?: boolean;
    ontype: (type: T) => void;
  } = $props();

  let iconButton = $state<HTMLButtonElement | null>(null);
  let typeButton = $state<HTMLButtonElement | null>(null);
  /** What the type list was opened from, while it's open. */
  let from = $state<HTMLElement | null>(null);

  function toggle(e: MouseEvent) {
    from = from ? null : (e.currentTarget as HTMLElement);
  }

  // As a select's: Down or Up opens the list.
  function key(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    from = e.currentTarget as HTMLElement;
  }
</script>

<div class="prop-form-head">
  {#if locked}
    <span class="prop-form-icon" aria-hidden="true"><Icon name={icon} /></span>
  {:else}
    <button
      bind:this={iconButton}
      type="button"
      class="prop-form-icon"
      aria-label={t("Change type")}
      title={t("Change type")}
      aria-haspopup="listbox"
      aria-expanded={!!from && from === iconButton}
      onclick={toggle}
      onkeydown={key}
    >
      <Icon name={icon} />
    </button>
  {/if}
  <input class="input" data-autofocus placeholder={t("Property name")} aria-label={t("Property name")} bind:value={name} />
</div>
{#if !locked}
  <div class="prop-setting">
    <span class="prop-setting-label" aria-hidden="true">{t("Type")}</span>
    <button
      bind:this={typeButton}
      type="button"
      class="select prop-type"
      aria-label={t("Type")}
      aria-haspopup="listbox"
      aria-expanded={!!from && from === typeButton}
      onclick={toggle}
      onkeydown={key}
    >
      <Icon name={icon} />
      <span class="select-value">{typeLabel}</span>
      <Icon name="chevron-down" size={14} />
    </button>
  </div>
{/if}
{#if from}
  <PickList anchor={from} label={t("Property type")} searchLabel={t("Search for a type")} groups={types} value={type} onpick={ontype} onclose={() => (from = null)} />
{/if}
