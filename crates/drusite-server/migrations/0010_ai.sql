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
