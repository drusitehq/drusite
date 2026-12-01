<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A page's description, under its title: a line or two, saved as it's typed. Shown when there is
  one, or once Add description is chosen.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageInfo } from "../../core/types";

  let {
    client,
    info,
    readOnly = false,
    focus = false,
    ondone,
    onenter,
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
    onerror: (e: unknown) => void;
  } = $props();

  let field = $state<HTMLTextAreaElement>(null!);
  let draft = $state("");
  let typing = $state(false);
  let saving: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    if (saving === undefined && !typing) draft = info.description;
  });

  function fit() {
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${field.scrollHeight}px`;
  }

  $effect(() => {
    void draft;
    fit();
  });

  function save() {
    clearTimeout(saving);
    saving = setTimeout(flush, 400);
  }

  async function flush() {
    clearTimeout(saving);
    saving = undefined;
    try {
      await client.setPageDescription(info.id, draft);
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
    fit();
    if (focus) field.focus();
    return () => {
      if (saving !== undefined) void flush();
    };
  });
</script>

<textarea
  bind:this={field}
  class="page-description"
  rows="1"
  placeholder="Add a description"
  aria-label="Page description"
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
