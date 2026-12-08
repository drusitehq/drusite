// SPDX-License-Identifier: AGPL-3.0-or-later

// Notifications where there's no app around the page: the browser's own (the web app, and the
// in-memory core of `npm run dev`). The browser shows a notification only while the tab is open,
// and can't schedule one, so reminders are timers in the page; a reminder that comes due shows in
// the page itself (lib/notify/MeetingCard.svelte), and as a system notification too when the
// tab isn't the one in front. No push service: Drusite is self-hosted, and a browser's push goes
// through its maker's servers.

import type { NativeShell, NotifyPermission, ShellAction, ShellInfo, ShellReminder } from "../../core/client";

function permission(): NotifyPermission {
  if (typeof Notification === "undefined") return "unsupported";
  return Notification.permission === "default" ? "prompt" : Notification.permission;
}

export function browserShell(): NativeShell {
  const waiting: ShellAction[] = [];
  const wakers = new Set<() => void>();
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  const shown = new Map<string, Notification>();
  /** Reminders already shown, by event and start: given again every few minutes, each comes once. */
  const fired = new Set<string>();
  const push = (a: ShellAction) => {
    waiting.push(a);
    for (const w of wakers) w();
  };
  const show = (id: string, title: string, body: string, onclick: () => void) => {
    if (permission() !== "granted" || document.visibilityState === "visible") return;
    shown.get(id)?.close();
    const n = new Notification(title, { body, tag: id });
    n.onclick = () => {
      window.focus();
      n.close();
      onclick();
    };
    shown.set(id, n);
  };
  const info = (): ShellInfo => ({ platform: "web", notifications: permission(), background: null });
  return {
    info: async () => info(),
    async requestPermission() {
      if (typeof Notification === "undefined") return "unsupported";
      await Notification.requestPermission();
      return permission();
    },
    async notify(n) {
      show(n.id, n.title, n.body, () => push({ kind: n.kind, id: n.id.replace(/^\w+:/, ""), action: "open", data: n.data }));
    },
    async withdraw(id) {
      shown.get(id)?.close();
      shown.delete(id);
    },
    async schedule(reminders: ShellReminder[]) {
      for (const t of timers.values()) clearTimeout(t);
      timers.clear();
      for (const r of reminders) {
        const wait = r.at - Date.now();
        // Timers further off than a day are set again by the next schedule (every few minutes).
        const key = `${r.id}@${r.start}`;
        if (wait > 86_400_000 || r.start + 60_000 < Date.now() || fired.has(key)) continue;
        timers.set(
          r.id,
          setTimeout(() => {
            timers.delete(r.id);
            fired.add(key);
            // In the page: the card. Out of it: the system's notification, which brings it back.
            push({ kind: "meeting", id: r.id, action: "show", data: r.data });
            show(`meeting:${r.id}`, r.title, r.body, () => push({ kind: "meeting", id: r.id, action: "open", data: r.data }));
          }, Math.max(0, wait)),
        );
      }
    },
    async actions() {
      return waiting.splice(0);
    },
    listen(wake) {
      wakers.add(wake);
      return () => wakers.delete(wake);
    },
    async status() {},
    async setBackground() {
      return info();
    },
  };
}
