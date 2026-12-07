-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- An account's earlier key versions, sealed by each version's root key (docs/security/e2ee.md
-- §3.4, 1.6.2). A device approved or recovered after a rotation holds only the current version;
-- with these it checks certificates signed by the earlier keys, so what devices certified then
-- (one signed out since, an agent token) stays readable on it. The server can't open them.
--
-- Written with a rotation, and by any device that holds the earlier versions when the current
-- one has none (accounts rotated before 1.6.2). A version reset from scratch never has any.

ALTER TABLE e2ee_account_keys ADD COLUMN sealed_earlier bytea;
