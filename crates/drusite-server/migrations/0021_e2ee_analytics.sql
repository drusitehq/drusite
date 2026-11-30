-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- End-to-end encryption, part 7: page views are metadata, so analytics is off by default in an
-- encrypted workspace (docs/phase11.md §6). An owner can turn it on, or off in any workspace.
-- NULL is the default: on for a standard workspace, off for an encrypted one.
ALTER TABLE workspaces ADD COLUMN analytics boolean;
