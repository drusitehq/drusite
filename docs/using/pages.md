# Pages, the outline and version history

## Pages and blocks

A page is a title, optional properties, and blocks: text, three levels of heading, bulleted and
numbered lists, to-dos, toggles, quotes, [callouts](#callouts), code, dividers, [tables](#tables),
[formulas](#formulas), [columns](#columns), files and images, inline databases and task boards,
canvases, filters over a database, meeting notes, and links to other pages. Type `/` for the
block menu, and use [a block's handle](#the-block-handle-and-its-menu) to move, colour or turn
it into something else. Pages nest: a page can hold pages, as deep as you like (see
[Pages inside pages](#pages-inside-pages)).

Under the title are the page's [tags](#tags) and its own [properties](#properties), each added
there.

An empty block says what it is, where its text will start, as in Notion: a heading says **Heading
1**, a list item **List**, a to-do **To-do**, a toggle **Toggle** and a quote **Empty quote**. An
empty line or callout says **Press / to insert blocks** while the cursor is in it. A code block
says nothing.

Everything is saved as you type, on the device first, and synced when there's a connection. Two
people typing in the same paragraph both keep what they typed: see
[When two devices change the same thing](offline.md#when-two-devices-change-the-same-thing).

- **Search**: ⌘K (Ctrl+K), with no text selected. See [Search and Ask](search-and-ask.md).
- **Trash**: a deleted page goes to the workspace's trash, from the account menu at the foot of
  the sidebar, where it can be restored or deleted forever.
- **Files**: drop or paste them onto a page. They're synced through your server, up to its size
  limit (100 MB unless your server says otherwise). A picture copied to the clipboard (a
  screenshot, or **Copy image** in a browser) pastes straight onto the page as a picture, named
  for when it was pasted ("Pasted image 2026-12-15 at 15.44.png"); a Mac's clipboard gives it as
  TIFF, or as HEIC when the Mac takes HDR screenshots, and either is kept as PNG. Pictures show
  on the page; a HEIC one (a Mac's screenshots, an iPhone's photos) shows on every device,
  Android and the browser included, while the file itself stays as it came. A 10-bit HEIC (a
  Mac's HDR screenshots) shows on a Mac, an iPhone and in Safari, which read it themselves, but
  not yet on Android or in other browsers.

## Home

Drusite opens on **Home** (a new install opens on its Welcome page instead). It's in the sidebar
under Search and Ask, and the first tab on a phone. Home has:

- a greeting with today's date, and the workspace's name and number of pages;
- **Recently edited**: large cards for the pages you changed last on this device (their text,
  title, icon or a value), newest first, each saying when;
- **Recently viewed**: a smaller row of the pages you opened last on this device, each saying when;
- **Start something**: a page, a database, a task board or a canvas (each opens
  [New page](#making-a-page) on that kind), today's journal entry, or a meeting;
- **Upcoming events**, once a [calendar](calendars.md) is connected, with **View all** by its
  heading for the whole agenda;
- **In this workspace**: the pages at the top of the sidebar.

**Customize** hides a section or moves it up or down; **Reset** puts them back. The choice is
kept on this device.

## Making a page

The **+** beside **Pages** in the sidebar (**Workspace** once there are private pages), or on a
page's row to make one inside it,
**Add a page inside** in a page's "…" menu, the phone's **New page** tab and Home's tiles all open
the **New page** dialog. Give it a name (or leave it Untitled), choose **Page**, **Database**,
**Task board** or **Canvas**, and where it goes: the top level, or inside a page. **Create** (or
Enter) makes it and opens it; Esc makes nothing. Opened from a database's row, it asks only for a
name, since a page there is a row.

## Typing in Markdown

Type Markdown and it turns into formatting, as in Notion and Typora. **Backspace** straight after
it changes it back to what you typed, and none of it happens in a code block or in inline code.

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
| `$$` then a space or Enter | A [formula](#formulas) on a line of its own |

Inside text, formatting happens when you type the **closing** mark. Until then what you type shows
as typed, stars and all, and what you type after it is plain:

| Type | For |
| --- | --- |
| `*text*` or `_text_` | *Italic* |
| `**text**` or `__text__` | **Bold** |
| `***text***` | Bold italic |
| `` `text` `` | Inline code |
| `~~text~~` | ~~Strikethrough~~ |
| `[text](https://…)` | A link |
| `https://…` then a space or Enter | A link to that address |
| `$x^2$` | A [formula](#formulas) in the line (amounts such as `$5 and $10` stay text) |

A mark only opens at the start of a line, or after a space or an opening bracket or quote, and
never right after `/`, `\`, `.`, `:` or `=`. So `snake_case`, `2*3*4`, `a * b`, `/usr/_local_/bin`
and web addresses stay as typed.

**Getting out of formatting**: **→** at the end of a line's bold, italic, underline or
strikethrough steps out of it (the cursor stays; what you type next is plain), and a second → moves
on. At either edge of inline code, → and ← step into or out of it the same way. **Escape** makes
what you type next plain, wherever the cursor is.

**Brackets and quotes close themselves**: typing `(`, `[` or `"` adds its closing partner after
the cursor, typing the closing one when it's already next steps over it, and **Backspace** in an
empty pair deletes both. With text selected, typing one wraps the text. It stays out of the way
after or before a letter or digit (`f(x`), and in code. Switch it off in **Settings → Editor →
Auto-close brackets and quotes**, for this device. Markdown's own marks (`*`, `_`, `` ` ``, `~`)
are never closed for you.

**Pasting**: plain text pasted from a text editor, a terminal or a chat is read as Markdown,
headings, lists (nested ones indented), to-dos, quotes, dividers, fenced code, pipe tables and
inline formatting included. Paste with Shift held
(⌘⇧V, Ctrl+Shift+V) to keep the text as it is.

What you paste goes into the block the cursor is in, as in Notion: pasted into an empty (or any)
bullet, to-do, quote, callout or heading, the first pasted paragraph becomes its text and the
block stays what it was. Lines pasted into a list item carry the list on, an item each. Anything
pasted into a code block is code.

A toggle has no typed shortcut: type `/toggle`, or pick **Toggle** in the `/` menu.

Drusite has no highlight, so `==text==` stays as typed.

## The block handle and its menu

Every block has a handle on its left, as in Notion and Flowplan: hover a block and **⋮⋮** shows
beside it, with **+** before it.

- **Drag ⋮⋮** to move the block, and the blocks nested under it with it. A line across shows
  where it will land: dragging up or down the page's margin, as from the handle, only ever moves
  it between blocks. Drag well into a block's text, on its lower half, to nest it under that
  block. To put the two side by side in [columns](#columns), drop it on another block's **right
  edge**, or on its **first letters** (a little way into its text, past any bullet or checkbox);
  an upright line shows on that side. On the edge of a block in a column it adds a column there.
  Hold ⌥ (Alt) as you drop to copy instead.
- **Click ⋮⋮** for the block menu. **+** adds an empty line below with the `/` menu open (⌥-click:
  above).
- On a phone, **⋮⋮** in the bar above the keyboard opens the menu of the block you're typing in
  (the margin is too narrow for a handle beside each block). On a tablet the handle shows beside
  the block you're typing in: tap into a block first, then tap its handle.
- A locked page has no handles.

The menu has a search field at its top (**Search actions…**, which finds actions in its submenus
too) and what's done to the block, by what it is:

| For | Actions |
| --- | --- |
| Every block | **Turn into** (text, headings, lists, to-do, toggle, quote, callout, code, block equation, page, 2 or 3 columns), **Colour**, **Text direction**, **Indent**, **Outdent**, **Copy**, **Cut**, **Duplicate**, **Move** (up, down, to the top, to the end, below one of the page's headings), **Add block below**, **Add block above**, **Copy link to block**, **Select several**, **Delete** |
| A to-do | **Mark all as open**, **Check all**, **Delete checked items**, for the whole run of to-dos it's in |
| A callout | **Callout type** and **Symbol** (see [Callouts](#callouts)) |
| A block with a link to a page | **Show page link**: in the text (a mention), or as a card (a line of its own, with the page's icon) |
| A formula | **Edit formula** |
| An image or a file | **Add caption** |
| A code block or a table | **Add caption** (or **Edit caption**): a line under it; Enter keeps it, Escape leaves it as it was, and emptying it takes it away |
| Columns (the handle beside the row) | **Equal widths**, **Add a column**, **Unstack columns** |
| Several blocks | **Side by side**: each in a column of its own |

**Colour** gives a block's text one of nine colours (gray, brown, orange, yellow, green, blue,
purple, pink, red) or its background one, or both; **Default** takes it away. Colours follow the
light and dark themes. **Text direction** is **Automatic** (from the text's first letters),
**Left to right** or **Right to left**. Colours and direction sync with the page and show on
[published pages](publishing.md); Markdown has neither, so an export or the Markdown folder leaves
them out (and leaves them alone).

### Selecting several blocks

- **Escape** in a block selects it. **↑** and **↓** select the block above or below, **⇧↑** and
  **⇧↓** add to the selection, **⌘A** selects every block.
- **Click** a handle to select its block; **⇧-click** another handle to select the blocks between.
- **Drag a rectangle** from the page's margin, or from below its text: the blocks it touches are
  selected.
- On a phone or tablet, **Select several** in the block menu: tap blocks to select or unselect
  them, **Actions** opens the menu for all of them, **Done** stops.

With blocks selected: **Delete** or **Backspace** deletes them, **⌘D** duplicates them, **⌘⇧↑**
and **⌘⇧↓** move them, **Tab** and **⇧Tab** indent and outdent them, **⌘C** and **⌘X** copy and
cut them (paste them as blocks, on this page or another), **/** opens the menu for all of them,
**Enter** goes back to typing in the first, and **Escape** or a click in the text stops selecting.
Dragging any of their handles moves all of them.

## Formatting toolbar

Select some text and a toolbar shows above it, as in Notion: **Turn into** (text, headings, lists,
to-do, toggle, quote, callout, code, block equation), **bold**, *italic*, underline,
~~strikethrough~~, `inline code`, **inline formula** and **Link**. What the selection already has shows pressed; formatting text that's only
partly bold makes all of it bold.

- With a mouse or a trackpad it shows once the button is up; with the keyboard (Shift and the
  arrows), once the selection rests. **Alt+F10** moves into it, the arrows move along it, Enter
  presses a button, and Escape goes back to the text with the selection kept.
- On a phone or tablet, the system's own menu (Cut, Copy, Paste) sits on the selection, so nothing
  floats there: the bar above the keyboard shows the same tools while text is selected.

## Code blocks

A code block is highlighted in its language. A new one detects it (**Auto**): a shell command
such as `sudo lvextend …` is Shell, and a short or unclear snippet stays plain text rather than
getting a wrong guess. Hover the block, or put the cursor in it, for its toolbar at the top
right:

- **The language** (it says *Auto · Shell* while it's detected): pick one from the list, search
  it by name, or go back to **Auto-detect**. `` ```python `` at the start of a line sets it too,
  and fences' other names work (`sh`, `yml`, `ts`).
- **Copy** copies the code.
- **Wrap lines** wraps long lines rather than scrolling them sideways. It stays with the block and
  syncs, but it isn't Markdown, so an export or the Markdown folder leaves it out.
- **⋯**: **Turn into** another kind of block (the text is kept), **Duplicate**, **Delete**.

Each button has a hint when you rest the pointer on it. In the language list and the **⋯** menu,
the row under the pointer is highlighted, and the arrow keys move the same highlight: Enter picks
it.

**Alt+F10** in a code block moves to its toolbar, the arrows move along it, and Escape goes back
to the code. Enter in a code block is a new line; **⌘Enter** (Ctrl+Enter) leaves it for a new
line below. **Tab** and **⇧Tab** indent and dedent the code itself: the line the cursor is on, or
every selected line, by two spaces. Published pages show code unhighlighted for now.

**In a list.** A code block nests in a list item like any other block, lined up with the item's
text. Make it in the item below (`` ``` `` or **Code** in the `/` menu), then press **Tab** while
it's still empty to nest it; **⇧Tab** in a block with no indented line takes it back out. A
numbered list numbers its items 1, 2, 3, a list nested in it a, b, c, and one nested deeper i,
ii, iii, as in Notion.

## Tables

A table is rows of cells holding text, as Notion's simple table: type `/table`, or paste one. It
isn't a database: no properties or views (for those, `/` menu → **Database**). Cells take bold,
italic, inline code, links and `@` mentions, and Markdown typed in them turns into formatting as
anywhere.

- **Moving around**: **Tab** goes to the next cell and **⇧Tab** to the one before; **Tab** in the
  last cell adds a row. **Enter** goes down a row (on the last row, out of the table), **⇧Enter**
  starts a new line in the cell, and **⌘Enter** leaves the table for the line after it. The arrows
  cross from cell to cell at their edges. **⌘A** selects the cell's text (again, the whole page's).
  **Backspace** never merges two cells, and deleting a selection across cells empties them.
- **Selecting cells**: drag from one cell into another, **⇧**-click a cell, or press **⇧** and an
  arrow at the edge of a cell's text, and the cells between are selected as cells: a rectangle,
  outlined and tinted, as in Notion. The arrows move it, **⇧** and an arrow grow it, **⌘A** takes
  the whole table, and **Enter** or **Escape** goes back to typing in the cell it reached.
  **Backspace** empties the cells, typing replaces them with what you type, bold and the other
  formatting apply to all of them, and copying copies them as a table: pasted into a cell they
  fill the cells from there, pasted elsewhere they make a new table. A row's or column's handle
  selects its row or column.
- **Rows and columns**: hover a cell for a handle on its row (left of the table) and on its column
  (above it). Each opens a menu: insert above or below (left or right), move, duplicate, clear,
  delete, and **Header row** or **Header column**, which shows the first row or column as
  headings. The bars below and to the right of the table add a row or a column. On a phone or
  tablet the handles and bars show around the cell the cursor is in. **Alt+F10** in a cell moves to
  its row's handle, → to its column's, → again to the table's, and Escape back to the text.
- **The table's ⋯ handle**, above its top left corner, opens the table's menu: switches for
  **Header row**, **Header column** (the whole first column tinted, the corner too) and **Fit to
  width**, which stretches the table across the page with its columns sharing the width, then
  **Duplicate** and **Delete table**.
- **Pasting**: a Markdown pipe table (from Obsidian, a README, a chat) or a table from a web page
  or a spreadsheet becomes a table, its formatting kept. Pasted into a cell, its cells fill the
  table from there, which grows to hold them, as in a spreadsheet.
- **A table kept as code**: a code block holding a pipe table (as older versions imported one)
  has **Turn into table** in its **⋯** menu, and in its toolbar when its language is `table`.
- **Column widths**: drag a column's right edge to resize it. The others keep the widths they had,
  and text wraps inside the column. Widths go wherever the table does (other devices, the
  Markdown folder, a published page); with **Fit to width** on, they share out the page's width.
- **Narrow screens**: columns keep their width (at least 120 px) and the table scrolls sideways,
  fitted to the width or not.

Search, Ask, agents, export, the Markdown folder and published pages read a table's cells too;
Markdown writes it as a GFM pipe table.

## Keyboard shortcuts

⌘ is Ctrl on Windows and Linux.

| Keys | Does |
| --- | --- |
| ⌘B, ⌘I, ⌘U | Bold, italic, underline |
| ⌘⇧X | Strikethrough |
| ⌘E | Inline code |
| ⌘K | With text selected or the cursor in a link: add or edit a link. Elsewhere: search |
| ⌘⌥0, ⌘⌥1, ⌘⌥2, ⌘⌥3 | Text, heading 1, 2, 3 |
| ⌘⇧8, ⌘⇧7, ⌘⇧9 | Bulleted list, numbered list, to-do |
| ⌘⇧E | An inline formula (the selected text is its LaTeX) |
| ⌘D | Duplicate the block (or the blocks selected) |
| ⌘⇧↑, ⌘⇧↓ | Move the block (or the blocks selected) up or down |
| ⌘⇧L | Copy a link to the block |
| ⌘Enter | Tick or untick a to-do; leave a code block or a table |
| Tab, ⇧Tab | Indent, outdent (in a code block: the code's lines; in a table: the next or previous cell) |
| → at the end of formatting | Step out of it |
| Escape | Type plain from here; close a menu or the link box; select the block (pressed again) |
| Alt+F10 | Into the formatting toolbar, a code block's toolbar, or a table row's handle |
| ⌘Z, ⌘⇧Z | Undo, redo (in the Mac app, **Edit → Undo** and **Redo** in the menu bar too) |
| ⌘J | Ask |
| ⌘\ | Show or hide the sidebar |
| ⌘, | Settings |

## Pages inside pages

A page can hold pages, as deep as you like. A page made inside another is in the sidebar under
it, however it was made: **Page** in the `/` menu, **Add a page inside** in the sidebar or the
page's "…" menu, an agent, or another device. **Page** in the `/` menu leaves an `@` mention of
the new page where you typed it, and opens the page. Made any other way, a page adds nothing to
its parent's text: use `@` to mention it where you want a link, or **Link to page** for a line of
its own. Deleting a mention or a line leaves the page.

- **Full-page database**: `/` menu → **Full-page database** makes a database inside the page,
  leaves a mention of it and opens it, the same way. **Database** makes an *inline* one: its
  views, right in the text, with their own toolbar (search, filter, sort, view settings, **Open
  as full page**, **New**). Both are the page's subpages in the sidebar. See [Databases](databases.md).
- **Link to page**: `/` → **Link to page** puts a line linking to any page of the workspace (search
  it by name): its icon and title, kept up as the page is renamed, opening it on a click.
  **Linked view of database** shows the views of a database that lives elsewhere, in this page.
- **Deleting a line** deletes only the link: the page stays where it is. **Backspace** next to a
  line highlights it; Backspace again (or Delete) takes it out, and **⌘Z** (Ctrl+Z) puts it back. A
  line to a page in the trash says *In the Trash*.
- **Inline databases and canvases** are different: their block is where they are, so deleting the
  block moves them to the trash, and ⌘Z brings them back.
- **Turn into page**: on a line with text, `/` → **Turn into page** makes it a subpage titled with
  that text, holding the blocks nested under the line. A mention of the new page stays where the
  line was.
- **Moving** a page (drag it in the sidebar) leaves lines linking to it where they are; they still
  open it.
- Versions 0.5.0 to 0.5.2 added a line to a page for each subpage. Those lines stay, as ordinary
  links you can delete. A device still on one of those versions keeps adding them when it opens a
  page, until it's updated.

### Mentions

Type `@` (at the start of a line or after a space) for a list of the workspace's pages and
databases, found by title as you type, and, in a workspace on a server, its members. Pick a page
and it goes in as a **mention**: a chip with the page's icon and title, which keeps up when the
page is renamed and opens the page on a click. `[[` (as in Obsidian) does the same, for pages.

- **People** go in as their name, `@Sam`, linked to them.
- **Dates**: `@today`, `@tomorrow` and `@yesterday` write the day out as the journal titles
  days, linked to that day's journal entry when there is one.

Hovering a mention, a line linking to a page or a link to a page shows a **preview**: where the
page is, its title, description and first lines. A link to one block shows the page's title and
its lines from that block on, or the page's first lines and *This block no longer exists* when the
block was deleted. A link, a mention or a line to a page in the trash, or deleted for good, doesn't
open it: a click says *This page is in the Trash* or *This page was deleted*.

### Backlinks

A page that other pages link to says so under its title: **2 backlinks**. Click it for the list
of those pages, with the line that links. Links, mentions and **Link to page** lines all count; a
line to a subpage in its own parent doesn't.

### Expand in sidebar

Opening a page that's inside others (from a mention, search or a link) unfolds the sidebar down to
it, so you can see where it is. For a page with many pages inside (the journal, a big project),
the page's "…" menu, or its row's "…" in the sidebar, → **Expand in sidebar** (there once the
page has pages inside) turns that off: the page stays folded when you open something inside it,
and its row is the one lit. The choice holds for every page inside it, those you make later
included; a page inside can then choose otherwise for itself and what's inside it, and choosing
again on the outer page makes it hold for all of them once more. It's on unless you turn it off,
and it syncs with the page. Folding and unfolding a row by hand is unchanged.

## Properties

**Property**, under a page's title, adds a property to it: a name, a type and a value. The types are
a [database's](databases.md#properties), all but those that need one (relation, rollup, formula and
ID):

- **Text, number, checkbox, date** (with a time or an end, if you like), **URL, email, phone**
- **Select, multi-select, status**: chosen from options
- **Person** and **Files & media**
- **Created time**, **Created by**, **Last edited time** and **Last edited by**, which Drusite fills
  in. Drusite didn't note who made a page before it had these types: on those, Created by is empty.
  It's also empty on pages made while signed out. Edits are noted from when a page has a property
  that shows them

Click a value to change it (Enter, or a click away, saves it): it opens the same editor as a
database's cell. A link opens instead, and **Edit** beside it changes it. Click a property's name to
rename it, change its type or edit its options, and × to take it off the page. When there are more
options, files or people than fit, the rest are behind **+N**.

**A property's options are the same on every page that has it.** Give a second page a "Status" and
it has the first one's options; rename one, recolour it or take it off, and it changes on every page
you can edit. As you name a new property, the ones on other pages that match are listed: pick one to
get its type and options with it. Upper and lower case don't matter.

An option used only on a [private page](workspaces.md#private-pages-and-sharing-a-page) stays there. You're offered it on your other pages;
nobody else sees it unless you choose it on a page they can see. Someone you share a single page with
sees the options chosen on it, and not the others.

## Tags

A tag is a word put on pages to find them together, wherever they are in the tree: *recipes*,
*homelab*, *waiting*. Any page can have them, as many as you like: a database and its rows, a canvas
and a journal entry too.

- **Tag** under a page's title lists the tags there are. Type to find one, or a new name to make it;
  **Enter** adds it, and the list stays open for the next. The × on a tag takes it off. A page with
  many tags shows a line of them, then how many more (**+12**), which lists them all. On a canvas,
  it's **Add tag** above the title.
- **Tags** in the sidebar, there once any page has one, shows the tags most pages have, with how
  many, and **+N** for the rest. Choose one for its pages, the newest first, and narrow them with
  **Narrow by**: the other tags those pages have, as many as you like. A tag under a page's title
  opens the same.
- **In search**, type `#` and a few letters, or pick one of the tags shown before you type: see
  [Search](search-and-ask.md#search).
- **Rename, colour, merge**: with one tag chosen, its **…** has its name, ten colours, and **Remove
  from every page**. Renaming a tag to another's name makes the two one. The pages stay whatever
  happens to their tags. It changes the pages you can edit.

A tag is its name, whatever its case: *Recipes* and *recipes* are one. There's no list to keep: a
tag is made when it's first put on a page, and is gone when no page has it. Its colour comes from its
name until you choose one. Names have up to 60 characters, and no commas.

Tags on a private page are seen only by whoever can see the page, and so are their names. A
published page doesn't show its tags. A page's tags are in its version history, and a journal
entry starts with its [template's](journal.md#templates).

## Icon, cover and description

Hover above a page's title for **Add icon**, **Add cover** and **Add description** (on a phone,
they're always there). The same goes for databases and canvases.

- **Icon**: an emoji (search them by name; your recent ones come first), an icon of the
  [workspace's library](#the-workspaces-icon-library), or a picture of your own. It shows before
  the page's title in the sidebar, the breadcrumb, search, a database's list and gallery, and on
  canvas cards. Click it to change or remove it.
- **Cover**: a banner across the top of the page, one of Drusite's gradients or a picture of your
  own. **Reposition** moves a picture up or down (drag it, or use the arrow keys), and **Change
  cover** replaces or removes it. In a database's gallery, a row's cover is its card's picture.
- **Description**: a line or two under the title.

They sync with the page, and in an end-to-end encrypted workspace they're encrypted with it,
pictures included.

### The workspace's icon library

A picture you upload as an icon can be saved for everyone in the workspace, as Notion's workspace
emoji are. In the icon picker's **Upload** tab, choose a picture: it's shown on a light and a dark
background, with **Add to workspace icon library** ticked and a name made from the file's (letters,
digits, `_` and `-`). **Save** uses it and keeps it in the library; untick the box to use it on
this page only.

The library's icons are in every icon picker of the workspace, a page's or a
[callout's](#callouts), under **Workspace** in the **Emoji** tab, and searching finds them by name
(`:name:` or just the name). They sync to every device, and in an end-to-end encrypted workspace
they're encrypted as the pages' pictures are. **Settings → Icons** (or **Manage** in the picker)
lists them: **Upload…** adds one, **Rename** renames one, and **Remove** takes one out of the
library. A page or callout that uses a removed icon keeps showing it.

## Callouts

A callout is a note set apart, with an icon before it: type `! ` at the start of a line, or `/`
menu → **Callout**. Click its icon to change it: an emoji, an icon of the workspace's library, or a
picture of your own, from the same picker a page's icon has. Blocks nested under a callout (press
Tab on the line after it) are inside its box, their text lined up with the callout's, and a list
in it counts from 1. Blocks nested under a quote are inside its bar the same way. A callout of a
kind whose own text is empty goes straight from its title to the blocks in it; press ↑ from the
first of them to write on its empty line.

A callout can also be one of the five kinds GitHub and Obsidian know: **Note** (blue), **Tip**
(green), **Important** (purple), **Warning** (yellow) and **Caution** (red). Each is coloured as
its kind, titled with its name, and has its kind's symbol. Make one with `/note`, `/tip`,
`/important`, `/warning` or `/caution`, or change a callout's kind in its block menu:

- **Callout type**: **Plain** (the emoji callout above) or one of the five kinds.
- **Symbol** → **Choose emoji or character…**: any emoji, a character such as ★ or →, or an icon
  of your own, in place of the kind's symbol. **Remove symbol** brings the kind's back.
- **Colour**: a background or text colour of its own, whatever its kind.

In Markdown a callout of a kind is written as GitHub writes alerts, `> [!NOTE]`, and an Obsidian
callout (`> [!tip]`) reads as a plain callout with that type's icon, as before.

## Formulas

Formulas are LaTeX, typeset as you'd expect (with KaTeX), in a line or on a line of their own:

- **In a line**: type `$x^2$` (the closing `$` makes it), select text and press ⌘⇧E or the
  toolbar's √x, or `/` → **Inline formula**.
- **On a line of its own**: `$$` and a space or Enter on an empty line, `/` → **Block
  equation**, or **Turn into** → **Block equation** (the block's text becomes the LaTeX).

Click a formula (or select it and press Enter) to edit it. The editor has building blocks to
insert (fraction, roots, powers and subscripts, a dot and a cross product, a vector and its arrow,
±, π, ≠, ≤, ≥, brackets and a sum: the selected LaTeX goes inside them), the LaTeX, and the
formula as it will look, drawn as you type. **⌘Enter** saves (in a line, Enter does too, and
⇧Enter starts a new line), **Escape** or **Cancel** leaves it as it was, and **Delete formula**
(or saving it empty) takes it away. A formula that isn't valid LaTeX shows its LaTeX underlined in
red, with what's wrong when you hover it.

Formulas are text to search, Ask and agents. Markdown writes them as `$…$` and `$$…$$`, as
Obsidian, GitHub and most editors do. A [published page](publishing.md) typesets formulas as
MathML, which browsers draw with no script; one its converter can't read shows as its LaTeX.

## Columns

Blocks can sit side by side, in two to five columns:

- `/` → **2 columns** or **3 columns** (or **Turn into** → 2 or 3 columns, which puts the block in
  the first);
- drag a block's handle onto another block's right edge, or its first letters;
- select several blocks and choose **Side by side**.

Each column is a column of blocks of every kind (but not of columns). **Drag the gap** between two
columns to make one wider (each keeps at least a seventh of the row); **double-click** it, or
**Equal widths** in the row's menu, to make them all as wide. **Backspace** at the start of an
empty column's only line takes the column away, and so does moving or deleting the last block in
a column; a row left with one column becomes ordinary blocks again, as does **Unstack columns**. On a phone, and in a narrow window, columns show one
under another.

Markdown has no columns, so each column is written as a callout of its own kind,
`> [!column]` (`> [!column|40]` for one given 40% of the row), holding its blocks; the Markdown
folder reads them back as columns. An app from before columns shows a column's blocks one under
another.

## Locking a page

The page's "…" menu → **Lock page** (**Lock database**, **Lock canvas**) guards it against
changes made by accident, as in Notion. A locked page reads as it is: its text, title, tags,
properties, icon, cover and description can't be changed (toggles still fold), and a **Locked**
button shows by its title in the top bar. That button, or the menu's switch, unlocks it.

- **A locked database** keeps its properties and views as they are: no new view, no view
  settings changes, and its columns don't open their property's form or resize. Rows still come
  and change, as in Notion; each row has its own **Lock page**. You can still search, filter and
  sort it, but only for yourself on that screen ("Only for you"): nothing is saved into the view,
  and **Reset**, another view or leaving the database brings back the view's own.
- **A locked canvas** can be looked around but not drawn on.
- It's a guard, not a permission: anyone who can edit the page can unlock it. The lock syncs with
  the page, and [agents](agents.md) and the [Markdown folder](markdown-folder.md) leave a locked
  page alone. Restoring an old version doesn't lock or unlock a page.

## Templates

The page's "…" menu → **Use as template** marks a page, or a database's row, as a template: new
journal entries can start from it ([The journal](journal.md#templates) has how). A **Template**
badge shows by its title in the top bar while it's one, and **Stop using as template** takes the
mark off. Databases, canvases, the journal and its entries can't be templates. The mark syncs with
the page.

## Links

**Making a link**:

- Select text and press **⌘K** (Ctrl+K), or **Link** in the formatting toolbar: type or paste
  the address (`example.com` gets `https://`), or a page's name to link to that page, and press
  Enter. The box has the link's text too, to change it.
- Paste an address over selected text: the text becomes a link to it.
- Type `[text](https://…)`, or an address followed by a space or Enter.

**Links to blocks**: **Copy link to block** in a block's menu (or ⌘⇧L in it) copies a link to that
one block, `drusite:page/<page>#<block>`. Pasted on its own into a page, it becomes a link reading
"Page › the block's first words"; pasted over selected text, it links the text. Following it
opens the page, scrolls to the block and briefly highlights it; a block that's gone opens the page
and says so. Only that link scrolls to the block: opening the page, or any other, later starts at
its top. The link survives the block being edited, moved or turned into another kind.

**Following one**: a click opens a link, as in Notion: a web link in your browser, a link to
another page in Drusite. **⌘-click** (Ctrl-click) does too. Hovering a link first shows a small
box under it with the **address**, **Copy**, **Edit** and **Remove**:

- **Edit** changes the address and the text in place (⌘K with the cursor in the link does too).
- **Remove** takes the link off and keeps the text.
- With the cursor in a link (the arrow keys), the same box shows; Escape closes it.
- On a phone or tablet, a tap puts the cursor in the link, so you can edit its text, and shows the
  box: tap the address to open it.

Pages can come from imports, shared workspaces and agents, so Drusite opens only web pages
(`http`, `https`) and email addresses (`mailto`), and only when you click. A link to anything
else (`file:`, `javascript:`, another app's scheme), or a web address with a user name in front
of the site, shows its address with a note that Drusite doesn't open it, and the link box won't
make one. In the desktop and phone apps, links open in the system's browser or mail app; in the
browser version, in a new tab.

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
  The newest come first, and **Show more** lists earlier ones.
- **The selected version** is shown as the page looked then, with its changes marked: new text
  highlighted, deleted text struck through, moved and changed blocks marked in the margin. ⌥↑ and
  ⌥↓ (Alt) step between changes. **Compare with current** compares it with the page as it is now.
- **Restore this version** makes the page what it was then, as one new change by you. Nothing is
  removed from history, so you can restore the restore. It doesn't touch subpages, where the page
  sits, or whether it's published.
- **Name this version** (up to 80 characters) bookmarks one; **Only named** shows just
  those, however old. Naming isn't an edit to the page.

History is kept for the life of the page, on the server and on every device that has it, so it
works offline. When a page is deleted forever from the trash, its history goes with it. History
isn't exported.

## Updates and analytics

The **Updates** panel lists who changed what and when, for this page or all pages. **Analytics**
shows a page's views per day and, to owners and editors, who viewed it (people can choose not to
be listed). Owners can turn analytics off; in an encrypted workspace it's off unless they turn it
on.
