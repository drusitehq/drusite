<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { MOODS } from "../journal/mood";
  import { t } from "./i18n/i18n";
  import Icon from "./ui/Icon.svelte";

  let {
    score,
    onpick,
    disabled = false,
  }: { score: number | null; onpick: (score: number | null) => void; /** On a locked entry. */ disabled?: boolean } = $props();
</script>

<div class="mood-picker" role="radiogroup" aria-label={t("Mood")}>
  {#each MOODS as m (m.score)}
    <button
      class="mood mood-{m.score}"
      class:picked={score === m.score}
      role="radio"
      aria-checked={score === m.score}
      aria-label={m.label}
      title={score === m.score ? t("{mood}: click to clear", { mood: m.label }) : m.label}
      {disabled}
      onclick={() => onpick(score === m.score ? null : m.score)}
    >
      <Icon name={m.icon} size={20} />
    </button>
  {/each}
</div>
