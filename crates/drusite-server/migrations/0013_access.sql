-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Private pages and pages shared with chosen people. A workspace's ordinary pages are listed in
-- its workspace document, which every member syncs. A page that isn't for everyone (private,
-- shared with some members, or with guests from outside) is listed instead in a tree document
-- of its own, with the pages inside it, and only the people it's shared with can sync that
-- tree or its pages.

ALTER TABLE documents DROP CONSTRAINT documents_kind_check;
ALTER TABLE documents ADD CONSTRAINT documents_kind_check
    CHECK (kind IN ('workspace', 'page', 'tree'));
-- The tree a page is listed in: NULL for the workspace document; otherwise a `tree` document.
ALTER TABLE documents ADD COLUMN tree_id uuid REFERENCES documents ON DELETE SET NULL;
CREATE INDEX documents_tree ON documents (tree_id) WHERE tree_id IS NOT NULL;

-- Who can reach a tree: a person (`user_id`), or every member of the workspace (`user_id`
-- NULL, for a workspace page also shared with guests). `role` is `editor` (can edit) or
-- `viewer` (can view).
CREATE TABLE page_access (
    tree_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid REFERENCES users ON DELETE CASCADE,
    role text NOT NULL CHECK (role IN ('editor', 'viewer')),
    added_by uuid REFERENCES users ON DELETE SET NULL,
    added_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX page_access_person ON page_access (tree_id, user_id) WHERE user_id IS NOT NULL;
CREATE UNIQUE INDEX page_access_everyone ON page_access (tree_id) WHERE user_id IS NULL;
CREATE INDEX page_access_user ON page_access (user_id, workspace_id);

-- People outside a workspace who have some of its pages: they aren't members, and see only
-- what's shared with them.
CREATE TABLE workspace_guests (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    added_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);
CREATE INDEX workspace_guests_user ON workspace_guests (user_id);

-- The role a person has in a tree: through a row naming them, or as a member when the tree is
-- shared with everyone. NULL when they can't reach it.
CREATE FUNCTION drusite_tree_role(tree uuid) RETURNS text
    LANGUAGE plpgsql STABLE PARALLEL SAFE
    AS $$
    DECLARE
        mine text;
        everyone text;
        ws uuid;
    BEGIN
        SELECT role INTO mine FROM page_access
            WHERE tree_id = tree AND user_id = drusite_user_id();
        SELECT a.role, a.workspace_id INTO everyone, ws FROM page_access a
            WHERE a.tree_id = tree AND a.user_id IS NULL;
        IF everyone IS NOT NULL AND drusite_role(ws) IS NOT NULL THEN
            IF mine = 'editor' OR everyone = 'editor' THEN
                RETURN 'editor';
            END IF;
            RETURN 'viewer';
        END IF;
        RETURN mine;
    END
    $$;

ALTER TABLE page_access ENABLE ROW LEVEL SECURITY;
ALTER TABLE page_access FORCE ROW LEVEL SECURITY;
ALTER TABLE workspace_guests ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_guests FORCE ROW LEVEL SECURITY;

-- Who has a tree is seen by those who have it; the server changes it as the system after
-- checking who may share.
CREATE POLICY page_access_select ON page_access FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id()
           OR (user_id IS NULL AND drusite_role(workspace_id) IS NOT NULL));
CREATE POLICY page_access_write ON page_access FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY guests_select ON workspace_guests FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id()
           OR drusite_role(workspace_id) IS NOT NULL);
CREATE POLICY guests_write ON workspace_guests FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());

-- Documents in a restricted tree are read and written only by the people the tree is shared
-- with; ordinary ones, as before, by members. (Cedar decides first; this is the second line.)
DROP POLICY documents_select ON documents;
CREATE POLICY documents_select ON documents FOR SELECT
    USING (drusite_is_system()
           OR (kind <> 'tree' AND tree_id IS NULL AND drusite_role(workspace_id) IS NOT NULL)
           OR (kind = 'tree' AND drusite_tree_role(id) IS NOT NULL)
           OR (tree_id IS NOT NULL AND drusite_tree_role(tree_id) IS NOT NULL));
DROP POLICY documents_update ON documents;
CREATE POLICY documents_update ON documents FOR UPDATE
    USING (drusite_is_system()
           OR (kind <> 'tree' AND tree_id IS NULL AND drusite_role(workspace_id) IN ('owner', 'editor'))
           OR (kind = 'tree' AND drusite_tree_role(id) = 'editor')
           OR (tree_id IS NOT NULL AND drusite_tree_role(tree_id) = 'editor'));

-- Whether the current person may read document `doc` (or, for search, the page `doc`): its
-- row in `documents` is visible to them, which that table's policy decides (a member for the
-- workspace's own documents, someone the tree is shared with for a tree and its pages).
CREATE FUNCTION drusite_doc_readable(doc uuid, ws uuid) RETURNS boolean
    LANGUAGE plpgsql STABLE PARALLEL SAFE
    AS $$
    BEGIN
        RETURN EXISTS (SELECT 1 FROM documents WHERE id = doc AND workspace_id = ws);
    END
    $$;

-- The same, for writing.
CREATE FUNCTION drusite_doc_writable(doc uuid, ws uuid) RETURNS boolean
    LANGUAGE plpgsql STABLE PARALLEL SAFE
    AS $$
    DECLARE
        k text;
        t uuid;
    BEGIN
        SELECT kind, tree_id INTO k, t FROM documents WHERE id = doc;
        IF NOT FOUND THEN
            RETURN false;
        END IF;
        IF k = 'tree' THEN
            RETURN drusite_tree_role(doc) = 'editor';
        END IF;
        IF t IS NOT NULL THEN
            RETURN drusite_tree_role(t) = 'editor';
        END IF;
        RETURN drusite_role(ws) IN ('owner', 'editor');
    END
    $$;

-- A page made inside a restricted tree, by someone who can edit that tree (a guest, say).
DROP POLICY documents_insert ON documents;
CREATE POLICY documents_insert ON documents FOR INSERT
    WITH CHECK (
        drusite_is_system()
        OR (created_by = drusite_user_id() AND tree_id IS NULL
            AND drusite_role(workspace_id) IN ('owner', 'editor'))
        OR (created_by = drusite_user_id() AND tree_id IS NOT NULL
            AND drusite_tree_role(tree_id) = 'editor')
    );

DROP POLICY updates_select ON document_updates;
CREATE POLICY updates_select ON document_updates FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(doc_id, workspace_id));
DROP POLICY updates_insert ON document_updates;
CREATE POLICY updates_insert ON document_updates FOR INSERT
    WITH CHECK (
        drusite_is_system()
        OR (
            drusite_doc_writable(doc_id, workspace_id)
            AND EXISTS (
                SELECT 1 FROM documents d
                WHERE d.id = doc_id AND d.workspace_id = document_updates.workspace_id
            )
        )
    );
DROP POLICY snapshots_select ON document_snapshots;
CREATE POLICY snapshots_select ON document_snapshots FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(doc_id, workspace_id));

-- Search: a restricted page's words are found only by those who have its tree.
DROP POLICY search_blocks_select ON search_blocks;
CREATE POLICY search_blocks_select ON search_blocks FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(page_id, workspace_id));
DROP POLICY search_embeddings_select ON search_embeddings;
CREATE POLICY search_embeddings_select ON search_embeddings FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(page_id, workspace_id));
