<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<!--
  What runs while signed in, whatever's on screen: requests from new devices
  (lib/security/requests.svelte.ts) with their popup and the asking device's bar, meeting
  reminders from the connected calendars (reminders.svelte.ts), what the menu bar or tray lists,
  and clicks on notifications, the floating panel and the menu, which arrive here.
-->
<script lang="ts">
  import { onMount, untrack } from "svelte";

  import type { CoreClient, NativeShell, ShellAction } from "../../core/client";
  import { openWebLink } from "../../editor/links";
  import { type CalEvent, feed, over, when } from "../calendar/feed.svelte";
  import { t } from "../i18n/i18n";
  import ApprovalDialog from "../security/ApprovalDialog.svelte";
  import Asking from "../security/Asking.svelte";
  import { deviceLabel, requests } from "../security/requests.svelte";
  import type { Opening } from "../Settings.svelte";
  import MeetingCard from "./MeetingCard.svelte";
  import { reminderPrefs, remindersFor } from "./reminders.svelte";
  import { theShell } from "./state.svelte";

  let {
    client,
    online,
    onmeeting,
    onsettings,
    onbadge,
  }: {
    client: CoreClient;
    online: boolean;
    /** Opens an event's meeting notes, and starts transcribing into them when `record`. */
    onmeeting: (e: CalEvent, record: boolean) => void;
    onsettings: (s: Opening) => void;
    onbadge: (n: number) => void;
  } = $props();

  const shell: NativeShell = $derived(theShell(client));
  let card = $state<CalEvent | null>(null);
  let snoozed: ReturnType<typeof setTimeout> | undefined;

  function act(a: ShellAction) {
    if (a.kind === "approval") {
      if (a.action === "list") return onsettings("security");
      requests.shown = a.id;
      requests.look();
      return;
    }
    if (a.kind === "app") return onsettings(a.action === "settings" ? "notifications" : "security");
    let e: CalEvent;
    try {
      e = JSON.parse(a.data) as CalEvent;
    } catch {
      return;
    }
    run(e, a.action);
  }

  function run(e: CalEvent, action: string) {
    if (action === "show") {
      card = e;
      return;
    }
    card = null;
    if (action === "snooze") {
      clearTimeout(snoozed);
      snoozed = setTimeout(() => (card = e), 5 * 60_000);
      return;
    }
    if ((action === "join-transcribe" || action === "join") && e.meetingUrl) void openWebLink(client, e.meetingUrl).catch(() => {});
    if (action === "join-transcribe" || action === "transcribe") onmeeting(e, true);
    else if (action === "open") onmeeting(e, false);
  }

  async function take() {
    for (const a of await shell.actions().catch(() => [])) act(a);
  }

  onMount(() => {
    let stopRequests = () => {};
    let gone = false;
    void shell
      .info()
      .catch(() => null)
      .then((i) => {
        if (!gone) stopRequests = requests.start(client, { shell, platform: i?.platform ?? "", online: () => online });
      });
    const stopListening = shell.listen(() => void take());
    const back = () => {
      if (document.visibilityState === "visible") void take();
    };
    document.addEventListener("visibilitychange", back);
    void take();
    return () => {
      gone = true;
      stopRequests();
      stopListening();
      document.removeEventListener("visibilitychange", back);
      clearTimeout(snoozed);
    };
  });

  // Reminders, given again whenever the events or the choices change.
  $effect(() => {
    const list = remindersFor(feed.events, { on: reminderPrefs.on, lead: reminderPrefs.lead });
    void shell.schedule(list).catch(() => {});
  });

  // What the menu bar or tray lists, and the sidebar's row.
  $effect(() => {
    const now = new Date();
    const meetings = feed.events
      .filter((e) => !over(e, now) && !e.allDay)
      .slice(0, 5)
      .map((e) => ({ id: e.id, title: e.title || t("Meeting"), when: when(e, now), link: !!e.meetingUrl, data: JSON.stringify(e) }));
    const approvals = requests.waiting.map((r) => ({ id: r.id, name: deviceLabel(r) }));
    onbadge(approvals.length);
    void shell.status({ meetings, approvals }).catch(() => {});
  });

  // Online again (signed in again, or back from being offline): look now, and fetch the events
  // again, so reminders don't wait for the feed's next turn.
  $effect(() => {
    if (online) {
      requests.look();
      untrack(() => void feed.refresh());
    }
  });
</script>

<ApprovalDialog />
<Asking onsecurity={() => onsettings("security")} />
{#if card}
  <MeetingCard event={card} onaction={(action) => card && run(card, action)} />
{/if}
