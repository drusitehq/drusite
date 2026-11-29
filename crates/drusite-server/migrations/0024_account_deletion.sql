-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Deleting an account (docs/phase11.md §14, item 8). The workspaces and pages someone made in a
-- workspace they shared stay with that workspace when they go: who made them is forgotten, as
-- their name already is on the updates they wrote.

ALTER TABLE workspaces ALTER COLUMN created_by DROP NOT NULL;
ALTER TABLE workspaces DROP CONSTRAINT workspaces_created_by_fkey;
ALTER TABLE workspaces ADD CONSTRAINT workspaces_created_by_fkey
    FOREIGN KEY (created_by) REFERENCES users ON DELETE SET NULL;

ALTER TABLE documents ALTER COLUMN created_by DROP NOT NULL;
ALTER TABLE documents DROP CONSTRAINT documents_created_by_fkey;
ALTER TABLE documents ADD CONSTRAINT documents_created_by_fkey
    FOREIGN KEY (created_by) REFERENCES users ON DELETE SET NULL;
