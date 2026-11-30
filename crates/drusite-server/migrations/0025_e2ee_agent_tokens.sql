-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 9: agent tokens that carry their key (docs/security/e2ee.md §6.9).
-- An agent uses an end-to-end encrypted workspace through this server's /mcp with a token made by
-- its person's app. The app derives a key pair from the token's secret and wraps the workspace's
-- key to it; the server keeps only the wrap and the public keys. On each request it derives the
-- private key from the token presented, opens the wrap in memory, and drops it after.
--
-- Nothing here opens a wrap: that needs the token, and only its BLAKE3 hash is stored
-- (access_tokens), which derives nothing.

-- A token's certificate: its signing and encryption public keys, signed by its person's account
-- key when their app made it, so what it writes is checked like any device's. Kept after the
-- token is revoked or swept (not a foreign key to its grant), so its signed edits still verify.
CREATE TABLE e2ee_token_certificates (
    grant_id uuid PRIMARY KEY,
    user_id uuid NOT NULL,
    version integer NOT NULL,
    certificate bytea NOT NULL,
    -- The device that made it.
    made_by uuid REFERENCES oauth_grants ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (user_id, version) REFERENCES e2ee_account_keys ON DELETE CASCADE
);
CREATE INDEX e2ee_token_certificates_user ON e2ee_token_certificates (user_id);

-- Container keys wrapped to a token's own key, by epoch. Deleted with the token's grant, and at
-- once when it's revoked.
CREATE TABLE e2ee_token_keys (
    grant_id uuid NOT NULL REFERENCES oauth_grants ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    container uuid NOT NULL,
    epoch integer NOT NULL,
    wrapped bytea NOT NULL,
    wrapped_by uuid REFERENCES oauth_grants ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (container, epoch, grant_id),
    FOREIGN KEY (container, epoch) REFERENCES e2ee_container_epochs ON DELETE CASCADE
);
CREATE INDEX e2ee_token_keys_grant ON e2ee_token_keys (grant_id);
CREATE INDEX e2ee_token_keys_workspace ON e2ee_token_keys (workspace_id);

-- In an encrypted workspace an agent call's summary is sealed with the workspace's own key
-- (end to end), not the server's.
ALTER TABLE agent_activity ADD COLUMN e2ee boolean NOT NULL DEFAULT false;

ALTER TABLE e2ee_token_certificates ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_token_certificates FORCE ROW LEVEL SECURITY;
ALTER TABLE e2ee_token_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_token_keys FORCE ROW LEVEL SECURITY;
-- A person reads their own tokens' certificates (a token's writes are checked as its person, as
-- a device's are); only the system writes them, after its checks.
CREATE POLICY token_certificates_read ON e2ee_token_certificates FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY token_certificates_write ON e2ee_token_certificates FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY token_keys_system ON e2ee_token_keys FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
