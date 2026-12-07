<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A meeting's transcription settings, from the sliders by Start transcribing: the model that
  transcribes, the one that summarizes when asked, the language, whether to record the computer's
  sound too (desktop apps), Upload a recording, and one line saying where the audio goes. Kept on
  this device for every meeting.
-->
<script lang="ts">
  import type { CoreClient } from "../../core/client";
  import ModelMenu from "../ai/ModelMenu.svelte";
  import { type Catalog, findModel, forUse } from "../ai/catalog";
  import Icon from "../ui/Icon.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { type Choice, prefs, summarisers } from "./session.svelte";

  let {
    client,
    catalog,
    choice,
    canComputer,
    note = null,
    uploads = true,
    onchange,
    onupload,
    onsettings,
  }: {
    client: CoreClient;
    catalog: Catalog | null;
    choice: Choice | null;
    canComputer: boolean;
    /** Why they were opened ("Choose a model to …"). */
    note?: string | null;
    /** Whether to offer Upload a recording (the new-meeting sheet has its own button). */
    uploads?: boolean;
    onchange: (c: Choice) => void;
    onupload: () => void;
    onsettings: () => void;
  } = $props();

  let computerSound = $state(prefs.computerSound);
  /** A phone's browser stops recording when it's switched away from. */
  const phoneBrowser = $derived(!client.recorder && /Android|iPhone|iPad/.test(navigator.userAgent));

  const transcribers = $derived(catalog ? forUse(catalog.groups, "transcription") : []);
  const chats = $derived(catalog ? summarisers(catalog, choice?.transcription ?? null) : []);
  const here = $derived(choice?.transcription.startsWith("device:") ?? false);

  function set(c: Partial<Choice>) {
    const next: Choice = { transcription: "", summaries: null, language: null, ...choice, ...c };
    // A summary model in the other place gives way to the first that fits.
    if (catalog && !findModel(summarisers(catalog, next.transcription), next.summaries)) next.summaries = summarisers(catalog, next.transcription)[0]?.models[0]?.ref ?? null;
    prefs.transcription = next.transcription || null;
    prefs.summaries = next.summaries;
    prefs.language = next.language ?? "";
    onchange(next);
  }

  function where(ref: string | null): string {
    if (!catalog || !ref) return "";
    const found = findModel(catalog.groups, ref);
    if (!found) return "";
    const g = found.group;
    return g.place === "server" ? `${g.name} (your server)` : g.place === "account" ? `${g.name} (your account)` : `${g.name} (this device)`;
  }

  const LANGUAGES: { value: string; label: string }[] = [
    { value: "", label: "Detect" },
    ...(
      [
        ["en", "English"],
        ["de", "German"],
        ["es", "Spanish"],
        ["fr", "French"],
        ["hi", "Hindi"],
        ["it", "Italian"],
        ["ja", "Japanese"],
        ["ko", "Korean"],
        ["nl", "Dutch"],
        ["pl", "Polish"],
        ["pt", "Portuguese"],
        ["ru", "Russian"],
        ["sv", "Swedish"],
        ["ta", "Tamil"],
        ["te", "Telugu"],
        ["tr", "Turkish"],
        ["uk", "Ukrainian"],
        ["zh", "Chinese"],
      ] as const
    ).map(([value, label]) => ({ value, label })),
  ];
</script>

<div class="meeting-settings-body">
  {#if note}<p class="meeting-settings-note" role="status">{note}</p>{/if}
  {#if !catalog}
    <p class="set-desc">Checking your models…</p>
  {:else if transcribers.length === 0}
    <p class="set-desc">No provider here transcribes audio. OpenAI, Mistral, Google and most self-hosted Whisper servers do.</p>
    <button class="btn small" onclick={onsettings}>Add a provider</button>
  {:else}
    <div class="meeting-setting">
      <span class="meeting-setting-label">Transcribe with</span>
      <ModelMenu groups={transcribers} boxed label="Transcribe with" value={choice?.transcription || null} onpick={(r) => set({ transcription: r })} />
    </div>
    <div class="meeting-setting">
      <span class="meeting-setting-label">Summarize with</span>
      {#if chats.length}
        <ModelMenu groups={chats} boxed label="Summarize with" value={choice?.summaries ?? null} onpick={(r) => set({ summaries: r })} />
      {:else}
        <span class="set-desc">No chat model {here ? "on this device" : "on your server or in your account"}.</span>
      {/if}
    </div>
    <div class="meeting-setting">
      <span class="meeting-setting-label">Language</span>
      <Select label="Language" boxed value={choice?.language ?? ""} options={LANGUAGES} onchange={(v) => set({ language: v || null })} />
    </div>
    {#if canComputer}
      <div class="meeting-setting">
        <label class="meeting-setting-label" for="meeting-computer-sound">Record the computer's sound</label>
        <Switch
          id="meeting-computer-sound"
          checked={computerSound}
          onchange={(on) => {
            computerSound = on;
            prefs.computerSound = on;
          }}
        />
      </div>
      <p class="set-desc meeting-setting-help">For calls on headphones: the other side is recorded too, with your microphone.</p>
    {/if}
    <p class="set-desc meeting-where">
      The audio is saved with the meeting's page. It's sent to {where(choice?.transcription ?? null) || "the model you choose"} to transcribe{#if choice?.summaries}, and
        a summary is written by {where(choice.summaries)} when you ask for one{/if}.
      {#if here}Runs on this device: keep Drusite open until it's done.{/if}
      {#if phoneBrowser}In a phone's browser, recording stops if you switch apps or lock the phone.{/if}
    </p>
  {/if}
  {#if uploads}
    <div class="meeting-settings-foot">
      <button class="menu-item meeting-upload" onclick={onupload}><Icon name="upload" size={16} />Upload a recording…</button>
    </div>
  {/if}
</div>
