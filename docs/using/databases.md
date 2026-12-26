# Databases

Drusite's databases work as Notion's do: a database is a page, each row is a page of its own, and
**views** (table, board, calendar, list, gallery) show the rows with their own filter, sorts,
grouping and visible properties.

- **Database** in a page's `/` menu makes one *inline*: its views right in the page's text, with
  their own toolbar (search, filter, sort, view settings, **Open as full page**, **New**).
  **Full-page database** makes one inside the page, leaves an `@` mention of it where you typed
  the command, and opens it; it's in the sidebar under the page. **Linked view of database**
  shows a database that lives elsewhere. Every database made in a page is that page's subpage in
  the sidebar (see [Pages inside pages](pages.md#pages-inside-pages)).
- **Database** in the [New page](pages.md#making-a-page) dialog makes an empty one, at the top
  level or inside a page, and opens it.
- **Task board** in the New page dialog or in the `/` menu makes a database from the tasks
  template: Status, Due, Priority and Assignee, with a board to work from.
- Open a row to write in it like any page; its properties sit above its text.

### A row's menu

Hover a row and click its handle (**⋮⋮**, in the margin to its left), or right-click the row or a
card, for its menu, as in Notion: a search field over **Open**, **Edit icon**, **Edit property** (one
of the row's properties, to change in place), **Copy link**, **Duplicate**, **Move…**, **Select**
(not in a calendar) and **Delete**.

Dragging the handle moves the row, in a view without a sort. In a long database **Move…** is
quicker, as in Flowplan: **To the top**, **Up**, **Down** and **To the end** move it at once, and
**Position** (before or after) and **Reference record** (any row the view shows, searchable when
there are many) with **Move here** put it beside that row. The order is the database's own, which
every view without a sort shows; rows a view hides keep their places.

### Several rows at once

In a table, each row has a checkbox beside its handle; a board's or gallery's card has one in its
corner, and a list's row one beside it, shown with the pointer on it. Tick rows to work on them
together, as in Notion: Shift-click ticks every row from the last one ticked, ⌘-click (Ctrl-click)
ticks a card or list row without opening it, and the checkbox above a table's rows ticks them all.
A box drawn from the space between cards or rows ticks those it crosses (hold Shift or ⌘ to add
to what's ticked). Once one is ticked, ↑ and ↓ move to the row before or after, Shift+↑ and
Shift+↓ tick the rows on the way, ⌘A (Ctrl+A) ticks them all and Delete sends them to the trash.

A bar at the bottom says how many are ticked; its **Actions** has **Edit property** (a value set
on all of them, the first row's shown to start from; a checkbox is ticked on all, or cleared where
all have it), **Duplicate**, **Move…** (they go together, in their order) and **Delete** (one
**Undo** brings them all back). After a value is set on them, the bar's **Undo** puts back what
each had. **Done**, Escape or Back (Android's too) lets them go.

On a phone the checkboxes appear once you choose **Select** in a row's menu (press and hold the
row or card; a board's card held and let go without moving, since holding and moving drags it);
then a tap on a row or card ticks it rather than opening it.

## Views

A database's views are tabs above its rows. **Add a view** (+ after the tabs) adds a **Table**,
**Board**, **Calendar**, **List** or **Gallery**. Click the open view's tab for **View settings**:
its name, **Layout**, **Properties** (which show, and in what order; the title always shows),
**Filter**, **Sort** and **Group**, then **Move left**, **Move right**, **Duplicate view** and
**Delete view** (a database keeps at least one). A table also has **Wrap cells**, a calendar
**Show by** (the date it's laid out by), and a gallery **Card cover** and **Card size**. A view's
settings are saved for everyone; the search field isn't.

- **Filter**: each rule is a property, a condition and a value that fit the property's type:
  people from a list with **Me** first, dates from a calendar or as days such as **Today** and
  **One week ago**, a status by its option or its group, and a formula or rollup by what it works
  out. A date can also be **Is between** two days or **Is within** a span (**The past week**,
  **This month**, **The next year**…); a date with an end matches if its range overlaps. The
  second rule chooses **And** or **Or** for all of them. A rule not filled in yet filters nothing.
  Rules show as pills under the toolbar: click one to change it, or **+ Filter** for another.
- **Sort**: **Add a sort**, by any property, **Ascending** or **Descending**; the first sort
  counts most. Text sorts as people read it (`Item 2` before `Item 10`), and empty values go
  last either way. With a sort on, rows can't be dragged into order.
- **Group**: **Group by** a property (a board always groups); dates group by **Day**, **Week**,
  **Month** or **Year**. **Hide empty groups**, or hide any group under **Groups**. The arrow by a
  group's name folds it: a board's column to a narrow strip, a table's section to its heading.
  Folded and hidden groups are saved in the view.

Weeks, in filters and groups, start on the day set in **Settings → Journal → Weeks start on**. On
a [locked](pages.md#locking-a-page) database, View settings don't open, and a filter or sort you
set is only for you, on that screen.

## Properties

Text, number, select, multi-select, status, date, person, files, checkbox, URL, email, phone,
relation, rollup, formula, unique ID, and created and last edited time and person. Properties are
named by ID, never by name, so renaming one keeps every value.

- **People** (Assignee on a task board, say) are picked from the people who can open the
  database, as in Notion: signed in to a server, every member of the workspace when the whole
  workspace has the database, or only the people it's shared with (guests too) when it's private
  or shared with some. Viewers are listed with editors. Click the cell to see them, you first;
  type to filter by name or email. Names can't be typed in: to assign someone new, share the
  database with them first. Someone who loses access stays in the cells they were in until
  removed. Signed out, or in a workspace only on this device, there's no one to ask, so it
  offers you and the people already in the database, and takes an email address typed in.

- **Adding or changing one**: click a column's name, or **Add a property** (+ at the end of a
  table, or under a row's title). Name it, then pick its type from the Type row or the icon beside
  the name: a list grouped into Basic, Advanced and Automatic, which you can type into to filter.
  What the type needs (its options and their colours, a number's format, a relation's database, a
  formula) is set below that; Delete property is at the foot of an existing one's form. Options
  are put in any order by dragging the handle at their left, or with **↑** and **↓** on it, and a
  board's columns follow that order.
- **Editing a value**: click its cell. Text, a number, a link, an email address or a phone number
  is edited over the cell, in a field at least as wide as the cell that grows to show everything
  typed (on a phone, in a sheet from the bottom). **Enter** saves, and so do **Escape**, **Tab**
  and a click elsewhere: nothing typed is lost by leaving it. **⇧Enter** starts a new line in
  text. Options, dates, people, relations and files open their own editor below the cell. A cell
  partly scrolled out of the table comes into view first, so its editor is always by it.
- **Options** (select, multi-select, status) are picked from a list over the cell: what's chosen
  shows at its top, each with × to take it off (Backspace takes off the last), and typing
  filters the list or, with **Enter**, makes a new option. A status's options are listed under
  To-do, In progress and Complete.
- **Dates** are picked on a calendar under the start and end fields: a click sets the day, and
  with **End date** on, the first click sets the start and the second the end.
- **Worked-out values** (formulas, rollups, IDs, created and edited time and person) open over
  their cell when clicked, to be read in full and copied; they can't be typed over.
- **Created by** and **Last edited by** show people by their names as members of the workspace.
  A row an agent added or changed (its values, its title or its page's text) shows the agent
  itself, by the name you gave it and with the agent's icon, so you can see what an agent did.
  Agents are never offered in a Person property.
- **Links**: a URL or email address in a cell opens when you click it (in the system's browser or
  mail app, in the apps); hover the cell for **Edit** to change it. Hovering a value that's text
  (a number, a link, an ID, a date) shows **Copy to clipboard** too. Like every button in the app
  that's only an icon, each says what it does when the pointer rests on it.
- **Files**: **Upload a file** in a files cell's editor keeps the file with the workspace, as a
  page's attachments are; **Paste a link** adds one by its address.
- **Columns**: a table's columns are 200 px (the title's 280 px) until you drag a column's right
  edge to resize it; with the edge focused, **←** and **→** do it too. A long value is cut off at
  the column's edge, with "…"; **Wrap content**, in a column's form (click its name), shows all
  of it on as many lines as it takes. **Wrap cells** in the view's settings wraps every column
  that hasn't its own setting. Widths and wrapping are the view's, so another view of the same
  database keeps its own.
- **Two-way relations** are a pair of properties: one holds the links, the other shows the rows
  that link to it. Setting either side changes the other, so they can never disagree.
- **Dates** can have an end and a time. Turn on **End date** and **Include time** in a date's
  editor: the start and the end each get a day and a time, side by side. A new end is an hour
  after the start; moving the start moves the end with it; an end before the start isn't saved.
  A range shows in full, with the day once when it starts and ends on it:
  `December 9, 2026 10:30 AM → 11:05 AM`. A meeting recorded from a calendar event gets the
  event's start and end this way.
- **Computed values** (formulas, rollups, created and edited time and person, the mirror side of a
  relation) are never stored. They're worked out when a view is shown, so they're the same on
  every device and never stale.
- **Unique IDs** number rows 1, 2, 3…, shown with a prefix if you give one (`TASK-12`). Add an ID
  property, or change one to an ID, and every row already there is numbered in the order the rows
  were made, oldest first; new rows count on from the last. Rows in the trash are numbered too, so
  one brought back keeps its number, and no number is given twice. A row that has a number keeps
  it: a database whose older rows were left empty fills them in the next time it's shown, with
  the numbers after the highest. Each device counts from the rows it has, so two rows made on two
  devices while both were offline can share a number.

## Formulas

Drusite has Notion's formula language (Formulas 2.0): the operators, `if`/`ifs`, `let`/`lets`,
`map`/`filter`/`find`/`some`/`every` with `current` and `index`, and the text, number, date, list
and people functions. Empty values behave as Notion's do (`prop("Number") + 1` is 1 when the number
is unset; `empty(0)` is true), and numbers show to 12 decimal places, as Notion shows them. The
editor refuses what Notion's refuses, with the reason.

A formula can be up to 64 KB long and 200 levels deep, far more than one that's written by hand.
One that would build an enormous text or list, or never end, shows an error in its cells instead,
and the rest of the database shows as usual.

Checked against Notion itself: the results Notion showed for about 120 formulas, on a filled row
and an empty one, are a test. Not supported yet: text colours, links as links, and time zones in
`formatDate`.

## Two devices at once

Every fact in a database is kept on its own, so edits from two devices or two people merge fact
by fact: a rename on one and a new value on another both stay; two people adding a tag each keep
theirs; two changing one view's filter and its sort keep both. Two changing the very same value
keep the later one.

## Version history

A row has the same [version history](pages.md#version-history) as any page. The database itself
has a history of its **structure**: columns added, renamed, retyped or removed, options, views,
rows added and moved to the trash, each listed in words ("Added the column Priority"). Restoring
puts back the columns, options and views; a removed row is in the trash, with its own history.

## In the Markdown folder and for agents

A database is a folder of rows, each a Markdown file with its values in the frontmatter: see
[The Markdown folder](markdown-folder.md#databases). Agents read a database through one of its
views (`query_database`) and add or change rows by property name (`add_row`, `update_row`); see
[Agents and MCP](agents.md).

## How they're stored

For the curious: everything lives in the workspace's document, so a view is computed without
loading any page.

- A database is a page of kind `database`; its rows are its subpages.
- Its **schema** is a set of flat keys in its tree entry: `db:p:<property>:name`, `:kind`, `:pos`
  and `:desc` for each property, `db:o:<property>:<option>` for each option, and
  `db:v:<view>:<field>` for each field of each view. Values are JSON.
- Each **row's values** are keys in the row's tree entry: `v:<property>` for one value, and
  `v:<property>#<item>` for each item of a multi-select, relation, people or files value. Who made
  and last edited a row, and when, are `createdBy`, `created`, `editedBy` and `edited`.

Because nothing is a container of its own, two devices can't each make one and lose the other's.
`crates/drusite-crdt/tests/database.rs` checks this, with a property test of three devices editing
at random. The formula engine is `crates/drusite-formula`; views are computed by
`crates/drusite-db`.
