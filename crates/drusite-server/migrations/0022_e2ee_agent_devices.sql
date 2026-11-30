-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 8: agent devices (docs/phase11.md §6.4). A headless Drusite that
-- serves MCP for encrypted workspaces from wherever an agent runs. It belongs to one person, is
-- approved like a new device, and holds keys only for what they gave it: never the root key, only
-- the container keys of the workspaces (and, if they chose, the private and shared trees) it may
-- read, wrapped to its own device key.

CREATE TABLE agent_devices (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    name text NOT NULL,
    -- The encrypted workspaces it may read.
    workspaces uuid[] NOT NULL,
    -- Also the trees its person is in (private pages, pages shared with them).
    private boolean NOT NULL DEFAULT false,
    -- It may edit, up to its person's own role; otherwise read only.
    write boolean NOT NULL DEFAULT false,
    -- The one-time enrollment code (its BLAKE3 hash), until it's used or runs out.
    code_hash bytea,
    code_expires_at timestamptz,
    -- Its sign-in, once it enrolled: its device ID too.
    grant_id uuid UNIQUE REFERENCES oauth_grants ON DELETE SET NULL,
    -- Where agents reach its MCP endpoint, as it says.
    address text,
    last_seen timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX agent_devices_user ON agent_devices (user_id);
CREATE UNIQUE INDEX agent_devices_code ON agent_devices (code_hash) WHERE code_hash IS NOT NULL;

-- Container keys wrapped to an agent device's own key (§6.4), by epoch.
CREATE TABLE e2ee_agent_keys (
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
CREATE INDEX e2ee_agent_keys_grant ON e2ee_agent_keys (grant_id);

-- Owners may turn agent devices off for a workspace (Settings → Members). On unless they do.
ALTER TABLE workspaces ADD COLUMN agent_devices boolean NOT NULL DEFAULT true;

ALTER TABLE agent_devices ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_devices FORCE ROW LEVEL SECURITY;
ALTER TABLE e2ee_agent_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_agent_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY agent_devices_own ON agent_devices FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY agent_keys_system ON e2ee_agent_keys FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
