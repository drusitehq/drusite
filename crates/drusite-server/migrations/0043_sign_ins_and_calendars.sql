-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Taking back everything an account is signed in with, at once; and connecting a calendar in the
-- browser of whoever started it.

-- Goes up when every sign-in of an account is ended. A sign-in reads it when it starts and is
-- refused at the end if it changed meanwhile, so a password being checked or a code being issued
-- just then can't leave a session behind.
ALTER TABLE users ADD COLUMN sign_in_epoch bigint NOT NULL DEFAULT 0;

-- Signing out everywhere takes back the account's unused codes.
CREATE INDEX oauth_codes_user ON oauth_codes (user_id);

-- The hash of a cookie set in the browser that went on to Google or Microsoft: the answer is
-- taken from that browser only.
ALTER TABLE calendar_pending ADD COLUMN binding bytea;

-- Why a feed couldn't be read used to name its address, which is often secret and is sealed in
-- `secret`.
SELECT set_config('drusite.system', 'on', true);
UPDATE calendar_accounts SET problem = split_part(problem, ' for url (', 1)
    WHERE problem LIKE '% for url (%';
SELECT set_config('drusite.system', '', true);
