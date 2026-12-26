// SPDX-License-Identifier: AGPL-3.0-or-later

// Approving a new device (docs/phase11.md §3.3), as the whole app sees it, both ways:
//
// - On a device with the keys: every open request of the account, kept in a list (Settings →
//   Security, and a row in the sidebar) until it's approved, rejected, cancelled or runs out. A
//   request is taken up only when the person chooses to check it, so putting the popup away
//   ("Not now") leaves it for any device. One another device is checking says so, and can be
//   checked here instead.
// - On the device asking: its request, followed wherever the app is (not only in Security), and
//   picked up again after a restart, with the result when it comes.
//
// Looks every 10 seconds, every 2 while a request is being checked or this device is asking, and
// at once when the app comes back to the front.

import type { CoreClient, NativeShell } from "../../core/client";
import { reportError } from "../../core/errors";
import { formatTime } from "../../core/time";
import { locale, t } from "../i18n/i18n";
import * as flow from "./flow";

type Outcome = { kind: "approved" | "rejected" | "cancelled" | "expired" | "mismatch" | "unproven"; name: string | null };

const HIDDEN = "drusite.approvals.hidden";
const PENDING = new Set(["waiting", "answered", "revealed"]);

function load(key: string): string[] {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function save(key: string, ids: string[]): void {
  try {
    localStorage.setItem(key, JSON.stringify(ids));
  } catch {
    // Private browsing: kept for as long as the page is open.
  }
}

/** "Mac", "Pixel 9 (Android)": a request's device as the person knows it. */
export function deviceLabel(r: flow.Approval): string {
  const name = r.deviceName || t("A device");
  const platform = flow.platformName(r.platform);
  return platform && !name.toLowerCase().includes(platform.toLowerCase()) ? t("{device} ({platform})", { device: name, platform }) : name;
}

/** "just now", "3 minutes ago". */
export function ago(iso: string, now = Date.now()): string {
  const minutes = Math.round((now - new Date(iso).getTime()) / 60_000);
  if (minutes < 1) return t("just now");
  return new Intl.RelativeTimeFormat(locale(), { numeric: "auto" }).format(-minutes, "minute");
}

/** "3:45 PM", on the app's clock (core/time). */
export function clock(iso: string): string {
  return formatTime(iso, { hour: "numeric", minute: "2-digit" });
}

class Requests {
  // ---- A device with the keys ----
  /** Other devices' open requests. */
  list = $state<flow.Approval[]>([]);
  /** Whether this device holds the keys (and so sees requests). */
  holds = $state(false);
  /** Requests whose popup was put away. They stay in the list. */
  hidden = $state<string[]>(load(HIDDEN));
  /** The request the dialog shows, if it's open. */
  shown = $state<string | null>(null);
  /** This device's code for a request it's checking, once the new device showed its own. */
  codes = $state<Record<string, string>>({});
  busy = $state(false);
  problem = $state<string | null>(null);
  /** Waiting for a device to ask again after "Check it here instead" (it had shown its code). */
  restarting = $state<string | null>(null);
  /** What this device just did, for a moment's word. */
  done = $state<{ name: string; how: "approved" | "rejected" } | null>(null);
  /** This device's sign-in, to tell its own checking from another's. */
  me = $state<string | null>(null);

  // ---- The device asking ----
  mine = $state<flow.Approval | null>(null);
  myCode = $state<string | null>(null);
  /** The person said here that the other device shows the same code. */
  confirmed = $state(false);
  /** Raw: it's compared with itself a while later, to take it down, and a proxy isn't what was set. */
  outcome = $state.raw<Outcome | null>(null);
  /** A word while asking: another device started over, so this one asked again. */
  note = $state<string | null>(null);

  /** Requests taken up on this device since it started (only this run of the app can finish them). */
  private here = new Set<string>();
  /** Whose request the reveal was for, so a new device checking it gets a new code. */
  private codeFor: string | null = null;
  private notified = new Set<string>();
  private client: CoreClient | null = null;
  private shell: NativeShell | null = null;
  private platform = "";
  private online: () => boolean = () => true;
  private stop: AbortController | null = null;
  private poke: (() => void) | null = null;

  get waiting(): flow.Approval[] {
    return this.list.filter((r) => PENDING.has(r.state));
  }

  get asking(): boolean {
    // Approved there, but not yet confirmed here.
    return !!this.mine && (PENDING.has(this.mine.state) || this.mine.state === "approved");
  }

  /** The request the dialog is on. */
  get current(): flow.Approval | null {
    return this.list.find((r) => r.id === this.shown) ?? null;
  }

  /** Whether this device is the one checking `r`, and can finish it. */
  checkingHere(r: flow.Approval): boolean {
    return r.state !== "waiting" && this.here.has(r.id) && (!r.approver || r.approver === this.me);
  }

  /** Another device is checking `r`, or this one was and lost its half (it restarted). */
  checkingElsewhere(r: flow.Approval): boolean {
    return r.state !== "waiting" && !this.checkingHere(r);
  }

  start(client: CoreClient, o: { shell: NativeShell | null; platform: string; online: () => boolean }): () => void {
    this.stopLooking();
    this.client = client;
    this.shell = o.shell;
    this.platform = o.platform;
    this.online = o.online;
    const stop = new AbortController();
    this.stop = stop;
    const back = () => {
      if (document.visibilityState === "visible") this.poke?.();
    };
    document.addEventListener("visibilitychange", back);
    stop.signal.addEventListener("abort", () => document.removeEventListener("visibilitychange", back));
    void this.loop(stop.signal);
    return () => this.stopLooking();
  }

  private stopLooking() {
    this.stop?.abort();
    this.stop = null;
  }

  /** Looks now rather than at the next tick. */
  look() {
    this.poke?.();
  }

  private async loop(signal: AbortSignal) {
    while (!signal.aborted) {
      if (this.online()) {
        try {
          await this.tick();
        } catch {
          // Offline, or a server before 1.7.0: the next look tries again.
        }
      }
      const fast = this.asking || (this.shown !== null && this.current !== null && this.current.state !== "waiting") || this.restarting;
      await new Promise<void>((resolve) => {
        const t = setTimeout(resolve, fast ? 2000 : 10_000);
        this.poke = () => {
          clearTimeout(t);
          resolve();
        };
        signal.addEventListener("abort", () => {
          clearTimeout(t);
          resolve();
        });
      });
      this.poke = null;
    }
  }

  private async tick() {
    const client = this.client;
    if (!client) return;
    const local = await flow.localStatus(client);
    const state = local.status.state;
    this.holds = state === "ready";
    if (state === "ready") {
      this.mine = null;
      this.myCode = null;
      if (!this.me) this.me = (await client.api<flow.ServerKeys>("GET", "api/v1/account/keys")).thisDevice;
      await this.lookAtRequests(client);
    } else {
      this.list = [];
      // Signed in again, or asking for the keys: a new sign-in, so read which one this is anew.
      this.me = null;
      if (state === "waiting" || this.mine) await this.lookAtMine(client);
    }
  }

  private async lookAtRequests(client: CoreClient) {
    const list = await flow.openRequests(client);
    const ids = new Set(list.map((r) => r.id));
    this.list = list;
    // New ones: a word from the system (when this window isn't in front), and the popup.
    for (const r of list) {
      if (this.notified.has(r.id)) continue;
      this.notified.add(r.id);
      if (this.restarting && r.device === this.restarting) {
        // The device asked again after "Check it here instead": take it up straight away.
        this.restarting = null;
        this.shown = r.id;
        await this.takeUp(r);
        continue;
      }
      if (r.state === "waiting" && !this.hidden.includes(r.id) && this.shown === null) this.shown = r.id;
      if (!document.hasFocus() || document.visibilityState !== "visible") {
        void this.shell
          ?.notify({
            id: `approval:${r.id}`,
            kind: "approval",
            title: t("A new device wants your keys"),
            body: t("{device} asked at {time}. Approve it or reject it in Drusite.", { device: deviceLabel(r), time: clock(r.createdAt) }),
            data: "",
          })
          .catch(() => {});
      }
    }
    for (const id of this.notified) {
      if (!ids.has(id)) void this.shell?.withdraw(`approval:${id}`).catch(() => {});
    }
    if (this.shown && !ids.has(this.shown) && !this.restarting) this.shown = null;
    this.hidden = this.hidden.filter((id) => ids.has(id));
    save(HIDDEN, this.hidden);
    // The one being checked here: its code, once the new device showed its own.
    const r = this.current;
    if (r && r.state === "revealed" && this.checkingHere(r) && !this.codes[r.id]) {
      const full = await flow.approval(client, r.id);
      this.codes = { ...this.codes, [r.id]: await flow.approverCode(client, full) };
    }
  }

  private async lookAtMine(client: CoreClient) {
    let r: flow.Approval | null;
    if (this.mine) {
      r = (await flow.myRequest(client)) ?? (await flow.approval(client, this.mine.id).catch(() => null));
      if (!r) r = this.mine.state === "approved" ? this.mine : { ...this.mine, state: "expired" };
    } else {
      // Picked up again after the app restarted while waiting.
      r = await flow.myRequest(client);
      if (!r || !(PENDING.has(r.state) || r.state === "approved")) return;
    }
    this.mine = r;
    if (r.state === "waiting") {
      // Handed back before it was revealed: the next device brings a new code.
      this.myCode = null;
      this.codeFor = null;
      this.confirmed = false;
    } else if (PENDING.has(r.state) || r.state === "approved") {
      if (this.myCode === null || this.codeFor !== r.approver) {
        try {
          this.myCode = await flow.revealCode(client, r);
        } catch (e) {
          if ((e as { code?: string }).code !== "otherApprover") throw e;
          // It showed its code to another device before: a new request, with a new code.
          await this.askAgain(client);
          return;
        }
        this.codeFor = r.approver ?? null;
        this.confirmed = false;
      }
      if (r.state === "approved" && this.confirmed) {
        const { status } = await flow.standing(client);
        if (status.state === "ready") this.finish({ kind: "approved", name: r.approverName ?? null });
        else if (status.state !== "waiting") this.unproven();
      }
    } else if (r.state === "denied" && r.reason === "restart") {
      // Another device is checking it instead: this one's code was out, so it asks again.
      // (The ended request names the device that was checking it, not the one taking over.)
      await this.askAgain(client);
    } else if (r.state === "denied" || r.state === "expired") {
      const kind = r.state === "expired" ? "expired" : r.reason === "cancelled" ? "cancelled" : r.reason === "mismatch" ? "mismatch" : "rejected";
      // Cancelled here: nothing to say.
      if (kind === "cancelled") this.finish(null);
      else this.finish({ kind, name: r.approverName ?? null });
    }
  }

  private async askAgain(client: CoreClient) {
    this.note = t("Another device is checking it now, so this one asked again: compare the new code.");
    this.myCode = null;
    this.codeFor = null;
    this.confirmed = false;
    this.mine = await flow.askForKeys(client, this.platform);
  }

  /** It was approved, but nothing the other device signed says whose keys these are. */
  unproven() {
    this.finish({ kind: "unproven", name: this.mine?.approverName ?? null });
  }

  private finish(outcome: Outcome | null) {
    this.mine = null;
    this.myCode = null;
    this.codeFor = null;
    this.confirmed = false;
    this.note = null;
    this.outcome = outcome;
    // Long enough to read; Settings → Security still offers to ask again after.
    if (outcome) setTimeout(() => this.outcome === outcome && (this.outcome = null), outcome.kind === "approved" ? 8000 : 20_000);
  }

  // ---- What the person does on a device with the keys ----

  /** Opens the dialog on a request, and takes it up unless another device is checking it. */
  async review(id: string) {
    this.shown = id;
    this.problem = null;
    const r = this.list.find((x) => x.id === id);
    if (r && r.state === "waiting") await this.takeUp(r);
  }

  private async takeUp(r: flow.Approval) {
    const client = this.client;
    if (!client) return;
    await this.act(async () => {
      // A code from an earlier try isn't this one's.
      const { [r.id]: _, ...codes } = this.codes;
      this.codes = codes;
      const answered = await flow.answer(client, r);
      this.here.add(r.id);
      this.replace(answered);
    });
    this.look();
  }

  /** Checks a request here that another device took up (or this one did, before it restarted). */
  async checkHere(id: string) {
    const client = this.client;
    const r = this.list.find((x) => x.id === id);
    if (!client || !r) return;
    await this.act(async () => {
      const back = await flow.release(client, id);
      if (back.state === "waiting") {
        this.replace(back);
        await this.takeUp(back);
      } else {
        // It had shown its code: it asks again, and this device takes the new request up.
        this.restarting = r.device;
        this.list = this.list.filter((x) => x.id !== id);
      }
    });
  }

  async approve(id: string) {
    const client = this.client;
    if (!client) return;
    await this.act(async () => {
      const full = await flow.approval(client, id);
      await flow.approve(client, full);
      this.done = { name: deviceLabel(full), how: "approved" };
      this.closeOn(id);
    });
  }

  async reject(id: string, signOut: boolean) {
    const client = this.client;
    const r = this.list.find((x) => x.id === id);
    if (!client || !r) return;
    await this.act(async () => {
      await flow.deny(client, r, signOut);
      this.done = { name: deviceLabel(r), how: "rejected" };
      this.closeOn(id);
    });
  }

  /** "Not now": the popup goes; the request stays in the list, for this or any device. */
  dismiss() {
    if (this.shown && !this.hidden.includes(this.shown)) this.hidden = [...this.hidden, this.shown];
    save(HIDDEN, this.hidden);
    this.shown = null;
    this.restarting = null;
    this.problem = null;
  }

  private closeOn(id: string) {
    this.list = this.list.filter((x) => x.id !== id);
    this.here.delete(id);
    if (this.shown === id) this.shown = null;
    void this.shell?.withdraw(`approval:${id}`).catch(() => {});
    setTimeout(() => (this.done = null), 6000);
  }

  private replace(r: flow.Approval) {
    this.list = this.list.map((x) => (x.id === r.id ? { ...x, ...r } : x));
  }

  private async act(f: () => Promise<void>) {
    this.busy = true;
    this.problem = null;
    try {
      await f();
    } catch (e) {
      this.problem = reportError(e);
      this.look();
    } finally {
      this.busy = false;
    }
  }

  // ---- The device asking ----

  async ask(from?: CoreClient) {
    this.client ??= from ?? null;
    const client = this.client;
    if (!client) return;
    this.outcome = null;
    this.note = null;
    this.myCode = null;
    this.codeFor = null;
    this.confirmed = false;
    this.mine = await flow.askForKeys(client, this.platform);
    this.look();
  }

  /** The other device shows the same code: this one takes the keys once it's approved there. */
  async matches() {
    const client = this.client;
    const code = this.myCode;
    if (!client || !code) return;
    await flow.confirmCode(client, code);
    this.confirmed = true;
    this.look();
  }

  /** The codes differ: someone may be in between. The request ends, and this device keeps nothing. */
  async differs() {
    const client = this.client;
    const r = this.mine;
    this.finish({ kind: "mismatch", name: r?.approverName ?? null });
    if (!client) return;
    await flow.forget(client);
    if (r) await flow.deny(client, r, false).catch(() => {});
  }

  cancel() {
    const client = this.client;
    const r = this.mine;
    this.finish(null);
    if (client && r) void flow.deny(client, r, false).catch(() => {});
  }
}

export const requests = new Requests();
