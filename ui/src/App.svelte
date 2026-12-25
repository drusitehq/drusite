<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  import { mount, onMount, unmount, untrack } from "svelte";

  import { splashDone } from "./splash/splash";
  import mark from "./assets/mark-64.png";
  import { type CoreClient, onPageEdited } from "./core/client";
  import type { AccountStatus, BlockId, JournalDraft, KeptPage, PageId, PageInfo, SearchHit, Section, Settings, UpdateCheck, WorkspaceInfo } from "./core/types";
  import { setAttachmentClient } from "./editor/attachments";
  import { forget as forgetFonts, refresh as refreshFonts } from "./core/fonts";
  import { setQueryHost } from "./editor/query";
  import { setWeekStart } from "./lib/week.svelte";
  import { setPages, setTrashed } from "./editor/names";
  import { today } from "./journal/dates";
  import { sameDay } from "./journal/entries";
  import { locale, plural, t } from "./lib/i18n/i18n";
  import { dateOfEntry } from "./journal/mood";
  import { phaseLabel } from "./lib/Account.svelte";
  import AskPanel, { type AskMode } from "./lib/Ask.svelte";
  import { openLayer, pushPage, replacePage, startHistory } from "./lib/back";
  import JournalViews from "./lib/JournalViews.svelte";
  import Home from "./lib/home/Home.svelte";
  import { edited, visited, type NewKind } from "./lib/home/home";
  import NewPage from "./lib/NewPage.svelte";
  import { canvasBlocked, checkAutomatically, EVERY_MS, found as foundUpdate, openRelease, prefs as updatePrefs, setServerVersion, skip as skipUpdate, skipped as updateSkipped } from "./lib/updates-check";
  import PageEditor from "./lib/PageEditor.svelte";
  import PageIcon from "./lib/page/PageIcon.svelte";
  import { type CalEvent, feed, forNote } from "./lib/calendar/feed.svelte";
  import Upcoming from "./lib/calendar/Upcoming.svelte";
  import OutlineSheet from "./lib/OutlineSheet.svelte";
  import VersionHistory from "./lib/history/VersionHistory.svelte";
  import Switcher from "./lib/workspaces/Switcher.svelte";
  import UpdatesPanel from "./lib/updates/UpdatesPanel.svelte";
  import { outlineInMenu } from "./lib/outline-state.svelte";
  import { reportError } from "./core/errors";
  import { watchLibrary } from "./lib/page/workspace-icons.svelte";
  import PageTree from "./lib/PageTree.svelte";
  import SearchPalette from "./lib/Search.svelte";
  import SettingsSheet, { type Opening } from "./lib/Settings.svelte";
  import ShareSheet from "./lib/Share.svelte";
  import TrashSheet from "./lib/Trash.svelte";
  import { setMeetingHost } from "./editor/meeting-host";
  import Unfinished from "./lib/meeting/Unfinished.svelte";
  import { clock as recordingClock } from "./lib/meeting/recorder";
  import { session as recording } from "./lib/meeting/session.svelte";
  import type { NewMeeting } from "./editor/slash";
  import Icon from "./lib/ui/Icon.svelte";
  import { windowShrunk } from "./lib/ui/keyboard";
  import Menu, { type MenuItem } from "./lib/ui/Menu.svelte";
  import RightPanel from "./lib/ui/RightPanel.svelte";
  import { isMoving, moving } from "./lib/workspaces/moving";

  let { client }: { client: CoreClient } = $props();

  let pages = $state<PageInfo[]>([]);
  let current = $state<PageId | null>(null);
  /**
   * The Journals screen is open instead of a page: the calendar, On this day and Mood over time.
   * It isn't a page, so the Journal page in the tree, where entries are saved, opens as an
   * ordinary page. `current` stays the page that was open, for Back and for when it closes.
   */
  let journals = $state(false);
  /** Home is open (lib/home/Home.svelte): a screen of its own, as Journals is. */
  let home = $state(false);
  const HOME = "home";
  /** New page is open: where it was opened for, and what it makes to start with. */
  let creating = $state<{ parent: PageId | null; kind: NewKind } | null>(null);
  /** The Upcoming events screen (View all) is open. */
  let agenda = $state(false);
  const AGENDA = "agenda";
  /** The Tags screen is open, with the tags whose pages it lists. In the history as `tags:` and
   *  their names, which have no commas. */
  let tagged = $state<string[] | null>(null);
  const TAGGED = "tags:";
  /** The Journals screen's place in the history, which otherwise holds page ids. */
  const JOURNALS = "journals";
  /**
   * A journal day with no entry, open and ready to write: the date as the title, the
   * template's content. Nothing is stored until the first change makes the entry (`page`);
   * left without one, the day leaves nothing behind. Like the Journals screen, `current` stays
   * the page that was open until then. In the history as `day:` and its date.
   */
  let day = $state<{ date: string; draft: JournalDraft; page: PageId | null } | null>(null);
  const DAY = "day:";
  let error = $state<string | null>(null);
  let readySent = false;
  let account = $state<AccountStatus>({ server: null, email: null, phase: "signedOut", message: null, serverVersion: null });
  /** The open Settings section, or null when Settings is closed. */
  let settingsAt = $state<Opening | null>(null);
  /** A newer Drusite, from the daily check on launch. */
  /** A newer Drusite, as the last automatic check found: the sidebar says so until it's taken. */
  let update = $state<UpdateCheck | null>(foundUpdate());
  /** The toast about it, once per version. */
  let updateToast = $state(false);
  /** Installing it from the toast: how far the download is. */
  let updating = $state<{ downloaded: number; total: number | null } | null>(null);

  async function checkUpdates(force: boolean) {
    const c = await checkAutomatically(client, force);
    update = c;
    if (c?.update && !updateSkipped(c.update.version)) updateToast = true;
  }

  /** The toast's and the sidebar's action: install and restart (desktops), the file (Android and
   *  other installs that can't update themselves), else the release. */
  async function takeUpdate() {
    const u = update?.update;
    if (!update || !u) return;
    if (update.install === "inApp") {
      updating = { downloaded: 0, total: null };
      localStorage.setItem("drusite.updates.installing", u.version);
      try {
        await client.installUpdate(u.version, updatePrefs.prereleases);
      } catch (e) {
        updating = null;
        localStorage.removeItem("drusite.updates.installing");
        show(e);
      }
    } else if (update.download) void openRelease(client, update.download.url);
    else settingsAt = "about";
  }
  $effect(() => setServerVersion(account.serverVersion));
  let showSearch = $state(false);
  let showTrash = $state(false);
  let showOutline = $state(false);
  let workspaces = $state<WorkspaceInfo[]>([]);
  let newWorkspace = $state(false);
  /** The workspace that went away from this device, to say so once. */
  let lost = $state<{ name: string; reason: string } | null>(null);
  /** After switching: the page to open once the new workspace's pages arrive. */
  let reopen: string | null = null;
  const currentWorkspace = $derived(workspaces.find((w) => w.current) ?? null);
  /** A workspace this person is only a guest of: just the pages shared with them. */
  const guest = $derived(currentWorkspace?.role === "guest");
  /** The sidebar splits pages into Workspace, Private and Shared with me once any page isn't everyone's. */
  const sectioned = $derived(guest || pages.some((p) => p.section !== "workspace"));
  const signedInHere = $derived(account.phase !== "signedOut" && !!account.server);

  /** Sends the views this device noted to the server, when it can. */
  async function sendViews() {
    if (account.phase !== "online") return;
    try {
      const pending = await client.pendingViews();
      if (pending.length === 0) return;
      await client.api("POST", "ws/views", { views: pending.map((v) => ({ page: v.page, at: v.at })) });
      await client.viewsSent(pending.map((v) => v.id));
    } catch {
      // Kept until next time.
    }
  }

  // A page shown for five seconds in the foreground counts as a view.
  $effect(() => {
    const page = shown;
    if (!page) return;
    const timer = setTimeout(() => {
      if (document.visibilityState !== "visible") return;
      void client.recordView(page).then(sendViews, () => {});
    }, 5000);
    return () => clearTimeout(timer);
  });
  $effect(() => {
    if (account.phase === "online") void sendViews();
  });
  // The account's encryption keys, kept up without opening Settings → Security: each time sync
  // comes online (the server ends connections when keys change), a device that holds them takes a
  // version made elsewhere and the earlier versions' keys, and gives the earlier ones it holds
  // that the server lacks.
  let keysCheckedAt = 0;
  function keepUpWithKeys() {
    keysCheckedAt = Date.now();
    void import("./lib/security/flow")
      .then((flow) => flow.keepUp(client))
      .catch((e) => console.warn("drusite: keeping up with the account's keys", e));
  }
  $effect(() => {
    if (account.phase === "online") untrack(keepUpWithKeys);
  });
  // And when the app comes back after a while (a phone keeps its connection in the background).
  // Home's Recently edited: the pages changed from this device.
  onMount(() => onPageEdited(edited));

  onMount(() => {
    const back = () => {
      if (document.visibilityState === "visible" && account.phase === "online" && Date.now() - keysCheckedAt > 60_000)
        keepUpWithKeys();
    };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  });

  /**
   * Moves a page into the person's Private, or back to everyone in the workspace: the server does
   * it, or in an end-to-end encrypted workspace this device does (docs/phase11.md §5.3).
   */
  async function moveSection(id: PageId, to: "private" | "workspace") {
    moving(id);
    try {
      if (workspaces.find((w) => w.current)?.encrypted) {
        const flow = await import("./lib/security/flow");
        await flow.movePage(client, id, to);
      } else {
        await client.api("POST", `ws/pages/${id}/move`, { to });
      }
    } catch (e) {
      show(e);
    }
  }
  let showHistory = $state<PageId | null>(null);
  /** Updates & analytics, beside the page (it takes Ask's place there). */
  let showUpdates = $state(false);
  /** The toast after a restore, with Undo (another restore, to the version before it). */
  let restored = $state<{ page: PageId; when: string; undo: string | null } | null>(null);
  let restoredTimer: ReturnType<typeof setTimeout> | undefined;

  function afterRestore(page: PageId, when: string, undo: string | null) {
    clearTimeout(restoredTimer);
    restored = { page, when, undo };
    restoredTimer = setTimeout(() => (restored = null), 6000);
  }

  async function undoRestore() {
    const r = restored;
    restored = null;
    if (!r?.undo) return;
    try {
      await client.restoreVersion(r.page, r.undo);
    } catch (e) {
      show(e);
    }
  }
  /**
   * Ask your notes: beside the open page when opened from it ("side", which asks about that page
   * and stays open across launches), or over the page from the sidebar and ⌘J ("overlay", which
   * can fill the page: "full"). Phones show either full screen.
   */
  const phone = () => window.matchMedia?.("(max-width: 700px)").matches ?? false;
  const kept = localStorage.getItem("drusite.ask");
  let askMode = $state<AskMode | null>(!phone() && (kept === "side" || kept === "open") ? "side" : null);
  function setAsk(mode: AskMode | null) {
    askMode = mode;
    if (mode === "side") showUpdates = false;
    drawer = false;
    if (!phone()) localStorage.setItem("drusite.ask", mode === "side" ? "side" : "closed");
  }
  /** ⌘J and the sidebar's Ask: over the page, or closed if it's already there. */
  const toggleAsk = () => setAsk(askMode === "overlay" || askMode === "full" ? null : "overlay");
  /** The page's own Ask button: beside the page. */
  const toggleAskBeside = () => setAsk(askMode === "side" ? null : "side");
  /** The panel beside the page, as wide as it was left. */
  const PANEL = { min: 300, normal: 400, max: 720 };
  let askWidth = $state(Number(localStorage.getItem("drusite.askWidth")) || PANEL.normal);
  function setAskWidth(w: number) {
    askWidth = w;
    localStorage.setItem("drusite.askWidth", String(w));
  }
  /** A citation: its page, at its block. On a phone the panel gives way to the page; filling the page, it shrinks. */
  function openCited(page: PageId, block: BlockId | null) {
    select(page);
    if (block) revealIn(page, block);
    if (phone()) askMode = null;
    else if (askMode === "full") askMode = "overlay";
  }
  /** The page just moved to the trash, for the Undo toast. */
  /** What was just moved to the trash, for its Undo: a page, or the rows picked together. */
  let trashed = $state<{ ids: PageId[]; title: string } | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  /**
   * The block a search hit, a link to a block or a citation points at, for the editor to show;
   * bumped so the same one can repeat. It belongs to its page: opening any page forgets it, and
   * only that page is given it, so another page never looks for it (and says it's gone).
   */
  let reveal = $state<{ page: PageId; block: BlockId; seq: number } | null>(null);
  /** Counts every block shown, so a page already open shows the next one too. */
  let revealSeq = 0;
  function revealIn(page: PageId, block: BlockId) {
    reveal = { page, block, seq: ++revealSeq };
  }
  /** The block for the open page to show, if it's that page's. */
  const revealHere = $derived(reveal && reveal.page === current && !(day && day.page === null) ? reveal : null);
  let settings = $state<Settings>({
    journalParent: null,
    journalTemplate: null,
    weekStart: 1,
    askJournal: false,
    meetingsParent: null,
    meetingInstructions: null,
  });
  // Every calendar starts its weeks on the day the settings say.
  $effect(() => setWeekStart(settings.weekStart));
  /** Starting a meeting: the sheet is open; from the slash menu, `link` puts a link to it there. */
  let newMeeting = $state<{ link: ((page: PageId, title: string) => void) | null } | null>(null);
  /** On phones, the page list is a drawer over the page. */
  let drawer = $state(false);
  /** On desktops, the sidebar can be put away, and made wider or narrower. */
  let collapsed = $state(localStorage.getItem("drusite.sidebar") === "collapsed");
  const WIDTH = { min: 200, normal: 248, max: 480 };
  const clampWidth = (w: number) => Math.round(Math.max(WIDTH.min, Math.min(WIDTH.max, w)));
  let sidebarWidth = $state(clampWidth(Number(localStorage.getItem("drusite.sidebarWidth")) || WIDTH.normal));
  let resizing = $state(false);
  let accountMenu = $state<HTMLElement | null>(null);
  /**
   * The tab bar steps aside on a touch screen while the keyboard is up (the editor's formatting
   * bar takes the bottom edge then). Focus alone doesn't mean a keyboard: iOS doesn't open one for
   * a field focused without a tap.
   */
  let writing = $state(false);
  const touch = window.matchMedia?.("(pointer: coarse)").matches ?? false;
  function keyboardUp(): boolean {
    const vv = window.visualViewport;
    // iOS shrinks only the visual viewport; Android shrinks the window.
    return (vv ? window.innerHeight - vv.height > 120 : false) || windowShrunk();
  }
  function focusChanged() {
    // After focusout the new focus isn't set yet; look once it is.
    setTimeout(() => {
      if (!touch) return;
      const el = document.activeElement;
      const inEditor = !!el?.closest(".ProseMirror");
      const typing = !!el?.closest("input:not([type=checkbox]):not([type=radio]), textarea");
      writing = (inEditor || typing) && keyboardUp();
    });
  }
  onMount(() => {
    window.visualViewport?.addEventListener("resize", focusChanged);
    window.addEventListener("resize", focusChanged);
    return () => {
      window.visualViewport?.removeEventListener("resize", focusChanged);
      window.removeEventListener("resize", focusChanged);
    };
  });
  // How much of the window the keyboard covers (iOS draws it over the window), so bottom sheets
  // can sit above it: `--keyboard-cover`. Not in the Android app, which shrinks the page for the
  // keyboard itself (MainActivity.kt): there the visual viewport, read while the page is being
  // resized, can count the keyboard twice for a moment, which threw a sheet up over the top bar.
  onMount(() => {
    const vv = window.visualViewport;
    if (!vv || window.DrusiteInsets) return;
    const cover = () => {
      // The root's client height, as fixed elements are placed in: iOS's innerHeight can be a
      // little shorter (see PhoneToolbar.svelte).
      const px = Math.max(0, Math.round(document.documentElement.clientHeight - vv.height - vv.offsetTop));
      document.documentElement.style.setProperty("--keyboard-cover", `${px}px`);
      // How far iOS has moved what's visible down the window to show a field above its
      // keyboard: the phone's top bar follows (`--vv-top`, shell.css), so it stays in view
      // rather than going up under the status bar.
      document.documentElement.style.setProperty("--vv-top", `${Math.max(0, Math.round(vv.offsetTop))}px`);
      // Full-screen sheets (Settings, on a phone) take what's visible, so their header stays
      // under the status bar and the field being typed in stays above the keyboard.
      document.documentElement.style.setProperty("--vv-height", `${Math.round(vv.height)}px`);
      const typing = document.activeElement;
      if (typing instanceof HTMLElement && typing.closest(".modal") && typing.matches("input, textarea, select")) {
        requestAnimationFrame(() => typing.scrollIntoView({ block: "nearest" }));
      }
    };
    cover();
    vv.addEventListener("resize", cover);
    vv.addEventListener("scroll", cover);
    return () => {
      vv.removeEventListener("resize", cover);
      vv.removeEventListener("scroll", cover);
      document.documentElement.style.removeProperty("--keyboard-cover");
      document.documentElement.style.removeProperty("--vv-top");
      document.documentElement.style.removeProperty("--vv-height");
    };
  });

  // The account's fonts (Settings → Appearance): fetched once sync is online, again when the
  // window comes back after a while (another device may have changed them), and forgotten on
  // signing out.
  let fontsFetchedAt = 0;
  /** Whether `account` is the core's answer yet, not the placeholder it starts as. */
  let accountKnown = $state(false);
  function syncFonts() {
    if (!accountKnown) return;
    if (account.phase === "signedOut") {
      fontsFetchedAt = 0;
      forgetFonts();
      return;
    }
    if (account.phase !== "online") return;
    fontsFetchedAt = Date.now();
    void refreshFonts(client).catch((e) => console.warn("drusite: fonts", e));
  }
  $effect(() => {
    void account.phase;
    void accountKnown;
    untrack(syncFonts);
  });
  onMount(() => {
    const back = () => {
      if (document.visibilityState === "visible" && Date.now() - fontsFetchedAt > 60_000) syncFonts();
    };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  });

  let pageMenu = $state<HTMLElement | null>(null);
  // The slash menu's "Meeting notes".
  onMount(() => {
    const start = (e: Event) => (newMeeting = { link: (e as CustomEvent<NewMeeting>).detail.link });
    window.addEventListener("drusite:new-meeting", start);
    return () => window.removeEventListener("drusite:new-meeting", start);
  });
  /** Pages deleted on another device while they were written in here, so they came back. */
  let cameBack = $state<KeptPage[]>([]);
  /** A word from the page about what just happened ("Link to block copied"), for a moment. */
  let notice = $state<string | null>(null);
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  onMount(() => {
    const say = (e: Event) => {
      notice = (e as CustomEvent<string>).detail;
      clearTimeout(noticeTimer);
      noticeTimer = setTimeout(() => (notice = null), 3000);
    };
    window.addEventListener("drusite:notice", say);
    return () => window.removeEventListener("drusite:notice", say);
  });
  /** A link to a block: its page, showing the block. */
  function openBlock(page: PageId, block: BlockId) {
    select(page);
    revealIn(page, block);
  }
  let shareButton = $state<HTMLElement | null>(null);
  /** Share to web: open, from the top bar's button (desktops) or the page actions (phones). */
  let sharing = $state<{ anchor: HTMLElement | null } | null>(null);

  const LAST = "drusite.lastPage";
  /** Startup has settled what's open (until then, no page open doesn't mean there are none). */
  let loaded = $state(false);
  /** Pages being made here, each opened by what made it. */
  let making = 0;
  /** The open page, gone from the list a moment ago: a page moved into a tree of its own (made
   *  private, or shared with some people) leaves the workspace's pages a moment before its tree
   *  arrives, so it stays open for a few seconds in case it comes back. */
  let vanished: { page: (typeof pages)[number]; timer: ReturnType<typeof setTimeout> } | null = null;
  const VANISHED_FOR = 5000;

  function show(e: unknown) {
    error = reportError(e);
  }

  onMount(() => {
    const stop = client.subscribe((event) => {
      if (event.type === "updateProgress" && updating) updating = { downloaded: event.downloaded, total: event.total };
      if (event.type === "pagesChanged") {
        const before = pages;
        pages = event.pages;
        // The open page can go away underneath: deleted on another device, or a new device's
        // Welcome page given up for the account's notes.
        // With none left, nothing is open. And pages arriving while none is open (another
        // device's, or restored from the trash) open the first, unless a page made here opens itself.
        const gone = current !== null && !pages.some((p) => p.id === current);
        // Just switched workspace: back to the page last open in it.
        if (reopen !== null && !home) {
          const again = pages.find((p) => p.id === reopen);
          reopen = null;
          if (again) {
            select(again.id, "replace");
            return;
          }
        }
        if (vanished && pages.some((p) => p.id === vanished?.page.id)) {
          clearTimeout(vanished.timer);
          vanished = null;
        }
        // While it may come back, it stays as it was: its title, where it's listed.
        if (vanished && current === vanished.page.id) pages = [...pages, vanished.page];
        // Home stays open while pages come and go; Back from it finds none to return to.
        if (home) {
          if (gone) current = null;
        } else if (gone && current !== null) {
          const id = current;
          const was = isMoving(id) ? before.find((p) => p.id === id) : undefined;
          if (vanished?.page.id === id) {
            // Still waiting for it.
          } else if (was) {
            if (vanished) clearTimeout(vanished.timer);
            pages = [...pages, was];
            vanished = {
              page: was,
              timer: setTimeout(() => {
                vanished = null;
                pages = pages.filter((p) => p.id !== id || p !== was);
                if (current !== id || home || pages.some((p) => p.id === id)) return;
                select(instead(was), "replace");
              }, VANISHED_FOR),
            };
          } else {
            select(instead(before.find((p) => p.id === id)), "replace");
          }
        } else if (current === null && loaded && making === 0 && !day) {
          const first = pages[0];
          if (first) select(first.id, "replace");
        }
      }
      if (event.type === "accountChanged") {
        account = event.status;
        accountKnown = true;
        void client.listWorkspaces().then((w) => (workspaces = w), () => {});
      }
      if (event.type === "workspacesChanged") workspaces = event.workspaces;
      if (event.type === "workspaceChanged") {
        // Each workspace remembers its own last page on this device.
        if (current) localStorage.setItem(`${LAST}.${currentWorkspace?.id ?? ""}`, current);
        reopen = localStorage.getItem(`${LAST}.${event.workspace}`);
        journals = false;
        day = null;
        agenda = false;
        tagged = null;
        showHistory = null;
        void client.listWorkspaces().then((w) => (workspaces = w), show);
      }
      if (event.type === "workspaceLost") lost = { name: event.name, reason: event.reason };
      if (event.type === "settingsChanged") settings = event.settings;
      if (event.type === "trashChanged") setTrashed(event.pages);
      if (event.type === "pagesKept") cameBack = [...cameBack.filter((k) => !event.pages.some((p) => p.id === k.id)), ...event.pages];
    });
    setQueryHost({ client, open: (id) => select(id), openBlock, pages: () => pages, error: show, remove: (id) => deletePage(id) });
    // A meeting's controls, at the end of its tab bar (editor/meeting-host.ts), loaded the first
    // time a meeting shows.
    setMeetingHost((target, tabs) => {
      const page = current;
      if (!page) return { update() {}, destroy() {} };
      const props = $state({ client, page, tabs, onerror: show, onopen: (id: PageId) => select(id) });
      let controls: ReturnType<typeof mount> | null = null;
      let gone = false;
      void import("./lib/meeting/MeetingControls.svelte").then(({ default: MeetingControls }) => {
        if (!gone) controls = mount(MeetingControls, { target, props });
      }, show);
      meetingsShown.add(page);
      return {
        update: (t) => {
          props.tabs = t;
        },
        destroy: () => {
          gone = true;
          meetingsShown.delete(page);
          if (controls) void unmount(controls);
        },
      };
    });
    void client.trash().then(setTrashed, () => {});
    setAttachmentClient(client);
    const stopLibrary = watchLibrary(client);
    // An icon picker's "Manage" opens Settings › Icons.
    const toSettings = (e: Event) => (settingsAt = (e as CustomEvent<Opening>).detail);
    window.addEventListener("drusite:settings", toSettings);
    // A newer Drusite: checked a little after it starts (so it never slows opening), every few
    // hours while it's open, and when it's come back to after a while.
    const later = setTimeout(() => void checkUpdates(true), 5_000);
    const every = setInterval(() => void checkUpdates(true), EVERY_MS);
    const back = () => {
      if (document.visibilityState === "visible") void checkUpdates(false);
    };
    document.addEventListener("visibilitychange", back);
    (async () => {
      try {
        account = await client.accountStatus();
        accountKnown = true;
        workspaces = await client.listWorkspaces().catch(() => []);
        settings = await client.settings();
        pages = await client.listPages();
        // A new install opens on the Welcome page. The core makes it once, in a new store's
        // first workspace only, so a workspace that was emptied stays empty.
        const welcomed = pages.length === 0;
        if (welcomed) pages = await client.welcome();
        const last = localStorage.getItem(LAST);
        current = pages.find((p) => p.id === last)?.id ?? pages[0]?.id ?? null;
        if (!current) localStorage.removeItem(LAST);
        // Drusite opens on Home, but a new install on its Welcome page.
        home = !(welcomed && current);
        if (current && !home) visited(current);
        loaded = true;
        stopHistory = startHistory(home ? HOME : current, (id) => {
          if (id === HOME) openHome("none");
          else if (id === JOURNALS) openJournals("none");
          else if (id.startsWith(DAY)) void openDay(id.slice(DAY.length), "none");
          else if (id === AGENDA) openAgenda("none");
          else if (id.startsWith(TAGGED)) openTags(id.slice(TAGGED.length).split(",").filter(Boolean), "none");
          else if (byId.has(id)) select(id, "none");
        });
      } catch (e) {
        show(e);
      }
    })();
    return () => {
      clearTimeout(later);
      if (vanished) clearTimeout(vanished.timer);
      clearInterval(every);
      document.removeEventListener("visibilitychange", back);
      setMeetingHost(null);
      stop();
      stopLibrary();
      window.removeEventListener("drusite:settings", toSettings);
      stopHistory?.();
    };
  });

  let stopHistory: (() => void) | undefined;

  /**
   * Opens a page, or none (the last one went to the trash). `push` lets Back return to the one
   * before; `replace` doesn't (it went away, or there was none open).
   */
  function select(id: PageId | null, how: "push" | "replace" | "none" = "push") {
    if (id === null || current === null) how = how === "none" ? "none" : "replace";
    reveal = null;
    if (how === "push" && id) pushPage(id);
    else if (how === "replace") replacePage(id);
    current = id;
    journals = false;
    home = false;
    if (day && day.page !== id) day = null;
    agenda = false;
    tagged = null;
    drawer = false;
    if (id) visited(id);
    if (id) localStorage.setItem(LAST, id);
    else localStorage.removeItem(LAST);
  }

  /** Opens the Journals screen; `push` lets Back return to what was open before. */
  function openJournals(how: "push" | "none" = "push") {
    if (how === "push" && !journals) pushPage(JOURNALS);
    journals = true;
    home = false;
    day = null;
    agenda = false;
    tagged = null;
    drawer = false;
  }

  /** Opens Home; `push` lets Back return to what was open before. */
  function openHome(how: "push" | "none" = "push") {
    if (how === "push" && !onHome) pushPage(HOME);
    home = true;
    journals = false;
    day = null;
    agenda = false;
    tagged = null;
    drawer = false;
  }

  /** Opens all upcoming events; `push` lets Back return to what was open before. */
  function openAgenda(how: "push" | "none" = "push") {
    if (how === "push" && !agenda) pushPage(AGENDA);
    agenda = true;
    tagged = null;
    journals = false;
    home = false;
    day = null;
    drawer = false;
  }

  /** Opens the Tags screen on the pages that have all of `tags`: every tagged page for none.
   *  Choosing others there replaces its place in the history: Back leaves the screen. */
  function openTags(tags: string[], how: "push" | "none" = "push") {
    const at = TAGGED + tags.join(",");
    if (how === "push") {
      if (tagged) replacePage(at);
      else pushPage(at);
    }
    tagged = tags;
    agenda = false;
    journals = false;
    home = false;
    day = null;
    drawer = false;
  }

  /** Devices asking for the keys (lib/security/requests.svelte.ts), for the sidebar's row. */
  let approvalsWaiting = $state(0);

  /** A reminder's Join and transcribe or Transcribe: the event's meeting notes, recording once
   *  their controls are on screen. */
  async function meetingFor(e: CalEvent, record: boolean) {
    const page = await openEvent(e);
    if (!page || !record) return;
    for (let i = 0; i < 50 && !meetingsShown.has(page); i++) await new Promise((r) => setTimeout(r, 100));
    recordInto(page);
  }

  /** Opens a calendar event's meeting notes, made the first time. */
  async function openEvent(e: CalEvent): Promise<PageId | null> {
    drawer = false;
    try {
      const page = await client.openEventNote(forNote(e));
      pages = await client.listPages();
      select(page.id);
      return page.id;
    } catch (err) {
      show(err);
      return null;
    }
  }

  // Calendars are the account's, on its server: asked for while signed in.
  $effect(() => {
    const on = signedInHere;
    // Only signing in or out restarts it, not the feed's own state changing.
    untrack(() => feed.start(on ? client : null));
  });

  // What's open over the page closes with Back: the pages drawer, and Ask where it fills a phone.
  $effect(() => {
    if (drawer) return openLayer(() => (drawer = false));
  });
  $effect(() => {
    if (askMode && phone()) return openLayer(() => (askMode = null));
  });

  /** Opens New page, to make a page inside `parent` (or at the top level). */
  function createPage(parent: PageId | null, kind: NewKind = "page") {
    drawer = false;
    creating = { parent, kind };
  }

  /** What New page asked for: made, then opened. */
  async function create(kind: NewKind, parent: PageId | null, title: string) {
    if (kind === "database" || kind === "tasks") return createDatabase(parent, kind === "tasks" ? "tasks" : "empty", title);
    if (kind === "canvas") return createCanvas(parent, title);
    making++;
    try {
      const page = await client.createPage(parent, title);
      select(page.id);
    } catch (e) {
      show(e);
    } finally {
      making--;
    }
  }

  function openHit(hit: SearchHit) {
    showSearch = false;
    select(hit.page);
    if (hit.block) revealIn(hit.page, hit.block);
  }

  function globalKey(e: KeyboardEvent) {
    const mod = (e.metaKey || e.ctrlKey) && !e.altKey;
    // ⌘K in the page with text selected, or in a link, is the editor's: it makes or edits a link.
    if (mod && !e.shiftKey && e.key.toLowerCase() === "k" && !e.defaultPrevented) {
      e.preventDefault();
      showSearch = true;
    } else if (mod && !e.shiftKey && e.key === ",") {
      e.preventDefault();
      settingsAt = "home";
    } else if (mod && e.key === "\\") {
      e.preventDefault();
      toggleSidebar();
    } else if (mod && !e.shiftKey && e.key.toLowerCase() === "j") {
      e.preventDefault();
      toggleAsk();
    } else if (e.key === "Escape" && askMode && !e.defaultPrevented && !settingsAt && !showSearch && !showTrash) {
      // Esc closes the panel when it has the focus, or when nothing does.
      const at = document.activeElement;
      if (!at || at === document.body || at.closest(".ask")) setAsk(null);
    }
  }

  function toggleSidebar() {
    setCollapsed(!collapsed);
  }

  function setCollapsed(to: boolean) {
    collapsed = to;
    localStorage.setItem("drusite.sidebar", collapsed ? "collapsed" : "open");
  }

  function setWidth(w: number) {
    sidebarWidth = clampWidth(w);
    localStorage.setItem("drusite.sidebarWidth", String(sidebarWidth));
  }

  /**
   * Dragging the sidebar's edge resizes it, no narrower than the narrowest; a click without a
   * drag closes it, as in Notion.
   */
  function startResize(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    const startX = e.clientX;
    const startW = sidebarWidth;
    let moved = false;
    resizing = true;
    const move = (ev: PointerEvent) => {
      const dx = ev.clientX - startX;
      if (Math.abs(dx) > 3) moved = true;
      if (!moved) return;
      sidebarWidth = clampWidth(startW + dx);
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      resizing = false;
      if (moved) setWidth(sidebarWidth);
      else setCollapsed(true);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  }

  function resizeKey(e: KeyboardEvent) {
    if (e.key === "ArrowLeft") setWidth(sidebarWidth - 16);
    else if (e.key === "ArrowRight") setWidth(sidebarWidth + 16);
    else if (e.key === "Enter") setCollapsed(true);
    else return;
    e.preventDefault();
  }

  async function signOut() {
    try {
      await client.signOut();
    } catch (e) {
      show(e);
      // Notes that haven't reached the server: signing out anyway is offered there.
      settingsAt = "account";
    }
  }

  /** The account menu, at the foot of the sidebar: who and where, then the app-wide places. */
  function accountItems(): MenuItem[] {
    const items: MenuItem[] = [
      { label: t("Settings"), icon: "settings", hint: "⌘,", run: () => (settingsAt = "home") },
      { label: t("Trash"), icon: "trash-2", run: () => (showTrash = true) },
    ];
    if (account.server) items.push({ label: t("Sign out"), icon: "log-out", group: true, run: signOut });
    else items.push({ label: t("Sign in to sync"), icon: "log-in", group: true, run: () => (settingsAt = "account") });
    return items;
  }

  /**
   * Opens the journal entry for `date`. A day without one opens ready to write, with nothing
   * stored: its entry is made from the template on the first change (`dayCreated`).
   */
  async function openDay(date: string, how: "push" | "none" = "push") {
    try {
      const { page, draft } = await client.peekJournalDay(date);
      if (page) return select(page.id, how);
      if (!draft || (day && day.date === date && day.page === null)) return;
      if (how === "push") pushPage(DAY + date);
      day = { date, draft, page: null };
      journals = false;
      home = false;
      agenda = false;
      tagged = null;
      drawer = false;
    } catch (e) {
      show(e);
    }
  }

  /** The open day's first change made its entry: it's now the open page. */
  function dayCreated(page: PageInfo) {
    if (!day || day.page !== null) return;
    day.page = page.id;
    current = page.id;
    replacePage(page.id);
    localStorage.setItem(LAST, page.id);
    // Listed until the core's own list arrives (`pagesChanged`): a list read here could be
    // older than that one, and undo the first change's mood.
    if (!pages.some((p) => p.id === page.id)) pages = [...pages, page];
  }

  /** What to show when the open page has gone away: a day's other entry, made of the two, or the first page. */
  function instead(gone: PageInfo | undefined): PageId | null {
    return ((gone && sameDay(gone, pages)[0]) ?? pages[0])?.id ?? null;
  }

  async function deletePage(which: PageId | PageId[]) {
    const ids = Array.isArray(which) ? which : [which];
    if (!ids.length) return;
    try {
      const page = pages.find((p) => p.id === ids[0]);
      const parent = page?.parent ?? null;
      for (const id of ids) await client.deletePage(id);
      trashed = { ids, title: page?.title || t("Untitled") };
      clearTimeout(toastTimer);
      toastTimer = setTimeout(() => (trashed = null), 6000);
      // The pages inside go to the trash with it, and may include the open one.
      const rest = await client.listPages();
      if (current === null || !rest.some((p) => p.id === current)) {
        const next = rest.find((p) => p.id === parent)?.id ?? rest[0]?.id;
        select(next ?? null, "replace");
      }
    } catch (e) {
      show(e);
    }
  }

  async function undoDelete() {
    if (!trashed) return;
    const { ids } = trashed;
    trashed = null;
    try {
      for (const id of ids) await client.restorePage(id);
      if (ids.length === 1) select(ids[0] ?? null);
    } catch (e) {
      show(e);
    }
  }

  async function movePage(id: PageId, parent: PageId | null, index: number) {
    try {
      await client.movePage(id, parent, index);
    } catch (e) {
      show(e);
    }
  }

  async function createDatabase(parent: PageId | null, template: "empty" | "tasks", title = "") {
    making++;
    try {
      const { page } = await client.createDatabase(parent, title || (template === "tasks" ? "Tasks" : ""), false, template);
      select(page.id);
    } catch (e) {
      show(e);
    } finally {
      making--;
    }
  }

  async function createCanvas(parent: PageId | null, title = "") {
    const blocked = canvasBlocked();
    if (blocked) return show(blocked);
    making++;
    try {
      const page = await client.createCanvas(parent, title);
      select(page.id);
    } catch (e) {
      show(e);
    } finally {
      making--;
    }
  }

  /** Whether a page is a meeting: a row of the meetings database. */
  function isMeeting(id: PageId): boolean {
    return !!settings.meetingsParent && byId.get(id)?.parent === settings.meetingsParent;
  }

  /** Meetings whose controls are on screen (in their tab bar). */
  const meetingsShown = new Set<PageId>();

  /** Records into a meeting page that's open: its controls start it (and ask what they need). */
  function recordInto(id: PageId) {
    if (meetingsShown.has(id)) window.dispatchEvent(new CustomEvent("drusite:meeting-record", { detail: { page: id } }));
    else newMeeting = { link: null };
  }

  function pageActions(id: PageId): MenuItem[] {
    return [
      ...(outlineInMenu() ? [{ label: t("Outline"), icon: "table-of-contents", run: () => (showOutline = true) } as MenuItem] : []),
      { label: t("Add a page inside"), icon: "plus", run: () => createPage(id) },
      {
        label: byId.get(id)?.published ? t("Published to web") : t("Share to web"),
        icon: "globe",
        run: () => (sharing = { anchor: phone() ? null : shareButton }),
      },
      isMeeting(id)
        ? { label: t("Start transcribing"), icon: "mic", run: () => recordInto(id) }
        : { label: t("Record a meeting"), icon: "mic", run: () => (newMeeting = { link: null }) },
      ...templateAction(id),
      ...lockActions(id),
      // Viewers don't get history: it shows text that was deleted, which they never saw.
      ...(currentWorkspace?.role === "viewer" ? [] : [{ label: t("Version history"), icon: "file-clock", group: true, run: () => (showHistory = id) } as MenuItem]),
      { label: t("Updates & analytics"), icon: "activity", group: currentWorkspace?.role === "viewer", run: () => ((showUpdates = true), setAsk(null)) },
      ...(signedInHere && !guest && currentWorkspace?.role !== "viewer"
        ? byId.get(id)?.section === "workspace"
          ? [{ label: t("Move to Private"), icon: "lock", run: () => void moveSection(id, "private") } as MenuItem]
          : [{ label: t("Move to Workspace"), icon: "users", run: () => void moveSection(id, "workspace") } as MenuItem]
        : []),
      { label: t("Search"), icon: "search", hint: "⌘K", run: () => (showSearch = true) },
      { label: t("Move to Trash"), icon: "trash-2", danger: true, run: () => deletePage(id) },
    ];
  }

  /**
   * "Use as template", or its undo: on a page or a database's row (the journal's too), as the core
   * allows, for anyone who can edit.
   */
  function templateAction(id: PageId): MenuItem[] {
    const page = byId.get(id);
    if (!page || currentWorkspace?.role === "viewer") return [];
    const parent = page.parent ? byId.get(page.parent) : undefined;
    const may =
      id !== settings.journalParent && (page.kind === "page" || (page.kind === "journal" && parent?.kind === "database"));
    if (!may) return [];
    const on = !page.template;
    return [
      {
        label: on ? t("Use as template") : t("Stop using as template"),
        icon: "copy",
        run: () => void client.setPageTemplate(id, on).catch(show),
      },
    ];
  }

  /** Whoever can edit the workspace: not a viewer. */
  const mayEdit = $derived(currentWorkspace?.role !== "viewer");

  /** What locking a page is called for its kind, as in Notion. */
  function lockLabel(page: PageInfo): string {
    return page.kind === "database" ? t("Lock database") : page.kind === "canvas" ? t("Lock canvas") : t("Lock page");
  }

  /** Whether opening a page inside `id` unfolds it in the sidebar (see `PageTree`). */
  function expands(id: PageId): boolean {
    for (let p = byId.get(id); p; p = p.parent ? byId.get(p.parent) : undefined) if (p.expand !== null) return p.expand;
    return true;
  }

  function setExpand(id: PageId, on: boolean) {
    void client.setPageExpand(id, on).catch(show);
  }

  function setLocked(id: PageId, on: boolean) {
    void client.setPageLocked(id, on).catch(show);
  }

  /**
   * The page menu's switches, for anyone who can edit: Lock page (database, canvas), and Expand in
   * sidebar on a page with pages inside.
   */
  function lockActions(id: PageId): MenuItem[] {
    const page = byId.get(id);
    if (!page || !mayEdit) return [];
    const out: MenuItem[] = [
      { label: lockLabel(page), icon: page.locked ? "lock" : "lock-open", checked: page.locked, group: true, run: () => setLocked(id, !page.locked) },
    ];
    if (page.children.length > 0)
      out.push({ label: t("Expand in sidebar"), icon: "list-tree", checked: expands(id), run: () => setExpand(id, !expands(id)) });
    return out;
  }

  function opened() {
    if (readySent) return;
    readySent = true;
    splashDone();
    void client.ready();
  }

  const byId = $derived(new Map(pages.map((p) => [p.id, p])));
  // Mentions and page blocks name pages by their current titles.
  $effect(() => setPages(pages));
  /** The open day before its entry is made: as the entry will be listed. */
  const dayInfo = $derived<PageInfo | null>(
    day && day.page === null
      ? {
          id: "" as PageId,
          parent: settings.journalParent,
          title: day.draft.title,
          children: [],
          kind: "journal",
          properties: [{ name: "Date", value: { type: "date", value: day.date } }],
          published: false,
          section: "workspace",
          icon: day.draft.icon,
          cover: day.draft.cover,
          tags: day.draft.tags,
          description: "",
          day: day.date,
          template: false,
          locked: false,
          expand: null,
        }
      : null,
  );
  const info = $derived(dayInfo ?? (current ? (byId.get(current) ?? null) : null));
  /** Home is on screen: opened, or nothing else is (the last page went to the trash). */
  const onHome = $derived(home || (loaded && !current && !day && !journals && !agenda && !tagged));
  /** The page on screen: none on Home, Journals or Upcoming events, or a day not written in yet. */
  const shown = $derived(onHome || journals || agenda || tagged || dayInfo ? null : current);
  /**
   * One row in the sidebar is lit, the most specific place: Journals for its screen, Today for
   * today's entry, Meetings for the meetings database opened from it, and otherwise the open page
   * in the tree.
   */
  const onToday = $derived((shown !== null || dayInfo !== null) && info?.kind === "journal" && dateOfEntry(info) === today());
  /**
   * The meetings database was opened from the Meetings row above, so that row is lit and not its
   * row in the tree. Opened from the tree, a search or a link, its row in the tree is lit instead.
   */
  let meetingsFromNav = $state(false);
  $effect(() => {
    if (shown !== settings.meetingsParent) meetingsFromNav = false;
  });
  const onMeetings = $derived(meetingsFromNav && !!settings.meetingsParent && shown === settings.meetingsParent);
  /** Opens a page from anywhere but the Meetings row above, so its row in the tree is lit. */
  function openPage(id: PageId) {
    meetingsFromNav = false;
    select(id);
  }
  const title = $derived(info?.title ?? "");
  /** The open page's ancestors, outermost first, for the breadcrumb. */
  const trail = $derived.by(() => {
    const out: PageInfo[] = [];
    for (let p = info?.parent ? byId.get(info.parent) : undefined; p && out.length < 20; p = p.parent ? byId.get(p.parent) : undefined)
      out.unshift(p);
    return out;
  });
  const syncLabel = $derived(phaseLabel(account.phase));
  const host = $derived.by(() => {
    try {
      return account.server ? new URL(account.server).host : null;
    } catch {
      return account.server;
    }
  });
  const who = $derived(account.email ?? (account.server ? host : null));
</script>

<svelte:window onkeydown={globalKey} onfocusin={focusChanged} onfocusout={focusChanged} />

{#snippet syncDot()}
  <span class="dot sync-dot {account.phase}" aria-hidden="true"></span>
{/snippet}

{#snippet avatar(size: number)}
  {#if account.email}
    <span class="avatar" class:avatar-lg={size > 24} aria-hidden="true">{account.email[0]!.toUpperCase()}</span>
  {:else}
    <span class="avatar avatar-none" class:avatar-lg={size > 24} aria-hidden="true"><Icon name="user-round" size={size > 24 ? 18 : 13} /></span>
  {/if}
{/snippet}

{#snippet accountHead()}
  <div class="account-head">
    {@render avatar(32)}
    <div class="account-head-text">
      <span class="account-head-name">{who ?? t("Not signed in")}</span>
      <span class="account-head-sync">{@render syncDot()}<span>{syncLabel}</span></span>
      {#if host && account.email}<span class="account-head-host">{host}</span>{/if}
    </div>
  </div>
{/snippet}

<div
  class="app"
  class:drawer-open={drawer}
  class:collapsed
  class:writing
  class:resizing
  class:right-open={askMode === "side" || (showUpdates && !!shown)}
  style:--sidebar-width="{sidebarWidth}px"
>
  <aside class="sidebar" aria-label={t("Sidebar")}>
    <div class="sidebar-head">
      {#if workspaces.length > 0}
        <Switcher
          {client}
          {workspaces}
          onnew={() => ((drawer = false), (newWorkspace = true))}
          onsettings={() => ((drawer = false), (settingsAt = "workspace"))}
          onerror={show}
        />
      {:else}
        <div class="workspace">
          <img class="workspace-mark" src={mark} alt="" width="20" height="20" />
          <span class="workspace-name">Drusite</span>
        </div>
      {/if}
      <button class="icon-btn sidebar-collapse" aria-label={t("Close sidebar")} title={t("Close sidebar ({shortcut})", { shortcut: "⌘\\" })} onclick={() => (drawer ? (drawer = false) : toggleSidebar())}>
        <Icon name="panel-left-close" />
      </button>
    </div>
    <div class="sidebar-scroll">
      <div class="nav-group">
        <button class="nav-row" aria-keyshortcuts="Meta+K Control+K" onclick={() => ((drawer = false), (showSearch = true))}>
          <Icon name="search" /><span class="nav-label">{t("Search")}</span><kbd>⌘K</kbd>
        </button>
        <button class="nav-row" aria-keyshortcuts="Meta+J Control+J" aria-pressed={askMode === "overlay" || askMode === "full"} onclick={toggleAsk}>
          <Icon name="sparkles" /><span class="nav-label">{t("Ask")}</span><kbd>⌘J</kbd>
        </button>
        <button class="nav-row" class:current={onHome} aria-current={onHome ? "page" : undefined} onclick={() => openHome()}>
          <Icon name="house" /><span class="nav-label">{t("Home")}</span>
        </button>
        <button class="nav-row" class:current={onToday} aria-current={onToday ? "page" : undefined} onclick={() => openDay(today())}>
          <Icon name="calendar-days" /><span class="nav-label">{t("Today")}</span>
        </button>
        {#if settings.journalParent}
          <button class="nav-row" class:current={journals} aria-current={journals ? "page" : undefined} onclick={() => openJournals()}>
            <Icon name="notebook-tabs" /><span class="nav-label">{t("Journals")}</span>
          </button>
        {/if}
        <button
          class="nav-row"
          class:current={onMeetings}
          aria-current={onMeetings ? "page" : undefined}
          onclick={() => {
            drawer = false;
            if (settings.meetingsParent) {
              meetingsFromNav = true;
              select(settings.meetingsParent);
            } else newMeeting = { link: null };
          }}
        >
          <Icon name="mic" /><span class="nav-label">{t("Meetings")}</span>
          <span
            role="button"
            tabindex="-1"
            class="icon-btn nav-row-add"
            aria-label={t("New meeting")}
            title={t("New meeting")}
            onclick={(e) => {
              e.stopPropagation();
              drawer = false;
              newMeeting = { link: null };
            }}
            onkeydown={() => {}}><Icon name="plus" size={14} /></span
          >
        </button>
        {#if tagged || pages.some((p) => p.tags.length > 0)}
          <button class="nav-row" class:current={tagged} aria-current={tagged ? "page" : undefined} onclick={() => openTags([])}>
            <Icon name="tags" /><span class="nav-label">{t("Tags")}</span>
          </button>
        {/if}
      </div>
      <Upcoming onopen={openEvent} onall={() => openAgenda()} current={agenda} />
      {#if !sectioned}
        <div class="nav-section">
          <span class="nav-section-label">{t("Pages")}</span>
          <button class="icon-btn nav-section-add" aria-label={t("Add a page")} title={t("Add a page")} onclick={() => createPage(null)}>
            <Icon name="plus" size={14} />
          </button>
        </div>
      {/if}
      {#if !guest}
        {#if sectioned}
          <div class="nav-section">
            <span class="nav-section-label">{t("Workspace")}</span>
            <button class="icon-btn nav-section-add" aria-label={t("Add a page")} title={t("Add a page")} onclick={() => createPage(null)}>
              <Icon name="plus" size={14} />
            </button>
          </div>
        {/if}
        <PageTree
          {pages}
          section={sectioned ? "workspace" : null}
          label={sectioned ? t("Workspace pages") : t("Pages")}
          current={shown}
          unlit={onToday || onMeetings}
          journalParent={settings.journalParent}
          onselect={openPage}
          oncreate={createPage}
          ondelete={deletePage}
          onmove={movePage}
          onexpand={mayEdit ? setExpand : undefined}
        />
      {/if}
      {#each [{ s: "private", label: t("Private"), tree: t("Private pages") }, { s: "shared", label: t("Shared with me"), tree: t("Shared with me pages") }] as part (part.s)}
        {#if pages.some((p) => p.parent === null && p.section === part.s)}
          <div class="nav-section"><span class="nav-section-label">{part.label}</span></div>
          <PageTree
            {pages}
            section={part.s as Section}
            label={part.tree}
            newPage={false}
            current={shown}
            unlit={onToday || onMeetings}
            journalParent={settings.journalParent}
            onselect={openPage}
            oncreate={createPage}
            ondelete={deletePage}
            onmove={movePage}
            onexpand={mayEdit ? setExpand : undefined}
          />
        {/if}
      {/each}
    </div>
    <div class="sidebar-foot">
      {#if approvalsWaiting}
        <button class="update-row approvals-row" onclick={() => ((drawer = false), (settingsAt = "security"))} data-testid="approvals-row">
          <Icon name="key-round" size={14} /><span>{plural(approvalsWaiting, "A device is asking for your keys", "{n} devices are asking for your keys")}</span>
        </button>
      {/if}
      {#if update?.update}
        <button class="update-row" onclick={() => (settingsAt = "about")} aria-label={t("Drusite {version} is available: what's new", { version: update.update.version })}>
          <Icon name="download" size={14} /><span>{t("Update available")}</span><span class="update-row-version">{update.update.version}</span>
        </button>
      {/if}
      <button
        class="account-button"
        aria-label={who ? t("Account: {who}, {sync}", { who, sync: syncLabel }) : t("Account: not signed in, {sync}", { sync: syncLabel })}
        aria-haspopup="menu"
        aria-expanded={accountMenu !== null}
        onclick={(e) => (accountMenu = accountMenu ? null : e.currentTarget)}
      >
        {@render avatar(20)}
        <span class="account-name">{who ?? t("Not signed in")}</span>
        {@render syncDot()}
        <Icon name="chevrons-up-down" size={14} />
      </button>
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="sidebar-resize"
      role="separator"
      aria-orientation="vertical"
      aria-label={t("Resize sidebar")}
      aria-valuemin={WIDTH.min}
      aria-valuemax={WIDTH.max}
      aria-valuenow={sidebarWidth}
      tabindex="0"
      title={t("Drag to resize, click to close")}
      onpointerdown={startResize}
      onkeydown={resizeKey}
    ></div>
  </aside>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="drawer-backdrop" onclick={() => (drawer = false)}></div>

  <div class="main">
    <header class="topbar">
      <button class="icon-btn topbar-menu" aria-label={t("Pages")} aria-expanded={drawer} onclick={() => (drawer = !drawer)}>
        <Icon name="menu" size={20} />
      </button>
      {#if collapsed}
        <button class="icon-btn topbar-expand" aria-label={t("Open sidebar")} title={t("Open sidebar ({shortcut})", { shortcut: "⌘\\" })} onclick={toggleSidebar}>
          <Icon name="panel-left-open" />
        </button>
      {/if}
      {#if onHome}
        <nav class="breadcrumb" aria-label={t("Breadcrumb")}>
          <span class="crumb current topbar-title" aria-current="page"><span class="crumb-text">{t("Home")}</span></span>
        </nav>
      {:else if journals}
        <nav class="breadcrumb" aria-label={t("Breadcrumb")}>
          <span class="crumb current topbar-title" aria-current="page"><span class="crumb-text">{t("Journals")}</span></span>
        </nav>
      {:else if tagged}
        <nav class="breadcrumb" aria-label={t("Breadcrumb")}>
          <span class="crumb current topbar-title" aria-current="page"><span class="crumb-text">{t("Tags")}</span></span>
        </nav>
      {:else if agenda}
        <nav class="breadcrumb" aria-label={t("Breadcrumb")}>
          <span class="crumb current topbar-title" aria-current="page"><span class="crumb-text">{t("Upcoming events")}</span></span>
        </nav>
      {:else if current || day}
        <nav class="breadcrumb" aria-label={t("Breadcrumb")}>
          {#each trail as p (p.id)}
            <button class="crumb" onclick={() => select(p.id)}
              ><PageIcon icon={p.icon} fallback={null} size={16} class="crumb-icon" /><span class="crumb-text">{p.title || t("Untitled")}</span></button
            >
            <span class="crumb-sep" aria-hidden="true">/</span>
          {/each}
          <span class="crumb current topbar-title" aria-current="page"
            ><PageIcon icon={info?.icon} fallback={null} size={16} class="crumb-icon" /><span class="crumb-text">{title || t("Untitled")}</span></span
          >
          {#if info?.template}
            <span class="badge topbar-template" title={t("New journal entries can start from this page (Settings → Journal)")}>{t("Template")}</span>
          {/if}
          {#if shown && info?.locked}
            <!-- As Notion's: says it's locked, and unlocks it for whoever can edit. -->
            <button
              class="btn ghost small topbar-locked"
              disabled={!mayEdit}
              title={mayEdit ? t("Unlock to make changes") : t("Locked")}
              onclick={() => shown && setLocked(shown, false)}><Icon name="lock" size={14} /><span class="topbar-locked-label">{t("Locked")}</span></button
            >
          {/if}
        </nav>
      {:else}
        <span class="breadcrumb"></span>
      {/if}
      {#if recording.recorder && recording.page && recording.page !== shown}
        <button class="btn ghost small topbar-recording" onclick={() => recording.page && select(recording.page)}>
          <span class="meeting-dot" aria-hidden="true"></span>{t("Recording {time}", { time: (recording.tick, recordingClock(recording.recorder.elapsed())) })}
        </button>
      {/if}
      <button class="topbar-sync" aria-label={t("Sync: {status}", { status: syncLabel })} title={syncLabel} onclick={() => (settingsAt = "account")}>
        {@render syncDot()}<span class="topbar-sync-label">{syncLabel}</span>
      </button>
      {#if shown}
        <button
          bind:this={shareButton}
          class="btn ghost small topbar-share"
          class:published={info?.published}
          aria-haspopup="dialog"
          aria-expanded={sharing !== null}
          title={info?.published ? t("Published to web") : t("Share to web")}
          onclick={(e) => (sharing = sharing ? null : { anchor: e.currentTarget })}
        >
          {#if info?.published}<Icon name="globe" size={14} />{/if}{t("Share")}
        </button>
      {/if}
      <button
        class="icon-btn topbar-ask"
        class:active={askMode === "side"}
        aria-label={t("Ask about this page")}
        title={t("Ask about this page")}
        aria-pressed={askMode === "side"}
        onclick={toggleAskBeside}
      >
        <Icon name="sparkles" size={18} />
      </button>
      {#if shown}
        <button
          class="icon-btn topbar-more"
          aria-label={t("Page actions")}
          aria-haspopup="menu"
          aria-expanded={pageMenu !== null}
          onclick={(e) => (pageMenu = pageMenu ? null : e.currentTarget)}
        >
          <Icon name="ellipsis" size={18} />
        </button>
      {/if}
    </header>

    <main class="content">
      {#if error}
        <div class="error" role="alert">
          <Icon name="circle-alert" />
          <span class="error-text">{error}</span>
          <button class="btn small ghost" onclick={() => (error = null)}>{t("Dismiss")}</button>
        </div>
      {/if}
      {#if onHome}
        <Home
          {pages}
          workspace={currentWorkspace?.name ?? "Drusite"}
          journalParent={settings.journalParent}
          mayEdit={mayEdit}
          onselect={openPage}
          onnew={(kind) => createPage(null, kind)}
          ontoday={() => openDay(today())}
          onmeeting={() => (newMeeting = { link: null })}
          onevent={openEvent}
          onagenda={() => openAgenda()}
          onopened={opened}
        />
      {:else if tagged}
        {#await import("./lib/tags/Tags.svelte") then { default: Tags }}
          <Tags {client} {pages} chosen={tagged} {mayEdit} onchoose={(tags) => openTags(tags)} onselect={openPage} onopened={opened} onerror={show} />
        {/await}
      {:else if agenda}
        {#await import("./lib/calendar/Agenda.svelte") then { default: Agenda }}
          <Agenda {client} onopen={openEvent} onsettings={() => (settingsAt = "calendars")} />
        {/await}
      {:else if journals}
        <article class="page journals-screen" {@attach opened}>
          <h1 class="page-title journals-title">{t("Journals")}</h1>
          <JournalViews {pages} weekStart={settings.weekStart} onday={openDay} onselect={(p) => select(p.id)} />
        </article>
      {:else if current || day}
        {#if info && info.section !== "workspace"}
          <p class="page-access-line">
            <Icon name="lock" size={14} />{info.section === "private" ? t("Only you can see this page") : t("Shared with some people")}
            {#if signedInHere}<button class="btn ghost small" onclick={() => (sharing = { anchor: phone() ? null : shareButton })}>{t("Share")}</button>{/if}
          </p>
        {/if}
        {#key day ? DAY + day.date : current}
          {#if !day && info?.kind === "canvas"}
            <!-- The canvas is its own chunk, loaded the first time one opens. -->
            {#await import("./lib/canvas/CanvasPage.svelte") then { default: CanvasPage }}
              <CanvasPage
                {client}
                page={current!}
                {title}
                {pages}
                reveal={revealHere}
                readOnly={currentWorkspace?.role === "viewer" || !!info?.locked}
                onselect={openPage}
                onopentag={(tag) => openTags([tag])}
                onopened={opened}
                onerror={show}
              />
            {/await}
          {:else}
            <PageEditor
              {client}
              page={current!}
              {title}
              {info}
              {pages}
              reveal={revealHere}
              day={day && day.page === null ? day : null}
              oncreated={dayCreated}
              onentry={(p) => select(p.id, "none")}
              onselect={openPage}
              onopentag={(tag) => openTags([tag])}
              onopened={opened}
              onerror={show}
              ondelete={deletePage}
            />
          {/if}
        {/key}
      {/if}
    </main>
  </div>

  {#snippet askPanel(mode: AskMode)}
    <AskPanel
      {client}
      {settings}
      signedIn={account.server ?? ""}
      {mode}
      page={mode === "side" ? shown : null}
      pageTitle={title}
      onmode={setAsk}
      onclose={() => setAsk(null)}
      oncite={openCited}
      onsettings={(s) => (settingsAt = s)}
    />
  {/snippet}
  {#if showUpdates && shown}
    <RightPanel label={t("Updates and analytics")} width={askWidth} min={PANEL.min} max={PANEL.max} onwidth={setAskWidth}>
      {#key shown}
        <UpdatesPanel
          {client}
          page={shown}
          {title}
          {pages}
          {account}
          workspace={currentWorkspace?.name ?? t("this workspace")}
          onopen={select}
          onhistory={(p) => (showHistory = p)}
          onclose={() => (showUpdates = false)}
        />
      {/key}
    </RightPanel>
  {:else if askMode === "side"}
    <RightPanel label={t("Ask panel")} width={askWidth} min={PANEL.min} max={PANEL.max} onwidth={setAskWidth}>
      {@render askPanel("side")}
    </RightPanel>
  {:else if askMode}
    <div class="ask-float" class:full={askMode === "full"}>
      {@render askPanel(askMode)}
    </div>
  {/if}

  <nav class="tabbar" aria-label={t("Main")}>
    <button class="tab" class:current={onHome} aria-current={onHome ? "page" : undefined} onclick={() => openHome()}><Icon name="house" size={22} /><span>{t("Home")}</span></button>
    <button class="tab" onclick={() => openDay(today())}><Icon name="calendar-days" size={22} /><span>{t("Today")}</span></button>
    <button class="tab" onclick={() => (showSearch = true)}><Icon name="search" size={22} /><span>{t("Search")}</span></button>
    <button class="tab" onclick={() => setAsk("overlay")}><Icon name="sparkles" size={22} /><span>{t("Ask")}</span></button>
    <button class="tab" onclick={() => createPage(null)}><Icon name="square-pen" size={22} /><span>{t("New page")}</span></button>
  </nav>
</div>

{#if accountMenu}
  <Menu
    anchor={accountMenu}
    label={t("Account")}
    wide
    header={accountHead}
    onclose={() => (accountMenu = null)}
    items={accountItems().map((item) => ({ ...item, run: () => ((drawer = false), item.run()) }))}
  />
{/if}
{#if creating}
  <NewPage
    pages={pages}
    parent={creating.parent}
    kind={creating.kind}
    journalParent={settings.journalParent}
    oncreate={create}
    onclose={() => (creating = null)}
  />
{/if}
{#if newMeeting}
  <!-- Loaded the first time a meeting is started from outside one. -->
  {#await import("./lib/meeting/MeetingStart.svelte") then { default: MeetingStart }}
    <MeetingStart
      {client}
      onclose={() => (newMeeting = null)}
      onsettings={() => ((newMeeting = null), (settingsAt = "ai"))}
      onstarted={(id, t) => {
        newMeeting?.link?.(id, t);
        select(id);
      }}
    />
  {/await}
{/if}
{#if pageMenu && shown}
  <Menu anchor={pageMenu} label={t("Page actions")} onclose={() => (pageMenu = null)} items={pageActions(shown)} />
{/if}
{#if sharing && shown}
  <!-- Opened again for the page it's on when that changes (restricting it redraws the top bar,
       so the button it opened from may be a new one: it's then placed by that). -->
  {#key shown}
    <ShareSheet
      {client}
      page={shown}
      {title}
      invite={signedInHere && !!currentWorkspace?.role}
      workspace={currentWorkspace?.name ?? t("this workspace")}
      anchor={sharing.anchor && !sharing.anchor.isConnected ? shareButton : sharing.anchor}
      phone={sharing.anchor === null}
      onclose={() => (sharing = null)}
    />
  {/key}
{/if}
{#if showSearch}
  <SearchPalette {client} {pages} onopen={openHit} onclose={() => (showSearch = false)} />
{/if}
{#if showHistory}
  {#key showHistory}
    <VersionHistory
      {client}
      page={showHistory}
      title={byId.get(showHistory)?.title ?? ""}
      onclose={() => (showHistory = null)}
      onrestored={(when, undo) => showHistory && afterRestore(showHistory, when, undo)}
    />
  {/key}
{/if}
{#if restored}
  <div class="toast" role="status">
    <Icon name="rotate-ccw" />
    <span class="toast-text">{t("Restored the version from {when}", { when: restored.when })}</span>
    {#if restored.undo}<button class="toast-action" onclick={undoRestore}>{t("Undo")}</button>{/if}
  </div>
{/if}
{#if newWorkspace}
  {#await import("./lib/workspaces/NewWorkspace.svelte") then { default: NewWorkspace }}
    <NewWorkspace {client} onclose={() => (newWorkspace = false)} />
  {/await}
{/if}
{#if update?.update && (updateToast || updating)}
  {@const u = update.update}
  <div class="toast toast-rich update-toast" role="status">
    <Icon name={updating ? "loader-circle" : "download"} class={updating ? "spin" : undefined} />
    <span class="toast-text">
      {#if updating}
        {updating.total
          ? t("Downloading Drusite {version}… {percent}", {
              version: u.version,
              percent: (updating.downloaded / updating.total).toLocaleString(locale(), { style: "percent", maximumFractionDigits: 0 }),
            })
          : t("Downloading Drusite {version}…", { version: u.version })}
      {:else}
        {t("Drusite {version} is available", { version: u.version })}
      {/if}
    </span>
    {#if !updating}
      <span class="toast-actions">
        <button class="toast-action" onclick={() => ((updateToast = false), void takeUpdate())}>
          {update.install === "inApp" ? t("Install and restart") : update.download ? t("Download") : t("View")}
        </button>
        <button class="toast-action" onclick={() => ((settingsAt = "about"), (updateToast = false))}>{t("What's new")}</button>
      </span>
      <button
        class="toast-close"
        aria-label={t("Later")}
        title={t("Later")}
        onclick={() => {
          skipUpdate(u.version);
          updateToast = false;
        }}><Icon name="x" size={14} /></button
      >
    {/if}
  </div>
{/if}
{#if lost}
  <div class="toast" role="status">
    <Icon name="info" />
    <span class="toast-text">
      {lost.reason === "deleted"
        ? t("{name} was deleted by its owner, so this device deleted its copy.", { name: lost.name })
        : t("You were removed from {name}, so this device deleted its copy.", { name: lost.name })}
    </span>
    <button class="toast-action" onclick={() => (lost = null)}>{t("OK")}</button>
  </div>
{/if}
{#if cameBack.length > 0}
  <div class="toast roomy" role="status">
    <Icon name="info" />
    <span class="toast-text">
      {cameBack.length === 1
        ? t("“{name}” was deleted on another device while you were writing in it here, so it's back.", { name: cameBack[0]!.title || t("Untitled") })
        : plural(cameBack.length, "{n} page was deleted on another device while you were writing in it here, so it's back.", "{n} pages were deleted on another device while you were writing in them here, so they're back.")}
    </span>
    <span class="toast-actions">
      {#if cameBack.length === 1 && cameBack[0]!.id !== current}
        <button class="toast-action" onclick={() => (select(cameBack[0]!.id), (cameBack = []))}>{t("Open it")}</button>
      {/if}
      <button class="toast-action" onclick={() => (cameBack = [])}>{t("OK")}</button>
    </span>
  </div>
{/if}
{#if notice}
  <div class="toast roomy" role="status">
    <Icon name="info" />
    <span class="toast-text">{notice}</span>
  </div>
{/if}
{#if showOutline}
  <OutlineSheet onclose={() => (showOutline = false)} />
{/if}
{#if showTrash}
  <TrashSheet {client} onrestore={select} onclose={() => (showTrash = false)} onerror={show} />
{/if}
{#if !trashed}
  <Unfinished {client} onopen={select} onerror={show} />
{/if}
{#if trashed}
  <div class="toast" role="status">
    <Icon name="trash-2" />
    <span class="toast-text"
      >{trashed.ids.length === 1
        ? t("Moved “{title}” to the trash", { title: trashed.title })
        : plural(trashed.ids.length, "Moved {n} pages to the trash", "Moved {n} pages to the trash")}</span
    >
    <button class="toast-action" onclick={undoDelete}>{t("Undo")}</button>
  </div>
{/if}
{#if signedInHere}
  <!-- Requests from new devices, meeting reminders, and clicks on notifications and the menu bar. -->
  {#await import("./lib/notify/Background.svelte") then { default: Background }}
    <Background
      {client}
      online={account.phase === "online"}
      onmeeting={meetingFor}
      onsettings={(s) => (settingsAt = s)}
      onbadge={(n) => (approvalsWaiting = n)}
    />
  {/await}
{/if}
{#if settingsAt}
  <SettingsSheet
    {client}
    {settings}
    {pages}
    {account}
    {workspaces}
    section={settingsAt}
    onsection={(s) => (settingsAt = s)}
    onclose={() => (settingsAt = null)}
    onerror={show}
    onopen={select}
  />
{/if}
