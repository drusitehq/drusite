// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { type DateForm, addMonths, cardTime, clock, endsBeforeStart, formOf, fromMinutes, monthWeeks, moveStart, pickDay, setWithEnd, setWithTime, showDate, toMinutes, valueOf } from "./dates";

describe("showing a date", () => {
  it("reads a clock as the core does", () => {
    expect(clock("00:05")).toBe("12:05 AM");
    expect(clock("12:00")).toBe("12:00 PM");
    expect(clock("13:05")).toBe("1:05 PM");
  });

  it("shows one moment, or both ends, naming one day once", () => {
    expect(showDate({ start: "2026-12-09", end: null })).toBe("December 9, 2026");
    expect(showDate({ start: "2026-12-09T10:30", end: null })).toBe("December 9, 2026 10:30 AM");
    expect(showDate({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" })).toBe("December 9, 2026 10:30 AM → 11:05 AM");
    expect(showDate({ start: "2026-12-09T23:00", end: "2026-12-10T01:00" })).toBe("December 9, 2026 11:00 PM → December 10, 2026 1:00 AM");
    expect(showDate({ start: "2026-12-03", end: "2026-12-05" })).toBe("December 3, 2026 → December 5, 2026");
    expect(showDate({ start: "2026-12-09T10:30", end: "2026-12-09T10:30" })).toBe("December 9, 2026 10:30 AM");
    expect(showDate({ start: "2026-12-09T10:30", end: "2026-12-09" })).toBe("December 9, 2026 10:30 AM → December 9, 2026");
  });

  it("gives a calendar card the times of its day", () => {
    const meeting = { start: "2026-12-09T10:30", end: "2026-12-09T11:05" };
    expect(cardTime(meeting, "2026-12-09")).toBe("10:30 → 11:05 AM");
    expect(cardTime({ start: "2026-12-09T11:30", end: "2026-12-09T13:00" }, "2026-12-09")).toBe("11:30 AM → 1:00 PM");
    expect(cardTime({ start: "2026-12-09T10:30", end: null }, "2026-12-09")).toBe("10:30 AM");
    const overnight = { start: "2026-12-09T23:00", end: "2026-12-11T01:00" };
    expect(cardTime(overnight, "2026-12-09")).toBe("11:00 PM");
    expect(cardTime(overnight, "2026-12-10")).toBeNull();
    expect(cardTime(overnight, "2026-12-11")).toBe("→ 1:00 AM");
    expect(cardTime({ start: "2026-12-03", end: "2026-12-05" }, "2026-12-03")).toBeNull();
  });
});

describe("minutes", () => {
  it("round-trip, across months, years and early years", () => {
    for (const [day, time] of [
      ["2026-12-09", "10:30"],
      ["2024-02-29", "23:59"],
      ["0002-01-01", "00:00"],
    ] as const) {
      expect(fromMinutes(toMinutes(day, time))).toEqual({ day, time });
    }
    expect(fromMinutes(toMinutes("2026-12-31", "23:30") + 60)).toEqual({ day: "2027-01-01", time: "00:30" });
  });
});

describe("the date editor's form", () => {
  it("opens a range with both times", () => {
    const f = formOf({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
    expect(f).toEqual({ startDay: "2026-12-09", startTime: "10:30", endDay: "2026-12-09", endTime: "11:05", withEnd: true, withTime: true });
    expect(valueOf(f)).toEqual({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
  });

  it("gives an end without a time one", () => {
    expect(formOf({ start: "2026-12-09T10:30", end: "2026-12-09" }).endTime).toBe("11:30");
    expect(formOf({ start: "2026-12-09T10:30", end: "2026-12-11" }).endTime).toBe("10:30");
  });

  it("moves the end with the start, keeping the length", () => {
    const f = formOf({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
    expect(valueOf(moveStart(f, { startTime: "16:00" }))).toEqual({ start: "2026-12-09T16:00", end: "2026-12-09T16:35" });
    expect(valueOf(moveStart(f, { startTime: "23:45" }))).toEqual({ start: "2026-12-09T23:45", end: "2026-12-10T00:20" });
    expect(valueOf(moveStart(f, { startDay: "2026-12-14" }))).toEqual({ start: "2026-12-14T10:30", end: "2026-12-14T11:05" });
    const days = formOf({ start: "2026-12-03", end: "2026-12-05" });
    expect(valueOf(moveStart(days, { startDay: "2026-12-30" }))).toEqual({ start: "2026-12-30", end: "2027-01-01" });
    // A half-typed start changes nothing else.
    expect(moveStart(f, { startDay: "" }).endDay).toBe("2026-12-09");
  });

  it("flags an end before the start", () => {
    const f = formOf({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
    expect(endsBeforeStart(f)).toBe(false);
    expect(endsBeforeStart({ ...f, endTime: "10:00" })).toBe(true);
    expect(endsBeforeStart({ ...f, endDay: "2026-12-08" })).toBe(true);
    expect(endsBeforeStart({ ...f, endDay: "2026-12-10", endTime: "09:00" })).toBe(false);
    // Without the time, only the days count.
    expect(endsBeforeStart({ ...f, endTime: "10:00", withTime: false })).toBe(false);
  });

  it("starts an end an hour after a timed start, or on the start's day", () => {
    const timed = formOf({ start: "2026-12-09T10:30", end: null });
    expect(valueOf(setWithEnd(timed, true))).toEqual({ start: "2026-12-09T10:30", end: "2026-12-09T11:30" });
    expect(valueOf(setWithEnd(formOf({ start: "2026-12-09T23:30", end: null }), true))).toEqual({ start: "2026-12-09T23:30", end: "2026-12-10T00:30" });
    expect(valueOf(setWithEnd(formOf({ start: "2026-12-09", end: null }), true))).toEqual({ start: "2026-12-09", end: "2026-12-09" });
    // Back on, a range keeps the end it had.
    const range = formOf({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
    expect(valueOf(setWithEnd(setWithEnd(range, false), true))).toEqual({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
  });

  it("drops the end, or both times, when turned off", () => {
    const range = formOf({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
    expect(valueOf(setWithEnd(range, false))).toEqual({ start: "2026-12-09T10:30", end: null });
    expect(valueOf(setWithTime(range, false))).toEqual({ start: "2026-12-09", end: "2026-12-09" });
    // And brings the times back when turned on again.
    expect(valueOf(setWithTime(setWithTime(range, false), true))).toEqual({ start: "2026-12-09T10:30", end: "2026-12-09T11:05" });
  });

  it("gives a date its first time when time is turned on", () => {
    const days = formOf({ start: "2026-12-09", end: "2026-12-09" });
    expect(valueOf(setWithTime(days, true))).toEqual({ start: "2026-12-09T09:00", end: "2026-12-09T10:00" });
    const span = formOf({ start: "2026-12-09", end: "2026-12-11" });
    expect(valueOf(setWithTime(span, true))).toEqual({ start: "2026-12-09T09:00", end: "2026-12-11T09:00" });
  });

  it("is none without a start day", () => {
    expect(valueOf(formOf(null))).toBeNull();
  });
});

describe("the date editor's calendar", () => {
  const form = (over: Partial<DateForm> = {}): DateForm => ({ startDay: "2026-12-09", startTime: "", endDay: "", endTime: "", withEnd: false, withTime: false, ...over });

  it("without an end, a click is the date, its time kept", () => {
    expect(pickDay(form({ withTime: true, startTime: "10:30" }), "2026-12-15", "start").form).toMatchObject({ startDay: "2026-12-15", startTime: "10:30" });
  });

  it("with an end, the first click is the start and the second the end", () => {
    const one = pickDay(form({ withEnd: true, endDay: "2026-12-10" }), "2026-12-14", "start");
    expect(one.form).toMatchObject({ startDay: "2026-12-14", endDay: "2026-12-14" });
    expect(one.next).toBe("end");
    const two = pickDay(one.form, "2026-12-18", one.next);
    expect(two.form).toMatchObject({ startDay: "2026-12-14", endDay: "2026-12-18" });
    expect(two.next).toBe("start");
  });

  it("an end clicked before the start swaps them", () => {
    const r = pickDay(form({ withEnd: true, endDay: "2026-12-09" }), "2026-12-02", "end");
    expect(r.form).toMatchObject({ startDay: "2026-12-02", endDay: "2026-12-09" });
  });

  it("a month's weeks start on Monday and hold every day of it", () => {
    const weeks = monthWeeks("2026-12");
    expect(weeks[0]![0]).toBe("2026-11-30");
    expect(weeks.flat().filter((d) => d.startsWith("2026-12"))).toHaveLength(31);
    expect(weeks.every((w) => w.length === 7)).toBe(true);
    expect(addMonths("2026-12", 1)).toBe("2027-01");
    expect(addMonths("2026-01", -1)).toBe("2025-12");
  });
});
