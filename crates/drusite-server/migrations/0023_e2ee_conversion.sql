-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 9: converting a workspace (docs/phase11.md §8), in either
-- direction. While it runs, the workspace is `encryption = 'encrypted'` with `converting` saying
-- which way, and each document has its own state (`documents.encrypted`): the work is resumable,
-- and edits never stop. When every document (and file) is done, `converting` goes back to NULL,
-- and for `standard`, `encryption` too.
ALTER TABLE workspaces ADD COLUMN converting text
    CHECK (converting IN ('encrypting', 'decrypting'));
