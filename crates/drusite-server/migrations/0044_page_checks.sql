-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Someone taken out of a workspace, or off a page, keeps no key of it: the server now deletes
-- their wraps when it happens. Those left from before go here, and a current key that one of them
-- has is due to be replaced.

-- Rows below are under row-level security; this migration acts as the system.
SELECT set_config('drusite.system', 'on', true);

WITH gone AS (
    SELECT k.container, k.epoch, k.user_id FROM e2ee_container_keys k
    WHERE (k.container = k.workspace_id
           OR EXISTS (SELECT 1 FROM documents d WHERE d.id = k.container))
      AND NOT EXISTS (SELECT 1 FROM page_access a
                      WHERE a.tree_id = k.container AND a.user_id = k.user_id)
      AND NOT EXISTS (SELECT 1 FROM workspace_members m
                      WHERE m.workspace_id = k.workspace_id AND m.user_id = k.user_id
                        AND (k.container = k.workspace_id
                             OR EXISTS (SELECT 1 FROM page_access a
                                        WHERE a.tree_id = k.container AND a.user_id IS NULL)))
), due AS (
    UPDATE e2ee_container_epochs e SET rotation_due = true FROM gone
        WHERE gone.container = e.container AND gone.epoch = e.epoch
          AND e.epoch = (SELECT max(x.epoch) FROM e2ee_container_epochs x
                         WHERE x.container = e.container)
)
DELETE FROM e2ee_container_keys k USING gone
    WHERE k.container = gone.container AND k.epoch = gone.epoch AND k.user_id = gone.user_id;
