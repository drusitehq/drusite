-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- SCIM 2.0 provisioning (DRU-14, docs/self-hosting/scim.md): a provider with `scim = true`
-- pushes its accounts and groups to /scim/v2/<provider>, so a change there applies within
-- seconds. Its groups are known by their SCIM ID (which a rename keeps), shown by their
-- display name, and feed the same mappings as the groups claim (0035).

-- The bearer tokens a provider's SCIM client uses. Only a hash of each is kept.
CREATE TABLE scim_tokens (
    id uuid PRIMARY KEY,
    provider text NOT NULL,
    token_hash bytea NOT NULL UNIQUE,
    name text NOT NULL DEFAULT '',
    created_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked_at timestamptz
);
CREATE INDEX scim_tokens_provider ON scim_tokens (provider);

-- The provider's accounts, each linked to a Drusite account (made for it, or an existing one
-- with the same verified email). `active` false: deactivated at the provider, so its groups
-- count for nothing and it can't sign in through the provider.
CREATE TABLE scim_users (
    provider text NOT NULL,
    id uuid NOT NULL,
    external_id text,
    user_name text NOT NULL,
    email text NOT NULL,
    display_name text NOT NULL DEFAULT '',
    active boolean NOT NULL DEFAULT true,
    -- Deleted at the provider: kept (inactive) so the person can't sign in through it, and
    -- brought back if the provider sends the same account again.
    deleted boolean NOT NULL DEFAULT false,
    -- This provider's push made the Drusite account: its first sign-in through the provider
    -- may claim it.
    made_account boolean NOT NULL DEFAULT false,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, id),
    UNIQUE (provider, user_id)
);
CREATE UNIQUE INDEX scim_users_name ON scim_users (provider, lower(user_name));
CREATE INDEX scim_users_email ON scim_users (provider, lower(email));

CREATE TABLE scim_groups (
    provider text NOT NULL,
    id uuid NOT NULL,
    external_id text,
    display_name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, id)
);
CREATE INDEX scim_groups_name ON scim_groups (provider, display_name);

CREATE TABLE scim_group_members (
    provider text NOT NULL,
    group_id uuid NOT NULL,
    member_id uuid NOT NULL,
    PRIMARY KEY (provider, group_id, member_id),
    FOREIGN KEY (provider, group_id) REFERENCES scim_groups ON DELETE CASCADE,
    FOREIGN KEY (provider, member_id) REFERENCES scim_users ON DELETE CASCADE
);
CREATE INDEX scim_group_members_member ON scim_group_members (provider, member_id);

-- People whose SCIM groups changed and aren't applied to workspaces yet: the worker applies
-- them (as `oidc_identities.groups_pending`), so a failure retries.
CREATE TABLE groups_pending (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    since timestamptz NOT NULL DEFAULT now()
);

-- Back-channel logout: the provider's session ID from each sign-in (a logout token may name
-- only that), and the logout tokens already used, so one can't be replayed.
ALTER TABLE oidc_identities ADD COLUMN session_id text;
CREATE INDEX oidc_identities_session ON oidc_identities (provider, session_id)
    WHERE session_id IS NOT NULL;
CREATE TABLE oidc_logout_tokens (
    provider text NOT NULL,
    jti text NOT NULL,
    seen_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, jti)
);

-- All of it is the server's own business: no user reads it directly.
ALTER TABLE scim_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE scim_tokens FORCE ROW LEVEL SECURITY;
ALTER TABLE scim_users ENABLE ROW LEVEL SECURITY;
ALTER TABLE scim_users FORCE ROW LEVEL SECURITY;
ALTER TABLE scim_groups ENABLE ROW LEVEL SECURITY;
ALTER TABLE scim_groups FORCE ROW LEVEL SECURITY;
ALTER TABLE scim_group_members ENABLE ROW LEVEL SECURITY;
ALTER TABLE scim_group_members FORCE ROW LEVEL SECURITY;
ALTER TABLE groups_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE groups_pending FORCE ROW LEVEL SECURITY;
ALTER TABLE oidc_logout_tokens ENABLE ROW LEVEL SECURITY;
ALTER TABLE oidc_logout_tokens FORCE ROW LEVEL SECURITY;
CREATE POLICY scim_tokens_system ON scim_tokens FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY scim_users_system ON scim_users FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY scim_groups_system ON scim_groups FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY scim_group_members_system ON scim_group_members FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY groups_pending_system ON groups_pending FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY oidc_logout_tokens_system ON oidc_logout_tokens FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
