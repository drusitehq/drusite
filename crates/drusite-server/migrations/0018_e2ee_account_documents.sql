-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 4: your own document in an encrypted workspace (docs/phase11.md
-- §6.3), which keeps your Ask chats now that the server can't. It is listed in its own tree
-- (`tree_id` is its own ID) that only you are in, so the policies that keep a restricted tree to
-- the people it's shared with keep it to you, and its key, like a tree's, is wrapped to you alone.
-- The page tree never lists it.

ALTER TABLE documents DROP CONSTRAINT documents_kind_check;
ALTER TABLE documents ADD CONSTRAINT documents_kind_check
    CHECK (kind IN ('workspace', 'page', 'tree', 'account'));
ALTER TABLE documents ADD CONSTRAINT documents_account_is_its_own_tree
    CHECK (kind <> 'account' OR (tree_id = id AND encrypted));
