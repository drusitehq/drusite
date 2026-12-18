# The Markdown folder

On desktops, Drusite can keep every page of a workspace as a Markdown file in a folder you pick,
**both ways**: edit a file in any editor (or let a tool or an agent edit it) and the page changes;
edit the page in Drusite and the file changes.

**Settings → Markdown folder → Choose a folder…**. It's set per workspace and per computer: Work
can go to `~/Notes/Work` and Personal to `~/Notes/Personal`, or not at all. Two workspaces can't
share a folder. The web app and phones don't have it.

> The folder holds plain text, outside Drusite's encrypted store. That's its point, but it means
> anything that can read your files can read those notes, encrypted workspace or not.

## How it's laid out

The page tree becomes folders. A page with subpages is a file, `Parent.md`, beside a folder,
`Parent/`, holding them. Names are made safe for every file system.

- **Editing a file** merges the change into its page. Two edits to different parts of a page,
  one in the file and one in the app, both stay.
- **A new `.md` file** becomes a new page.
- **Deleting a file** moves its page to the trash.
- **A [locked](pages.md#locking-a-page) page** takes nothing from its file, as in the app: an
  edited, renamed or moved file stays as it is, Settings → Markdown folder says why, and the change
  comes in once you unlock the page. A deleted file is put back. A new file inside a locked page
  waits the same way, but a locked database still takes new rows.
- Drusite checks the folder when it changes and every half minute in case it missed something.

History shows edits that came from the folder as "via Markdown folder".

Links between pages are relative links to their files. A line linking to a page (**Link to page**)
is an embed of the page's file on a line of its own, as Obsidian embeds a note;
writing one in a file makes that line. A mention (`@Garden`) is a link titled `mention`: it shows
as a plain link in other editors and stays a mention when read back, whatever its text says.

```markdown
![Garden](Projects/Garden.md)

Water the [Garden](Projects/Garden.md "mention") at dusk.
```

A table is a GFM pipe table, its first row the header, and a pipe table written in a file becomes
a table. A table without a header row, with a header column, fitted to the page's width, with
columns you resized or with a caption has a comment before it saying so
(`<!-- table no-header-row header-column fit-width widths=120,0,200 caption=Sales%20by%20month -->`,
the widths in pixels, 0 for a column left as it was); a column's alignment (`:---:`) is dropped. A code block's caption is in its fence's first line, after its
language (` ```rust caption=main.rs `); in both, a space is `%20` (and `%`, `-`, `>` and a
backtick are written the same way). A plain callout is an Obsidian callout, `> [!tip]`, or
`> [!note|🎉]` for an emoji Obsidian has no type for, and a toggle is `> [!toggle]-`. A callout
whose icon is a picture is written with its emoji (💡 if it has none).

A callout of a [kind](pages.md#callouts) is a GitHub alert, `> [!NOTE]` (`> [!TIP|★]` with a
symbol of its own), and a GitHub alert written in a file becomes one. A callout's text, or a
toggle's title, is the rest of its marker's line, or, when the marker is alone on its line as
GitHub writes it, the paragraph after it (a toggle takes that paragraph's first line); the `> `
lines after that, in a quote too, are the blocks inside it. Formulas are `$…$` in a line
and `$$` on lines of their own around a formula block; a `$` in ordinary text is written `\$`.
[Columns](pages.md#columns) are callouts of their own kind, one after another, each holding its
column's blocks:

```markdown
> [!column]
> The left column's text.

> [!column|40]
> The right one's, 40% of the row.
```

Colours and text direction aren't Markdown: a file doesn't have them, and editing it leaves the
page's as they are.

## Databases

A database is a folder of rows:

```text
Tasks.md                       the database: drusite-kind: database, and its schema
Tasks/Water the seedlings.md   a row: its values in frontmatter, its content below
Tasks/Buy compost.md
```

A row's file:

```markdown
---
drusite-id: 01934f6e-…
Status: In progress
Due: 2026-11-28
Priority: High
Tags: web, design
Project: "[[Garden app]]"
Estimate: 10
---
Twice a day while it is warm.
```

Values are written as a person would type them: an option's name, several joined with `, `, a date
as `2026-11-28`, `2026-11-28T14:30` or `2026-12-03 → 2026-12-05`, `true` or `false`, a number, and
`[[Row title]]` for a related row. Editing one sets it in the app; a value that can't be read (an
option the property doesn't have) is left as it was. A new `.md` file in the folder is a new row.
Computed values are written too, so search tools and agents can read them, and are ignored when
read back.

The database's own file carries its schema and views as a `drusite-schema` block, for reading.
Change the schema in the app or through an agent.

## Templates

A page or row marked as a [template](journal.md#templates) has `drusite-template: true` in its
frontmatter. Adding that line to a file marks its page, and taking it out takes the mark off.
