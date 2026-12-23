-- SPDX-License-Identifier: AGPL-3.0-or-later

-- Who was in a workspace and no longer is (DRU-30). A device whose workspace isn't in its account's
-- list asks what became of it, and deletes its copy if the person was taken out. Someone who never
-- was in it must get another answer: they may hold the only copy of a workspace this server lost
-- and another of its people brought back first. Kept when the workspace itself is deleted for good:
-- then its people's devices delete their copies, instead of taking it for lost and bringing it back.
CREATE TABLE workspace_departures (
    workspace_id uuid NOT NULL,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    left_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id)
);
ALTER TABLE workspace_departures ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_departures FORCE ROW LEVEL SECURITY;
CREATE POLICY departures_system ON workspace_departures FOR ALL
    USING (drusite_is_system()) WITH CHECK (drusite_is_system());
-- Only the trigger below writes one outside the system: someone leaving by themselves.
CREATE POLICY departures_insert ON workspace_departures FOR INSERT WITH CHECK (true);

CREATE FUNCTION drusite_note_departure() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
    BEGIN
        -- Not when the account itself is going.
        IF EXISTS (SELECT 1 FROM users WHERE id = OLD.user_id) THEN
            INSERT INTO workspace_departures (workspace_id, user_id)
                VALUES (OLD.workspace_id, OLD.user_id)
                ON CONFLICT DO NOTHING;
        END IF;
        RETURN NULL;
    END
    $$;
CREATE TRIGGER note_departure AFTER DELETE ON workspace_members
    FOR EACH ROW EXECUTE FUNCTION drusite_note_departure();
CREATE TRIGGER note_departure AFTER DELETE ON workspace_guests
    FOR EACH ROW EXECUTE FUNCTION drusite_note_departure();

-- Those the log of group changes knows of.
INSERT INTO workspace_departures (workspace_id, user_id, left_at)
    SELECT workspace_id, user_id, max(at) FROM membership_events
    WHERE change = 'removed' AND user_id IS NOT NULL
    GROUP BY workspace_id, user_id;
