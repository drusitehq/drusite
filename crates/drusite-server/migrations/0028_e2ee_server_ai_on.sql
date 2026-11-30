-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Ask works in an end-to-end encrypted workspace as it does in any other (1.2.1). The server's AI
-- reads an encrypted workspace's pages when asked unless an owner turns that off: a device sends
-- the text one request needs (a question's sources, blocks to embed, a meeting's recording), and
-- the server keeps none of it. With `[e2ee] server_ai = false` the server still reads none.
-- Before, it was off unless an owner turned it on, so Ask in a new encrypted workspace answered
-- only with a model on the device, and said it wasn't available without one.

-- Rows below are under row-level security; this migration acts as the system.
SELECT set_config('drusite.system', 'on', true);

ALTER TABLE workspaces ALTER COLUMN server_ai SET DEFAULT true;
UPDATE workspaces SET server_ai = true WHERE encryption = 'encrypted' AND NOT server_ai;
