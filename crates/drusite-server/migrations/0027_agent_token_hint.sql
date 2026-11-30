-- SPDX-License-Identifier: AGPL-3.0-or-later
--
-- The last few characters of an agent token made in the app, as the app sent them, so Settings →
-- Agents can tell tokens apart (`••••x7Qa`). Four characters of a 43-character random secret say
-- nothing useful about the rest. Empty for agents that signed in through a browser, and for
-- tokens made before.
ALTER TABLE oauth_grants ADD COLUMN token_hint text NOT NULL DEFAULT '';
