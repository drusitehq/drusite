<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  Settings → Notifications: whether this device may notify, meeting reminders and how early,
  and on desktops running on in the menu bar or tray, and opening at login. Each platform says
  plainly what it can't do.
-->
<script lang="ts">
  import { onMount } from "svelte";

  import type { CoreClient, ShellInfo } from "../../core/client";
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

  const leadLabel = (m: number) => (m === 0 ? "When it starts" : m === 1 ? "1 minute before" : `${m} minutes before`);
  const where = $derived(info?.platform === "macos" ? "the menu bar" : "the system tray");
</script>

{#if info}
  <div class="set-group" data-testid="notify-settings">
    <h3 class="set-title">Notifications</h3>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">
          {#if info.notifications === "granted"}Notifications are on{:else if info.notifications === "denied"}Notifications are blocked{:else if info.notifications === "unsupported"}This {info.platform === "web" ? "browser" : "device"} can't notify{:else}Notifications aren't allowed yet{/if}
        </span>
        <span class="set-desc">
          {#if info.notifications === "denied"}
            Turn them on for Drusite in {info.platform === "web" ? "your browser's site settings" : "your system's settings"}. Until then,
            reminders and requests show only inside Drusite.
          {:else}
            For meeting reminders, and when a new device asks for your keys while Drusite isn't in front.
          {/if}
        </span>
      </div>
      {#if info.notifications === "prompt"}<button class="btn" onclick={allow}>Allow notifications</button>{/if}
    </div>
  </div>

  <div class="set-group">
    <h3 class="set-title">Meeting reminders</h3>
    <div class="set-row">
      <div class="set-row-text">
        <span class="set-label">Remind me before meetings</span>
        <span class="set-desc">For events in your connected calendars: Join and transcribe opens the call and starts transcribing into its meeting notes.</span>
      </div>
      <Switch checked={reminderPrefs.on} label="Remind me before meetings" onchange={(on) => setReminderPrefs({ on })} />
    </div>
    {#if reminderPrefs.on}
      <div class="set-row">
        <div class="set-row-text"><span class="set-label">When</span></div>
        <Select
          label="When to remind"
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
      <h3 class="set-title">Running in the background</h3>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Keep running when the window is closed</span>
          <span class="set-desc">
            Drusite stays in {where}, so reminders and requests from new devices still come. Quit it from there.
            {#if !info.background.tray}This desktop has no {where}: closing the window quits.{/if}
          </span>
        </div>
        <Switch
          checked={info.background.running}
          disabled={!info.background.tray}
          label="Keep running when the window is closed"
          onchange={(running) => void background({ running })}
        />
      </div>
      <div class="set-row">
        <div class="set-row-text">
          <span class="set-label">Open at login</span>
          <span class="set-desc">Starts in {where} when you log in, without opening a window.</span>
        </div>
        <Switch checked={info.background.atLogin} label="Open at login" onchange={(atLogin) => void background({ atLogin })} />
      </div>
    </div>
  {/if}

  <div class="set-group">
    <h3 class="set-title">What this device can do</h3>
    <p class="set-desc" data-testid="notify-limits">
      {#if info.platform === "ios" || info.platform === "ipados"}
        Meeting reminders are scheduled with iOS ahead of time, so they come even when Drusite is closed. Requests from a new
        device come only while Drusite is open: without a push service, iOS doesn't let an app look for them in the background,
        and Drusite doesn't send your account's activity through Apple's. The new device says to open Drusite here.
      {:else if info.platform === "android"}
        Meeting reminders are scheduled with Android ahead of time, so they come even when Drusite is closed (on time when
        Drusite may set exact alarms; otherwise within a few minutes). Requests from a new device come while Drusite is open or
        was just used: Android stops apps in the background, and Drusite doesn't send your account's activity through Google's
        push service.
      {:else if info.platform === "web"}
        A browser notifies only while a Drusite tab is open. For reminders with the tab closed, use the desktop or phone app.
      {:else}
        With Drusite running in {where}, reminders and requests come whether or not its window is open.
      {/if}
    </p>
  </div>
{/if}
