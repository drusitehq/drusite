-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- AI providers people add to their own account, which models they show, and which model each
-- feature starts with. Plus the model each Ask conversation last used.

-- Each account's own data key, wrapped by a master key from the key source, as workspace keys
-- are. It seals the API keys of that account's providers.
CREATE TABLE account_keys (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    version integer NOT NULL CHECK (version > 0),
    master_key_id text NOT NULL,
    wrapped bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, version)
);

-- A provider in someone's account. The API key is sealed with the account's data key, bound to
-- this row's ID and address, and never sent back to anyone: apps get only `key_hint`, its last
-- four characters.
CREATE TABLE ai_providers (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    kind text NOT NULL,
    name text NOT NULL,
    base_url text,
    api_key bytea,
    key_hint text,
    -- The models shown in Ask: [{"id", "name", "usedFor", "manual"}].
    models jsonb NOT NULL DEFAULT '[]',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ai_providers_user ON ai_providers (user_id, created_at);

-- The model each feature starts with, as `place:provider/model`. A device's model may be
-- chosen too; other devices fall back to the server's default.
CREATE TABLE ai_choices (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    feature text NOT NULL CHECK (feature IN ('chat', 'summaries', 'transcription')),
    model text NOT NULL,
    PRIMARY KEY (user_id, feature)
);

ALTER TABLE ask_conversations ADD COLUMN model text;
-- What the answer was written with, as `place:provider/model`, beside its display name.
ALTER TABLE ask_messages ADD COLUMN model_ref text;

ALTER TABLE account_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE account_keys FORCE ROW LEVEL SECURITY;
ALTER TABLE ai_providers ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_providers FORCE ROW LEVEL SECURITY;
ALTER TABLE ai_choices ENABLE ROW LEVEL SECURITY;
ALTER TABLE ai_choices FORCE ROW LEVEL SECURITY;

CREATE POLICY account_keys_own ON account_keys FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY ai_providers_own ON ai_providers FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY ai_choices_own ON ai_choices FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());

-- Meetings transcribed on the server: one job per request, run by whichever node takes it
-- (`SKIP LOCKED`), resumed after a restart. Each part's words are kept as they come, sealed
-- with the workspace's key like the documents, so a retry sends only the parts that failed.
CREATE TABLE meeting_jobs (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    page_id uuid NOT NULL,
    -- The recording: an attachment of the workspace.
    blob text NOT NULL,
    name text NOT NULL,
    mime text NOT NULL,
    transcription text NOT NULL,
    summaries text NOT NULL,
    language text,
    state text NOT NULL DEFAULT 'queued'
        CHECK (state IN ('queued', 'running', 'done', 'failed', 'cancelled')),
    error text,
    locked_until timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX meeting_jobs_waiting ON meeting_jobs (state, created_at);
CREATE INDEX meeting_jobs_page ON meeting_jobs (page_id, created_at DESC);

CREATE TABLE meeting_parts (
    page_id uuid NOT NULL,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    blob text NOT NULL,
    model text NOT NULL,
    part integer NOT NULL,
    key_version integer NOT NULL,
    -- [{"at", "speaker", "text"}], sealed.
    lines bytea NOT NULL,
    PRIMARY KEY (page_id, blob, model, part)
);

ALTER TABLE meeting_jobs ENABLE ROW LEVEL SECURITY;
ALTER TABLE meeting_jobs FORCE ROW LEVEL SECURITY;
ALTER TABLE meeting_parts ENABLE ROW LEVEL SECURITY;
ALTER TABLE meeting_parts FORCE ROW LEVEL SECURITY;

-- Theirs, in a workspace they still belong to; the worker runs as the system to find work,
-- then as the person.
CREATE POLICY meeting_jobs_own ON meeting_jobs FOR ALL
    USING (drusite_is_system()
           OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL))
    WITH CHECK (drusite_is_system()
                OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL));
CREATE POLICY meeting_parts_own ON meeting_parts FOR ALL
    USING (drusite_is_system()
           OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL))
    WITH CHECK (drusite_is_system()
                OR (user_id = drusite_user_id() AND drusite_role(workspace_id) IS NOT NULL));
