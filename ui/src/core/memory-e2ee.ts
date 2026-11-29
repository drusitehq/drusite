// SPDX-License-Identifier: AGPL-3.0-or-later

// End-to-end encryption in the in-memory core: enough of the core's commands and the server's
// `api/v1/account/keys` routes for the UI's tests to walk setup and the recovery key. No
// cryptography: the real thing is `crates/drusite-e2ee` and `crates/drusite-core/src/e2ee.rs`,
// tested against a real server in `crates/drusite-server/tests/e2ee.rs`.

import type { ApiError, E2eeStatus } from "./types";

function fail(code: ApiError["code"], message: string): never {
  throw { code, message } satisfies ApiError;
}

/** Words for the tests to type back: the real ones come from the BIP-39 list. */
export const TEST_WORDS = [
  "panther", "abuse", "life", "arctic", "frown", "win", "tragic", "cigar", "weasel", "jewel", "flush", "slide",
  "deputy", "trash", "syrup", "orbit", "letter", "brave", "canoe", "drift", "eagle", "fossil", "grape", "hollow",
];

export class MemoryE2ee {
  private held = false;
  private server: { version: number; recoveryMadeAt: string } | null = null;
  private readonly user = "00000000-0000-7000-8000-000000000001";
  private readonly device = "00000000-0000-7000-8000-000000000002";

  local(): { status: E2eeStatus; safetyCode: string | null } {
    return this.held
      ? { status: { state: "ready", version: this.server?.version ?? 1 }, safetyCode: "12345 67890 12345 67890 12345 67890" }
      : { status: { state: "unknown" }, safetyCode: null };
  }

  setUp(): { body: string; words: string } {
    if (this.held) fail("invalid", "this device already has encryption keys");
    this.held = true;
    return { body: JSON.stringify({ kind: "setup", version: 1 }), words: TEST_WORDS.join(" ") };
  }

  sync(): { status: E2eeStatus; safetyCode: string | null } {
    if (!this.server) return { status: { state: this.held ? "mismatch" : "notSetUp" }, safetyCode: null };
    if (!this.held) return { status: { state: "needsDevice" }, safetyCode: null };
    return this.local();
  }

  newRecoveryKey(): { body: string; words: string } {
    if (!this.held) fail("invalid", "this device doesn't hold your keys");
    return { body: JSON.stringify({ version: this.server?.version ?? 1 }), words: [...TEST_WORDS].reverse().join(" ") };
  }

  forget(): void {
    this.held = false;
  }

  isWord(word: string): boolean {
    return TEST_WORDS.includes(word.toLowerCase());
  }

  /** The server's side, for `Command::Api`; `undefined` for a path that isn't this. */
  api(method: string, path: string): unknown {
    const route = path.split("?")[0];
    if (method === "GET" && route === "api/v1/account/keys") {
      return {
        user: this.user,
        thisDevice: this.device,
        keys: this.server && {
          version: this.server.version,
          signingPublic: "AA",
          recoveryMadeAt: this.server.recoveryMadeAt,
          reset: false,
          devices: [
            { device: this.device, name: "This test", how: "setup", approvedBy: null, createdAt: this.server.recoveryMadeAt, thisDevice: true },
          ],
        },
      };
    }
    if (method === "POST" && route === "api/v1/account/keys") {
      if (this.server) fail("account", "this account already has encryption keys");
      this.server = { version: 1, recoveryMadeAt: new Date().toISOString() };
      return { version: 1 };
    }
    if (method === "POST" && route === "api/v1/account/keys/recovery") {
      if (this.server) this.server.recoveryMadeAt = new Date(Date.now() + 1000).toISOString();
      return { status: "ok" };
    }
    if (method === "GET" && route === "api/v1/account/approvals") return [];
    return undefined;
  }
}
