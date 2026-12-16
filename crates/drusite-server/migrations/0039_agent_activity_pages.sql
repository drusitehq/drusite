-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What agents changed, a page at a time (DRU-23): the apps list a workspace's agent calls
-- newest first, with filters, and ask for the page after the last call shown, by its time and
-- ID. The apps see times in milliseconds, so the list is ordered and cut by the millisecond
-- (`at_ms`, as the API gives `at`), then by ID: `created_at` holds microseconds, and two calls in
-- the same millisecond would otherwise fall on either side of a page's edge.
ALTER TABLE agent_activity
    ADD COLUMN at_ms bigint NOT NULL
    GENERATED ALWAYS AS (floor(extract(epoch FROM (created_at AT TIME ZONE 'UTC')) * 1000)::bigint) STORED;

CREATE INDEX agent_activity_pages ON agent_activity (workspace_id, at_ms DESC, id DESC);
