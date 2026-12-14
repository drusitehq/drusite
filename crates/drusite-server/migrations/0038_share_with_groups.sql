-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Sharing pages with a group (DRU-16, docs/using/workspaces.md): a page that isn't for the whole
-- workspace can be shared with a group, a directory group from the sign-in provider or one made
-- in Drusite, as well as with people. Someone who joins the group gets the page; someone who
-- leaves it loses it.
--
-- `page_access` stays what every check reads: each person's role in a tree. A group share is
-- kept apart (`page_group_access`), expanded to its members (`share_group_members`), and settled
-- into their `page_access` rows, as a member's role is settled from its sources (0035): the
-- highest of what was shared with them directly (`direct_role`) and what their groups give.

-- The groups a workspace shares with. `directory`: a group at a sign-in provider, as mappings
-- know it (provider, group_name). `local`: a group made in the workspace, with a name.
CREATE TABLE share_groups (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('directory', 'local')),
    provider text,
    group_name text,
    name text NOT NULL DEFAULT '',
    created_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((kind = 'directory') = (provider IS NOT NULL AND group_name IS NOT NULL))
);
CREATE UNIQUE INDEX share_groups_directory ON share_groups (workspace_id, provider, group_name)
    WHERE kind = 'directory';
CREATE INDEX share_groups_group ON share_groups (provider, group_name) WHERE kind = 'directory';

-- Who is in each: for a directory group, everyone the provider says is in it (kept by the groups
-- worker); for a local one, whom its workspace's owners put in it. A share reaches only those
-- who are also members of the workspace.
CREATE TABLE share_group_members (
    group_id uuid NOT NULL REFERENCES share_groups ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (group_id, user_id)
);
CREATE INDEX share_group_members_user ON share_group_members (user_id);

-- A tree shared with a group, and how.
CREATE TABLE page_group_access (
    tree_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    group_id uuid NOT NULL REFERENCES share_groups ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('editor', 'viewer')),
    added_by uuid REFERENCES users ON DELETE SET NULL,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tree_id, group_id)
);
CREATE INDEX page_group_access_group ON page_group_access (group_id);

-- What was shared with the person directly; NULL when only a group gives them the tree.
ALTER TABLE page_access ADD COLUMN direct_role text CHECK (direct_role IN ('editor', 'viewer'));
UPDATE page_access SET direct_role = role WHERE user_id IS NOT NULL;
-- A row written without it (by a server older than this, while servers are upgraded one at a
-- time) is a direct share; only settling a group share (which says so) writes one without.
CREATE FUNCTION drusite_page_access_direct() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF NEW.user_id IS NOT NULL AND NEW.direct_role IS NULL
           AND coalesce(current_setting('drusite.group_settle', true), '') <> 'on' THEN
            NEW.direct_role := NEW.role;
        END IF;
        RETURN NEW;
    END
    $$;
CREATE TRIGGER page_access_direct BEFORE INSERT ON page_access
    FOR EACH ROW EXECUTE FUNCTION drusite_page_access_direct();

ALTER TABLE share_groups ENABLE ROW LEVEL SECURITY;
ALTER TABLE share_groups FORCE ROW LEVEL SECURITY;
ALTER TABLE share_group_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE share_group_members FORCE ROW LEVEL SECURITY;
ALTER TABLE page_group_access ENABLE ROW LEVEL SECURITY;
ALTER TABLE page_group_access FORCE ROW LEVEL SECURITY;
CREATE POLICY share_groups_system ON share_groups FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY share_group_members_system ON share_group_members FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY page_group_access_system ON page_group_access FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
