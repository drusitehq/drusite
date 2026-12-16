// SPDX-License-Identifier: AGPL-3.0-or-later

// Takes the splash screen (index.html, which links its styles) away once the app has drawn its
// first screen, and the crystals have finished growing: the animation is never cut off. Nothing
// waits on it: the app starts under it as it plays.

import { applyTheme } from "../core/theme";

/** When the last crystal has grown (splash.css: 220 ms, four of 80 ms, and 520 ms), in ms. */
const GROWN_MS = 1_060;
/** However slowly the app starts, the splash goes this long after the page loads. */
const AT_MOST_MS = 8_000;
/** The app is drawn but hasn't said its first screen is up (one that doesn't say, say). */
export const AFTER_MOUNT_MS = 3_000;

const splash = document.getElementById("splash");
/** When the animation started playing (it waits for the window to be on screen), if it has. */
let started: number | null = null;
/** The app has said it's on screen: the splash goes once the animation is over. */
let done = false;
let going = false;

/** Starts the animation (held until now, splash.css), from its beginning. */
function play(): void {
  if (!splash || started !== null) return;
  started = performance.now();
  splash.classList.add("playing");
  if (done) leave();
}

/** The app is on screen: the splash fades out once its animation is over, counted from when it
 *  started playing (an app that's quicker than the window waits for it). */
export function splashDone(): void {
  done = true;
  if (started !== null) leave();
}

function leave(): void {
  if (!splash || going || started === null) return;
  going = true;
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const wait = still ? 0 : Math.max(0, GROWN_MS - (performance.now() - started));
  setTimeout(() => {
    splash.classList.add("leaving");
    const gone = () => {
      if (!splash.isConnected) return;
      splash.remove();
      // The system bars and the browser's colour, kept on the splash's purple, follow the theme.
      applyTheme();
    };
    splash.addEventListener("transitionend", gone, { once: true });
    // A webview that skips the transition (hidden, say) still lets it go.
    setTimeout(gone, 400);
  }, wait);
}

// The desktop apps keep their window hidden until the page has drawn (crates/drusite-app's
// `shell`), so the splash is the first thing in it, and the animation starts once the window is
// on screen: a hidden window's page draws no frames, and played there it would be over unseen.
// Two frames, so it's laid out, or 50 ms, since a hidden window may not give frames at all.
// Phones and tablets show the page at once (their launch screen is the splash's colour): it plays
// there straight away. iPadOS calls itself a Mac, but one with a touch screen (as core/tauri.ts).
const shell = (window as { __TAURI_INTERNALS__?: { invoke(cmd: string, args: unknown): Promise<unknown> } }).__TAURI_INTERNALS__;
const phone = /Android|iPhone|iPad/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1);
if (shell && !phone) {
  let told = false;
  const painted = () => {
    if (told) return;
    told = true;
    shell.invoke("shell", { call: { type: "painted" } }).then(play, play);
  };
  requestAnimationFrame(() => requestAnimationFrame(painted));
  setTimeout(painted, 50);
  // Should the app never answer, it plays anyway rather than wait on a still, empty splash.
  setTimeout(play, 1_000);
} else {
  play();
}

// The browser tests start at once, with nothing in front of the app.
if (import.meta.env.VITE_DRUSITE_TEST) splash?.remove();
else
  setTimeout(() => {
    play();
    splashDone();
  }, AT_MOST_MS);
