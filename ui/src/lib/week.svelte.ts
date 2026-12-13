// SPDX-License-Identifier: AGPL-3.0-or-later

// The day a week starts on (Settings → Language & region): the journal's calendar, a database's
// calendar and every month a day is picked from start their weeks on it. The app sets it when
// the settings arrive and when they change; what reads it in a `$derived` follows.

let start = $state(1);

/** 0 for Sunday, 1 for Monday. */
export const weekStart = (): number => start;

export function setWeekStart(day: number): void {
  start = day === 0 ? 0 : 1;
}
