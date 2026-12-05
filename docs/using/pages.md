# Pages, the outline and version history

## Pages and blocks

A page is a title, optional properties, and blocks: text, three levels of heading, bulleted and
numbered lists, to-dos, toggles, quotes, callouts, code, dividers, files and images, inline
databases and task boards, canvases, filters over a database, meeting notes, and links to other
pages. Type `/` for the block menu. Pages nest: a page can hold pages, as deep as you like (see
[Pages inside pages](#pages-inside-pages)).

Everything is saved as you type, on the device first, and synced when there's a connection. Two
people typing in the same paragraph both keep what they typed.

- **Search**: ⌘K (Ctrl+K). See [Search and Ask](search-and-ask.md).
- **Trash**: a deleted page goes to the workspace's trash, from the account menu at the foot of
  the sidebar, where it can be restored or deleted forever.
- **Files**: drop or paste them onto a page. They're synced through your server, up to its size
  limit (100 MB unless your server says otherwise).

## Typing in Markdown

Type Markdown and it turns into formatting as you go. **Backspace** straight after it changes
it back to what you typed, and none of it happens in a code block or in inline code.

At the start of a line:

| Type | For |
| --- | --- |
| `# `, `## `, `### ` | A heading (`####` and smaller are the smallest heading) |
| `- `, `* ` or `+ ` | A bulleted list |
| `1. ` (any number, or `1)`) | A numbered list |
| `[] ` or `- [ ] ` | A to-do; `- [x] ` for a ticked one |
| `> ` or `" ` | A quote |
| `! ` | A callout |
| `` ``` `` then a space | A code block; `` ```js `` then Enter for one in a language |
| `---` | A divider; `***` or `___` then Enter does the same |

Inside text, when you type the closing mark:

| Type | For |
| --- | --- |
| `*text*` or `_text_` | *Italic* |
| `**text**` or `__text__` | **Bold** |
| `***text***` | Bold italic |
| `` `text` `` | Inline code |
| `~~text~~` | ~~Strikethrough~~ |
| `[text](https://…)` | A link |
| `https://…` then a space | A link to that address |

A `*` or `_` inside a word stays as it is, so `snake_case` and `2*3*4` don't turn italic.

**Closing pairs for you**: as in Obsidian, typing an opening `*`, `_`, `` ` ``, `~`, `=`, `"`,
`(` or `[` adds its closing partner after the cursor: `*` gives `**` with the cursor in the
middle, and `**` gives `****`. Type in between and it's formatted as you go, as Obsidian's live
preview shows it: after `*` it's italic from the first letter, after `**` bold, `***` both,
`` ` `` inline code, `~~` struck through. Type the closing mark at the end to stop (all of it:
`**` after bold), and **Backspace** straight after puts the Markdown back. Typing a whole
`*word*` in one go works the same.

Also:

- typing a closing `)`, `]` or `"` when it's already next steps over it;
- with text selected, typing one of them wraps the text;
- **Backspace** in an empty pair deletes both.

At the start of a line block shortcuts still work: `* ` and `" ` (the space takes the closer
away), `[] ` and `[ ] ` (typing `]` steps over), and `` ```js `` or `***` then Enter.

It doesn't close anything:

- after or before a letter or digit, so `2*3` and `snake_case` stay as typed;
- in a code block or inline code (except that a backtick steps over the one closing inline code);
- when a space follows an opening `*`, `_`, `~`, `=` or `` ` ``, which can't start formatting:
  `a = b` and `2 * 3` stay as typed.

Switch it off in **Settings → Editor → Auto-close Markdown and brackets**, for this device.

**Pasting**: plain text pasted from a text editor, a terminal or a chat is read as Markdown,
headings, lists (nested ones indented), to-dos, quotes, dividers, fenced code and inline
formatting included. Paste with Shift held
(⌘⇧V, Ctrl+Shift+V) to keep the text as it is.

A toggle has no typed shortcut: type `/toggle`, or pick **Toggle** in the `/` menu.

Drusite has no highlight or tables in pages, so `==text==` and `| a | b |` stay as typed. For a
table, use a database (`/` menu → **Database**).

## Pages inside pages

As in Notion, a page made inside another shows in its text, as a line with its icon and title
that opens it, and under it in the sidebar. However it was made: **Page** in the `/` menu (which
puts it where you typed and opens it), **Add a page inside** in the sidebar or the page's "…"
menu, an agent, or another device (those go at the end of the text).

- **Full-page database**: `/` menu → **Full-page database** makes a database inside the page,
  shown as a line with a table icon, the same way. **Database** makes an *inline* one: its views,
  right in the text, with their own toolbar (search, filter, sort, view settings, **Open as full
  page**, **New**). Both are the page's subpages in the sidebar. See [Databases](databases.md).
- **Renaming** a subpage changes its line wherever it shows. **Moving** one to another page (drag
  it in the sidebar) takes its line out of the old page and puts it at the end of the new one;
  moving it among its sibling pages leaves the text as it is.
- **Deleting**: **Backspace** next to a subpage's line selects it; Backspace again (or Delete)
  takes the line out and moves the subpage to the trash, as in Notion. **⌘Z** (Ctrl+Z) puts both
  back. A subpage trashed from the sidebar keeps its line, marked *In the Trash*, until it's
  restored or the line is deleted.
- **Turn into page**: on a line with text, `/` → **Turn into page** makes it a subpage titled
  with that text, holding the blocks nested under the line.
- **Link to page**: `/` → **Link to page** puts a line linking to any page of the workspace
  (search it by name). **Linked view of database** shows the views of a database that lives
  elsewhere, in this page.
- Pages made before this (or by older versions of the apps) get their subpages' lines the first
  time they're opened. Journal entries never get lines: the journal lists them. Nor do the pages
  under the journal's or the meetings' page, a database's rows (its views show them), or a
  canvas's pages.

### Mentions

Type `@` (at the start of a line or after a space) for a list of the workspace's pages and
databases, found by title as you type, and, in a workspace on a server, its members. Pick a page
and it goes in as a **mention**: a chip with the page's icon and title, which keeps up when the
page is renamed and opens the page on a click. `[[` (as in Obsidian) does the same, for pages.

- **People** go in as their name, `@Sam`, linked to them.
- **Dates**: `@today`, `@tomorrow` and `@yesterday` write the day out as the journal titles
  days, linked to that day's journal entry when there is one.

Hovering a mention, a page's line or a link to a page shows a **preview**: where the page is,
its title, description and first lines.

### Backlinks

A page that other pages link to says so under its title: **2 backlinks**. Click it for the list
of those pages, with the line that links. Links, mentions and **Link to page** lines all count; a
subpage's line in its own parent doesn't.

## Icon, cover and description

Hover above a page's title for **Add icon**, **Add cover** and **Add description** (on a phone,
they're always there). The same goes for databases and canvases.

- **Icon**: an emoji (search them by name; your recent ones come first) or a picture of your own.
  It shows before the page's title in the sidebar, the breadcrumb, search, a database's list and
  gallery, and on canvas cards. Click it to change or remove it.
- **Cover**: a banner across the top of the page, one of Drusite's gradients or a picture of your
  own. **Reposition** moves a picture up or down (drag it, or use the arrow keys), and **Change
  cover** replaces or removes it. In a database's gallery, a row's cover is its card's picture.
- **Description**: a line or two under the title.

They sync with the page, and in an end-to-end encrypted workspace they're encrypted with it,
pictures included.

## Templates

The page's "…" menu → **Use as template** marks a page, or a database's row, as a template: new
journal entries can start from it ([The journal](journal.md#templates) has how). A **Template**
badge shows by its title in the top bar while it's one, and **Stop using as template** takes the
mark off. Databases, canvases, the journal and its entries can't be templates. The mark syncs with
the page.

## Links

A click on a link puts the cursor in it, as anywhere else on the page, so you can edit its text.
To follow it:

- **⌘-click** (Ctrl-click on Windows and Linux) opens it: a web link in your browser, a link to
  another page in Drusite. A mention and a subpage's line open on a plain click.
- With the cursor in a link, a small box under the line shows **where it goes** and an **Open**
  button. On a phone or tablet, tap the link, then Open. Hovering a web link shows its address
  too.

Pages can come from imports, shared workspaces and agents, so Drusite opens only web pages
(`http`, `https`) and email addresses (`mailto`), and only when you click. A link to anything
else (`file:`, `javascript:`, another app's scheme), or a web address with a user name in front
of the site, shows its address with a note that Drusite doesn't open it. In the desktop and phone
apps, links open in the system's browser or mail app; in the browser version, in a new tab.

## The outline

A page with three or more headings gets a column of short dashes at its right edge, one per
heading. Hover it, or Tab to it, for the **outline**: click a heading to jump there. On phones
and narrow windows it's in the page's "…" menu as **Outline**. A heading inside a folded toggle,
or in a meeting tab that isn't shown, is listed too; jumping there opens it.

Turn it off in **Settings → Appearance → Show page outline** (per device).

## Version history

The page's "…" menu → **Version history** shows every version of the page, for owners and
editors (viewers don't see it, because it shows text that was deleted).

- **The list**: each version is a run of changes by one person, grouped by 10 minutes unless you
  pick another window (every change, 1 minute, 1 hour, 1 day). Each row says when, who, and how:
  "Sam · MacBook, iPhone", "via Markdown folder", "Research agent for Sam", "Imported from Notion".
- **The selected version** is shown as the page looked then, with its changes marked: new text
  highlighted, deleted text struck through, moved and changed blocks marked in the margin. ⌥↑ and
  ⌥↓ (Alt) step between changes. **Compare with current** compares it with the page as it is now.
- **Restore this version** makes the page what it was then, as one new change by you. Nothing is
  removed from history, so you can restore the restore. It doesn't touch subpages, where the page
  sits, or whether it's published.
- **Name this version** (up to 80 characters) bookmarks one; **Only named versions** shows just
  those. Naming isn't an edit to the page.

History is kept for the life of the page, on the server and on every device that has it, so it
works offline. When a page is deleted forever from the trash, its history goes with it. History
isn't exported.

## Updates and analytics

The **Updates** panel lists who changed what and when, for this page or all pages. **Analytics**
shows a page's views per day and, to owners and editors, who viewed it (people can choose not to
be listed). Owners can turn analytics off; in an encrypted workspace it's off unless they turn it
on.
