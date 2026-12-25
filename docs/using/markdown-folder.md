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

Beside your notes are two things of Drusite's own: `.drusite`, which says which workspace the folder
is for, and `.drusite-record`, which remembers what each file said when Drusite last wrote or read
it. Leave them where they are.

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

The database's own file carries its schema and views as a `drusite-schema` block. It's for reading,
and for making the database again [from the folder alone](#if-the-folder-is-all-you-have): editing it
changes nothing in a database you have. Change the schema in the app or through an agent.

## Turning it off, on, or choosing an old folder

Turning the folder off leaves its files. When you turn it on again, or choose a folder Drusite
wrote before, perhaps on another computer, `.drusite-record` tells what changed on which side
meanwhile: a file you edited goes into its page, a page you edited goes into its file, and a page
you deleted stays deleted.

A folder without that record (a fresh clone from Git, or one last used before Drusite 0.12.5) can't
say which side is newer. Its files win: their text goes into the pages, and a page in the trash whose
file is there comes back. What a page said before is in its
[version history](pages.md#version-history).

A folder that holds **another workspace's** pages isn't used unless you say so. **Use it anyway**
copies the pages into this workspace, and the other workspace stops using the folder. To keep two
workspaces apart, choose an empty folder.

## If the folder is all you have

Choose it in an empty workspace and its pages come back, in their places, with their links and
files, and so do databases: their properties with types, options and status groups, their rows,
and their views with the layout, grouping and date they had.

What the files don't hold doesn't come back: version history, colours, and a view's filters, sorts
and hidden columns. A relation between two databases comes back on one side only, and a canvas comes
back as a page of its text. So keep the folder for what it's good at, and rely on
[your devices](sign-in.md#if-your-server-is-lost) and the server's backups for everything.

## Keeping the folder in Git

Make the folder a Git repository and commit whenever you like. `.drusite-record` keeps itself out
of Git, as it's only about this copy.

- **Going back** (`git checkout` of an older commit, or of a branch) changes the files, so it
  changes the pages too: Drusite reads the folder both ways, and a file that isn't in that commit
  moves its page to the trash. To look at an old version without changing your notes, check it out
  somewhere else: `git worktree add ../notes-before <commit>`.
- **A merge Git couldn't finish** leaves conflict markers (`<<<<<<<`) in a file. Drusite leaves that
  page alone and says so in Settings → Markdown folder, until you finish the merge.
- **Links** (symbolic links) in the folder aren't followed: a file or folder that is one is left
  alone, and a page whose file would go through one isn't written, which Settings → Markdown folder
  says. The folder you choose may itself be one.
- One computer writing the folder is enough. Drusite already syncs your devices, so there's no need
  to clone the repository into another computer's Markdown folder, where old files would go over
  newer pages.

## Tags

A page's [tags](pages.md#tags) are in its frontmatter as Obsidian writes them, so both find the same:

```markdown
---
tags:
  - recipes
  - weekend
---
```

Adding or taking out a line does the same to the page, and `tags: [recipes, weekend]` reads too. A row of
a database with a property called Tags, as in the example above, has its page's tags under
`drusite-tags` instead.

## Properties

A page's own [properties](pages.md#properties) are in its frontmatter by name. Text, numbers, true or
false and days are written as they are. The other types are written as you'd type them, with their type
under `drusite-types`:

```yaml
Areas:
  - Kitchen
  - Garden
Source: https://example.com
Status: In progress
When: 2026-12-24T10:30 → 2026-12-26
drusite-types:
  Areas: multi_select
  Source: url
  Status: status
  When: date
```

Changing a value in the file changes it on the page, and an option that isn't there yet is made. A
value that can't be read as its type (a date that isn't one) leaves the page as it was. When a page was
made and edited, and by whom, is written to be read; changing it does nothing. The options' colours and
a status's groups aren't in the file.

## Templates

A page or row marked as a [template](journal.md#templates) has `drusite-template: true` in its
frontmatter. Adding that line to a file marks its page, and taking it out takes the mark off.
