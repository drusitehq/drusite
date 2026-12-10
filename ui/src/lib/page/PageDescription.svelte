<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A page's description, under its title: a line or two, saved as it's typed. Shown when there is
  one, or once Add description is chosen.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId, PageInfo } from "../../core/types";
  import { t } from "../i18n/i18n";
  import { autosize } from "../ui/autosize";

  let {
    client,
    info,
    readOnly = false,
    focus = false,
    ondone,
    onenter,
    ensure,
    onerror,
  }: {
    client: CoreClient;
    info: PageInfo;
    readOnly?: boolean;
    /** Put the cursor in it when it appears (Add description was chosen). */
    focus?: boolean;
    /** It lost the focus. */
    ondone?: () => void;
    /** Enter: go on to the page's text. */
    onenter?: () => void;
    /** The page's ID, making it first if it isn't stored yet (a journal day not written in). */
    ensure?: () => Promise<PageId>;
    onerror: (e: unknown) => void;
  } = $props();

  let field = $state<HTMLTextAreaElement>(null!);
  let draft = $state("");
  let typing = $state(false);
  let saving: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    if (saving === undefined && !typing) draft = info.description;
  });

  function save() {
    clearTimeout(saving);
    saving = setTimeout(flush, 400);
  }

  async function flush() {
    clearTimeout(saving);
    saving = undefined;
    // Taken now: making a journal day's entry first is a wait, in which the field may show the
    // stored description again.
    const text = draft;
    try {
      await client.setPageDescription(ensure ? await ensure() : info.id, text);
    } catch (e) {
      onerror(e);
    }
  }

  function key(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      onenter?.();
    }
  }

  onMount(() => {
    if (focus) field.focus();
    return () => {
      if (saving !== undefined) void flush();
    };
  });
</script>

<textarea
  bind:this={field}
  use:autosize={draft}
  class="page-description"
  rows="1"
  placeholder={t("Add a description")}
  aria-label={t("Page description")}
  maxlength="2000"
  readonly={readOnly}
  bind:value={draft}
  oninput={save}
  onkeydown={key}
  onfocus={() => (typing = true)}
  onblur={() => {
    typing = false;
    if (saving !== undefined) void flush();
    ondone?.();
  }}
></textarea>
