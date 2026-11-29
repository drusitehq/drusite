// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { compareVersions, parseVersion } from "./updates-check";

describe("versions", () => {
  it("sort as semver says", () => {
    const order = ["0.1.0-alpha.2", "0.1.0-alpha.10", "0.1.0-beta", "0.1.0", "1.0.0-rc.1", "1.0.0", "1.0.1", "1.10.0"];
    for (let i = 1; i < order.length; i++) expect(compareVersions(order[i - 1]!, order[i]!)).toBeLessThan(0);
    expect(compareVersions("v1.2.3+meta", "1.2.3")).toBe(0);
  });

  it("refuse what isn't one", () => {
    expect(parseVersion("1.2")).toBeNull();
    expect(parseVersion("nightly")).toBeNull();
  });
});
