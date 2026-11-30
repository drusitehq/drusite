-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 2: encrypted workspaces and their documents (docs/phase11.md §4).
--
-- An encrypted workspace's documents are logs of sealed entries the devices made. The server
-- stores them as they are, with no key of its own on top: it can't read them, check them as
-- Loro, or compact them, so devices do. What it does check is in `src/sync/sealed.rs`.

ALTER TABLE workspaces
    ADD COLUMN encryption text NOT NULL DEFAULT 'standard'
        CHECK (encryption IN ('standard', 'encrypted'));

ALTER TABLE documents
    ADD COLUMN encrypted boolean NOT NULL DEFAULT false,
    -- A device was asked to compact the log, until this time; nobody else is asked meanwhile.
    ADD COLUMN compacting_until timestamptz,
    -- A device whose snapshot was found missing changes: not asked to compact this one again.
    ADD COLUMN bad_compactor uuid;

-- A device's snapshot replaces updates, which are kept 14 days in case another device finds the
-- snapshot missing something (`BadSnapshot`), and then deleted.
ALTER TABLE document_updates ADD COLUMN replaced_at timestamptz;
-- Updates were never changed before; only the system marks them replaced (or not again).
CREATE POLICY updates_update ON document_updates FOR UPDATE
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE INDEX document_updates_replaced ON document_updates (replaced_at) WHERE replaced_at IS NOT NULL;
ALTER TABLE document_snapshots
    ADD COLUMN previous_through bigint,
    ADD COLUMN previous_data bytea,
    ADD COLUMN made_by uuid;

-- Each container's key, by epoch, wrapped to each person who has it (§3.1). A container is a
-- workspace (its ID) or a restricted tree.
CREATE TABLE e2ee_container_epochs (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    container uuid NOT NULL,
    epoch integer NOT NULL CHECK (epoch > 0),
    -- The previous epoch's key, sealed by this one's; empty for the first.
    chain bytea NOT NULL DEFAULT '',
    rotation_due boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (container, epoch)
);
CREATE INDEX e2ee_container_epochs_ws ON e2ee_container_epochs (workspace_id);

CREATE TABLE e2ee_container_keys (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    container uuid NOT NULL,
    epoch integer NOT NULL,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    -- The version of the person's account keys it's wrapped to.
    account_version integer NOT NULL,
    wrapped bytea NOT NULL,
    wrapped_by uuid REFERENCES oauth_grants ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (container, epoch, user_id),
    FOREIGN KEY (container, epoch) REFERENCES e2ee_container_epochs ON DELETE CASCADE
);
CREATE INDEX e2ee_container_keys_user ON e2ee_container_keys (user_id);

ALTER TABLE e2ee_container_epochs ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_container_epochs FORCE ROW LEVEL SECURITY;
ALTER TABLE e2ee_container_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE e2ee_container_keys FORCE ROW LEVEL SECURITY;

-- Epochs: members see their workspace's; owners add them (rotation), the system always.
CREATE POLICY container_epochs_read ON e2ee_container_epochs FOR SELECT
    USING (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL);
CREATE POLICY container_epochs_write ON e2ee_container_epochs FOR ALL
    USING (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL)
    WITH CHECK (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL);

-- Wraps: each person reads their own; any member may write wraps for others (sharing a key
-- needs only public keys), which the server checks first.
CREATE POLICY container_keys_read ON e2ee_container_keys FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY container_keys_write ON e2ee_container_keys FOR INSERT
    WITH CHECK (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL);
CREATE POLICY container_keys_delete ON e2ee_container_keys FOR DELETE
    USING (drusite_is_system() OR drusite_role(workspace_id) = 'owner');

-- Encrypted documents can't be read for search: they're never queued.
CREATE OR REPLACE FUNCTION drusite_search_enqueue() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    doc uuid;
BEGIN
    IF TG_TABLE_NAME = 'documents' THEN
        doc := NEW.id;
        IF NEW.encrypted THEN
            RETURN NULL;
        END IF;
    ELSE
        doc := NEW.doc_id;
        IF EXISTS (SELECT 1 FROM documents d WHERE d.id = doc AND d.encrypted) THEN
            RETURN NULL;
        END IF;
    END IF;
    INSERT INTO search_queue (doc_id, workspace_id)
    VALUES (doc, NEW.workspace_id)
    ON CONFLICT (doc_id) DO UPDATE SET queued_at = now(), attempts = 0;
    RETURN NULL;
END;
$$;
