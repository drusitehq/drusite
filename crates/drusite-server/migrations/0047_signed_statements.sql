-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- What devices sign or seal so that another device doesn't go by this server's word
-- (docs/security/e2ee.md §5.5 and §6.9). The server stores and passes them on; it can't make them.
-- Null for what was made by apps before 0.14.1.

-- What the approving device told this one about the account, signed with its device key.
ALTER TABLE e2ee_device_keys ADD COLUMN statement bytea;

-- Which workspaces an agent token was made for, signed by its person's account key.
ALTER TABLE e2ee_token_certificates ADD COLUMN scope bytea;

-- What an agent's call changed, sealed with the encrypted workspace's own key, for a member's
-- device to undo. (`effects` keeps the same in the clear, for older apps.)
ALTER TABLE agent_activity ADD COLUMN sealed_effects bytea;
