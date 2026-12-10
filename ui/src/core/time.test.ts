// SPDX-License-Identifier: AGPL-3.0-or-later

import { afterEach, describe, expect, it } from "vitest";

import {
  allZones,
  chosenZone,
  clockAt,
  dayAt,
  daysBetween,
  deviceZone,
  formatTime,
  instantAt,
  offsetText,
  setTimeZone,
  startOfDay,
  timeZone,
  utcOffset,
  wallClock,
  zoneName,
  zoneOptions,
} from "./time";

const KOLKATA = "Asia/Kolkata";
const CHICAGO = "America/Chicago";
const at = (iso: string) => Date.parse(iso);

afterEach(() => setTimeZone(null));

describe("a fixed zone", () => {
  it("reads the wall clock there", () => {
    expect(wallClock(at("2026-01-15T00:00:00Z"), KOLKATA)).toEqual({ year: 2026, month: 1, day: 15, hour: 5, minute: 30, second: 0, weekday: 4 });
    expect(wallClock(at("2026-01-15T00:00:00Z"), CHICAGO)).toEqual({ year: 2026, month: 1, day: 14, hour: 18, minute: 0, second: 0, weekday: 3 });
    expect(wallClock("2026-07-01T05:00:00Z", CHICAGO).hour).toBe(0);
  });

  it("knows the offset, with daylight saving", () => {
    expect(utcOffset(at("2026-01-15T00:00:00Z"), KOLKATA)).toBe(330);
    expect(utcOffset(at("2026-07-15T00:00:00Z"), KOLKATA)).toBe(330);
    expect(utcOffset(at("2026-01-15T00:00:00Z"), CHICAGO)).toBe(-360);
    expect(utcOffset(at("2026-07-15T00:00:00Z"), CHICAGO)).toBe(-300);
  });

  it("changes offset at the moment the clocks change", () => {
    // Chicago goes forward at 02:00 on 8 March 2026 (08:00 UTC), and back at 02:00 on 1 November (07:00 UTC).
    expect(clockAt(at("2026-03-08T07:59:00Z"), CHICAGO)).toBe("2026-03-08T01:59");
    expect(clockAt(at("2026-03-08T08:00:00Z"), CHICAGO)).toBe("2026-03-08T03:00");
    expect(utcOffset(at("2026-03-08T07:59:00Z"), CHICAGO)).toBe(-360);
    expect(utcOffset(at("2026-03-08T08:00:00Z"), CHICAGO)).toBe(-300);
    expect(clockAt(at("2026-11-01T06:30:00Z"), CHICAGO)).toBe("2026-11-01T01:30");
    expect(clockAt(at("2026-11-01T07:30:00Z"), CHICAGO)).toBe("2026-11-01T01:30");
  });

  it("finds the instant a wall time is, as a Date would", () => {
    expect(instantAt(2026, 12, 10, 9, 15, 0, KOLKATA)).toBe(at("2026-12-10T03:45:00Z"));
    expect(instantAt(2026, 7, 4, 12, 0, 0, CHICAGO)).toBe(at("2026-07-04T17:00:00Z"));
    // 02:30 never happens on the day the clocks go forward: it's 03:30, on the new offset.
    expect(instantAt(2026, 3, 8, 2, 30, 0, CHICAGO)).toBe(at("2026-03-08T08:30:00Z"));
    // 01:30 happens twice on the day they go back: the first.
    expect(instantAt(2026, 11, 1, 1, 30, 0, CHICAGO)).toBe(at("2026-11-01T06:30:00Z"));
  });

  it("says which day it is there", () => {
    const evening = at("2026-12-10T20:00:00Z");
    expect(dayAt(evening, KOLKATA)).toBe("2026-12-11");
    expect(dayAt(evening, CHICAGO)).toBe("2026-12-10");
    expect(dayAt(evening, "UTC")).toBe("2026-12-10");
  });

  it("starts a day at its midnight", () => {
    expect(startOfDay("2026-12-11", KOLKATA)).toBe(at("2026-12-10T18:30:00Z"));
    expect(startOfDay("2026-03-08", CHICAGO)).toBe(at("2026-03-08T06:00:00Z"));
    expect(startOfDay("2026-03-09", CHICAGO)).toBe(at("2026-03-09T05:00:00Z"));
  });

  it("counts calendar days, whatever the clocks did", () => {
    expect(daysBetween("2026-03-07", "2026-03-09")).toBe(2);
    expect(daysBetween("2026-11-02", "2026-10-31")).toBe(-2);
    expect(daysBetween("2026-12-31", "2027-01-01")).toBe(1);
  });

  it("formats on that zone's clock", () => {
    const t = at("2026-01-15T00:00:00Z");
    expect(formatTime(t, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }, KOLKATA)).toContain("05:30");
    expect(formatTime(t, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }, CHICAGO)).toContain("18:00");
  });
});

describe("the choice", () => {
  it("follows the device by default, exactly as a Date does", () => {
    expect(chosenZone()).toBeNull();
    expect(localStorage.getItem("drusite.timeZone")).toBeNull();
    expect(timeZone()).toBe(deviceZone());
    const t = at("2026-03-08T07:30:00Z");
    const d = new Date(t);
    expect(wallClock(t)).toEqual({
      year: d.getFullYear(),
      month: d.getMonth() + 1,
      day: d.getDate(),
      hour: d.getHours(),
      minute: d.getMinutes(),
      second: d.getSeconds(),
      weekday: d.getDay(),
    });
    expect(utcOffset(t)).toBe(-d.getTimezoneOffset());
    expect(instantAt(2026, 3, 8, 2, 30)).toBe(new Date(2026, 2, 8, 2, 30).getTime());
    expect(formatTime(t, { hour: "numeric", minute: "2-digit" })).toBe(d.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }));
  });

  it("tells time in a chosen zone, kept on the device", () => {
    setTimeZone(KOLKATA);
    expect(chosenZone()).toBe(KOLKATA);
    expect(timeZone()).toBe(KOLKATA);
    expect(localStorage.getItem("drusite.timeZone")).toBe(KOLKATA);
    expect(dayAt(at("2026-12-10T20:00:00Z"))).toBe("2026-12-11");
    expect(utcOffset(at("2026-12-10T20:00:00Z"))).toBe(330);

    setTimeZone("Nowhere/Atlantis");
    expect(chosenZone()).toBe(KOLKATA);

    setTimeZone(null);
    expect(chosenZone()).toBeNull();
    expect(localStorage.getItem("drusite.timeZone")).toBeNull();
  });
});

describe("the list of zones", () => {
  it("names each with its offset, west to east", () => {
    const options = zoneOptions([], at("2026-01-15T00:00:00Z"));
    const kolkata = options.find((o) => o.value === KOLKATA)!;
    expect(kolkata.label).toBe("(UTC+05:30) Asia — Kolkata");
    expect(kolkata.keywords).toContain("GMT+5:30");
    expect(options.find((o) => o.value === CHICAGO)!.label).toBe("(UTC−06:00) America — Chicago");
    const offsets = options.map((o) => o.offset);
    expect(offsets).toEqual([...offsets].sort((a, b) => a - b));
  });

  it("uses the offset of the moment, daylight saving included", () => {
    expect(zoneOptions([], at("2026-07-15T00:00:00Z")).find((o) => o.value === CHICAGO)!.label).toBe("(UTC−05:00) America — Chicago");
  });

  it("lists zones by their current names, once, with UTC", () => {
    const names = zoneOptions(["Asia/Calcutta"]).map((o) => o.value);
    expect(names).toContain(KOLKATA);
    expect(names).not.toContain("Asia/Calcutta");
    expect(names.filter((n) => n === KOLKATA)).toHaveLength(1);
    expect(names).toContain("UTC");
    expect(zoneName("Asia/Calcutta")).toBe(KOLKATA);
    expect(zoneName(CHICAGO)).toBe(CHICAGO);
    // The old name still finds it.
    expect(zoneOptions().find((o) => o.value === KOLKATA)!.keywords).toContain("Asia/Calcutta");
  });

  it("falls back to a short list where the engine can't give one", () => {
    const intl = Intl as { supportedValuesOf?: unknown };
    const real = intl.supportedValuesOf;
    intl.supportedValuesOf = undefined;
    try {
      const zones = allZones();
      expect(zones).toContain(KOLKATA);
      expect(zones).toContain(CHICAGO);
      expect(zones.length).toBeGreaterThan(30);
    } finally {
      intl.supportedValuesOf = real;
    }
  });

  it("writes offsets with a real minus", () => {
    expect(offsetText(330)).toBe("+05:30");
    expect(offsetText(-360)).toBe("−06:00");
    expect(offsetText(0)).toBe("+00:00");
  });
});
