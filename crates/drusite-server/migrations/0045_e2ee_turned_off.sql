-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Proof that someone with an encrypted workspace's key turned its encryption off
-- (docs/security/e2ee.md §6.6). Devices don't take the server's word for that: before one sends
-- anything readable, it checks this with the key it has. The server can't make or check one, only
-- pass it on, to devices that were away too, so it's kept after the workspace is standard again (and
-- if it's encrypted anew, for a device that missed both).

CREATE TABLE e2ee_turned_off (
    -- The workspace, or a restricted tree, whose key it's made with.
    container uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    proof bytea NOT NULL CHECK (octet_length(proof) <= 16384),
    made_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX e2ee_turned_off_ws ON e2ee_turned_off (workspace_id);

-- The people who have the key it's made with may read it; only the server writes, for those it has
-- checked.
ALTER TABLE e2ee_turned_off ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_turned_off FORCE ROW LEVEL SECURITY;
CREATE POLICY e2ee_turned_off_select ON e2ee_turned_off FOR SELECT
    USING (drusite_is_system()
           OR (container = workspace_id AND drusite_role(workspace_id) IS NOT NULL)
           OR drusite_tree_role(container) IS NOT NULL);
CREATE POLICY e2ee_turned_off_system ON e2ee_turned_off
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
