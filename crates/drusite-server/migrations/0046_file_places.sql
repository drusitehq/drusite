-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Where each file is, so that it's given only to those who can read a page it's on; and which
-- server runs a meeting's job.
--
-- A file is named by its hash, and anyone may write any hash into a page of theirs. So a page that
-- names a file counts only once it's proven that whoever wrote it there had the file: they sent its
-- bytes to this workspace, or could read a document it was in already.

-- Who sent a file's bytes to a workspace (every upload is checked against the file's hash, also one
-- the workspace has already), and when they last did.
CREATE TABLE file_holders (
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    -- The file's hash, keyed with the first version of the workspace's key, as in `attachments`.
    lookup text NOT NULL,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    put_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, lookup, user_id)
);
CREATE INDEX file_holders_user ON file_holders (user_id);

-- The documents (pages, workspace documents, trees) that name a file: one row once that's proven,
-- and until then one for each person who wrote it there.
CREATE TABLE file_places (
    -- In the order they came.
    id bigserial PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    lookup text NOT NULL,
    -- Kept without its document: that someone named a file they weren't known to have still counts
    -- against copies made of it.
    doc_id uuid REFERENCES documents ON DELETE SET NULL,
    -- NULL when nobody's word is enough: a document that was end-to-end encrypted until now, or a
    -- deleted account.
    writer uuid REFERENCES users ON DELETE SET NULL,
    proven boolean NOT NULL,
    -- When it was written, its writer could read another document where someone else had named the
    -- file without proof, so it may be a copy of that.
    doubted boolean NOT NULL DEFAULT false,
    -- The key the file had in a document that was end-to-end encrypted, sealed with the workspace's
    -- key: it proves the place once the file is here to check it with.
    proof bytea,
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX file_places_proven ON file_places (workspace_id, lookup, doc_id) WHERE proven;
CREATE UNIQUE INDEX file_places_waiting ON file_places (workspace_id, lookup, doc_id, writer)
    WHERE NOT proven;
CREATE INDEX file_places_doc ON file_places (doc_id);
CREATE INDEX file_places_writer ON file_places (writer) WHERE NOT proven;

ALTER TABLE file_holders ENABLE ROW LEVEL SECURITY;
ALTER TABLE file_holders FORCE ROW LEVEL SECURITY;
ALTER TABLE file_places ENABLE ROW LEVEL SECURITY;
ALTER TABLE file_places FORCE ROW LEVEL SECURITY;

-- A place is seen by whoever can read its document, as that is now. Only the server writes.
CREATE POLICY file_holders_select ON file_holders FOR SELECT
    USING (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY file_holders_write ON file_holders FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY file_places_select ON file_places FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(doc_id, workspace_id));
CREATE POLICY file_places_write ON file_places FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());

-- How far a document has been looked through for files. The server does that as each change comes.
-- `files_due` is set on a document with changes nobody has looked through: those from before this,
-- and those a server from before this takes while servers are upgraded one at a time.
ALTER TABLE documents
    ADD COLUMN files_seq bigint NOT NULL DEFAULT 0,
    ADD COLUMN files_due timestamptz,
    -- The version it had when this ran: the files named by then count as proven, since nothing
    -- says who had them.
    ADD COLUMN files_before bytea;

SELECT set_config('drusite.system', 'on', true);
UPDATE documents SET
    files_seq = head_seq,
    -- Workspaces' own documents and trees first: they hold every page's icon and cover.
    files_due = CASE WHEN encrypted OR head_seq = 0 THEN NULL
                     WHEN kind = 'page' THEN now()
                     ELSE now() - interval '1 second' END,
    files_before = CASE WHEN encrypted OR head_seq = 0 THEN NULL ELSE known_version END;
SELECT set_config('drusite.system', 'off', true);

CREATE INDEX documents_files_due ON documents (files_due) WHERE files_due IS NOT NULL;
CREATE INDEX documents_files_due_here ON documents (workspace_id) WHERE files_due IS NOT NULL;

CREATE FUNCTION drusite_files_due() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF NOT NEW.encrypted AND NEW.head_seq > OLD.head_seq AND NEW.files_seq < NEW.head_seq THEN
            NEW.files_due := coalesce(NEW.files_due, now());
        END IF;
        RETURN NEW;
    END
    $$;
CREATE TRIGGER documents_files BEFORE UPDATE OF head_seq ON documents
    FOR EACH ROW EXECUTE FUNCTION drusite_files_due();

-- The server that runs a job, so that one which lost it (it was cut off for longer than its lock)
-- neither goes on with it nor ends it; and how often it was put back to let others' go.
ALTER TABLE meeting_jobs
    ADD COLUMN runner uuid,
    ADD COLUMN turns int NOT NULL DEFAULT 0;
CREATE INDEX meeting_jobs_running ON meeting_jobs (user_id) WHERE state = 'running';
