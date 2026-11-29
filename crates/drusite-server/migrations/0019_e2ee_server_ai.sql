-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 5: the opt-in (docs/phase11.md §6). An owner may let the server's
-- AI read an encrypted workspace's pages when asked: a device then sends the text one request
-- needs (a question's sources, blocks to embed, a meeting's recording), and the server keeps
-- none of it. Off unless an owner turns it on, and never on while the server's `[e2ee]
-- server_ai` is off.
ALTER TABLE workspaces ADD COLUMN server_ai boolean NOT NULL DEFAULT false;
