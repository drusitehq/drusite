// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import type { Author, ClashAnswer } from "../../core/types";
import { writtenBy } from "./words";

describe("who wrote an answer", () => {
  const now = new Date("2026-12-10T20:00:00Z");
  const at = Date.parse("2026-12-10T19:00:00Z") / 1000;
  const by = (author: Partial<Author> | null, when = at): string => {
    const whole = author && { name: "Sam", email: null, device: null, you: false, agent: null, ...author };
    const answer: ClashAnswer = { id: "a", kind: { type: "paragraph" }, spans: [], author: whole, at: when };
    return writtenBy(answer, now, "UTC");
  };

  it("names other people, and your own devices", () => {
    expect(by({ device: "iPhone" })).toBe("Sam · iPhone · Today at 19:00");
    expect(by({ you: true, device: "This device" })).toBe("This device · Today at 19:00");
    expect(by({ you: true })).toBe("Another device · Today at 19:00");
  });

  it("doesn't make out that a line nobody is known to have written is from a device of yours", () => {
    expect(by(null, 0)).toBe("Someone");
  });
});
