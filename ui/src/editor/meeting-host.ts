// SPDX-License-Identifier: AGPL-3.0-or-later

// The app's side of a meeting's tab bar: what the bar shows at its end (Start transcribing, the
// recording's time, Summarize…). The editor draws the tabs; the app mounts its controls in the
// space after them, so they sit on the tabs' line as Notion's do.

export type MeetingPart = "summary" | "notes" | "transcript";

/** What the tab bar knows of its meeting, for the controls. */
export interface MeetingTabs {
  /** The tab shown. */
  shown: MeetingPart;
  /** The tabs with words in them. */
  filled: Record<MeetingPart, boolean>;
  /** Whether the Transcript tab has a recording. */
  recorded: boolean;
  /** Shows another tab. */
  show: (part: MeetingPart) => void;
}

/** Controls mounted in one tab bar. */
export interface MeetingSlot {
  update(tabs: MeetingTabs): void;
  destroy(): void;
}

type Host = (target: HTMLElement, tabs: MeetingTabs) => MeetingSlot;

let host: Host | null = null;

export function setMeetingHost(h: Host | null): void {
  host = h;
}

export function meetingHost(): Host | null {
  return host;
}
