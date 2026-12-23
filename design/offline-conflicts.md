# What two devices change apart

What happens when the server is away, two devices (or two people) change the same things, and they
connect again. Tried on the version after 0.12.4 with a real server, the apps and browsers;
`crates/drusite-server/tests/conflicts.rs` does it on every build.

## How it was

Text always merged well (Loro). What's around the text didn't:

| Done on both while the server was away | What came of it |
|---|---|
| Today's entry written | Two entries. Today showed the older one on every device, so the other text seemed lost |
| The first journal entry ever | Two journals too |
| "Notes" renamed to "Garden" and "Kitchen" | "GardenKitchen" |
| Deleted on one, written in on the other | In the trash, with the writing, and nobody told |
| A page made inside one deleted on the other | Hidden, and not listed in the trash |
| The same empty line begun | One line of both: "Rain all morning.Dinner with Sam." (once a day is one page) |

## How others do it

Read in their code and docs, December 2026.

- **AFFiNE** (Yjs): `ensureJournalByDate` makes a new page when this device has none for the day, so
  two devices make two. The journal lists them under "Duplicate Entries in Today's Journal", and the
  person takes the mark off one or deletes it. Their texts aren't merged.
- **Flowplan** (Yjs, TipTap): exactly one page for a day. Only the server makes it. Offline, today is
  written in a draft on the device, whose text the server adds to the day later. For a record's field
  changed on both sides, a dialog asks which stays.
- **Obsidian Sync**: merges Markdown files. Its help warns that a note made here within a couple of
  minutes of a remote one of the same name is replaced by it.

Drusite has no server that can read every workspace (some are encrypted), so it can't do as Flowplan
does. It can do better than a list to clean up, because its pages are CRDTs: the two devices only have
to make the *same* page.

## What it does now

- **A day is one page.** Its ID is worked out from the journal and the date, and so is everything a
  new page starts with, written by a writer (Loro peer) worked out from what it writes
  (`Page::create_same`). Two devices write the same changes, so what's typed merges as in any page. A
  template is in it once; two different templates are both in it. The first journal is made the same
  way. What those writers write is pinned by a test: it must never change under the same name.
- **Its entry in the page tree** can't be the same (Loro names tree nodes after the writer), so a page
  can be listed twice for a moment. The first of the two is the page's on every device, and takes over
  what only the other has (`twins`). The other is put aside, not deleted: a device that went away again
  before hearing of it is still writing under it, and what turns up there goes to the page. (Deleting
  it lost those pages; the network simulation found that.) Two devices doing this at once write the
  same.
- **A line begun on both** becomes two. Both devices see the two runs of text; the one that wrote the
  run of the higher peer splits them, so it's done once (`page/apart`).
- **Names**: edits of different parts merge, as before. Of two to the same part, the later stays
  (`names`). A rename by an older app still counts.
- **Writing beats deleting**, unless it's deleted forever: a page comes back if it has writing the
  server got only after the page was deleted, which whoever deleted it can't have known of
  (`Core::keep_written`). The device it was written on says so.
- **Two entries for a day** that are there already, or from an older app, say so and can be brought
  together.
- **Two devices offering the same new page at once**: the server gave the second "not allowed", and
  its writing waited for the next connection. It now opens the page.

Left as it was: one value stays of two for the same property (the other is in the version history),
and rows made apart can share a unique ID, as the docs say.
