-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Workspaces with other people: names come from the workspace document, but who may join, how,
-- and when a workspace is going away live here.

-- A workspace its owner deleted: gone from everyone's list at once, deleted for good after 30
-- days unless an owner restores it.
ALTER TABLE workspaces ADD COLUMN deleting_at timestamptz;
-- Owners decide whether editors may invite people, and whether pages may be shared with guests.
ALTER TABLE workspaces ADD COLUMN editors_can_invite boolean NOT NULL DEFAULT false;
ALTER TABLE workspaces ADD COLUMN allow_guests boolean NOT NULL DEFAULT true;
-- The workspace's invite link, while it's on: its token's hash (the link is shown once, when
-- it's made; a new one replaces it), the role it gives, and the email domains it's limited to
-- (space-separated; empty for any).
ALTER TABLE workspaces ADD COLUMN invite_link_hash bytea UNIQUE;
ALTER TABLE workspaces ADD COLUMN invite_link_role text
    CHECK (invite_link_role IN ('editor', 'viewer'));
ALTER TABLE workspaces ADD COLUMN invite_link_domains text NOT NULL DEFAULT '';

-- Invitations by email: one use, for that email, for 7 days. One for a page (`page_id`) makes a
-- guest of someone outside the workspace, or shares the page with a member.
CREATE TABLE workspace_invites (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces ON DELETE CASCADE,
    email text NOT NULL CHECK (email <> ''),
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    page_id uuid,
    token_hash bytea NOT NULL UNIQUE,
    invited_by uuid REFERENCES users ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    used_at timestamptz,
    used_by uuid REFERENCES users ON DELETE SET NULL,
    revoked_at timestamptz
);
CREATE INDEX workspace_invites_ws ON workspace_invites (workspace_id, created_at DESC);
CREATE INDEX workspace_invites_email ON workspace_invites (lower(email)) WHERE used_at IS NULL;

ALTER TABLE workspace_invites ENABLE ROW LEVEL SECURITY;
ALTER TABLE workspace_invites FORCE ROW LEVEL SECURITY;

-- Owners and editors see and make them (the server checks who may invite whom); joining runs
-- as the system, since the person joining isn't a member yet.
CREATE POLICY invites_members ON workspace_invites FOR ALL
    USING (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'))
    WITH CHECK (drusite_is_system() OR drusite_role(workspace_id) IN ('owner', 'editor'));
