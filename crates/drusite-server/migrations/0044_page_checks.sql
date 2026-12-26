-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What's published, counted, recorded and shared keys to follows who can reach the page itself,
-- not only who is in its workspace.

-- Rows below are under row-level security; this migration acts as the system.
SELECT set_config('drusite.system', 'on', true);

-- Someone taken out of a workspace, or off a page, keeps no key of it: the server now deletes
-- their wraps when it happens. Those left from before go here, and a current key that one of them
-- has is due to be replaced.
WITH gone AS (
    SELECT k.container, k.epoch, k.user_id FROM e2ee_container_keys k
    WHERE (k.container = k.workspace_id
           OR EXISTS (SELECT 1 FROM documents d WHERE d.id = k.container))
      AND NOT EXISTS (SELECT 1 FROM page_access a
                      WHERE a.tree_id = k.container AND a.user_id = k.user_id)
      AND NOT EXISTS (SELECT 1 FROM workspace_members m
                      WHERE m.workspace_id = k.workspace_id AND m.user_id = k.user_id
                        AND (k.container = k.workspace_id
                             OR EXISTS (SELECT 1 FROM page_access a
                                        WHERE a.tree_id = k.container AND a.user_id IS NULL)))
), due AS (
    UPDATE e2ee_container_epochs e SET rotation_due = true FROM gone
        WHERE gone.container = e.container AND gone.epoch = e.epoch
          AND e.epoch = (SELECT max(x.epoch) FROM e2ee_container_epochs x
                         WHERE x.container = e.container)
)
DELETE FROM e2ee_container_keys k USING gone
    WHERE k.container = gone.container AND k.epoch = gone.epoch AND k.user_id = gone.user_id;

-- A page's link, and the copy and files behind it, are read by those who can read the page and
-- changed by those who can edit it, in the page's own workspace. Readers on the public host go
-- through the system role, as before.
DROP POLICY published_pages_select ON published_pages;
CREATE POLICY published_pages_select ON published_pages FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(page_id, workspace_id));
DROP POLICY published_pages_write ON published_pages;
CREATE POLICY published_pages_write ON published_pages FOR ALL
    USING (drusite_is_system()
           OR (drusite_role(workspace_id) IN ('owner', 'editor')
               AND drusite_doc_readable(page_id, workspace_id)
               AND drusite_doc_writable(page_id, workspace_id)))
    WITH CHECK (drusite_is_system()
                OR (drusite_role(workspace_id) IN ('owner', 'editor')
                    AND drusite_doc_readable(page_id, workspace_id)
                    AND drusite_doc_writable(page_id, workspace_id)));
DROP POLICY published_copies_read ON published_copies;
CREATE POLICY published_copies_read ON published_copies FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(page_id, workspace_id));
DROP POLICY published_copies_write ON published_copies;
CREATE POLICY published_copies_write ON published_copies FOR ALL
    USING (drusite_is_system()
           OR (drusite_role(workspace_id) IN ('owner', 'editor')
               AND drusite_doc_readable(page_id, workspace_id)
               AND drusite_doc_writable(page_id, workspace_id)))
    WITH CHECK (drusite_is_system()
                OR (drusite_role(workspace_id) IN ('owner', 'editor')
                    AND drusite_doc_readable(page_id, workspace_id)
                    AND drusite_doc_writable(page_id, workspace_id)));
DROP POLICY published_files_read ON published_files;
CREATE POLICY published_files_read ON published_files FOR SELECT
    USING (drusite_is_system() OR drusite_doc_readable(page_id, workspace_id));
DROP POLICY published_files_write ON published_files;
CREATE POLICY published_files_write ON published_files FOR ALL
    USING (drusite_is_system()
           OR (drusite_role(workspace_id) IN ('owner', 'editor')
               AND drusite_doc_readable(page_id, workspace_id)
               AND drusite_doc_writable(page_id, workspace_id)))
    WITH CHECK (drusite_is_system()
                OR (drusite_role(workspace_id) IN ('owner', 'editor')
                    AND drusite_doc_readable(page_id, workspace_id)
                    AND drusite_doc_writable(page_id, workspace_id)));

-- A copy or file sent through another workspace than its page's was never shown rightly.
DELETE FROM published_copies c USING published_pages p
    WHERE p.page_id = c.page_id AND p.workspace_id <> c.workspace_id;
DELETE FROM published_files f USING published_pages p
    WHERE p.page_id = f.page_id AND p.workspace_id <> f.workspace_id;

-- Whether the file is stored apart, for this page alone (the server's storage module); those from
-- before are among the workspace's files.
ALTER TABLE published_files ADD COLUMN apart boolean NOT NULL DEFAULT false;

-- The readable recordings devices sent for meeting jobs in end-to-end encrypted workspaces, until
-- each is deleted: when its job ends or is stopped, or when no job asks for it in time. A row
-- outlives its workspace and its job, so the recording is still found and deleted.
CREATE TABLE meeting_recordings (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL,
    user_id uuid REFERENCES users ON DELETE SET NULL,
    -- Its name in the object store, which the device repeats when it asks for the job.
    address text NOT NULL,
    -- Stored among the workspace's files, by a server older than this.
    among_files boolean NOT NULL DEFAULT false,
    -- The job that uses it: one, once.
    job_id uuid,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX meeting_recordings_address ON meeting_recordings (address);
CREATE INDEX meeting_recordings_job ON meeting_recordings (job_id);
CREATE INDEX meeting_recordings_created ON meeting_recordings (created_at);

ALTER TABLE meeting_recordings ENABLE ROW LEVEL SECURITY;
ALTER TABLE meeting_recordings FORCE ROW LEVEL SECURITY;
-- Theirs, in a workspace they belong to, as their jobs are; the server deletes them as the system.
CREATE POLICY meeting_recordings_own ON meeting_recordings FOR ALL
    USING (drusite_is_system()
           OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL))
    WITH CHECK (drusite_is_system()
                OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL));

INSERT INTO meeting_recordings (id, workspace_id, user_id, address, among_files, job_id, created_at)
    SELECT gen_random_uuid(), workspace_id, user_id, readable, true, id, created_at
    FROM meeting_jobs WHERE readable IS NOT NULL;

-- A job that's over keeps nothing readable, however it ended: done, failed, stopped, or replaced
-- by another.
CREATE FUNCTION drusite_meeting_job_over() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        IF NEW.state NOT IN ('queued', 'running') THEN
            NEW.readable := NULL;
            NEW.notes := NULL;
            NEW.instructions := NULL;
            NEW.transcript := NULL;
        END IF;
        RETURN NEW;
    END
    $$;
CREATE TRIGGER meeting_job_over BEFORE UPDATE ON meeting_jobs
    FOR EACH ROW EXECUTE FUNCTION drusite_meeting_job_over();
-- Those from before; and the words of a provider's answer, which may quote what it was sent.
UPDATE meeting_jobs SET readable = NULL
    WHERE state NOT IN ('queued', 'running')
      AND (readable IS NOT NULL OR notes IS NOT NULL OR instructions IS NOT NULL
           OR transcript IS NOT NULL);
UPDATE meeting_jobs SET error = 'Failed on the server', progress = 'Failed on the server'
    WHERE sealed AND state = 'failed';

-- A page is counted in its own workspace only.
DELETE FROM page_view_days v USING documents d
    WHERE d.id = v.page_id AND d.workspace_id <> v.workspace_id;
