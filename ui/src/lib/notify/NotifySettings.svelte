<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Notifications: whether this device may notify, meeting reminders and how early,
  and on desktops running on in the menu bar or tray, and opening at login. Each platform says
  plainly what it can't do.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient, ShellInfo } from "../../core/client";
  import { plural, t } from "../i18n/i18n";
  import Select from "../ui/Select.svelte";
  import Switch from "../ui/Switch.svelte";
  import { LEADS, reminderPrefs, setReminderPrefs } from "./reminders.svelte";
  import { theShell } from "./state.svelte";

  let { client, onerror }: { client: CoreClient; onerror: (e: unknown) => void } = $props();

  const shell = $derived(theShell(client));
  let info = $state<ShellInfo | null>(null);

  onMount(() => {
    void shell.info().then((i) => (info = i), onerror);
  });

  async function allow() {
    try {
      await shell.requestPermission();
      info = await shell.info();
    } catch (e) {
      onerror(e);
    }
  }

  async function background(b: { running?: boolean; atLogin?: boolean }) {
    const now = info?.background;
    if (!now) return;
    try {
      info = await shell.setBackground({ running: b.running ?? now.running, atLogin: b.atLogin ?? now.atLogin });
    } catch (e) {
      onerror(e);
    }
  }

  const leadLabel = (m: number) => (m === 0 ? t("When it starts") : plural(m, "{n} minute before", "{n} minutes before"));
  const where = $derived(info?.platform === "macos" ? t("the menu bar") : t("the system tray"));
</script>

{#if info}
  <div class="set-group" data-testid="notify-settings">
    <h3 class="set-title">{t("Notifications")}</h3>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">
          {#if info.notifications === "granted"}{t("Notifications are on")}{:else if info.notifications === "denied"}{t(
              "Notifications are blocked",
            )}{:else if info.notifications === "unsupported"}{info.platform === "web"
              ? t("This browser can't notify")
              : t("This device can't notify")}{:else}{t("Notifications aren't allowed yet")}{/if}
        </span>
        <span class="set-desc">
          {#if info.notifications === "denied"}
            {info.platform === "web"
              ? t("Turn them on for Drusite in your browser's site settings. Until then, reminders and requests show only inside Drusite.")
              : t("Turn them on for Drusite in your system's settings. Until then, reminders and requests show only inside Drusite.")}
          {:else}
            {t("For meeting reminders, and when a new device asks for your keys while Drusite isn't in front.")}
          {/if}
        </span>
      </div>
      {#if info.notifications === "prompt"}<button class="btn" onclick={allow}>{t("Allow notifications")}</button>{/if}
    </div>
  </div>

  <div class="set-group">
    <h3 class="set-title">{t("Meeting reminders")}</h3>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">{t("Remind me before meetings")}</span>
        <span class="set-desc"
          >{t("For events in your connected calendars: Join and transcribe opens the call and starts transcribing into its meeting notes.")}</span
        >
      </div>
      <Switch checked={reminderPrefs.on} label={t("Remind me before meetings")} onchange={(on) => setReminderPrefs({ on })} />
    </div>
    {#if reminderPrefs.on}
      <div class="set-row">
        <div class="set-row-text"><span class="set-label">{t("When")}</span></div>
        <Select
          label={t("When to remind")}
          boxed
          value={String(reminderPrefs.lead)}
          options={LEADS.map((m) => ({ value: String(m), label: leadLabel(m) }))}
          onchange={(v) => setReminderPrefs({ lead: Number(v) })}
        />
      </div>
    {/if}
  </div>

  {#if info.background?.supported}
    <div class="set-group">
      <h3 class="set-title">{t("Running in the background")}</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{t("Keep running when the window is closed")}</span>
          <span class="set-desc">
            {t("Drusite stays in {where}, so reminders and requests from new devices still come. Quit it from there.", { where })}
            {#if !info.background.tray}{t("This desktop has no {where}: closing the window quits.", { where })}{/if}
          </span>
        </div>
        <Switch
          checked={info.background.running}
          disabled={!info.background.tray}
          label={t("Keep running when the window is closed")}
          onchange={(running) => void background({ running })}
        />
      </div>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">{t("Open at login")}</span>
          <span class="set-desc">{t("Starts in {where} when you log in, without opening a window.", { where })}</span>
        </div>
        <Switch checked={info.background.atLogin} label={t("Open at login")} onchange={(atLogin) => void background({ atLogin })} />
      </div>
    </div>
  {/if}

  <div class="set-group">
    <h3 class="set-title">{t("What this device can do")}</h3>
    <p class="set-desc" data-testid="notify-limits">
      {#if info.platform === "ios" || info.platform === "ipados"}
        {t("Meeting reminders are scheduled with iOS ahead of time, so they come even when Drusite is closed. Requests from a new device come only while Drusite is open: without a push service, iOS doesn't let an app look for them in the background, and Drusite doesn't send your account's activity through Apple's. The new device says to open Drusite here.")}
      {:else if info.platform === "android"}
        {t("Meeting reminders are scheduled with Android ahead of time, so they come even when Drusite is closed (on time when Drusite may set exact alarms; otherwise within a few minutes). Requests from a new device come while Drusite is open or was just used: Android stops apps in the background, and Drusite doesn't send your account's activity through Google's push service.")}
      {:else if info.platform === "web"}
        {t("A browser notifies only while a Drusite tab is open. For reminders with the tab closed, use the desktop or phone app.")}
      {:else}
        {t("With Drusite running in {where}, reminders and requests come whether or not its window is open.", { where })}
      {/if}
    </p>
  </div>
{/if}
