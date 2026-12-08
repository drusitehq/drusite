-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Approving a new device, 1.7.0 (docs/phase11.md §3.3): a request stays in every approving
-- device's list until it's approved, rejected, cancelled or expires, so the asking device says
-- what it is, and an ended request says why it ended. A device that took a request up can hand
-- it back ('restart': the new device's nonce was already out, so it asks again).
ALTER TABLE e2ee_device_approvals
    -- "macos", "windows", "linux", "ios", "ipados", "android", "web", or '' from older apps.
    ADD COLUMN platform text NOT NULL DEFAULT '' CHECK (length(platform) <= 20),
    ADD COLUMN ended_reason text CHECK (ended_reason IN ('cancelled', 'rejected', 'restart', 'mismatch'));
