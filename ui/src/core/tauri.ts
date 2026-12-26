// SPDX-License-Identifier: AGPL-3.0-or-later

// The Tauri transport: the only file in the UI that imports Tauri.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";

import type { NativeRecorder, NativeShell, Transport } from "./client";
import { type MenuEdit, menuEdit } from "./menu-edit";
import type { Command, Event, Response } from "./types";

/** The Tauri event the core's events arrive on (see crates/drusite-app). */
const EVENT = "drusite://event";

/** Phones and tablets have no dialog plugin (see crates/drusite-app): files come from an
 *  `<input type="file">` as bytes there. iPadOS calls itself a Mac, but one with a touch screen. */
const mobile =
  typeof navigator !== "undefined" &&
  (/Android|iPhone|iPad/.test(navigator.userAgent) ||
    (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1));

const pickers: Pick<Transport, "pickFolder" | "pickFile"> = {
  async pickFolder(title: string): Promise<string | null> {
    const folder = await open({ directory: true, title });
    return typeof folder === "string" ? folder : null;
  },

  async pickFile(title: string, extensions: string[]): Promise<string | null> {
    const file = await open({ directory: false, title, filters: [{ name: title, extensions }] });
    return typeof file === "string" ? file : null;
  },
};

/** The native meeting recorder (crates/drusite-app/src/recordings.rs). */
const recorder: NativeRecorder = {
  abilities: () => invoke("recorder", { call: { type: "abilities" } }),
  start: (computerSound, meta) => invoke("recorder", { call: { type: "start", computerSound, meta } }),
  note: (meta) => invoke("recorder", { call: { type: "note", meta } }),
  status: () => invoke("recorder", { call: { type: "status" } }),
  pause: () => invoke("recorder", { call: { type: "pause" } }),
  resume: () => invoke("recorder", { call: { type: "resume" } }),
  stop: () => invoke("recorder", { call: { type: "stop" } }),
  discard: () => invoke("recorder", { call: { type: "discard" } }),
  unfinished: () => invoke("recorder", { call: { type: "unfinished" } }),
  delete: (id) => invoke("recorder", { call: { type: "delete", id } }),
};

/** Notifications, the menu bar and running in the background (crates/drusite-app/src/shell.rs). */
const shellCall = <T>(call: Record<string, unknown>) => invoke<T>("shell", { call });
const shell: NativeShell = {
  info: () => shellCall({ type: "info" }),
  requestPermission: () => shellCall({ type: "requestPermission" }),
  notify: (n) => shellCall({ type: "notify", ...n }),
  withdraw: (id) => shellCall({ type: "withdraw", id }),
  schedule: (reminders) => shellCall({ type: "schedule", reminders }),
  actions: () => shellCall({ type: "actions" }),
  listen(wake) {
    let stop: (() => void) | undefined;
    let stopped = false;
    void listen(SHELL_EVENT, () => wake()).then((unlisten) => {
      if (stopped) unlisten();
      else stop = unlisten;
    });
    return () => {
      stopped = true;
      stop?.();
    };
  },
  status: (s) => shellCall({ type: "status", ...s }),
  setBackground: (b) => shellCall({ type: "setBackground", ...b }),
  clipboardPicture: () => shellCall({ type: "clipboardPicture" }),
};

/** The Tauri event that says a notification or the menu bar was clicked. */
const SHELL_EVENT = "drusite://shell";

// The Mac menu bar's Undo and Redo, for what has the focus (crates/drusite-app/src/shell.rs).
// (In the browser this file is only bundled, never used.)
if ("__TAURI_INTERNALS__" in window) void listen<MenuEdit>("drusite://edit", (e) => menuEdit(e.payload));

export const tauriTransport: Transport = {
  ...(mobile ? {} : pickers),
  recorder,
  shell,

  call(command: Command): Promise<Response> {
    return invoke<Response>("core", { command });
  },

  subscribe(handler: (event: Event) => void): () => void {
    let stop: (() => void) | undefined;
    let stopped = false;
    void listen<Event>(EVENT, (e) => handler(e.payload)).then((unlisten) => {
      if (stopped) unlisten();
      else stop = unlisten;
    });
    return () => {
      stopped = true;
      stop?.();
    };
  },
};
