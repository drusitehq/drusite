// SPDX-License-Identifier: AGPL-3.0-or-later

// End-to-end encryption, the account half (docs/phase11.md §3): the steps that need both the
// server and the core. The core does every piece of cryptography and keeps every key; this file
// only carries the server's JSON to it and the bodies it makes back. One flow for the apps, the
// browser and the tests.

import type { CoreClient } from "../../core/client";
import type { Command, E2eeStatus } from "../../core/types";
import { t } from "../i18n/i18n";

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
}

/** A request to approve a device, as the server keeps it. */
export interface Approval {
  id: string;
  /** "expired" only from `mine` (the asking device's own, after it ran out). */
  state: "waiting" | "answered" | "revealed" | "approved" | "denied" | "expired";
  device: string;
  deviceName: string;
  createdAt: string;
  expiresAt: string;
  approverNonce: string | null;
  newNonce: string | null;
  approverCertificate: string | null;
  mine: boolean;
  /** What the asking device runs on (servers and apps from 1.7.0; "" before). */
  platform?: string;
  /** The device checking it, once one took it up, and its name (servers from 1.7.0). */
  approver?: string | null;
  approverName?: string | null;
  /** Why it was turned down: "cancelled", "rejected", "restart" (asks again) or "mismatch". */
  reason?: string | null;
}

/** How a request's platform reads: "Mac", "iPhone", "a web browser". */
export function platformName(platform: string | undefined): string | null {
  const names: Record<string, string> = {
    macos: "Mac",
    windows: "Windows",
    linux: "Linux",
    ios: "iPhone",
    ipados: "iPad",
    android: "Android",
    web: t("Web browser"),
  };
  return (platform && names[platform]) || null;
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

/**
 * Asks the server, and brings this device's keys up to date with what it says: a newer version
 * (after a device was removed elsewhere), and the earlier versions' keys, which the core takes
 * only through the signed steps from the first (hence `since=0`). Then, if this device holds
 * earlier versions the server's record lacks (keys replaced before 1.6.2), gives them, sealed
 * for the current version, so a device approved later trusts what was certified under them.
 */
export async function standing(client: CoreClient): Promise<Standing> {
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys?since=0");
  const synced = await sync(client, keys);
  if (synced.status.state === "ready") {
    const up = await client.e2ee({ type: "e2eeEarlierKeys", keys: JSON.stringify(keys) }, "e2eeUpload");
    if (up.body) await client.api("POST", "api/v1/account/keys/earlier", JSON.parse(up.body));
  }
  return { ...synced, keys };
}

/**
 * [`standing`] quietly, for the app to run when sync comes online: a device keeps up with its
 * account's keys without anyone opening Settings → Security (before 1.6.2 it didn't, so a tablet
 * kept approving with keys the server no longer took). Only for a device that holds the keys.
 */
export async function keepUp(client: CoreClient): Promise<void> {
  const here = await local(client);
  if (here.status.state !== "ready") return;
  await standing(client);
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

/** Asks another device for the keys, saying what this device runs on. Answers the request. */
export async function askForKeys(client: CoreClient, platform = ""): Promise<Approval> {
  const request = (await body(client, { type: "e2eeRequestApproval" })) as Record<string, unknown>;
  return client.api<Approval>("POST", "api/v1/account/approvals", { ...request, platform });
}

/** This device's own request, the latest it made (to pick up waiting after a restart). */
export async function myRequest(client: CoreClient): Promise<Approval | null> {
  return client.api<Approval>("GET", "api/v1/account/approvals/mine").catch(() => null);
}

/** Every open request of the account, whichever device is checking it (approving devices). */
export async function openRequests(client: CoreClient): Promise<Approval[]> {
  return client.api<Approval[]>("GET", "api/v1/account/approvals?all=true");
}

/** Hands a request this or another device took up back: it waits again, or (once the asking
 *  device showed its code) ends, and that device asks again by itself. */
export async function release(client: CoreClient, id: string): Promise<Approval> {
  return client.api<Approval>("POST", `api/v1/account/approvals/${id}/release`);
}

/**
 * The asking device, once another device answered: reveals its nonce and answers the code to show.
 * Asked again for the same one (after a restart), it's the same code.
 */
export async function revealCode(client: CoreClient, approval: Approval): Promise<string> {
  const keys = await client.api<{ keys: { signingPublic: string } | null }>("GET", "api/v1/account/keys");
  if (!keys.keys) throw new Error(t("This account has no encryption keys any more."));
  const r = await client.e2ee(
    { type: "e2eeReveal", approval: JSON.stringify(approval), accountSigning: keys.keys.signingPublic },
    "e2eeCode",
  );
  if (approval.state === "answered") {
    await client.api("POST", `api/v1/account/approvals/${approval.id}/reveal`, JSON.parse(r.body ?? "null"));
  }
  return r.code;
}

/**
 * The person says the other device shows the code this one does. This device takes no keys before:
 * a server in the middle could say it was approved when the codes differed.
 */
export async function confirmCode(client: CoreClient, code: string): Promise<void> {
  await client.e2ee({ type: "e2eeConfirmCode", code }, "done");
}

export async function approval(client: CoreClient, id: string): Promise<Approval> {
  return client.api<Approval>("GET", `api/v1/account/approvals/${id}`);
}

/** Requests waiting for this device (only a device that holds the keys gets any). */
export async function waitingRequests(client: CoreClient): Promise<Approval[]> {
  return client.api<Approval[]>("GET", "api/v1/account/approvals");
}

/** The approving device takes up a request, once its keys are up to date (it signs with them). */
export async function answer(client: CoreClient, request: Approval): Promise<Approval> {
  await standing(client);
  const nonce = await body(client, { type: "e2eeAnswer", approval: JSON.stringify(request) });
  return client.api<Approval>("POST", `api/v1/account/approvals/${request.id}/answer`, nonce);
}

/** The approving device's code, once the asking device revealed its own. */
export async function approverCode(client: CoreClient, request: Approval): Promise<string> {
  return (await client.e2ee({ type: "e2eeApproverCode", approval: JSON.stringify(request) }, "e2eeCode")).code;
}

/** The approving device's yes. Only after the person compared the codes. */
export async function approve(client: CoreClient, request: Approval): Promise<void> {
  // Keys replaced on another device since it answered: catch up, so the certificate is signed
  // with the keys the server takes now.
  await standing(client);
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
 * Removes devices from the keys (§3.5): new account keys, signed by the current ones, for every
 * other device, then each is signed out. What they already had stays with them. Several at once
 * replace the keys once (a reinstalled phone's earlier sign-ins, say), not once each.
 */
export async function removeDevices(client: CoreClient, devices: string[]): Promise<void> {
  await standing(client);
  const keys = await client.api<ServerKeys>("GET", "api/v1/account/keys?since=0");
  const rotation = await body(client, { type: "e2eeRotate", keys: JSON.stringify(keys), remove: devices });
  await client.api("POST", "api/v1/account/keys", rotation);
  for (const device of devices) await client.api("POST", `api/v1/account/devices/${device}/sign-out`, {});
  await standing(client);
}

/**
 * The devices with your keys, newest first within each name, with each one's earlier sign-ins of
 * the same name: a phone reinstalled, or signed out and in, leaves its old sign-in in the list
 * until it's removed, and all of them show the same name.
 */
export function earlierSignIns(devices: KeyDevice[]): Map<string, KeyDevice[]> {
  const byName = new Map<string, KeyDevice[]>();
  for (const d of devices) {
    const list = byName.get(d.name) ?? [];
    list.push(d);
    byName.set(d.name, list);
  }
  const older = new Map<string, KeyDevice[]>();
  for (const list of byName.values()) {
    if (list.length < 2) continue;
    list.sort((a, b) => b.createdAt.localeCompare(a.createdAt));
    // The newest is the one in use, unless this device is one of them.
    const keep = list.find((d) => d.thisDevice) ?? list[0]!;
    // Only older ones: a newer sign-in of the same name is another device, or this one's successor.
    const rest = list.filter((d) => d !== keep && !d.thisDevice && d.createdAt < keep.createdAt);
    if (rest.length) older.set(keep.device, rest);
  }
  return older;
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
