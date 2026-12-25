-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Taking back everything an account is signed in with, at once.

-- Goes up when every sign-in of an account is ended. A sign-in reads it when it starts and is
-- refused at the end if it changed meanwhile, so a password being checked or a code being issued
-- just then can't leave a session behind.
ALTER TABLE users ADD COLUMN sign_in_epoch bigint NOT NULL DEFAULT 0;

-- Signing out everywhere takes back the account's unused codes.
CREATE INDEX oauth_codes_user ON oauth_codes (user_id);
