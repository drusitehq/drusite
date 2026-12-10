// SPDX-License-Identifier: AGPL-3.0-or-later

// Check for Updates, on the UI's side: this device's choices (kept on the device, like the
// theme), the automatic checks (when the app starts, every few hours while it's open, and when
// it's come back to after a while), versions compared, and whether the server is older or newer
// than the app.
//
// iOS and iPadOS update from the App Store or TestFlight only: nothing here checks there, and
// nothing offers a download.

import type { CoreClient } from "../core/client";
import type { UpdateCheck } from "../core/types";
import { APP_VERSION } from "../version";
import { t } from "./i18n/i18n";

const AUTO = "drusite.updates.auto";
const PRE = "drusite.updates.prereleases";
const LAST = "drusite.updates.lastCheck";
const SKIPPED = "drusite.updates.skipped";
/** What the last check found: an update still to take, shown until it's installed. */
const FOUND = "drusite.updates.found";
const HOUR_MS = 60 * 60 * 1000;
/** Checks while the app is open, this often. Releases come several a day. */
export const EVERY_MS = 4 * HOUR_MS;
/** A check isn't made again sooner than this (a restart, a window coming back). */
const AGAIN_MS = HOUR_MS;

/** The web app updates with its server: it has nothing to check. */
export const isWeb = import.meta.env.MODE === "web" || import.meta.env.VITE_DRUSITE_CORE === "wasm";

/** iOS and iPadOS (an iPad says it's a Mac with a touch screen): the App Store updates it. */
export const isIos =
  typeof navigator !== "undefined" && (/iPhone|iPad|iPod/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1));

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
    ? t("Your server runs Drusite {server}, which is older than this app. Canvases need it updated to {version} or later.", {
        server: serverVersion ?? "",
        version: APP_VERSION.replace(/-.*$/, ""),
      })
    : null;
}

/**
 * An automatic check: when the app starts, every few hours while it's open, and when it's come
 * back to. The update to tell about, if there's one newer than this app. Quiet on any failure
 * (the button in Settings › About says what went wrong). `force` checks even if one was made in
 * the last hour.
 */
export async function checkAutomatically(client: CoreClient, force = false): Promise<UpdateCheck | null> {
  if (isWeb || isIos || !prefs.auto) return null;
  const last = Number(store?.getItem(LAST) ?? 0);
  if (!force && Date.now() - last < AGAIN_MS) return found();
  try {
    const check = await client.checkForUpdates(prefs.prereleases);
    store?.setItem(LAST, String(Date.now()));
    if (check.update) store?.setItem(FOUND, JSON.stringify(check));
    else store?.removeItem(FOUND);
    return check.update ? check : null;
  } catch {
    return found();
  }
}

/** The update the last check found, if it's still newer than this app. */
export function found(): UpdateCheck | null {
  try {
    const check = JSON.parse(store?.getItem(FOUND) ?? "null") as UpdateCheck | null;
    if (!check?.update || compareVersions(check.update.version, APP_VERSION) <= 0) return null;
    return check;
  } catch {
    return null;
  }
}

/** Whether the toast for this version was put away (the sidebar still says it's there). */
export function skipped(version: string): boolean {
  return store?.getItem(SKIPPED) === version;
}

/** Putting the toast away: it doesn't come back for this version. */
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
