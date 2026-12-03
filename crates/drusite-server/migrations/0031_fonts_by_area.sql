-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- Fonts by area (docs/using/fonts.md): the interface (sidebar, settings, menus), pages (everything
-- in a page but code) and code. Before, it was body text, headings and code.
--
-- `body` keeps the font pages show in: what was the body text's font now covers the whole page.
-- Headings follow it, so `heading` goes back to the default and is no longer read; the column
-- stays so a server of the version before (still running during an upgrade) keeps working, and
-- so do its apps, which the API still answers with `body` and `heading`.

ALTER TABLE account_font_choices ADD COLUMN interface text NOT NULL DEFAULT 'default';
UPDATE account_font_choices SET heading = 'default' WHERE heading <> 'default';
COMMENT ON COLUMN account_font_choices.body IS 'The font pages show in (the API''s "pages").';
COMMENT ON COLUMN account_font_choices.heading IS 'Unused since 0031: headings follow "pages".';
