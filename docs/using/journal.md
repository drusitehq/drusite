# The journal

The journal is a database with one entry per day.

- **Today** in the sidebar (and **Today's entry** on [Home](pages.md#home)) opens today's entry,
  making it from your [template](#templates) if it isn't there yet.
- **Journals** shows a calendar of your entries, coloured by mood, the entries themselves, and
  your mood over time.
- Each entry has a **Date** and a **Mood**; pick the mood with the picker at the top of the entry.
  Every other column is yours to add, like any database's. Date and Mood can be renamed but not
  deleted, because Today, the mood picker, Journals and agents read them.
- An entry is **named after its day** ("Tuesday, 8 December 2026"), so you can always find a day
  by its name: its title can't be typed over, on its page, in the Journal's table, by an agent
  or from the Markdown folder. Change its **Date** to move it to another day, and its name
  follows. A [template](#templates) in the journal isn't an entry and takes any name. Entries
  renamed before this rule keep their names until their Date changes.

A day has one entry, even when you write in it on two devices while your server is away: both texts
are there once they've connected. (Two entries, if each device had another version of the
template.) An entry whose day has another one says so, and **Bring them
together** makes one of them. See
[When two devices change the same thing](offline.md#when-two-devices-change-the-same-thing).

A workspace has a journal once you first write in it. In a workspace shared with others, a new
journal starts in **Private**, so only you see it; move it like any page if you want to share it.

## Templates

A new entry can start as a copy of a **template**: any page you've marked as one. To mark a page,
open it and choose **Use as template** in its "…" menu; a **Template** badge then shows by its
title in the top bar. **Stop using as template**, in the same menu, takes the mark off.

- A template can be an ordinary page, or a row of any database, so a **Templates** database whose
  rows are your templates works: mark each row you want to use. It can also be a row of the
  journal's own database.
- A database, a canvas, the journal itself and an entry under a journal page can't be templates.
- Then pick one in **Settings → Journal → New entries start from**. It lists only templates, each
  named with the pages it's inside, such as "Templates / Daily". With none marked yet, it says how
  to mark one.

A new entry gets a copy of the template's content, icon, cover and [tags](pages.md#tags), with these filled in:

| In the template | Becomes |
|---|---|
| `{{date}}` | The entry's day, as `2026-11-26` |
| `{{title}}` | Its title, as "Thursday, 26 November 2026" |
| `{{weekday}}` | Its weekday, as "Thursday" |

A template that's a row of the journal's database gives the entry its values too (a Sleep or
Weather column, say), as a database template does in Notion; the entry's Date is always its own
day. A row of any other database gives its content, icon and cover only.

A template in the journal's database isn't an entry, whatever its Date: it's not in Journals, in
the database's own views (its calendar and All entries) or in the sidebar's years, and Today never
opens it. Find it in the sidebar under **Journal**, after the years. Taking the mark off makes it
an entry again.

Taking the mark off the template the journal uses leaves the journal starting from an empty page.
If you picked a template before templates were marked (Drusite 0.5.1 and earlier), Drusite marks
that page once, when it first opens the workspace, so nothing changes. Older apps ignore the
mark: there, a template in the journal's database still shows as an entry on its Date.

## In the sidebar

Under **Journal** in the sidebar, entries are grouped by year, then by month, newest first: "2026",
then "November · 12" with its entries inside, the latest day at the top. Each group shows how many
entries it holds, and years or months without entries aren't shown.

- This year and this month start open; older ones start folded. Open or fold any group and the
  sidebar remembers it on this device, as it does for pages.
- Opening an entry, from Today, Journals, search or a link, opens its year and month in the
  sidebar.
- An entry's group comes from its **Date**: change its Date and it moves to that month (and
  takes that day's name).
- Years and months aren't pages. You can't drop a page onto one, and you can't drag an entry
  to another month or into another entry; change its Date instead.
- Entries without a Date are listed after the years.

## Settings → Journal

These sync, so every device you sign in on has them:

| Setting | |
|---|---|
| **Journal entries go under** | The database (or page) that holds an entry per day |
| **New entries start from** | A [template](#templates) to copy for each new entry, or an empty page |
| **Weeks start on** | For the journal's calendar |
| **Ask your notes reads the journal** | Off by default: Ask leaves journal entries out unless you allow it |

## Privacy

- Ask leaves journal entries out unless you turn on **Ask your notes reads the journal**.
- Agents can read journal entries but can't edit them unless you allowed that when connecting
  them.
- Journal entries are pages like any other: they sync, have version history, and are exported.
