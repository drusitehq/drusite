// SPDX-License-Identifier: AGPL-3.0-or-later

// A meeting reminder's floating panel in the desktop apps, as Notion's: what the reminder says
// comes in the page's address (crates/drusite-app/src/shell.rs makes the window), and each
// button goes back through the app's `shell` command. Plain TypeScript, so the panel loads none
// of the app.

import { plural, t } from "../lib/i18n/i18n";
import { loadLanguage } from "../lib/i18n/load";

// In the app's language: the device's choice is in the same storage.
await loadLanguage();

type Content = { id: string; title: string; body: string; start: number; provider: string; link: boolean };

const internals = (window as unknown as { __TAURI_INTERNALS__?: { invoke: (cmd: string, args: unknown) => Promise<unknown> } })
  .__TAURI_INTERNALS__;

function call(c: Record<string, unknown>): Promise<unknown> {
  return internals ? internals.invoke("shell", { call: c }) : Promise.resolve();
}

const content: Content = JSON.parse(decodeURIComponent(location.hash.slice(1).replace(/\+/g, " "))) as Content;
const $ = (id: string) => document.getElementById(id)!;

$("panel-title").textContent = content.title;
$("panel-body").textContent = content.body;
const main = $("panel-main") as HTMLButtonElement;
// The page's own labels, in English in panel.html, in the app's language.
for (const id of ["panel-more", "panel-menu"]) $(id).setAttribute("aria-label", t("More"));
$("panel-close").setAttribute("aria-label", t("Dismiss"));
$("panel-close").title = t("Dismiss");
main.textContent = content.link ? t("Join and transcribe") : t("Transcribe");

function soon() {
  const left = content.start - Date.now();
  $("panel-soon").textContent = left > 60_000 ? plural(Math.round(left / 60_000), "In {n} min", "In {n} min") : t("Now");
}
soon();
setInterval(soon, 15_000);

const act = (action: string) => void call({ type: "panelAction", id: content.id, action });
main.addEventListener("click", () => act(content.link ? "join-transcribe" : "transcribe"));
$("panel-close").addEventListener("click", () => act("dismiss"));

// The menu takes the card's place, in the same window: no resizing (which redraws badly on macOS).
const panel = $("panel");
const menu = $("panel-menu");
const items: [string, string][] = [
  ...(content.link ? ([["transcribe", t("Transcribe only")], ["join", t("Join only")]] as [string, string][]) : []),
  ["snooze", t("Snooze 5 min")],
  ["dismiss", t("Dismiss")],
];
for (const [action, label] of items) {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "panel-item";
  b.setAttribute("role", "menuitem");
  b.textContent = label;
  b.addEventListener("click", () => act(action));
  menu.append(b);
}
const back = document.createElement("button");
back.type = "button";
back.className = "panel-item back";
back.setAttribute("aria-label", t("Back"));
// An icon, as the card's other buttons have: a "‹" character sits on the text's baseline, low
// and to the left of the circle's middle.
back.innerHTML =
  '<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m15 18-6-6 6-6" /></svg>';
menu.prepend(back);

const more = $("panel-more");
function showMenu(open: boolean) {
  menu.hidden = !open;
  panel.classList.toggle("menu-open", open);
  more.setAttribute("aria-expanded", String(open));
  (open ? (menu.querySelector(".panel-item:not(.back)") as HTMLElement) : more).focus();
}
more.addEventListener("click", () => showMenu(true));
back.addEventListener("click", () => showMenu(false));
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (!menu.hidden) showMenu(false);
  else act("dismiss");
});

// Another reminder takes this panel's place by changing its hash.
addEventListener("hashchange", () => location.reload());
