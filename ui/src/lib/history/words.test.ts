// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { versionTime } from "./words";

describe("a version's time", () => {
  const now = new Date("2026-12-10T20:00:00Z");
  const s = (iso: string) => Date.parse(iso) / 1000;

  it("reads on the zone's clock, and its day", () => {
    // 19:00 UTC: still the 10th in Chicago, already the 11th in India (where it's "now" too).
    expect(versionTime(s("2026-12-10T19:00:00Z"), now, "America/Chicago")).toBe("Today at 13:00");
    expect(versionTime(s("2026-12-10T19:00:00Z"), now, "Asia/Kolkata")).toBe("Today at 00:30");
    expect(versionTime(s("2026-12-10T18:00:00Z"), now, "Asia/Kolkata")).toBe("Yesterday at 23:30");
    expect(versionTime(s("2026-09-19T06:32:00Z"), now, "Asia/Kolkata")).toBe("19 Sep at 12:02");
    expect(versionTime(s("2025-09-19T06:32:00Z"), now, "Asia/Kolkata")).toBe("19 Sep 2025 at 12:02");
  });
});
