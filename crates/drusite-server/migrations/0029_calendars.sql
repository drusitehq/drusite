-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Calendars people connect (docs/self-hosting/calendars.md): Google and Microsoft through OAuth,
-- CalDAV (Nextcloud among them) with an app password, and calendar feeds by address. They belong
-- to the person, not to a workspace. What signs in (a refresh token, an app password, a feed's
-- secret address) is sealed with the account's data key, as AI provider keys are, so a database
-- dump holds ciphertext. Events are never stored: the server fetches them when a device asks.

CREATE TABLE calendar_accounts (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('google', 'microsoft', 'caldav', 'ics')),
    -- What it shows as: an email address, or a host.
    name text NOT NULL,
    -- A CalDAV server's address; empty for the others (a feed's is in `secret`).
    url text,
    username text,
    -- The refresh token, app password or feed address, sealed with the account's data key.
    secret bytea NOT NULL,
    -- Why the last fetch failed, for the person to see; cleared when one works.
    problem text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX calendar_accounts_user ON calendar_accounts (user_id, created_at);

-- The calendars of an account, and which of them show.
CREATE TABLE calendars (
    id uuid PRIMARY KEY,
    account_id uuid NOT NULL REFERENCES calendar_accounts ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    -- The provider's ID for it (a CalDAV collection's address).
    remote text NOT NULL,
    name text NOT NULL,
    color text,
    shown boolean NOT NULL DEFAULT true,
    position integer NOT NULL DEFAULT 0,
    UNIQUE (account_id, remote)
);
CREATE INDEX calendars_user ON calendars (user_id);

-- A connection being made: an OAuth sign-in in the browser (`state` is its ID), or a Nextcloud
-- login flow being polled. Its secret (the PKCE verifier, or the poll token) is sealed too.
-- Gone once used, and after 15 minutes.
CREATE TABLE calendar_pending (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('google', 'microsoft', 'nextcloud')),
    -- The Nextcloud's address, or nothing.
    url text,
    -- Where to poll, for Nextcloud.
    endpoint text,
    secret bytea NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX calendar_pending_user ON calendar_pending (user_id);

ALTER TABLE calendar_accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE calendar_accounts FORCE ROW LEVEL SECURITY;
ALTER TABLE calendars ENABLE ROW LEVEL SECURITY;
ALTER TABLE calendars FORCE ROW LEVEL SECURITY;
ALTER TABLE calendar_pending ENABLE ROW LEVEL SECURITY;
ALTER TABLE calendar_pending FORCE ROW LEVEL SECURITY;

CREATE POLICY calendar_accounts_own ON calendar_accounts FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY calendars_own ON calendars FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY calendar_pending_own ON calendar_pending FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
