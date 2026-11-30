-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Agent devices are removed (1.2.1). An agent reaches an end-to-end encrypted workspace only through
-- this server's /mcp, with a token made in the app that carries the workspace's key
-- (docs/security/e2ee.md §6.9): one copy of the notes, on the server, and none elsewhere.
--
-- An agent device that was enrolled is signed out, its certificate goes, and every container whose
-- key it held gets a new key, as when anyone holding one leaves.

-- Rows below are under row-level security; this migration acts as the system.
SELECT set_config('drusite.system', 'on', true);

UPDATE e2ee_container_epochs e SET rotation_due = true
WHERE EXISTS (SELECT 1 FROM e2ee_agent_keys k WHERE k.container = e.container)
  AND e.epoch = (SELECT max(x.epoch) FROM e2ee_container_epochs x WHERE x.container = e.container);

UPDATE oauth_grants SET revoked_at = now()
WHERE revoked_at IS NULL
  AND id IN (SELECT grant_id FROM agent_devices WHERE grant_id IS NOT NULL);

DELETE FROM e2ee_device_keys
WHERE grant_id IN (SELECT grant_id FROM agent_devices WHERE grant_id IS NOT NULL);

DROP TABLE e2ee_agent_keys;
DROP TABLE agent_devices;
ALTER TABLE workspaces DROP COLUMN agent_devices;
