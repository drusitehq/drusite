<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  The recovery key's 24 words, shown once (docs/phase11.md §3.2): copy them or save them as a file,
  then type three of them back. The words are never shown again: the device doesn't keep them.
-->
<script lang="ts">
  import { reportError } from "../../core/errors";
  import Icon from "../ui/Icon.svelte";

  let {
    words,
    server,
    email,
    ondone,
  }: { words: string; server: string | null; email: string | null; ondone: (checked: boolean) => void } = $props();

  const list = $derived(words.split(" "));
  /** The words asked for back: the 3rd, 11th and 20th. */
  const asked = [3, 11, 20];
  let checking = $state(false);
  let typed = $state<string[]>(["", "", ""]);
  let copied = $state(false);
  let problem = $state<string | null>(null);

  const right = $derived(asked.every((n, i) => (typed[i] ?? "").trim().toLowerCase() === list[n - 1]));

  async function copy() {
    try {
      await navigator.clipboard.writeText(words);
      copied = true;
    } catch (e) {
      problem = reportError(e);
    }
  }

  function save() {
    const text =
      "Drusite recovery key\n\n" +
      (server ? `Server: ${server}\n` : "") +
      (email ? `Account: ${email}\n` : "") +
      "\n" +
      list.map((w, i) => `${String(i + 1).padStart(2, " ")}. ${w}`).join("\n") +
      "\n\nThis opens your end-to-end encrypted workspaces if every device is gone.\n" +
      "Keep it somewhere safe, such as a password manager. Anyone with it, and your sign-in, can read them.\n";
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
    a.download = "Drusite recovery key.txt";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
</script>

{#if !checking}
  <div class="form-card recovery" data-testid="recovery-words">
    <p class="set-label">Save your recovery key</p>
    <p class="set-desc">
      It's the one key that opens your encrypted workspaces if every device is gone. Neither Drusite nor your server can
      recover it, and it won't be shown again.
    </p>
    <ol class="recovery-words" aria-label="Recovery key">
      {#each list as word, i (i)}
        <li><span class="recovery-n">{i + 1}</span>{word}</li>
      {/each}
    </ol>
    {#if problem}<p class="field-error">{problem}</p>{/if}
    <div class="button-row form-actions">
      <button class="btn ghost" onclick={copy}><Icon name={copied ? "check" : "copy"} size={15} />{copied ? "Copied" : "Copy"}</button>
      <button class="btn ghost" onclick={save}><Icon name="download" size={15} />Save as a file</button>
      <button class="btn primary" onclick={() => (checking = true)}>I've saved it</button>
    </div>
  </div>
{:else}
  <form
    class="form-card recovery"
    data-testid="recovery-check"
    onsubmit={(e) => {
      e.preventDefault();
      if (right) ondone(true);
    }}
  >
    <p class="set-label">Check your recovery key</p>
    <p class="set-desc">Type these words from it.</p>
    {#each asked as n, i (n)}
      <div class="field">
        <label for="recovery-check-{n}">Word {n}</label>
        <input id="recovery-check-{n}" class="input" autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={typed[i]} />
      </div>
    {/each}
    <div class="button-row form-actions">
      <button type="button" class="btn ghost" onclick={() => (checking = false)}>Show the words again</button>
      <button type="button" class="btn ghost" onclick={() => ondone(false)}>Skip</button>
      <button type="submit" class="btn primary" disabled={!right}>Check</button>
    </div>
  </form>
{/if}
