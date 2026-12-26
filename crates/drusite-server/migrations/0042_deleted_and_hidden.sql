-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- A workspace its owner deleted is nobody's until it's restored, its private and shared pages
-- too; and who wrote in a page is told only to those who can read the page.

-- Someone a page is shared with sees the workspace's row, as its members do (0001): without it a
-- guest's access couldn't tell that the workspace was deleted.
CREATE POLICY workspaces_shared ON workspaces FOR SELECT
    USING (EXISTS (SELECT 1 FROM page_access a
                   WHERE a.workspace_id = workspaces.id AND a.user_id = drusite_user_id()));

-- As in 0013, and nobody's while the workspace is deleted.
CREATE OR REPLACE FUNCTION drusite_tree_role(tree uuid) RETURNS text
    LANGUAGE plpgsql STABLE PARALLEL SAFE
    AS $$
    DECLARE
        mine text;
        mine_ws uuid;
        everyone text;
        ws uuid;
    BEGIN
        SELECT role, workspace_id INTO mine, mine_ws FROM page_access
            WHERE tree_id = tree AND user_id = drusite_user_id();
        SELECT a.role, a.workspace_id INTO everyone, ws FROM page_access a
            WHERE a.tree_id = tree AND a.user_id IS NULL;
        IF everyone IS NOT NULL AND drusite_role(ws) IS NULL THEN
            everyone := NULL;
        END IF;
        IF mine IS NULL AND everyone IS NULL THEN
            RETURN NULL;
        END IF;
        IF NOT EXISTS (SELECT 1 FROM workspaces w
                       WHERE w.id = coalesce(mine_ws, ws) AND w.deleting_at IS NULL) THEN
            RETURN NULL;
        END IF;
        IF mine = 'editor' OR everyone = 'editor' THEN
            RETURN 'editor';
        END IF;
        RETURN 'viewer';
    END
    $$;

-- Owners and editors read who wrote in a page (0011), among the pages they can read.
DROP POLICY document_peers_select ON document_peers;
CREATE POLICY document_peers_select ON document_peers FOR SELECT
    USING (drusite_is_system()
           OR (drusite_role(workspace_id) IN ('owner', 'editor')
               AND drusite_doc_readable(doc_id, workspace_id)));

SELECT set_config('drusite.system', 'on', true);

-- A tree is shared in its own workspace: rows that name another go back to it.
UPDATE page_access a SET workspace_id = d.workspace_id
    FROM documents d WHERE d.id = a.tree_id AND a.workspace_id <> d.workspace_id;

-- The groups of accounts deactivated at their provider count for nothing now: the worker takes
-- away what they still give.
INSERT INTO groups_pending (user_id)
    SELECT DISTINCT user_id FROM scim_users WHERE NOT active
    ON CONFLICT DO NOTHING;

SELECT set_config('drusite.system', 'off', true);
