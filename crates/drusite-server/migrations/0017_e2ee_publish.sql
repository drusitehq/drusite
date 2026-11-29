-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 3: publishing a page of an encrypted workspace (docs/phase11.md
-- §6). The server can't read the workspace, so a device sends a readable copy of what the link
-- shows, and its files; publishing is what makes them readable, and the Share panel says so.

-- The link's token, readable: there's no workspace key to seal it with, and it's the address of
-- a page the server serves to anyone who has it anyway. Standard workspaces keep `token` sealed.
ALTER TABLE published_pages ADD COLUMN token_plain text;

-- What the link shows (drusite_model::published::PublishedCopy, as JSON), as a device last sent it.
CREATE TABLE published_copies (
    page_id uuid PRIMARY KEY REFERENCES published_pages ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    copy jsonb NOT NULL,
    updated_by uuid REFERENCES users ON DELETE SET NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- The files the copy shows, readable, by their content ID.
CREATE TABLE published_files (
    page_id uuid NOT NULL REFERENCES published_pages ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    blob text NOT NULL,
    address text NOT NULL,
    size bigint NOT NULL,
    PRIMARY KEY (page_id, blob)
);

ALTER TABLE published_copies ENABLE ROW LEVEL SECURITY;
ALTER TABLE published_copies FORCE ROW LEVEL SECURITY;
ALTER TABLE published_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE published_files FORCE ROW LEVEL SECURITY;

-- Members read them; editors and owners (who may publish) write them; the public host reads as
-- the system.
CREATE POLICY published_copies_read ON published_copies FOR SELECT
    USING (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL);
CREATE POLICY published_copies_write ON published_copies FOR ALL
    USING (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'))
    WITH CHECK (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'));
CREATE POLICY published_files_read ON published_files FOR SELECT
    USING (drusite_is_system() OR drusite_role(workspace_id) IS NOT NULL);
CREATE POLICY published_files_write ON published_files FOR ALL
    USING (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'))
    WITH CHECK (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'));
