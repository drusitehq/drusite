// SPDX-License-Identifier: AGPL-3.0-or-later

// End-to-end encryption, the account half (docs/phase11.md §3): the steps that need both the
// server and the core. The core does every piece of cryptography and keeps every key; this file
// only carries the server's JSON to it and the bodies it makes back. One flow for the apps, the
// browser and the tests.

import type { CoreClient } from "../../core/client";
import type { Command, E2eeStatus } from "../../core/types";

/** The server's record of the account's keys (`GET api/v1/account/keys`), as far as the UI reads it. */
export interface ServerKeys {
  keys: {
    version: number;
    signingPublic: string;
    recoveryMadeAt: string;
    reset: boolean;
    devices: KeyDevice[];
  } | null;
  user: string;
  thisDevice: string;
}

export interface KeyDevice {
  device: string;
  name: string;
  how: "setup" | "approval" | "recovery" | "rotation";
  approvedBy: string | null;
  createdAt: string;
  thisDevice: boolean;
  /** An agent device (docs/phase11.md §6.4): its name, and the workspaces it reads. */
  agent?: { name: string; workspaces: string[] } | null;
}

/** A request to approve a device, as the server keeps it. */
export interface Approval {
  id: string;
  state: "waiting" | "answered" | "revealed" | "approved" | "denied";
  device: string;
  deviceName: string;
  createdAt: string;
  expiresAt: string;
  approverNonce: string | null;
  newNonce: string | null;
  approverCertificate: string | null;
  mine: boolean;
  /** From an agent device (docs/phase11.md §6.4): what it may read. */
  agent?: { name: string; workspaces: string[]; private: boolean } | null;
}

// ---- The core's commands -------------------------------------------------------------------

type Local = { status: E2eeStatus; safetyCode: string | null };

async function local(client: CoreClient): Promise<Local> {
  const r = await client.e2ee({ type: "e2eeLocal" }, "e2ee");
  return { status: r.status, safetyCode: r.safetyCode };
}

async function sync(client: CoreClient, keys: unknown): Promise<Local> {
  const r = await client.e2ee({ type: "e2eeSync", keys: JSON.stringify(keys) }, "e2ee");
  return { status: r.status, safetyCode: r.safetyCode };
}

async function body(client: CoreClient, command: Command): Promise<unknown> {
  return JSON.parse((await client.e2ee(command, "e2eeBody")).body);
}

/** Forgets every key this device holds. */
export async function forget(client: CoreClient): Promise<void> {
  await client.e2ee({ type: "e2eeForget" }, "done");
}

/** Whether a word is on the recovery key's list. */
export async function isWord(client: CoreClient, word: string): Promise<boolean> {
  return (await client.e2ee({ type: "e2eeCheckWord", word }, "e2eeWord")).known;
}

/** What this device holds, without asking the server. */
export const localStatus = local;

export interface Standing {
  status: E2eeStatus;
  safetyCode: string | null;
  keys: ServerKeys;
}

/** Asks the server, and brings this device's keys up to date with what it says. */
export async function standing(client: CoreClient): Promise<Standing> {
  const here = await local(client);
  const since = here.status.state === "ready" ? here.status.version : 0;
  const keys = await client.api<ServerKeys>("GET", `api/v1/account/keys?since=${since}`);
  const synced = await sync(client, keys);
  return { ...synced, keys };
}

/** Makes the account's first keys. Answers the recovery key's words, to show once. */
export async function setUp(client: CoreClient): Promise<string> {
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys");
  const made = await client.e2ee({ type: "e2eeSetUp", user: keys.user, device: keys.thisDevice, resetFrom: null }, "e2eeSetUp");
  const words = made.words;
  try {
    await client.api("POST", "api/v1/account/keys", JSON.parse(made.body));
  } catch (e) {
    // The server didn't take them: nothing was sealed with them, so they go.
    await forget(client);
    throw e;
  }
  await standing(client);
  return words;
}

/**
 * Starts over with new keys, for someone who lost every device and their recovery key (§3.5).
 * People they share with see their safety code change, and give them access again once they
 * accept it. Answers the new recovery key's words, to show once.
 */
export async function startOver(client: CoreClient): Promise<string> {
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys");
  if (!keys.keys) return await setUp(client);
  const made = await client.e2ee(
    { type: "e2eeSetUp", user: keys.user, device: keys.thisDevice, resetFrom: keys.keys.version },
    "e2eeSetUp",
  );
  await client.api("POST", "api/v1/account/keys", JSON.parse(made.body));
  await standing(client);
  return made.words;
}

/** Opens the keys with the recovery key's words. */
export async function recover(client: CoreClient, words: string): Promise<void> {
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys?since=0");
  const registration = await body(client, { type: "e2eeRecover", words, keys: JSON.stringify(keys) });
  await client.api("POST", "api/v1/account/devices/keys", registration);
  await standing(client);
}

/** Asks another device for the keys. Answers the request. */
export async function askForKeys(client: CoreClient): Promise<Approval> {
  const request = await body(client, { type: "e2eeRequestApproval" });
  return client.api<Approval>("POST", "api/v1/account/approvals", request);
}

/** The asking device, once another device answered: reveals its nonce and answers the code to show. */
export async function revealCode(client: CoreClient, approval: Approval): Promise<string> {
  const keys = await client.api<{ keys: { signingPublic: string } | null }>("GET", "api/v1/account/keys");
  if (!keys.keys) throw new Error("This account has no encryption keys any more.");
  const r = await client.e2ee(
    { type: "e2eeReveal", approval: JSON.stringify(approval), accountSigning: keys.keys.signingPublic },
    "e2eeCode",
  );
  await client.api("POST", `api/v1/account/approvals/${approval.id}/reveal`, JSON.parse(r.body ?? "null"));
  return r.code;
}

export async function approval(client: CoreClient, id: string): Promise<Approval> {
  return client.api<Approval>("GET", `api/v1/account/approvals/${id}`);
}

/** Requests waiting for this device (only a device that holds the keys gets any). */
export async function waitingRequests(client: CoreClient): Promise<Approval[]> {
  return client.api<Approval[]>("GET", "api/v1/account/approvals");
}

/** The approving device takes up a request. */
export async function answer(client: CoreClient, request: Approval): Promise<Approval> {
  const nonce = await body(client, { type: "e2eeAnswer", approval: JSON.stringify(request) });
  return client.api<Approval>("POST", `api/v1/account/approvals/${request.id}/answer`, nonce);
}

/** The approving device's code, once the asking device revealed its own. */
export async function approverCode(client: CoreClient, request: Approval): Promise<string> {
  return (await client.e2ee({ type: "e2eeApproverCode", approval: JSON.stringify(request) }, "e2eeCode")).code;
}

/** The approving device's yes. Only after the person compared the codes. */
export async function approve(client: CoreClient, request: Approval): Promise<void> {
  const yes = await body(client, { type: "e2eeApprove", approval: JSON.stringify(request) });
  await client.api("POST", `api/v1/account/approvals/${request.id}/approve`, yes);
}

export async function deny(client: CoreClient, request: Approval, signOut: boolean): Promise<void> {
  await client.api("POST", `api/v1/account/approvals/${request.id}/deny`, { signOut });
}

/** A new recovery key. Answers the new words; the old ones stop working. */
export async function newRecoveryKey(client: CoreClient): Promise<string> {
  const made = await client.e2ee({ type: "e2eeNewRecoveryKey" }, "e2eeSetUp");
  await client.api("POST", "api/v1/account/keys/recovery", JSON.parse(made.body));
  return made.words;
}

/**
 * Removes a device from the keys (§3.5): new account keys, signed by the current ones, for every
 * other device, then the device is signed out. What it already had stays with it.
 */
export async function removeDevice(client: CoreClient, device: string): Promise<void> {
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys");
  const rotation = await body(client, { type: "e2eeRotate", keys: JSON.stringify(keys), remove: [device] });
  await client.api("POST", "api/v1/account/keys", rotation);
  await client.api("POST", `api/v1/account/devices/${device}/sign-out`, {});
  await standing(client);
}

/** Waits `ms`, or less if `signal` aborts. */
export function pause(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(t);
      resolve();
    });
  });
}

/** Whether the open workspace is end-to-end encrypted. */
export async function openIsEncrypted(client: CoreClient): Promise<boolean> {
  const list = await client.listWorkspaces();
  return list.some((w) => w.current && w.encrypted);
}

/**
 * Moves a page in an encrypted workspace (§5.3): this device makes the move and seals it, and the
 * server applies it. `shared` makes a tree every member has too (`everyone` says how), for
 * sharing with guests.
 */
export async function movePage(
  client: CoreClient,
  page: string,
  to: "workspace" | "private" | "shared",
  everyone: "editor" | "viewer" | null = null,
): Promise<void> {
  const r = await client.e2ee({ type: "e2eeMovePage", page, to, everyone }, "e2eeBody");
  await client.api("POST", `ws/pages/${page}/move-sealed`, JSON.parse(r.body));
}
