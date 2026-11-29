// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, it } from "vitest";

import { checkAddress, unencryptedWarning } from "./address";

describe("provider addresses", () => {
  it("names the mistake and the fix, as the core does", () => {
    expect(checkAddress("https//ai.example.com/v1")).toEqual({
      message: "The address is missing a colon after https. Did you mean https://ai.example.com/v1?",
      suggestion: "https://ai.example.com/v1",
    });
    expect(checkAddress("http:/localhost:11434/v1")?.suggestion).toBe("http://localhost:11434/v1");
    expect(checkAddress("ai.example.com/v1")?.suggestion).toBe("https://ai.example.com/v1");
    expect(checkAddress("ftp://x.example")?.message).toBe("Addresses start with https:// or http://.");
    expect(checkAddress("https://ai.example.com /v1")?.message).toBe("The address has a space in it.");
    expect(checkAddress("https://ai.example.com/v1")).toBeNull();
    expect(checkAddress(" http://localhost:11434/v1 ")).toBeNull();
  });

  it("warns about plain http over the internet only", () => {
    expect(unencryptedWarning("http://api.example.com/v1")).toMatch(/unencrypted/);
    expect(unencryptedWarning("http://localhost:11434/v1")).toBeNull();
    expect(unencryptedWarning("http://192.168.1.5:8000/v1")).toBeNull();
    expect(unencryptedWarning("http://gateway.ai.svc.cluster.local:4000/v1")).toBeNull();
    expect(unencryptedWarning("https://api.example.com/v1")).toBeNull();
  });
});
