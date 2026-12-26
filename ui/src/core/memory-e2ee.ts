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
    if (!this.held && this.own && ["waiting", "answered", "revealed", "approved"].includes(this.own.state)) return { status: { state: "waiting" }, safetyCode: null };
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
    if (!this.held && this.own?.state === "approved") {
      if (!this.confirmed) return { status: { state: "waiting" }, safetyCode: null };
      this.held = !this.unsigned;
      this.own = null;
      if (this.unsigned) return { status: { state: "unproven" }, safetyCode: null };
    }
    if (!this.held) return { status: { state: "needsDevice" }, safetyCode: null };
    return this.local();
  }

  newRecoveryKey(): { body: string; words: string } {
    if (!this.held) fail("invalid", "this device doesn't hold your keys");
    return { body: JSON.stringify({ version: this.server?.version ?? 1 }), words: [...TEST_WORDS].reverse().join(" ") };
  }

  forget(): void {
    this.held = false;
    this.confirmed = false;
  }

  isWord(word: string): boolean {
    return TEST_WORDS.includes(word.toLowerCase());
  }

  /** The server's side, for `Command::Api`; `undefined` for a path that isn't this. */
  api(method: string, path: string): unknown {
    const route = path.split("?")[0] ?? path;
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
    if (route.startsWith("api/v1/account/approvals")) return this.approvals(method, route);
    return undefined;
  }

  /** For tests: the account has keys, set up on another device; this one has none. */
  keysElsewhere(): void {
    this.held = false;
    this.server ??= { version: 1, recoveryMadeAt: new Date().toISOString() };
  }

  /** For tests: this device holds the account's keys, as after setting up. */
  hold(): void {
    this.held = true;
    this.server ??= { version: 1, recoveryMadeAt: new Date().toISOString() };
  }

  // ---- Approving another device: the server's side, and the other devices' ----

  /** Requests from other devices, as the server lists them. Tests add them with [`ask`]. */
  readonly requests: Approval[] = [];

  /** Another device signs in and asks for the keys. Answers its request's ID. */
  ask(deviceName: string, platform = "android"): string {
    const id = `00000000-0000-7000-8000-${String(100 + this.requests.length).padStart(12, "0")}`;
    const now = Date.now();
    this.requests.push({
      id,
      state: "waiting",
      device: `00000000-0000-7000-9000-${String(100 + this.requests.length).padStart(12, "0")}`,
      deviceName,
      platform,
      createdAt: new Date(now - 60_000).toISOString(),
      expiresAt: new Date(now + 29 * 60_000).toISOString(),
      approverNonce: null,
      newNonce: null,
      approverCertificate: null,
      approver: null,
      approverName: null,
      reason: null,
      mine: false,
    });
    return id;
  }

  /** This device's own request, when it asks another for the keys. */
  own: Approval | null = null;
  /** The person said the codes match. */
  confirmed = false;
  /** For tests: the approving device is too old to sign whose keys they are. */
  unsigned = false;

  confirmCode(code: string): void {
    if (code !== "305118") fail("invalid", "that isn't the code this device shows");
    this.confirmed = true;
  }

  /** For tests: the other device approves this one. */
  approveOwn(): void {
    if (this.own) this.own.state = "approved";
  }

  /** This device asks for the keys (the body for `POST …/approvals`). */
  requestBody(): { body: string } {
    if (this.held) fail("invalid", "this device already has your keys");
    this.confirmed = false;
    return { body: JSON.stringify({ signingPublic: "AA", encryptionPublic: "AA", commitment: "AA" }) };
  }

  /** For tests: another device takes up this device's request. */
  answerOwn(name: string): void {
    if (this.own) Object.assign(this.own, { state: "answered", approver: "00000000-0000-7000-8000-0000000000bb", approverName: name, approverNonce: "BB", approverCertificate: "AA" });
  }

  revealBody(): { code: string; body: string } {
    if (this.own?.state === "answered") this.own.state = "revealed";
    return { code: "305118", body: JSON.stringify({ nonce: "CC" }) };
  }

  /** Another device with the keys takes a request up (it'll show "Being checked on …"). */
  takeUp(id: string, name: string): void {
    const r = this.find(id);
    Object.assign(r, { state: "answered", approver: "00000000-0000-7000-8000-0000000000aa", approverName: name, approverNonce: "BB" });
  }

  /** The asking device cancels. */
  cancel(id: string): void {
    Object.assign(this.find(id), { state: "denied", reason: "cancelled" });
  }

  private find(id: string): Approval {
    const r = this.requests.find((x) => x.id === id);
    if (!r) fail("invalid", "no such request");
    return r;
  }

  private approvals(method: string, route: string): unknown {
    const open = this.requests.filter((r) => ["waiting", "answered", "revealed"].includes(r.state));
    if (method === "GET" && route === "api/v1/account/approvals") return this.held ? open : [];
    if (method === "GET" && route === "api/v1/account/approvals/mine") {
      if (!this.own) fail("invalid", "no request");
      return { ...this.own };
    }
    if (method === "POST" && route === "api/v1/account/approvals") {
      const now = Date.now();
      this.own = {
        id: "00000000-0000-7000-8000-000000000999", state: "waiting", device: this.device, deviceName: "This test", platform: "web",
        createdAt: new Date(now).toISOString(), expiresAt: new Date(now + 30 * 60_000).toISOString(),
        approverNonce: null, newNonce: null, approverCertificate: null, approver: null, approverName: null, reason: null, mine: true,
      };
      return { ...this.own };
    }
    if (this.own && route === `api/v1/account/approvals/${this.own.id}`) return { ...this.own };
    if (this.own && route === `api/v1/account/approvals/${this.own.id}/reveal`) return { ...this.own };
    if (this.own && route === `api/v1/account/approvals/${this.own.id}/deny`) {
      Object.assign(this.own, { state: "denied", reason: "cancelled" });
      return { status: "denied" };
    }
    const [, id, step] = /^api\/v1\/account\/approvals\/([^/]+)(?:\/(\w+))?$/.exec(route) ?? [];
    if (!id) return undefined;
    const r = this.find(id);
    if (method === "GET" && !step) return { ...r };
    if (step === "answer") {
      if (r.state !== "waiting") fail("invalid", "another device is already approving it");
      Object.assign(r, { state: "answered", approver: this.device, approverName: "This test", approverNonce: "AA" });
      // The new device shows its code a moment later.
      setTimeout(() => {
        if (r.state === "answered" && r.approver === this.device) Object.assign(r, { state: "revealed", newNonce: "CC" });
      }, 300);
      return { ...r };
    }
    if (step === "release") {
      if (r.state === "answered") Object.assign(r, { state: "waiting", approver: null, approverName: null, approverNonce: null });
      else if (r.state === "revealed") Object.assign(r, { state: "denied", reason: "restart" });
      return { ...r };
    }
    if (step === "approve") {
      Object.assign(r, { state: "approved" });
      return { ...r };
    }
    if (step === "deny") {
      Object.assign(r, { state: "denied", reason: "rejected" });
      return { status: "denied" };
    }
    return undefined;
  }

  /** The approving device's side of the exchange: no cryptography here, a fixed code. */
  answerBody(approval: string): { body: string } {
    if (!this.held) fail("invalid", "only a device that holds your keys can approve another");
    void approval;
    return { body: JSON.stringify({ nonce: "AA" }) };
  }

  approverCode(approval: string): { code: string; body: null } {
    const r = JSON.parse(approval) as Approval;
    if (r.approver !== this.device) fail("invalid", "this device didn't answer that request");
    return { code: "482913", body: null };
  }

  approveBody(): { body: string } {
    return { body: JSON.stringify({ certificate: "AA", rootWrapped: "AA" }) };
  }
}

interface Approval {
  id: string;
  state: string;
  device: string;
  deviceName: string;
  platform: string;
  createdAt: string;
  expiresAt: string;
  approverNonce: string | null;
  newNonce: string | null;
  approverCertificate: string | null;
  approver: string | null;
  approverName: string | null;
  reason: string | null;
  mine: boolean;
}
