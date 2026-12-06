## 1.6.1

**Finish, as Notion has it.** The small things that decide how a page feels, set right across the
editor, the page header and the sidebar.

- **Hints where the text starts.** An empty block's hint sits exactly where typing will start, on
  the caret's line: after a callout's icon, a bullet, a number, a checkbox or a toggle's arrow,
  however deeply nested. As in Notion, an empty heading says **Heading 1** (2, 3), a list item
  **List**, a to-do **To-do**, a toggle **Toggle** and a quote **Empty quote** even without the
  cursor, and an empty line or callout says **Press / to insert blocks** while you're in it. Code
  blocks say nothing. A callout's hint used to sit on its padding, over the icon.
- **Cells selected as cells.** In a table, drag from one cell into another, ⇧-click, or ⇧ and an
  arrow at a cell's edge: the cells between are selected as a rectangle, outlined and tinted.
  Backspace empties them, typing replaces them, formatting applies to all of them, and copying
  copies them as a table. A row's or column's handle selects its row or column.
- **The table's ⋯ menu**, above its corner: switches for **Header row**, **Header column** and
  **Fit to width** (the table across the page, its columns sharing the width), then Duplicate and
  Delete table.
- **The workspace's icon library.** Upload a picture as an icon and see it on light and dark first;
  **Add to workspace icon library** saves it under a name for every page and callout in the
  workspace, on every device (encrypted in an encrypted workspace). Find it by name in any icon
  picker; rename or remove it in **Settings → Icons**. Pages using a removed icon keep it. Agents
  set one with `set_page_icon` and `:name:`.
- **A callout's icon** opens the icon picker when clicked: an emoji, a library icon or a picture.
- **Lined up.** A list's, to-do's and toggle's text starts where text nested under it starts; the
  page's text, its properties and **Add a property** line up with its title; boxes (callouts, code,
  quotes, tables) have their edges on the text's; the sidebar's pages line up with Search, Ask and
  Today.
- **Errors in plain words.** When something fails, Drusite says what happened and what to do, never
  an internal detail: a message from inside the app ("invalid args … UUID parsing failed") now
  reads "Something went wrong. Try again, and if it keeps happening, restart Drusite.", and the
  core's internal errors (the store, an edit that lost its place, a page deleted elsewhere) each
  have a sentence of their own.
- **Fixed**: "Turn into" showed in the formatting toolbar inside table cells, where it does nothing.
- **Fixed**: on the Mac (and in Safari and on Linux), the caret on any line of a block after its
  first (after a line break, or on a wrapped line) was a third taller than the text and reached up
  into the gap above it. It's now the text's height on every line, as on Windows and in Notion.
- **Fixed**: on a journal day not written in yet, Add icon, Add cover and a description failed with
  that internal message. Each now makes the day's entry, as typing or a mood does.

**Upgrading.** Update every device. An earlier version shows a fitted table at its usual width and a
callout's picture as its emoji; nothing is lost. Nothing changes on the server.
