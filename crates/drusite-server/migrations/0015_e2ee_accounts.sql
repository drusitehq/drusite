-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 1: each account's keys, which of its devices hold them, and the
-- requests that approve a new device (docs/phase11.md §3).
--
-- The server stores and hands out what the devices give it, and checks every signature it can:
-- certificates against the account's signing key, and each new key version against the one
-- before it. It never holds a key that opens anything: `sealed_private` is sealed by the
-- account's root key, `root_wrapped_recovery` is wrapped to the recovery key's public half, and
-- each device's `root_wrapped` to that device's own key.

-- An account's keys, one row per version. Version 1 is made at setup; each later one replaces
-- it (a lost device removed, or a reset), and `key_change` is the new public keys signed by the
-- previous version's signing key. A version with no `key_change` after the first is a reset,
-- which other people's devices flag as "safety code changed".
CREATE TABLE e2ee_account_keys (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    version integer NOT NULL CHECK (version > 0),
    signing_public bytea NOT NULL CHECK (length(signing_public) = 32),
    encryption_public bytea NOT NULL,
    sealed_private bytea NOT NULL,
    recovery_public bytea NOT NULL,
    root_wrapped_recovery bytea NOT NULL,
    recovery_made_at timestamptz NOT NULL DEFAULT now(),
    key_change bytea,
    reset boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, version),
    CHECK (version = 1 OR key_change IS NOT NULL OR reset)
);

-- The devices (sign-in grants) that hold an account version's root key: each one's
-- certificate, signed by that version's signing key, and the root key wrapped to it.
CREATE TABLE e2ee_device_keys (
    grant_id uuid NOT NULL REFERENCES oauth_grants ON DELETE CASCADE,
    user_id uuid NOT NULL,
    version integer NOT NULL,
    certificate bytea NOT NULL,
    root_wrapped bytea NOT NULL,
    how text NOT NULL CHECK (how IN ('setup', 'approval', 'recovery', 'rotation')),
    approved_by uuid REFERENCES oauth_grants ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (grant_id, version),
    FOREIGN KEY (user_id, version) REFERENCES e2ee_account_keys ON DELETE CASCADE
);
CREATE INDEX device_keys_user ON e2ee_device_keys (user_id, version);

-- A new device asking for the account's keys (§3.3): its public keys and a commitment to its
-- nonce, then the approving device's nonce, then the new device's revealed nonce, then the
-- answer. Expires after 10 minutes.
CREATE TABLE e2ee_device_approvals (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    grant_id uuid NOT NULL REFERENCES oauth_grants ON DELETE CASCADE,
    signing_public bytea NOT NULL CHECK (length(signing_public) = 32),
    encryption_public bytea NOT NULL,
    commitment bytea NOT NULL CHECK (length(commitment) = 32),
    approver_grant uuid REFERENCES oauth_grants ON DELETE CASCADE,
    approver_nonce bytea CHECK (length(approver_nonce) = 32),
    new_nonce bytea CHECK (length(new_nonce) = 32),
    state text NOT NULL DEFAULT 'waiting'
        CHECK (state IN ('waiting', 'answered', 'revealed', 'approved', 'denied')),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX device_approvals_user ON e2ee_device_approvals (user_id, expires_at);

ALTER TABLE e2ee_account_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_account_keys FORCE ROW LEVEL SECURITY;
ALTER TABLE e2ee_device_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_device_keys FORCE ROW LEVEL SECURITY;
ALTER TABLE e2ee_device_approvals ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_device_approvals FORCE ROW LEVEL SECURITY;

-- Each person reads and writes only their own. (Other people's public keys, for sharing, come
-- through the system context once someone shares with them, in a later migration.)
CREATE POLICY account_keys_own ON e2ee_account_keys FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY device_keys_own ON e2ee_device_keys FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY device_approvals_own ON e2ee_device_approvals FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
