-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- History: who wrote each change. A change in a Loro document names only its writer's peer,
-- a random number each time a device loads the document. The server records, the first time a
-- peer's changes reach it, which person and which sign-in (device or agent) pushed them. The
-- update log forgets who pushed what when it's compacted; this doesn't.

CREATE TABLE document_peers (
    -- Devices learn new rows by this, in order.
    id bigserial PRIMARY KEY,
    doc_id uuid NOT NULL REFERENCES documents ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    -- A Loro peer ID: a u64, stored as its bits.
    peer bigint NOT NULL,
    user_id uuid REFERENCES users ON DELETE SET NULL,
    -- The sign-in that pushed it: a device's or an agent's grant. Not a foreign key: the record
    -- outlives the sign-in. NULL for the server's own writes (a meeting job, a publish mirror).
    grant_id uuid,
    -- 'app', 'agent' or 'server'.
    kind text NOT NULL CHECK (kind IN ('app', 'agent', 'server')),
    first_seen timestamptz NOT NULL DEFAULT now(),
    -- The last push with new changes from it: "recently edited by", and the updates feed.
    last_seen timestamptz NOT NULL DEFAULT now(),
    UNIQUE (doc_id, peer)
);
CREATE INDEX document_peers_recent ON document_peers (workspace_id, last_seen DESC);
CREATE INDEX document_peers_doc ON document_peers (doc_id, id);

ALTER TABLE document_peers ENABLE ROW LEVEL SECURITY;
ALTER TABLE document_peers FORCE ROW LEVEL SECURITY;

-- Owners and editors read them (viewers don't see history); whoever pushes records their own.
CREATE POLICY document_peers_select ON document_peers FOR SELECT
    USING (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'));
CREATE POLICY document_peers_insert ON document_peers FOR INSERT
    WITH CHECK (
        drusite_is_system()
        OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IN ('owner', 'editor'))
    );
CREATE POLICY document_peers_update ON document_peers FOR UPDATE
    USING (drusite_is_system() OR user_id = drusite_user_id());
