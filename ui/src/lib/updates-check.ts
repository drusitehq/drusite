// SPDX-License-Identifier: AGPL-3.0-or-later

// Check for Updates, on the UI's side: this device's choices (kept on the device, like the
// theme), the daily check on launch, versions compared, and whether the server is older or newer
// than the app.

import type { CoreClient } from "../core/client";
import type { UpdateCheck } from "../core/types";
import { APP_VERSION } from "../version";

const AUTO = "drusite.updates.auto";
const PRE = "drusite.updates.prereleases";
const LAST = "drusite.updates.lastCheck";
const SKIPPED = "drusite.updates.skipped";
const DAY_MS = 24 * 60 * 60 * 1000;

/** The web app updates with its server: it has nothing to check. */
export const isWeb = import.meta.env.MODE === "web" || import.meta.env.VITE_DRUSITE_CORE === "wasm";

export interface Version {
  core: [number, number, number];
  pre: string[];
}

export function parseVersion(s: string | null | undefined): Version | null {
  const m = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+.*)?$/.exec((s ?? "").trim());
  if (!m) return null;
  return { core: [Number(m[1]), Number(m[2]), Number(m[3])], pre: m[4] ? m[4].split(".") : [] };
}

/** Semver order: negative when `a` is older. Unparseable versions compare equal. */
export function compareVersions(a: string, b: string): number {
  const x = parseVersion(a);
  const y = parseVersion(b);
  if (!x || !y) return 0;
  for (let i = 0; i < 3; i++) if (x.core[i] !== y.core[i]) return x.core[i]! - y.core[i]!;
  if (!x.pre.length || !y.pre.length) return y.pre.length - x.pre.length;
  for (let i = 0; i < Math.min(x.pre.length, y.pre.length); i++) {
    const p = x.pre[i]!;
    const q = y.pre[i]!;
    const np = /^\d+$/.test(p);
    const nq = /^\d+$/.test(q);
    if (np && nq && Number(p) !== Number(q)) return Number(p) - Number(q);
    if (np !== nq) return np ? -1 : 1;
    if (p !== q) return p < q ? -1 : 1;
  }
  return x.pre.length - y.pre.length;
}

export const isPrerelease = (v: string) => (parseVersion(v)?.pre.length ?? 0) > 0;

const store = (() => {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
})();

export const prefs = {
  /** Checks once a day on launch; on unless turned off. */
  get auto(): boolean {
    return store?.getItem(AUTO) !== "0";
  },
  set auto(on: boolean) {
    store?.setItem(AUTO, on ? "1" : "0");
  },
  /** Pre-releases: off on stable builds and on on pre-release builds, unless chosen. */
  get prereleases(): boolean {
    const v = store?.getItem(PRE);
    return v === null || v === undefined ? isPrerelease(APP_VERSION) : v === "1";
  },
  set prereleases(on: boolean) {
    store?.setItem(PRE, on ? "1" : "0");
  },
};

/** Where this app stands with its server, by major.minor (patch releases always work together). */
export function serverStanding(serverVersion: string | null): "same" | "older" | "newer" | "unknown" {
  const s = parseVersion(serverVersion);
  const a = parseVersion(APP_VERSION);
  if (!s || !a) return "unknown";
  if (s.core[0] === a.core[0] && s.core[1] === a.core[1]) return "same";
  return compareVersions(serverVersion!, APP_VERSION) < 0 ? "older" : "newer";
}

let serverVersion: string | null = null;

/** The signed-in server's version, as sync last heard it. */
export function setServerVersion(v: string | null): void {
  serverVersion = v;
}

/** Why a canvas can't be made now: the server is older than the app's major.minor, and servers
 *  before canvases refuse their documents. */
export function canvasBlocked(): string | null {
  return serverStanding(serverVersion) === "older"
    ? `Your server runs Drusite ${serverVersion}, which is older than this app. Canvases need it updated to ${APP_VERSION.replace(/-.*$/, "")} or later.`
    : null;
}

/**
 * The daily check on launch: the update to tell about, if there's one this device hasn't
 * skipped. Quiet on any failure (the button says what went wrong).
 */
export async function checkOnLaunch(client: CoreClient): Promise<UpdateCheck | null> {
  if (isWeb || !prefs.auto) return null;
  const last = Number(store?.getItem(LAST) ?? 0);
  if (Date.now() - last < DAY_MS) return null;
  try {
    const check = await client.checkForUpdates(prefs.prereleases);
    store?.setItem(LAST, String(Date.now()));
    if (!check.update || store?.getItem(SKIPPED) === check.update.version) return null;
    return check;
  } catch {
    return null;
  }
}

/** Dismissing the launch toast skips that version for automatic checks (not for the button). */
export function skip(version: string): void {
  store?.setItem(SKIPPED, version);
}

/** Opens a release page or file: in the system's browser in the apps, a new tab on the web. */
export async function openRelease(client: CoreClient, url: string): Promise<void> {
  try {
    await client.openReleaseLink(url);
  } catch {
    window.open(url, "_blank", "noopener,noreferrer");
  }
}
