-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Goes up each time someone's access changes, with the notice that tells their connections. A notice
-- is lost while a node isn't listening (PostgreSQL restarted, say): once it listens again, a
-- connection sees here whether it missed one.
ALTER TABLE users ADD COLUMN access_version bigint NOT NULL DEFAULT 0;
