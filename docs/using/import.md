# Importing from Notion

**Settings → Import** brings in a Notion workspace in one of two ways. Imported pages go to
**Private** when the workspace has other members, and Drusite asks otherwise. Notion's own
sharing settings aren't in what it exports, so they don't come across. Each imported page's
history starts at the import.

## From an export

In Notion, **Settings → Export**, with the format **Markdown & CSV** (subpages included). Then in
Drusite, **Settings → Import → Notion → Import a Notion export**, **Choose .zip…**, and pick the
`.zip` as Notion gave it (a large export's zip of `Part-N.zip`s works too). This works offline, in
every app and the web app.

Pages keep their tree, links and images; databases come from their CSVs, each row matched to its
page. A line that only links to a subpage (how Notion writes one into its parent) becomes a line
linking to it, where Notion had it, and one that only links to a database becomes the database, inline. The export has no property types, views, formulas or rollups, so:

- types are read off the values and names: a `Status` column is a status, with groups guessed
  from the option names; `Yes`/`No` is a checkbox; `$1,200.50` is a dollar number; `PREFIX-12` is
  an ID;
- formulas and rollups come in as the values they showed;
- each database gets a table and, when it has a status or select, a board;
- a pair of relations that link the same rows both ways becomes one two-way relation.

## From Notion's API

**Settings → Import → Notion → Import from Notion's API**, with an internal integration's token
([make one at Notion](https://www.notion.so/my-integrations), then share the pages you want with
it). This brings every page shared with the integration and keeps much more: every property's
type and options, status groups, formulas, rollups, two-way relations, unique IDs, and who made
and edited each row and when. Subpages and **Link to page** blocks become lines linking to the
pages, mentions of pages stay mentions, equations (on a line or in one) stay
[formulas](pages.md#formulas), columns stay [columns](pages.md#columns), code blocks keep their
captions, and blocks keep their text and background colours. Notion's API doesn't give views, so these get a table and a board
too.

The token is kept in the device's key store (the Keychain on Apple devices), sent only to Notion,
and never logged. The web app can't import through the API; use an export there.

## What doesn't come across

Both ways report what they couldn't carry over: a formula using a function Drusite lacks, a
relation to a database that wasn't shared, a property type Drusite doesn't have (buttons,
places).

## Markdown

On desktops, **Settings → Import → Import a folder** brings in a folder of Markdown notes, such as
an Obsidian vault, keeping its folders as pages: wikilinks become links, embedded files become
attachments, `tags` become [tags](pages.md#tags), and daily notes become journal entries. The folder
isn't changed. Pipe tables become
tables (and Notion's simple tables, through its API, too). The [Markdown folder](markdown-folder.md)
keeps a folder and a workspace in step both ways.
