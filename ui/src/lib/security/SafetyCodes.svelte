<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Safety codes on Members (docs/phase11.md §3.6): each person whose keys this device knows, their
  code to compare in person or on a call, "Mark as verified", and a warning when their keys
  changed in a way this device couldn't follow, which only accepting clears.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import { reportError } from "../../core/errors";
  import type { KeyedPerson } from "../../core/types";
  import { t } from "../i18n/i18n";

  let { client, members }: { client: CoreClient; members: { user: string; name: string; you: boolean }[] } = $props();

  let people = $state<KeyedPerson[]>([]);
  let open = $state<string | null>(null);

  async function load() {
    people = (await client.e2ee({ type: "e2eePeople" }, "e2eePeople")).people;
  }

  let problem = $state<string | null>(null);

  /** Says yes (or not any more) to the code shown, and no other: the core refuses if their keys
   *  changed since, and the new code shows instead. */
  async function trust(person: KeyedPerson, verified: boolean) {
    problem = null;
    try {
      await client.e2ee({ type: "e2eeTrust", user: person.user, verified, code: person.safetyCode }, "done");
    } catch (e) {
      problem = reportError(e);
    }
    await load();
  }

  onMount(() => void load().catch(() => {}));

  const shown = $derived(
    members
      .filter((m) => !m.you)
      .map((m) => ({ ...m, person: people.find((p) => p.user === m.user) }))
      .filter((m) => m.person),
  );
</script>

{#if shown.length}
  <div class="set-group" data-testid="safety-codes">
    <h3 class="set-title">{t("Safety codes")}</h3>
    <p class="set-desc">{t("Compare someone's code with what their own device shows, to know their keys are really theirs.")}</p>
    {#if problem}<p class="field-error">{problem}</p>{/if}
    {#each shown as m (m.user)}
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">
            {m.name}
            {#if m.person!.changed}<span class="badge danger">{t("Safety code changed")}</span>
            {:else if m.person!.verified}<span class="badge">{t("Verified")}</span>{/if}
          </span>
          {#if open === m.user || m.person!.changed}
            <span class="safety-code small">{m.person!.safetyCode}</span>
          {/if}
          {#if m.person!.changed}
            <span class="set-desc">
              {t("Their keys were replaced without being signed by their old ones.")}
              {t("Nothing is shared with them until you accept the new code, after checking it with them.")}
            </span>
          {/if}
        </div>
        {#if m.person!.changed}
          <button class="btn small" onclick={() => trust(m.person!, true)}>{t("Accept and verify")}</button>
        {:else if open === m.user}
          <button class="btn small" onclick={() => trust(m.person!, !m.person!.verified)}>{m.person!.verified ? t("Unmark") : t("Mark as verified")}</button>
        {:else}
          <button class="btn small ghost" onclick={() => (open = m.user)}>{t("Show code")}</button>
        {/if}
      </div>
    {/each}
  </div>
{/if}
