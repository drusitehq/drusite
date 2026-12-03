// SPDX-License-Identifier: AGPL-3.0-or-later

// One worker per tab. OPFS lets one worker at a time hold the store, so the tabs' workers elect
// one with the Web Locks API: it loads the core (leader.ts) and the others send it their
// commands over a BroadcastChannel. Events reach every tab. When the owning tab closes, its
// lock goes with it, the next worker in line takes over, and each tab opens its pages again.
//
// A closing tab's worker can live on for a moment after the tab is gone, answering what reaches
// it, and then end with commands unanswered. An unanswered command may or may not have been
// carried out, so it can't be sent again; it's refused, and the editor shows what was saved.
// To keep that from losing what's typed as a tab closes, the owner steps down when its tab
// goes: from then on it carries nothing out, and says so. What the other tabs sent it and
// haven't heard back about then wasn't carried out, so it waits for the next owner.

import type { ApiError, Command, Event, Response } from "../types";
import { Leader } from "./leader";
import type { FromTab, ToTab } from "./transport";

type Result = { ok: Response } | { err: ApiError };

/** Between workers. */
type Wire =
  | { kind: "call"; from: string; to: string; id: number; command: Command }
  | { kind: "reply"; to: string; id: number; result: Result }
  | { kind: "event"; event: Event; except?: string }
  | { kind: "navigate"; url: string; to?: string }
  | { kind: "leader"; id: string }
  /** The owner's tab closed: it carries out nothing more, and has answered all it carried out. */
  | { kind: "leaving"; id: string }
  | { kind: "who" };

const LOCK = "drusite-store";

const scope = self as unknown as {
  postMessage(message: ToTab): void;
  onmessage: ((e: MessageEvent<FromTab>) => void) | null;
};

const me = crypto.randomUUID();
const channel = new BroadcastChannel("drusite");
let leader: Leader | null = null;
let leaderId: string | null = null;
/** Whether an owner was ever known here, so a new one is a takeover with pages to open again. */
let hadLeader = false;
/** Whether this tab's commands go out: not while there's no owner, or a new one is being given this tab's pages. */
let settled = false;
/** Takeovers begun here, so one overtaken by the next stops. */
let takeovers = 0;
/** This worker's tab closed: as the owner, it carries out nothing more. */
let closing = false;
/** As the owner whose tab closed, it said it's leaving. */
let left = false;
/** Other tabs' commands this owner is carrying out. */
let carrying = 0;

interface Pending {
  command: Command;
  /** The owner it went to, or null while it waits for one. */
  sentTo: string | null;
  done: (r: Result) => void;
}
let nextId = 1;
const pending = new Map<number, Pending>();
/** The pages this tab has open, and how many views each, to open again under a new leader. */
const open = new Map<string, number>();

const REFUSED: Result = { err: { code: "reloaded", message: "the tab that kept your notes closed; try again" } };

const toTab = (m: ToTab) => scope.postMessage(m);
const post = (m: Wire) => channel.postMessage(m);

const host = {
  emit(event: Event, except?: string) {
    if (except !== me) toTab({ kind: "event", event });
    post({ kind: "event", event, except });
  },
  navigate(url: string, to?: string) {
    if (to === undefined || to === me) toTab({ kind: "navigate", url });
    if (to !== me) post({ kind: "navigate", url, to });
  },
};

/** Runs a command wherever the store is, once it's settled there. */
function call(command: Command): Promise<Result> {
  if (leader && settled) return leader.handle(me, command);
  return new Promise((done) => {
    const id = nextId++;
    const p: Pending = { command, sentTo: null, done };
    pending.set(id, p);
    if (settled) send(id, p);
    else if (!leaderId) post({ kind: "who" });
  });
}

/** Runs a command on the owner now, settled or not (opening pages again under a new one). */
function direct(command: Command): Promise<Result> {
  if (leader) return leader.handle(me, command);
  return new Promise((done) => {
    const id = nextId++;
    const p: Pending = { command, sentTo: null, done };
    pending.set(id, p);
    send(id, p);
  });
}

function send(id: number, p: Pending) {
  if (leader) {
    pending.delete(id);
    void leader.handle(me, p.command).then(p.done);
    return;
  }
  if (!leaderId) return post({ kind: "who" });
  p.sentTo = leaderId;
  post({ kind: "call", from: me, to: leaderId, id, command: p.command });
}

/**
 * A new owner of the store (this worker, or another tab's). What went to an owner that ended
 * without stepping down is refused: it may have been carried out. This tab's pages open under
 * the new owner first, since an edit needs its page open; then what waited goes, in order.
 */
async function takeOver(id: string) {
  const takeover = ++takeovers;
  const again = hadLeader;
  hadLeader = true;
  leaderId = id;
  settled = false;
  for (const [n, p] of pending) {
    if (p.sentTo !== null && p.sentTo !== id) {
      pending.delete(n);
      p.done(REFUSED);
    }
  }
  const reopened = again ? await reopen() : [];
  if (takeover !== takeovers) return;
  settled = true;
  for (const [n, p] of pending) if (p.sentTo === null) send(n, p);
  for (const page of reopened) {
    // Each editor reads its page again, after its own edits that waited are in.
    const patch = { upserted: [], removed: [], order: null, shapes: [], shapesRemoved: [] };
    toTab({ kind: "event", event: { type: "pageChanged", page, patch } });
  }
}

/**
 * Opens this tab's pages under the new owner, returning those it opened. The editor is told
 * the page changed rather than handed it as opened here: the person may be typing, and what
 * was opened can be older than that typing. The editor reads the page itself, after what's
 * typed is in.
 */
async function reopen(): Promise<string[]> {
  const reopened: string[] = [];
  for (const [page, views] of open) {
    let opened = false;
    for (let i = 0; i < views; i++) {
      const r = await direct({ type: "openPage", page });
      opened ||= "ok" in r && r.ok.type === "opened";
    }
    if (opened) reopened.push(page);
  }
  return reopened;
}

/** The owner's tab stepped down: what it wasn't answered about waits for the next owner. */
function leaving(id: string) {
  if (id !== leaderId) return;
  leaderId = null;
  settled = false;
  for (const p of pending.values()) if (p.sentTo === id) p.sentTo = null;
  post({ kind: "who" });
}

/** As the owner whose tab closed: once all it carried out is answered, says it's leaving. */
function stepDown() {
  if (!leader || !closing || carrying > 0 || left) return;
  left = true;
  post({ kind: "leaving", id: me });
}

channel.onmessage = (e: MessageEvent<Wire>) => {
  const m = e.data;
  switch (m.kind) {
    case "call":
      // A closing owner leaves the command unanswered: the tab sends it to the next owner.
      if (leader && m.to === me && !closing) {
        carrying++;
        void leader.handle(m.from, m.command).then((result) => {
          post({ kind: "reply", to: m.from, id: m.id, result });
          carrying--;
          stepDown();
        });
      }
      break;
    case "reply": {
      if (m.to !== me) break;
      const p = pending.get(m.id);
      if (p) {
        pending.delete(m.id);
        p.done(m.result);
      }
      break;
    }
    case "event":
      if (m.except !== me) toTab({ kind: "event", event: m.event });
      break;
    case "navigate":
      if (m.to === undefined || m.to === me) toTab({ kind: "navigate", url: m.url });
      break;
    case "leader":
      if (m.id !== leaderId) void takeOver(m.id);
      break;
    case "leaving":
      leaving(m.id);
      break;
    case "who":
      if (leader && !closing) post({ kind: "leader", id: me });
      break;
  }
};

scope.onmessage = (e: MessageEvent<FromTab>) => {
  const m = e.data;
  if (m.kind === "call") {
    const command = JSON.parse(m.command) as Command;
    void call(command).then((result) => {
      if ("ok" in result) track(command);
      toTab({ kind: "reply", id: m.id, result });
    });
  } else if (m.kind === "wake") {
    leader?.kick();
  } else if (m.kind === "memory") {
    toTab({ kind: "memory", id: m.id, bytes: leader?.memoryBytes ?? 0 });
  } else if (m.kind === "closing") {
    closing = true;
    stepDown();
  }
};

function track(command: Command) {
  if (command.type === "openPage") open.set(command.page, (open.get(command.page) ?? 0) + 1);
  if (command.type === "closePage") {
    const n = (open.get(command.page) ?? 0) - 1;
    if (n > 0) open.set(command.page, n);
    else open.delete(command.page);
  }
}

// Wait in line for the store. Holding the lock is owning it: the promise never settles, so the
// lock is released only when this worker ends (its tab closed).
void navigator.locks.request(LOCK, async () => {
  if (closing) return;
  try {
    leader = await Leader.start(host);
  } catch (e) {
    toTab({ kind: "failed", message: e instanceof Error ? e.message : String(e) });
    return;
  }
  post({ kind: "leader", id: me });
  toTab({ kind: "ready", persistent: leader.persistent });
  await takeOver(me);
  stepDown();
  await new Promise<never>(() => {});
});

// Find out who owns the store, if anyone does yet; a follower is ready once it knows.
post({ kind: "who" });
const asked = setInterval(() => {
  if (leaderId) {
    clearInterval(asked);
    if (!leader) toTab({ kind: "ready", persistent: true });
  } else post({ kind: "who" });
}, 100);
