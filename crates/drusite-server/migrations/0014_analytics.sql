-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Analytics: how often pages are viewed, and by whom, for those who allow it. No log of views,
-- no address, no device: a count per page per day, and per person who allows it their last
-- view and a count.

CREATE TABLE page_view_days (
    page_id uuid NOT NULL,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    day date NOT NULL,
    -- Views by people who can reach the page, and through its public link.
    members integer NOT NULL DEFAULT 0,
    public integer NOT NULL DEFAULT 0,
    PRIMARY KEY (page_id, day)
);
CREATE INDEX page_view_days_ws ON page_view_days (workspace_id, day);

CREATE TABLE page_viewers (
    page_id uuid NOT NULL,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    last_viewed timestamptz NOT NULL,
    views integer NOT NULL DEFAULT 1,
    PRIMARY KEY (page_id, user_id)
);
CREATE INDEX page_viewers_user ON page_viewers (user_id, workspace_id);

-- "Show your view history": per person, per workspace. No row is Allow, the default.
CREATE TABLE view_history_optout (
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    PRIMARY KEY (user_id, workspace_id)
);

ALTER TABLE page_view_days ENABLE ROW LEVEL SECURITY;
ALTER TABLE page_view_days FORCE ROW LEVEL SECURITY;
ALTER TABLE page_viewers ENABLE ROW LEVEL SECURITY;
ALTER TABLE page_viewers FORCE ROW LEVEL SECURITY;
ALTER TABLE view_history_optout ENABLE ROW LEVEL SECURITY;
ALTER TABLE view_history_optout FORCE ROW LEVEL SECURITY;

-- The server reads and counts as the system, after checking who may see the page.
CREATE POLICY view_days_system ON page_view_days FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY viewers_system ON page_viewers FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
CREATE POLICY optout_own ON view_history_optout FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
