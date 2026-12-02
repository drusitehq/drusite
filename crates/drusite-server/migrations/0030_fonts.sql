-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Fonts (docs/using/fonts.md): files a person installs, and which fonts the app shows text in.
-- Both belong to the person, not a workspace, so every device they sign in on has them. A font
-- file is checked when it's uploaded and kept in the blob store, sealed with the account's data
-- key as calendar and AI provider secrets are; this table holds where it is and what it says it
-- is. The server has to read a font to check it, so fonts aren't end-to-end encrypted.

CREATE TABLE account_fonts (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users ON DELETE CASCADE,
    -- The family it draws, from its name table, or its file's name when it has none.
    family text NOT NULL CHECK (length(family) BETWEEN 1 AND 100),
    file_name text NOT NULL,
    format text NOT NULL CHECK (format IN ('woff2', 'woff', 'ttf', 'otf')),
    weight smallint NOT NULL CHECK (weight BETWEEN 100 AND 900),
    italic boolean NOT NULL,
    size bigint NOT NULL,
    -- The BLAKE3 hash of the file, for devices to cache it by and check what they fetched.
    hash text NOT NULL,
    -- Where it is in the blob store, and the version of the account's data key it's sealed with.
    address text NOT NULL,
    key_version integer NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, hash)
);
CREATE INDEX account_fonts_user ON account_fonts (user_id, family, weight);

-- Which font each kind of text is shown in: `default`, `system`, `serif`, `mono`, or
-- `font:<family>` for an installed family. No row is every default.
CREATE TABLE account_font_choices (
    user_id uuid PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    body text NOT NULL DEFAULT 'default',
    heading text NOT NULL DEFAULT 'default',
    code text NOT NULL DEFAULT 'default',
    updated_at timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE account_fonts ENABLE ROW LEVEL SECURITY;
ALTER TABLE account_fonts FORCE ROW LEVEL SECURITY;
ALTER TABLE account_font_choices ENABLE ROW LEVEL SECURITY;
ALTER TABLE account_font_choices FORCE ROW LEVEL SECURITY;

CREATE POLICY account_fonts_own ON account_fonts FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
CREATE POLICY account_font_choices_own ON account_font_choices FOR ALL
    USING (drusite_is_system() OR user_id = drusite_user_id())
    WITH CHECK (drusite_is_system() OR user_id = drusite_user_id());
