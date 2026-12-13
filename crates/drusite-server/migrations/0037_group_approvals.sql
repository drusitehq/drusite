-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Group mappings in encrypted workspaces (DRU-15, docs/security/e2ee.md §6.11): a group can't add
-- anyone to an end-to-end encrypted workspace by itself, or whoever controls the identity
-- provider could add an account and have members' devices wrap it the key. Someone a mapping
-- would add waits here, outside the workspace (no access, no key), until an owner approves
-- them. Removals stay automatic, and replace the keys.
CREATE TABLE members_waiting (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    mapping_id uuid NOT NULL REFERENCES group_mappings ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    since timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id, mapping_id)
);
CREATE INDEX members_waiting_user ON members_waiting (user_id);

ALTER TABLE members_waiting ENABLE ROW LEVEL SECURITY;
ALTER TABLE members_waiting FORCE ROW LEVEL SECURITY;
CREATE POLICY members_waiting_system ON members_waiting FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());

-- Owners see who started waiting, and who approved whom.
ALTER TABLE membership_events DROP CONSTRAINT membership_events_change_check;
ALTER TABLE membership_events ADD CONSTRAINT membership_events_change_check
    CHECK (change IN ('added', 'role', 'removed', 'kept_last_owner', 'waiting', 'approved'));
ALTER TABLE membership_events ADD COLUMN by_user uuid REFERENCES users ON DELETE SET NULL;
-- A mapping's waiting people (its count, and the cascade when it goes).
CREATE INDEX members_waiting_mapping ON members_waiting (mapping_id);
