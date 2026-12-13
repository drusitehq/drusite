-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Roles from groups at an OIDC provider (DRU-13, docs/self-hosting/groups.md): a workspace
-- maps a provider group to a role, and everyone in the group has it. Groups are read at each
-- sign-in and again on a schedule with the provider's refresh token, so leaving a group takes
-- the role away without anyone signing in.

-- What the provider last said about each account: its groups (at most 500, as read), when,
-- and whether the claim was there at all. The provider's refresh token, when it gave one, is
-- sealed with the account's data key, never kept in the clear. `groups_pending`: the groups
-- changed and aren't applied to workspaces yet (the worker applies them, so a failure retries).
-- `refresh_claimed_until`: a node is using the refresh token; no other may until then.
ALTER TABLE oidc_identities
    ADD COLUMN groups text[] NOT NULL DEFAULT '{}',
    ADD COLUMN groups_read_at timestamptz,
    ADD COLUMN groups_claim text NOT NULL DEFAULT 'unknown'
        CHECK (groups_claim IN ('unknown', 'present', 'missing', 'overage')),
    ADD COLUMN refresh_sealed bytea,
    ADD COLUMN refresh_due_at timestamptz,
    ADD COLUMN refresh_claimed_until timestamptz,
    ADD COLUMN refresh_error text,
    ADD COLUMN refresh_failed_at timestamptz,
    ADD COLUMN groups_pending boolean NOT NULL DEFAULT false;
CREATE INDEX oidc_identities_pending ON oidc_identities (user_id) WHERE groups_pending;
CREATE INDEX oidc_identities_groups ON oidc_identities USING gin (groups);
CREATE INDEX oidc_identities_refresh_due ON oidc_identities (refresh_due_at)
    WHERE refresh_sealed IS NOT NULL;

-- Groups a server admin opened to someone, who may then map them in workspaces they own.
-- Server admins (`admin_groups` in a provider's settings) may map any group.
CREATE TABLE idp_group_grants (
    provider text NOT NULL,
    group_name text NOT NULL CHECK (group_name <> ''),
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    granted_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, group_name, user_id)
);
CREATE INDEX idp_group_grants_user ON idp_group_grants (user_id);

-- A workspace's mappings. `version` goes up with every change and `applied_version` follows it
-- once everyone the change concerns has been brought in line; `removing` marks one being taken
-- away. Any node finishes what another started, so a restart loses nothing.
CREATE TABLE group_mappings (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    provider text NOT NULL,
    group_name text NOT NULL CHECK (group_name <> ''),
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    created_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    version integer NOT NULL DEFAULT 1,
    applied_version integer NOT NULL DEFAULT 0,
    removing boolean NOT NULL DEFAULT false,
    applying_until timestamptz,
    UNIQUE (workspace_id, provider, group_name)
);
CREATE INDEX group_mappings_group ON group_mappings (provider, group_name);
CREATE INDEX group_mappings_pending ON group_mappings (id)
    WHERE removing OR applied_version < version;

-- Why each member has their role. A direct source (`mapping_id` NULL) is an invitation, an
-- invite link, an owner's choice or making the workspace; the others are mappings. The role in
-- workspace_members is the highest of them, kept there so every access check stays as it was.
CREATE TABLE member_sources (
    workspace_id uuid NOT NULL,
    user_id uuid NOT NULL,
    mapping_id uuid REFERENCES group_mappings ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    added_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (workspace_id, user_id) REFERENCES workspace_members ON DELETE CASCADE
);
CREATE UNIQUE INDEX member_sources_direct ON member_sources (workspace_id, user_id)
    WHERE mapping_id IS NULL;
CREATE UNIQUE INDEX member_sources_mapped ON member_sources (workspace_id, user_id, mapping_id)
    WHERE mapping_id IS NOT NULL;
CREATE INDEX member_sources_user ON member_sources (user_id) WHERE mapping_id IS NOT NULL;
CREATE INDEX member_sources_mapping ON member_sources (mapping_id);

-- Every membership so far was given directly.
INSERT INTO member_sources (workspace_id, user_id, role, added_at)
    SELECT workspace_id, user_id, role, added_at FROM workspace_members;

-- What mappings did to memberships, for owners and admins: who, what, and through which group.
CREATE TABLE membership_events (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at timestamptz NOT NULL DEFAULT now(),
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid REFERENCES users ON DELETE SET NULL,
    change text NOT NULL CHECK (change IN ('added', 'role', 'removed', 'kept_last_owner')),
    role text,
    -- "provider:group" of the mapping behind it, or '' for the person's own direct source.
    source text NOT NULL DEFAULT ''
);
CREATE INDEX membership_events_ws ON membership_events (workspace_id, at DESC);

ALTER TABLE group_mappings ENABLE ROW LEVEL SECURITY;
ALTER TABLE group_mappings FORCE ROW LEVEL SECURITY;
ALTER TABLE member_sources ENABLE ROW LEVEL SECURITY;
ALTER TABLE member_sources FORCE ROW LEVEL SECURITY;
ALTER TABLE membership_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE membership_events FORCE ROW LEVEL SECURITY;

-- The server reads and writes these as the system after its own checks. Members see their own
-- sources; the creator of a workspace gives themselves its first, as on workspace_members.
CREATE POLICY mappings_system ON group_mappings FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY events_system ON membership_events FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY sources_select ON member_sources FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY sources_insert ON member_sources FOR INSERT
    WITH CHECK (
        drusite_is_system()
        OR (
            user_id = drusite_user_id()
            AND mapping_id IS NULL
            AND role = 'owner'
            AND EXISTS (
                SELECT 1 FROM workspaces w
                WHERE w.id = workspace_id AND w.created_by = drusite_user_id()
            )
        )
    );
CREATE POLICY sources_change ON member_sources FOR UPDATE
    USING (drusite_is_system());
CREATE POLICY sources_delete ON member_sources FOR DELETE
    USING (drusite_is_system());
