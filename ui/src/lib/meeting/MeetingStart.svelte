<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Starting a meeting: Record or Upload a file, the models that transcribe and summarise it, its
  language, whether to record the computer's sound too (desktop apps), and one line saying where
  the audio and transcript go. The first time on a device, a word about consent comes first. A
  bottom sheet on phones. In a phone's browser, a line says recording stops when you switch apps.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient } from "../../core/client";
  import type { PageId } from "../../core/types";
  import ModelMenu from "../ai/ModelMenu.svelte";
  import { type Catalog, defaultRef, findModel, forUse, loadCatalog } from "../ai/catalog";
  import Icon from "../ui/Icon.svelte";
  import Modal from "../ui/Modal.svelte";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { type Choice, process, startRecording } from "./session.svelte";

  let {
    client,
    onstarted,
    onclose,
    onsettings,
  }: {
    client: CoreClient;
    /** The meeting's page, to open, and its title. */
    onstarted: (page: PageId, title: string) => void;
    onclose: () => void;
    onsettings: () => void;
  } = $props();

  const CONSENT = "drusite.meetings.consent";
  let consented = $state(localStorage.getItem(CONSENT) === "1");
  let catalog = $state<Catalog | null>(null);
  let transcription = $state<string | null>(null);
  let summaries = $state<string | null>(null);
  let language = $state("");
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);
  const COMPUTER = "drusite.meetings.computerSound";
  /** Whether this app can record the computer's sound (desktops). */
  let canComputer = $state(false);
  let computerSound = $state(localStorage.getItem(COMPUTER) === "1");
  /** A phone's browser stops recording when it's switched away from. */
  const phoneBrowser = $derived(!client.recorder && /Android|iPhone|iPad/.test(navigator.userAgent));

  onMount(() => {
    void client.recorder
      ?.abilities()
      .then((a) => (canComputer = a.computerSound))
      .catch(() => {});
    void loadCatalog(client).then((c) => {
      catalog = c;
      transcription = defaultRef(c, "transcription");
      summaries = defaultRef(c, "summaries");
    });
  });

  const transcribers = $derived(catalog ? forUse(catalog.groups, "transcription") : []);
  /** Both run in the same place: on this device, or on the server. */
  const here = $derived(transcription?.startsWith("device:") ?? false);
  const summarisers = $derived(
    catalog ? forUse(catalog.groups, "chat").filter((g) => (g.place === "device") === here) : [],
  );
  // A summary model from the other place gives way to the first that fits.
  $effect(() => {
    if (!catalog || !summaries) return;
    if (!findModel(summarisers, summaries)) summaries = summarisers[0]?.models[0]?.ref ?? null;
  });

  function where(ref: string | null): string {
    if (!catalog || !ref) return "";
    const found = findModel(catalog.groups, ref);
    if (!found) return "";
    const g = found.group;
    return g.place === "server" ? `${g.name} (your server)` : g.place === "account" ? `${g.name} (your account)` : `${g.name} (this device)`;
  }

  const line = $derived(
    transcription && summaries
      ? `Audio is saved with the page and synced to your server. It's sent to ${where(transcription)} to transcribe, and the transcript to ${where(summaries)} to summarise.`
      : "",
  );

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

  function title(now = new Date()): { title: string; at: string } {
    const date = now.toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" });
    const time = now.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    const pad = (n: number) => String(n).padStart(2, "0");
    const at = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}T${pad(now.getHours())}:${pad(now.getMinutes())}`;
    return { title: `Meeting, ${date}, ${time}`, at };
  }

  const choice = (): Choice | null =>
    transcription && summaries ? { transcription, summaries, language: language || null } : null;

  let made = "";
  async function newPage(t = title()): Promise<PageId> {
    const page = await client.startMeeting(t.title, t.at);
    made = page.title;
    return page.id;
  }

  async function record() {
    const c = choice();
    if (!c) return;
    busy = true;
    problem = null;
    try {
      const t = title();
      const page = await startRecording(client, t, () => newPage(t), c, canComputer && computerSound);
      onstarted(page, made);
      onclose();
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }

  async function upload(file: File | undefined) {
    const c = choice();
    if (!file || !c) return;
    busy = true;
    problem = null;
    try {
      const page = await newPage();
      onstarted(page, made);
      onclose();
      // The page shows how it goes from here.
      void process(client, page, file, c).catch(() => {});
    } catch (e) {
      problem = e instanceof Error ? e.message : String(e);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={consented ? "New meeting" : "Before you record"} onclose={onclose} size="sm" class="meeting-start">
  {#if !consented}
    <div class="modal-body meeting-consent">
      <p>
        <strong>Tell everyone in the meeting that you're recording.</strong> In many places the law requires their consent.
      </p>
      <p>
        The audio is saved with the meeting page and synced to your server. To make the transcript and summary it's sent to the
        models you choose, which are named before you start.
      </p>
      <div class="button-row form-actions">
        <button
          class="btn primary"
          onclick={() => {
            localStorage.setItem(CONSENT, "1");
            consented = true;
          }}>Got it</button
        >
      </div>
    </div>
  {:else}
    <div class="modal-body meeting-start-body">
      {#if !catalog}
        <p class="set-desc">Checking your models…</p>
      {:else if transcribers.length === 0}
        <p class="set-desc" role="status">
          No provider here transcribes audio. OpenAI, Mistral, Google and most self-hosted Whisper servers do.
        </p>
        <button class="btn" onclick={onsettings}>Add a provider</button>
      {:else}
        <div class="meeting-ways">
          <button class="btn primary meeting-way" disabled={busy || !summaries} onclick={record}>
            <Icon name="circle-dot" size={18} />Record
          </button>
          <button class="btn meeting-way" disabled={busy || !summaries} onclick={() => fileInput?.click()}>
            <Icon name="upload" size={18} />Upload a file
          </button>
          <input
            bind:this={fileInput}
            type="file"
            hidden
            accept="audio/*,video/*,.m4a,.mp3,.wav,.flac,.ogg,.opus,.webm,.mp4,.mov"
            onchange={(e) => upload(e.currentTarget.files?.[0])}
          />
        </div>
        <div class="set-row meeting-model-row">
          <span class="set-label">Transcribe with</span>
          <ModelMenu groups={transcribers} boxed label="Transcribe with" value={transcription} onpick={(r) => (transcription = r)} />
        </div>
        <div class="set-row meeting-model-row">
          <span class="set-label">Summarise with</span>
          {#if summarisers.length}
            <ModelMenu groups={summarisers} boxed label="Summarise with" value={summaries} onpick={(r) => (summaries = r)} />
          {:else}
            <span class="set-desc">No chat model {here ? "on this device" : "on your server or in your account"}.</span>
          {/if}
        </div>
        <div class="set-row meeting-model-row">
          <span class="set-label">Language</span>
          <Select label="Language" boxed value={language} options={LANGUAGES} onchange={(v) => (language = v)} />
        </div>
        {#if canComputer}
          <div class="set-row meeting-model-row">
            <label class="set-label" for="meeting-computer-sound">Also record the computer's sound</label>
            <Switch
              id="meeting-computer-sound"
              checked={computerSound}
              onchange={(on) => {
                computerSound = on;
                localStorage.setItem(COMPUTER, on ? "1" : "0");
              }}
            />
          </div>
          <p class="set-desc">For calls on headphones: the other side is recorded too, mixed with your microphone.</p>
        {/if}
        {#if here}
          <p class="set-desc">Runs on this device: keep Drusite open until it's done.</p>
        {/if}
        {#if phoneBrowser}
          <p class="set-desc">In a phone's browser, recording stops if you switch apps or lock the phone. The Drusite app keeps going.</p>
        {/if}
        <p class="set-desc meeting-where">{line}</p>
      {/if}
      {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
    </div>
  {/if}
</Modal>
