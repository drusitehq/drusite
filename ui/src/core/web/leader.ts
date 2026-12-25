// SPDX-License-Identifier: AGPL-3.0-or-later

// The tab whose worker owns the store: the core, the session with the server, and the sync
// connection. Other tabs send it their commands (see worker.ts).
//
// The sync loop is `crates/drusite-core/src/sync/net.rs` and the account supervisor's, in the
// browser: the same pings, silence limit, backoff and "which workspace to join" rule.

import { passes } from "../agent-activity";
import type { AccountStatus, ApiError, AskStatus, AskUpdate, Command, Event, Response, ShareInfo, SyncPhase } from "../types";
import init, { WasmCore, wipeStore } from "./wasm/drusite_wasm.js";
import { forgetKey, remember, remembered, storeKey } from "./keys";
import * as server from "./server";

const PING_EVERY = 30_000;
/** drusite-core's `SETTLE_EVERY`: two answers to one line that the other device hasn't parted. */
const SETTLE_EVERY = 3_000;
const SILENT_FOR = 75_000;
const BACKOFF_MIN = 1_000;
const BACKOFF_MAX = 5 * 60_000;
const FAILED_RETRY = 5 * 60_000;
const FILES_AT_ONCE = 4;
/** The most documents one question to the server names (its limit). */
const ASK_AT_ONCE = 5000;
/** Protocol 2 first (end-to-end encrypted workspaces); an older server picks 1. */
const SUBPROTOCOLS = ["drusite.sync.v2", "drusite.sync.v1"];
/** The close code the server ends a connection with when it signed this device out. */
const SIGNED_OUT_CLOSE = 4001;

/** What to say while the server can't be reached. The cause goes to the console. */
const OFFLINE = "Can't reach the server right now. Your notes are in this browser, and sync when it's back.";

type Result = { ok: Response } | { err: ApiError };

const accountError = (e: unknown): ApiError => ({ code: "account", message: e instanceof Error ? e.message : String(e) });

/** What the leader needs from the worker around it. */
export interface Host {
  /** Sends an event to every tab, or every tab but `except`. */
  emit(event: Event, except?: string): void;
  /** Sends the tab `to` (or every tab) to `url`. */
  navigate(url: string, to?: string): void;
}

export class Leader {
  private status: AccountStatus = { server: null, email: null, phase: "signedOut", message: null, serverVersion: null };
  private socket: WebSocket | null = null;
  private wake: (() => void) | null = null;
  private stopped = false;
  private moving = new Set<string>();
  private sendingCopies = false;
  /** Files of workspaces that aren't open (`workspace/file`) the server didn't take: not tried
   * again until the next connection. */
  private notTaken = new Set<string>();
  /** When vectors were last made here (search by meaning in an encrypted workspace). */
  private vectorsAt = 0;
  /** Files already sent with a published copy (page + blob), so each goes once. */
  private copyFilesSent = new Set<string>();
  private asking = new Map<string, AbortController>();
  /** Signed in, as far as the last word from the server goes. */
  private signedIn = false;

  private constructor(
    private core: WasmCore,
    private readonly host: Host,
    private readonly memory: WebAssembly.Memory,
  ) {}

  /** How big the core's WebAssembly memory is, in bytes. */
  get memoryBytes(): number {
    return this.memory.buffer.byteLength;
  }

  /** Opens the store (OPFS where the browser has it) and starts the session with the server. */
  static async start(host: Host): Promise<Leader> {
    const { memory } = await init();
    const { key, fresh } = await storeKey();
    // A tab that closed a moment ago may still hold OPFS's handles: try a few times.
    let core: WasmCore | null = null;
    let cleared = false;
    for (let attempt = 0; ; attempt++) {
      try {
        core = await WasmCore.open(key, true);
        break;
      } catch (e) {
        // A key made just now meeting a store from before: that store's key is gone (the
        // browser's site data was partly cleared), so nothing can read it. Start afresh; a
        // signed-in browser gets its notes back from the server.
        if (fresh && !cleared && String(e).includes("store key doesn't open")) {
          console.warn("drusite: this browser's store is from a key it no longer has; starting afresh");
          wipeStore();
          cleared = true;
          continue;
        }
        console.warn("drusite: opening the store", e);
        if (attempt >= 20) throw e;
        await new Promise((r) => setTimeout(r, 250));
      }
    }
    const leader = new Leader(core, host, memory);
    void leader.run();
    return leader;
  }

  get persistent(): boolean {
    return this.core.persistent;
  }

  // ---- Commands ----

  /** Runs one command from tab `from`. */
  async handle(from: string, command: Command): Promise<Result> {
    try {
      const special = await this.account(from, command);
      if (special) return { ok: special };
    } catch (e) {
      return { err: isApiError(e) ? e : accountError(e) };
    }
    const result = this.run_core(command);
    // Another tab showing the page sees the edit as it would one from another device.
    if ("ok" in result && command.type === "edit" && result.ok.type === "edited" && !isEmpty(result.ok.outcome.patch))
      this.host.emit({ type: "pageChanged", page: command.page, patch: result.ok.outcome.patch }, from);
    return result;
  }

  private run_core(command: Command): Result {
    const result = JSON.parse(this.core.handle(JSON.stringify(command))) as Result;
    this.after();
    return result;
  }

  /** After every call into the core: pass its events on, and push what changed. */
  private after(): void {
    const events = JSON.parse(this.core.takeEvents()) as Event[];
    for (const e of events) this.host.emit(e);
    if (this.core.takeChanged()) this.pushChanges();
    // Another workspace is open: reconnect, for it.
    if (this.core.takeSwitched()) this.socket?.close();
  }

  private get workspace(): string {
    return this.core.workspaceId();
  }

  /** Refuses to go on with what began in workspace `ws` once another is open. */
  private stillIn(ws: string): void {
    if (this.workspace !== ws)
      throw { code: "invalid", message: "Another workspace was opened before this was done. Open the first one again, and try again." } satisfies ApiError;
  }

  /** The commands that need the server or the browser rather than the core, answered here. */
  private async account(from: string, command: Command): Promise<Response | null> {
    // Ask in an end-to-end encrypted workspace: found and kept here (docs/phase11.md §6).
    if (this.signedIn && (command.type === "setServerAi" || (this.core.asksHere() && /^(ask(Status)?|conversations?|renameConversation|deleteConversation|transcribeMeeting|summarizeMeeting)$/.test(command.type)))) {
      const answered = await (await import("./sealedAsk")).handle(this.here(), command);
      if (answered) return answered;
    }
    switch (command.type) {
      case "accountStatus":
        return { type: "account", status: this.status };
      case "api": {
        if (!this.signedIn) return null;
        const path = command.path === "ws" ? `api/v1/workspaces/${this.workspace}` : command.path.replace(/^ws\//, `api/v1/workspaces/${this.workspace}/`);
        if (!path.startsWith("api/v1/") || path.includes("..")) throw accountError(new Error("only the server's API can be called"));
        const body = await server.api(command.method, `/${path}`, command.body === null ? undefined : JSON.parse(command.body));
        return { type: "api", body: JSON.stringify(body ?? null) };
      }
      case "signIn":
        this.host.navigate("/web/login", from);
        return { type: "done" };
      case "cancelSignIn":
        return { type: "done" };
      case "signOut":
        await this.signOut(command.force ?? false);
        return { type: "done" };
      case "agentActivity": {
        // The browser has no agents of its own: the list is the server's.
        if (!this.signedIn) return { type: "agentActivity", calls: [], next: null, agents: [], serverProblem: null };
        try {
          const page = await server.agentActivityPage(this.workspace, command.query);
          // An encrypted workspace's summaries are sealed: the core opens them, and they're
          // searched here, as the server couldn't.
          const opened = this.run_core({ type: "openServerAgentCalls", items: JSON.stringify(page.items) });
          if ("err" in opened) throw opened.err;
          const calls = opened.ok.type === "serverAgentCalls" ? opened.ok.activity.filter((c) => passes(command.query, c)) : [];
          return { type: "agentActivity", calls, next: page.next, agents: page.agents ?? [], serverProblem: null };
        } catch (e) {
          return { type: "agentActivity", calls: [], next: null, agents: [], serverProblem: e instanceof Error ? e.message : String(e) };
        }
      }
      case "undoAgentCall": {
        if (command.source !== "server") return null;
        const ws = this.workspace;
        try {
          await server.undoAgentCall(ws, command.id);
        } catch (e) {
          // An encrypted workspace: the server can't undo it, so this device does, then says so.
          if (!(e instanceof server.ServerError) || e.code !== "on_device") throw e;
          const item = (await server.agentActivity(ws)).find((i) => i.id === command.id);
          if (!item) throw e;
          this.stillIn(ws);
          const undone = this.run_core({ type: "undoSealedAgentCall", id: item.id, sealedSummary: item.sealedSummary ?? null, effects: JSON.stringify(item.effects ?? []) });
          if ("err" in undone) throw undone.err;
          await server.markAgentCallUndone(ws, command.id);
        }
        return { type: "done" };
      }
      case "askStatus":
        return { type: "askStatus", status: await this.askStatus() };
      case "conversations":
        return { type: "conversations", conversations: await server.conversations(this.workspace) };
      case "conversation":
        return { type: "conversation", conversation: await server.conversation(this.workspace, command.id) };
      case "renameConversation":
        await server.renameConversation(this.workspace, command.id, command.title);
        return { type: "done" };
      case "deleteConversation":
        await server.deleteConversation(this.workspace, command.id);
        return { type: "done" };
      case "ask": {
        const control = new AbortController();
        this.asking.set(command.request, control);
        const update = (u: AskUpdate) => {
          if (control.signal.aborted) return;
          this.host.emit({ type: "ask", request: command.request, update: u });
          if (u.type === "done" || u.type === "failed") this.asking.delete(command.request);
        };
        // A browser keeps no providers of its own: device models are only in the apps.
        if (command.model?.startsWith("device:"))
          throw { code: "unsupported", message: "That model is set up on another device. Pick one from your server or your account." } satisfies ApiError;
        const body = {
          conversation: command.conversation,
          question: command.question,
          today: command.today,
          page: command.page,
          model: command.model ?? null,
        };
        await server.ask(this.workspace, body, control.signal, update);
        return { type: "done" };
      }
      // The server's AI and the account's own providers. A browser keeps no providers of its
      // own (a key in a web page is a key in JavaScript, and most vendors refuse browser
      // origins), so the "this device" commands answer that there are none.
      case "accountAi":
        if (!this.signedIn)
          return {
            type: "accountAi",
            ai: {
              signedIn: false,
              message: "Sign in to a Drusite server to use its AI.",
              server: [],
              account: [],
              accountsEnabled: false,
              accountsPrivate: false,
              choices: { chat: null, summaries: null, transcription: null },
              serverDefaults: { chat: null, summaries: null, transcription: null },
            },
          };
        return { type: "accountAi", ai: await server.accountAi() };
      case "saveAccountAiProvider": {
        const { provider, keyDropped } = await server.saveAccountAiProvider(command);
        this.host.emit({ type: "aiChanged" });
        return { type: "accountAiProviderSaved", provider, keyDropped };
      }
      case "deleteAccountAiProvider":
        await server.deleteAccountAiProvider(command.id);
        this.host.emit({ type: "aiChanged" });
        return { type: "done" };
      case "accountAiModels":
        return { type: "aiModels", models: await server.accountAiModels(command.provider) };
      case "setAccountAiModels":
        await server.setAccountAiModels(command.provider, command.models);
        this.host.emit({ type: "aiChanged" });
        return { type: "done" };
      case "testAccountAiProvider":
        return { type: "aiCheck", steps: await server.testAccountAiProvider(command.provider, command.chatModel, command.embeddingModel) };
      case "setAiChoice":
        await server.setAiChoice(command.feature, command.model);
        this.host.emit({ type: "aiChanged" });
        return { type: "done" };
      // Meetings are transcribed on the server: a browser keeps no models of its own.
      case "transcribeMeeting":
        if (command.transcription.startsWith("device:") || command.summaries?.startsWith("device:"))
          throw { code: "unsupported", message: "A browser can't use a device's models. Choose models from your server or account." } satisfies ApiError;
        await server.transcribeMeeting(this.workspace, command);
        return { type: "done" };
      case "summarizeMeeting":
        if (command.summaries.startsWith("device:"))
          throw { code: "unsupported", message: "A browser can't use a device's models. Choose a model from your server or account." } satisfies ApiError;
        await server.summarizeMeeting(this.workspace, command.page, command.summaries);
        return { type: "done" };
      case "stopMeeting":
        await server.stopMeeting(this.workspace, command.page);
        return { type: "done" };
      case "cancelAsk":
        this.asking.get(command.request)?.abort();
        this.asking.delete(command.request);
        return { type: "done" };
      case "share":
        try {
          return { type: "share", share: await server.share(this.workspace, command.page) };
        } catch (e) {
          const local = JSON.parse(this.core.localShare(command.page)) as ShareInfo | { err: ApiError };
          if ("err" in local) throw local.err;
          local.message = this.signedIn ? server.shareWords(e) : "Sign in to a Drusite server to publish pages.";
          return { type: "share", share: local };
        }
      case "publish":
        return this.mirrored(command.page, { type: "publish", includeSubpages: command.change.includeSubpages }, (ws) => server.publish(ws, command.page, command.change));
      case "unpublish":
        return this.mirrored(command.page, { type: "unpublish" }, (ws) => server.unpublish(ws, command.page));
      case "regenerateShareLink":
        return this.mirrored(command.page, { type: "newLink" }, (ws) => server.regenerateShareLink(ws, command.page));
      default:
        return null;
    }
  }

  private async askStatus(): Promise<AskStatus> {
    const none = (reason: string, message: string, signedIn: boolean): AskStatus => ({
      signedIn,
      available: false,
      message,
      reason,
      model: null,
      modelRef: null,
      semantic: false,
      embeddingModel: null,
      indexing: 0,
      pageScope: false,
    });
    if (!this.signedIn) return none("not_signed_in", "Sign in to a Drusite server to ask your notes.", false);
    try {
      const s = await server.askStatus(this.workspace);
      return {
        signedIn: true,
        available: s.available,
        message: s.message,
        reason: s.reason,
        model: s.model,
        modelRef: s.modelRef ?? null,
        semantic: s.semantic,
        embeddingModel: s.embeddingModel ?? null,
        indexing: Math.max(0, s.indexing),
        pageScope: s.pageScope ?? false,
      };
    } catch (e) {
      if (e instanceof server.Unreachable) return none("unreachable", "Not connected to the server right now.", true);
      if (e instanceof server.ServerError && e.code === "forbidden") return none("syncing", "Your notes are still syncing with the server.", true);
      return none("unreachable", e instanceof Error ? e.message : String(e), true);
    }
  }

  // ---- The account ----

  private setStatus(phase: SyncPhase, message: string | null = null): void {
    const next = { ...this.status, phase, message };
    if (JSON.stringify(next) === JSON.stringify(this.status)) return;
    this.status = next;
    this.host.emit({ type: "accountChanged", status: next });
  }

  /**
   * Signs this browser out: on the server, then its copy of the notes goes. Not while the server
   * may lack some of them, unless `force`: this copy may be the only one.
   */
  private async signOut(force: boolean): Promise<void> {
    if (!force) {
      const unsent = this.core.unsent();
      if (unsent > 0 || this.status.phase !== "online") {
        const what = unsent > 0 ? "Some of this browser's notes haven't reached the server yet" : "The server can't be reached to check that it has all of this browser's notes";
        throw { code: "invalid", message: `${what}. Signing out now deletes this browser's copy, and what only it has is lost. Connect to the server first, or sign out anyway.` } satisfies ApiError;
      }
    }
    try {
      await server.logout();
    } catch (e) {
      // Offline: the copy still goes. The server's session ends when it runs out, or from
      // Account → Devices on another device.
      if (!(e instanceof server.Unreachable)) throw e;
    }
    await this.wipe();
    this.host.navigate("/");
  }

  /** Closes the store and deletes it and its key. */
  private async wipe(): Promise<void> {
    this.stopped = true;
    this.socket?.close();
    this.socket = null;
    this.core.free();
    try {
      wipeStore();
    } finally {
      await forgetKey();
    }
  }

  /** Tells the loop to look again now (back online, a tab came forward). */
  kick(): void {
    this.wake?.();
  }

  private sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const timer = setTimeout(done, ms);
      function done() {
        clearTimeout(timer);
        resolve();
      }
      this.wake = done;
    });
  }

  /** The supervisor's loop: one connection at a time, until the store is closed. */
  private async run(): Promise<void> {
    let backoff = BACKOFF_MIN;
    const grow = () => {
      const current = backoff;
      backoff = Math.min(backoff * 2, BACKOFF_MAX);
      return current + current * Math.random() * 0.25;
    };
    while (!this.stopped) {
      let session: Awaited<ReturnType<typeof server.session>>;
      try {
        session = await server.session();
      } catch {
        // Offline. A browser that was signed in still is, as far as it knows.
        const last = this.signedIn ? null : await remembered().catch(() => null);
        if (last) {
          this.signedIn = true;
          this.status = { ...this.status, server: last.server, email: last.email };
        }
        this.setStatus(this.signedIn ? "offline" : "signedOut", this.signedIn ? OFFLINE : null);
        await this.sleep(grow());
        continue;
      }
      if (session === "noServer") {
        // The development server: notes stay in this browser.
        this.signedIn = false;
        this.setStatus("signedOut");
        return;
      }
      if (session === "signedOut") {
        // Signed out from another device: this browser's copy goes with the session.
        await this.wipe();
        this.host.navigate("/");
        return;
      }
      if (session === "none") {
        await remember(null).catch(() => {});
        // A first visit (or just signed out): straight to signing in. A browser with notes of
        // its own (its sign-in ran out) keeps them and offers Sign in under Settings.
        if (this.core.isBlank()) {
          this.host.navigate("/web/login");
          return;
        }
        this.signedIn = false;
        this.core.setAccountEmail(null);
        this.status = { ...this.status, server: location.origin + "/", email: null };
        this.setStatus("signedOut", null);
        await this.sleep(FAILED_RETRY);
        continue;
      }
      this.signedIn = true;
      this.status = { ...this.status, server: session.server, email: session.email };
      await remember({ server: session.server, email: session.email }).catch(() => {});
      // Another account than last time, or this server set up again: what it had is forgotten,
      // and everything here is offered to it.
      if (session.user) this.core.setAccountUser(session.user);
      this.core.setAccountEmail(session.email);
      const ended = await this.connect();
      if (this.stopped) return;
      if (ended === "online") backoff = BACKOFF_MIN;
      if (ended === "failed") await this.sleep(FAILED_RETRY);
      else await this.sleep(grow());
    }
  }

  /** One connection: how it ended. */
  private async connect(): Promise<"online" | "never" | "failed"> {
    this.setStatus("connecting");
    let join: string;
    try {
      const list = await server.workspaces();
      // The open workspace was on the server and isn't in the list now: find out why.
      const mine = this.workspace;
      if (this.core.currentOnServer() && !list.some((w) => w.id === mine)) {
        const s = await server.api<{ state: string }>("GET", `/api/v1/workspaces/${mine}/membership`).catch(() => null);
        if (s && (s.state === "removed" || s.state === "deleted")) {
          this.core.loseWorkspace(mine, s.state);
          this.after();
        }
      }
      // The restricted trees of the open workspace this person can reach.
      if (list.some((w) => w.id === this.workspace)) await this.listTrees();
      join = this.core.workspaceToJoin(JSON.stringify(list.filter((w) => w.role !== "guest")));
      if (join === "own" && this.core.asksHere() && !this.core.serverAiHere())
        void import("./sealedAsk")
          .then((m) => m.keepServerAiOff(this.here()))
          .catch(() => {});
    } catch (e) {
      console.warn("drusite: not connected", e);
      this.setStatus("offline", OFFLINE);
      return "never";
    }
    if (join === "conflict") {
      this.setStatus(
        "failed",
        "This device has notes of its own, and the account already has notes from another device. Drusite can't merge two sets of notes yet, so this device isn't syncing.",
      );
      return "failed";
    }
    const url = new URL("/api/v1/sync", location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    return new Promise((resolve) => {
      const socket = new WebSocket(url, SUBPROTOCOLS);
      socket.binaryType = "arraybuffer";
      this.socket = socket;
      this.notTaken.clear();
      let welcomed = false;
      let heard = Date.now();
      let nonce = 0n;
      let failed: string | null = null;
      const send = (frames: Uint8Array[]) => {
        for (const f of frames) if (socket.readyState === WebSocket.OPEN) socket.send(f as Uint8Array<ArrayBuffer>);
      };
      const ping = setInterval(() => {
        if (Date.now() - heard > SILENT_FOR) {
          failed = "the server stopped answering";
          socket.close();
          return;
        }
        nonce += 1n;
        send([WasmCore.ping(nonce)]);
        this.guard(() => send(this.core.syncRetry()));
        this.moveFiles();
      }, PING_EVERY);
      const settle = setInterval(() => started.then(() => this.guard(() => this.core.syncSettle())), SETTLE_EVERY);
      // Frames wait for the start: after the welcome the trees are listed again first.
      let started: Promise<void> = Promise.resolve();
      let joining = join === "own" ? null : join;
      const fail = (e: unknown) => {
        failed = e instanceof Error ? e.message : String(e);
        socket.close();
      };
      socket.onmessage = (m) => {
        heard = Date.now();
        if (!(m.data instanceof ArrayBuffer)) return;
        const frame = new Uint8Array(m.data);
        if (!welcomed) {
          try {
            const version = WasmCore.welcome(frame);
            welcomed = true;
            this.status = { ...this.status, serverVersion: version.trim() || null };
          } catch (e) {
            fail(e);
            return;
          }
          started = (async () => {
            // Now the server is listening for changes to this person's access, what they can
            // reach is looked at again: a change since the list above (whose notice found no
            // connection to close) shows here, and any later one closes this connection.
            if (join === "own" && this.core.currentOnServer()) await this.listTrees();
            if (socket.readyState !== WebSocket.OPEN) return;
            this.setStatus("online", join === "own" ? (this.core.notSyncing() ?? null) : null);
            send(this.core.syncStart(join === "own" ? undefined : join));
            this.after();
            this.moveFiles();
          })().catch(fail);
          return;
        }
        started = started
          .then(async () => {
            if (socket.readyState !== WebSocket.OPEN) return;
            send(this.core.syncReceive(frame));
            this.after();
            // Joined: the workspace's restricted trees this person has (a page a group shares
            // with them already) weren't listed for it. This connection is open, so a later
            // change closes it.
            if (joining && this.core.workspaceId() === joining) {
              joining = null;
              await this.listTrees();
              if (socket.readyState === WebSocket.OPEN) send(this.core.syncOutgoing());
            }
            // A page that may be someone else's now: what this person can reach, asked again.
            if (this.core.takeAccessInDoubt()) {
              await this.listTrees();
              if (socket.readyState === WebSocket.OPEN) send(this.core.syncOutgoing());
            }
          })
          .catch(fail);
      };
      socket.onclose = (c) => {
        clearInterval(ping);
        clearInterval(settle);
        if (this.socket === socket) this.socket = null;
        if (this.stopped) return resolve("never");
        try {
          this.core.syncStop();
        } catch {
          // The core is closing.
        }
        if (c.code === SIGNED_OUT_CLOSE) {
          void this.wipe().then(() => this.host.navigate("/"));
          return resolve("never");
        }
        if (failed && welcomed) {
          this.setStatus("failed", failed);
          return resolve("failed");
        }
        this.setStatus("connecting");
        resolve(welcomed ? "online" : "never");
      };
    });
  }

  /** Gives the core the restricted trees of the open workspace this person can reach. */
  private async listTrees(): Promise<void> {
    const ws = this.workspace;
    const trees = await server.api<unknown[]>("GET", `/api/v1/workspaces/${ws}/trees`).catch(() => null);
    if (!trees) return;
    const list = JSON.stringify(trees);
    const lost = await this.lostDocuments(ws, this.core.treesInDoubt(list));
    if (this.stopped || this.workspace !== ws) return;
    this.core.setTrees(list, lost ? JSON.stringify(lost) : undefined);
    this.after();
  }

  /**
   * Which of `docs` the server doesn't have at all: it lost them (its data is gone, or was restored
   * from an older backup). Null if it can't say, and then nothing here is dropped.
   */
  private async lostDocuments(ws: string, docs: string[]): Promise<string[] | null> {
    const lost: string[] = [];
    try {
      for (let i = 0; i < docs.length; i += ASK_AT_ONCE) {
        const answer = await server.api<{ unknown: string[] }>("POST", `/api/v1/workspaces/${ws}/unknown-documents`, { docs: docs.slice(i, i + ASK_AT_ONCE) });
        lost.push(...answer.unknown);
      }
    } catch (e) {
      console.warn("drusite: asking what the server has", e);
      return null;
    }
    return lost;
  }

  /** Runs `f` on the core, closing the connection if it fails. */
  private guard(f: () => void): void {
    try {
      f();
      this.after();
    } catch (e) {
      console.warn("drusite: sync", e);
      this.socket?.close();
    }
  }

  private pushChanges(): void {
    const socket = this.socket;
    if (!socket || socket.readyState !== WebSocket.OPEN || this.status.phase !== "online") return;
    try {
      for (const f of this.core.syncOutgoing()) socket.send(f as Uint8Array<ArrayBuffer>);
    } catch (e) {
      console.warn("drusite: sync", e);
      socket.close();
    }
    this.moveFiles();
  }

  /**
   * Changes how `page` is shared. In an encrypted workspace the device keeps that too, no wider than
   * what was `asked` whatever the server answers.
   */
  private async mirrored(
    page: string,
    asked: { type: "publish"; includeSubpages: boolean | null } | { type: "unpublish" } | { type: "newLink" },
    change: (ws: string) => Promise<ShareInfo>,
  ): Promise<Response> {
    const ws = this.workspace;
    const share = await shareCall(() => change(ws));
    this.stillIn(ws);
    const kept = JSON.parse(this.core.mirrorShare(page, JSON.stringify(share), JSON.stringify(asked))) as { ok?: ShareInfo; err?: ApiError };
    if (!kept.ok) throw kept.err;
    void this.sendCopies();
    return { type: "share", share: kept.ok };
  }

  /** Published pages of an encrypted workspace: their readable copies, a minute after an edit. */
  private async sendCopies(): Promise<void> {
    if (this.sendingCopies || this.status.phase !== "online") return;
    this.sendingCopies = true;
    const ws = this.workspace;
    for (const page of this.core.publishedDue()) {
      if (this.stopped || this.workspace !== ws) break;
      const made = this.core.publishedCopy(page);
      if (!made) continue;
      const { copy, files } = JSON.parse(made) as { copy: unknown; files: string[] };
      try {
        for (const blob of files) {
          if (this.stopped || this.workspace !== ws) break;
          const bytes = this.copyFilesSent.has(page + blob) ? null : this.core.publishedFile(blob);
          if (!bytes) continue;
          await server.sendPublishedFile(ws, page, blob, bytes);
          this.copyFilesSent.add(page + blob);
        }
        await server.sendPublishedCopy(ws, page, copy);
        if (!this.stopped && this.workspace === ws) this.core.publishedSent(page);
      } catch (e) {
        console.warn("drusite: published copy", e);
      }
    }
    this.sendingCopies = false;
  }

  private here() {
    return { core: this.core, workspace: this.workspace, emit: (request: string, update: AskUpdate) => this.host.emit({ type: "ask", request, update }), after: () => this.after(), asking: this.asking };
  }

  /** Attachments: up what the server lacks, down what the UI asked for. */
  private moveFiles(): void {
    if (this.status.phase !== "online") return;
    void this.sendCopies();
    if (this.core.asksHere() && this.core.serverAiHere() && Date.now() - this.vectorsAt > 30_000) {
      this.vectorsAt = Date.now() + 3_600_000;
      void import("./sealedAsk")
        .then((m) => m.background(this.here()))
        .catch(() => {})
        .finally(() => (this.vectorsAt = Date.now()));
    }
    const ws = this.workspace;
    const work: [string, boolean][] = [
      ...this.core.attachmentsToUpload().map((b): [string, boolean] => [b, true]),
      ...this.core.attachmentsWanted().map((b): [string, boolean] => [b, false]),
    ];
    for (const [blob, up] of work) {
      if (this.moving.size >= FILES_AT_ONCE) break;
      if (this.moving.has(blob)) continue;
      const bytes = up ? this.core.attachment(blob) : undefined;
      if (up && !bytes) continue;
      this.moving.add(blob);
      const done = (f: () => void) => {
        this.moving.delete(blob);
        if (this.stopped) return;
        this.guard(f);
        this.moveFiles();
      };
      // In an encrypted workspace the server knows a file by its sealed ID.
      const address = this.core.attachmentAddress(blob);
      (up ? server.upload(ws, address, bytes!).then(() => done(() => this.core.attachmentUploaded(blob))) :
        server.download(ws, address).then((got) =>
          done(() => (got ? this.core.attachmentArrived(blob, got) : this.core.attachmentUnavailable(blob))),
        )
      ).catch((e: unknown) => {
        this.moving.delete(blob);
        console.warn(`drusite: attachment ${blob}`, e);
      });
    }
    this.moveFilesElsewhere();
  }

  /** Files of workspaces that aren't open, once the open one's are on their way. */
  private moveFilesElsewhere(): void {
    if (this.moving.size >= FILES_AT_ONCE) return;
    for (const place of this.core.attachmentsElsewhere()) {
      if (this.moving.size >= FILES_AT_ONCE) break;
      const [ws, blob] = place.split("/") as [string, string];
      if (this.moving.has(blob) || this.notTaken.has(place)) continue;
      const ready = this.core.attachmentElsewhere(ws, blob) as [string, Uint8Array] | undefined;
      if (!ready) {
        this.notTaken.add(place);
        continue;
      }
      this.moving.add(blob);
      server
        .upload(ws, ready[0], ready[1])
        .then(() => {
          this.moving.delete(blob);
          if (this.stopped) return;
          this.core.attachmentUploadedTo(ws, blob);
          this.moveFiles();
        })
        .catch((e: unknown) => {
          this.moving.delete(blob);
          this.notTaken.add(place);
          console.warn(`drusite: attachment ${blob}`, e);
        });
    }
  }
}

async function shareCall(f: () => Promise<ShareInfo>): Promise<ShareInfo> {
  try {
    return await f();
  } catch (e) {
    throw accountError(new Error(server.shareWords(e)));
  }
}

function isApiError(e: unknown): e is ApiError {
  return typeof e === "object" && e !== null && "code" in e && "message" in e && !(e instanceof Error);
}

function isEmpty(patch: { upserted: unknown[]; removed: unknown[]; order: unknown[] | null }): boolean {
  return patch.upserted.length === 0 && patch.removed.length === 0 && patch.order === null;
}
