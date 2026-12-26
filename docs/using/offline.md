# Working offline, and on several devices

Every app keeps a full copy of your workspaces, so you can read, write and search without your
server. What you change waits on the device and goes up when the server is back. The top bar says
which it is: **Synced**, or **Offline; changes wait on this device**.

An app tries the server again after a second, then less and less often, up to every five minutes, so
that a server coming back isn't met by every device at once. Opening the app, or coming back to it or
to the browser tab, tries right away.

## When two devices change the same thing

You can write on two devices that haven't heard of each other, or two people can in a shared
workspace. When they connect, both end up with the same notes. Nothing you typed is dropped, and
there are no "conflicted copies" to sort out.

| Changed on both | What you get |
|---|---|
| Different places of one page | Both changes |
| Different places of one line | Both changes, in the line |
| [The same place of one line](#two-answers-to-one-line) | Two lines, each as its device had it |
| The same empty line, begun on both | Two lines, one for each |
| The same words, typed on both | Once |
| A paragraph deleted on one, typed in on the other | What was typed stays, on a line of its own |
| [Today's journal entry](#a-day-of-the-journal) | One entry with both texts |
| Different parts of a page's name | Both changes: "Weekly notes" and "Notes, Tuesday" become "Weekly notes, Tuesday" |
| The same part of a page's name | One of the two names |
| The same property, table cell or mood | One of the two values |
| Options, people, files or links added to one cell or property | All of them |
| [Tags](pages.md#tags) added to one page | All of them; the same one from both is there once |
| A [property's option](pages.md#properties) renamed on one, and chosen on the other | Its new name, chosen |
| A tag renamed on one, and put on a page by its old name on the other | Its new name, on that page too |
| A page moved to two places | One of the two places |
| A page deleted on one, [written in on the other](#deleted-on-one-device-written-in-on-another) | The page, with what was written |

Where one of two stays, it's the same one on every device. The other is in the page's
[version history](pages.md#version-history).

Rows made on two devices while both were offline can have the same
[unique ID](databases.md#properties).

### Two answers to one line

Say a line reads "Energy:", and you type 4 on your laptop and 3 on your phone. Once they've
connected you have two lines, "Energy: 4" and "Energy: 3". The same goes for a word you replaced
with two different ones.

The page then says **A line has more than one version**, at the top. **Review** opens the versions
side by side, with what's different highlighted, who wrote each on which device, and when:

- **Keep this** keeps that one and removes the others.
- **Keep both** leaves them all, as lines of the page like any other.
- **Undo** takes a choice back, as long as the review is open.

The name is that of whoever last typed in the line and left it reading as it does. If something was
taken out of it since, or the line came from another entry of the day that has been deleted for good,
the page can't show whose words it is, and says **Someone**.

A choice counts on all your devices. You don't have to make one: the page works as it is, and the
note goes once you've settled the lines, in the review or by editing the page. If you choose
differently on two devices that haven't heard of each other, one of the two choices counts, the same
one everywhere.

What was added after a finished sentence, or on a line that was empty, isn't a question: each stays
on a line of its own. At the end of a long line, the second text goes on a line of its own without
repeating the first, and in the middle of one both stay, side by side; the review shows the whole
line each way. In code and in a table, the second line stays in the block or the cell.

### A day of the journal

A day has one entry, whichever devices you write on. Write on your laptop in the morning and on your
phone in the evening, both offline: once they've connected, **Today** shows both, each in paragraphs
of its own. The same goes for the journal itself, if you hadn't one yet.

If the entry starts from a [template](journal.md#templates), the template is there once, filled in
with what you wrote on both. If you had changed the template on one device and the other hadn't heard
of it yet, the day has two entries, one from each version, rather than one with both mixed up.

There can also be two because an app from before Drusite 0.12.5 made its own, or because you changed an
entry's **Date** to a day that has one. The entry then says **There's another entry for this day**:

- **Compare** shows the two side by side, line by line, with what only one of them has highlighted.
  **Keep this** keeps one and moves the other to the trash.
- **Bring them together** makes one entry of them. What both have, such as the template's headings,
  is there once, and what only one has goes where it was. Lines they answer differently have both
  versions, for you to [review](#two-answers-to-one-line). The other entry goes to the trash.

### Deleted on one device, written in on another

If you delete a page on one device while you, or someone else, are writing in it on another that
hasn't heard of it, the page comes back with what was written, and the device it was written on says
so. Delete it again if you did mean to. A page made inside one that was deleted comes back at the top
of the sidebar.

This is only for writing that whoever deleted the page can't have known of. A page **deleted forever**
stays deleted.

## If the server is gone for good

Your devices have your notes, and can fill a new server: see
[If your server is lost](sign-in.md#if-your-server-is-lost).
