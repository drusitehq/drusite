<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  A new meeting, from outside one (the sidebar's +, a page's ⋯, the slash menu): Start
  transcribing or Upload a recording makes the meeting's page, opens it, and records (or
  transcribes the file) into it. The same settings as a meeting's own sliders, kept on this
  device. The first time, a word about consent comes first. A bottom sheet on phones.
  A meeting page that's open records into itself instead (MeetingControls.svelte).
-->
<script lang="ts">
  import { onMount } from "svelte";

  import { reportError } from "../../core/errors";
  import type { CoreClient } from "../../core/client";
  import type { PageId } from "../../core/types";
  import { type Catalog, findModel, forUse, loadCatalog } from "../ai/catalog";
  import { t } from "../i18n/i18n";
  import Icon from "../ui/Icon.svelte";
  import Modal from "../ui/Modal.svelte";
  import MeetingSettings from "./MeetingSettings.svelte";
  import { type Choice, meetingTitle, prefs, process, savedChoice, startRecording } from "./session.svelte";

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

  let consented = $state(prefs.consented);
  let catalog = $state<Catalog | null>(null);
  let choice = $state<Choice | null>(null);
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let fileInput = $state<HTMLInputElement | null>(null);
  let canComputer = $state(false);

  onMount(() => {
    void client.recorder
      ?.abilities()
      .then((a) => (canComputer = a.computerSound))
      .catch(() => {});
    void loadCatalog(client).then((c) => {
      catalog = c;
      choice = savedChoice(c);
    });
  });

  const ready = $derived(!!catalog && !!choice?.transcription && !!findModel(forUse(catalog.groups, "transcription"), choice.transcription));

  let made = "";
  async function newPage(t = meetingTitle()): Promise<PageId> {
    const page = await client.startMeeting(t.title, t.at);
    made = page.title;
    return page.id;
  }

  async function record() {
    if (!choice) return;
    busy = true;
    problem = null;
    try {
      const t = meetingTitle();
      const page = await startRecording(client, () => newPage(t), t, choice, canComputer && prefs.computerSound);
      onstarted(page, made);
      onclose();
    } catch (e) {
      problem = reportError(e);
    } finally {
      busy = false;
    }
  }

  async function upload(file: File | undefined) {
    if (!file || !choice) return;
    busy = true;
    problem = null;
    try {
      const page = await newPage();
      onstarted(page, made);
      onclose();
      // The page shows how it goes from here.
      void process(client, page, file, choice).catch(() => {});
    } catch (e) {
      problem = reportError(e);
    } finally {
      busy = false;
    }
  }
</script>

<Modal title={consented ? t("New meeting") : t("Before you record")} onclose={onclose} size="sm" class="meeting-start">
  {#if !consented}
    <div class="modal-body meeting-consent">
      <p>
        <strong>{t("Tell everyone in the meeting that you're recording.")}</strong> {t("In many places the law requires their consent.")}
      </p>
      <p>{t("The audio is saved with the meeting's page and synced to your server. It's sent to the model you choose to be transcribed, and to write a summary when you ask for one.")}</p>
      <div class="button-row form-actions">
        <button
          class="btn primary"
          onclick={() => {
            prefs.consent();
            consented = true;
          }}>{t("Got it")}</button
        >
      </div>
    </div>
  {:else}
    <div class="modal-body meeting-start-body">
      <div class="meeting-ways">
        <button class="btn primary meeting-way" disabled={busy || !ready} onclick={record}>
          <Icon name="mic" size={18} />{t("Start transcribing")}
        </button>
        <button class="btn meeting-way" disabled={busy || !ready} onclick={() => fileInput?.click()}>
          <Icon name="upload" size={18} />{t("Upload a recording")}
        </button>
        <input
          bind:this={fileInput}
          type="file"
          hidden
          accept="audio/*,video/*,.m4a,.mp3,.wav,.flac,.ogg,.opus,.webm,.mp4,.mov"
          onchange={(e) => upload(e.currentTarget.files?.[0])}
        />
      </div>
      <div class="meeting-start-settings">
        <MeetingSettings {client} {catalog} {choice} {canComputer} uploads={false} onchange={(c) => (choice = c)} onupload={() => fileInput?.click()} {onsettings} />
      </div>
      {#if problem}<p class="field-error" role="alert">{problem}</p>{/if}
    </div>
  {/if}
</Modal>
