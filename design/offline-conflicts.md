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
| The same line filled in: "Energy: 4" and "Energy: 3" | "Energy: 43" |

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
  (`Page::create_same`). Two devices write the same changes, so what's typed merges as in any page,
  and a template is in it once. The first journal is made the same way. What those writers write is pinned by a test: it must never change under the same name.
- **Its entry in the page tree** can't be the same (Loro names tree nodes after the writer), so a page
  can be listed twice for a moment. The first of the two is the page's on every device, and takes over
  what only the other has (`twins`). The other is put aside, not deleted: a device that went away again
  before hearing of it is still writing under it, and what turns up there goes to the page. (Deleting
  it lost those pages; the network simulation found that.) Two devices doing this at once write the
  same.
- **Two templates make two entries.** Which template a day starts from, as it was then, is part of
  its ID. One page with both had every heading twice, and a line of the second in the last block of
  the first. Two entries say so and can be brought together. The server sees page IDs, so the
  template's first block's ID, which it can't see in an encrypted workspace, is hashed in with it.
- **Two answers to one line** become two lines, each as its device had it (`page/apart`). Loro puts
  what both typed at one place one after the other: "Energy: 4" and "Energy: 3" were "Energy: 43",
  which nobody wrote and nothing pointed out. Whole sentences aren't answers: after a finished
  sentence, what was added gets a line without repeating the sentence. Nor is a long line repeated
  (`SHORT`), as finding the difference between two paragraphs is work.
- **Who parts them.** Doing it twice makes a third line, and moving text someone is still adding to
  leaves the rest of it behind. Every device sees the two texts in the same order, so the one that
  wrote the first parts them, right after its own text. The other can't tell whether that one is
  there. It waits a few seconds (`Core::sync_settle`; what it waits for is in the store, so closing
  the app doesn't lose it), and then moves its own text out. At first only the second's device did
  this, at once: with that one closed, the other showed "Energy: 43" until it was opened again. If
  both do it at the same moment, the line left without an answer is dropped, but only if what it had
  is in another line now. A line someone has just emptied, to answer it anew, looks the same, and
  went from under the cursor when anything arrived.
- **The same answer** from both is there once. That waits too, as one may still be being typed, and
  it's the later that goes, whoever does it, so two devices can't each give up theirs for the
  other's. From two of three devices it can be there twice.
- **What a device repeats** of a line ("Energy: ") is marked as a copy in the page's history. Taken
  for someone's typing, it clashed with a third device's answer.
- **Typing in a block that was deleted meanwhile** stays, as Loro has it, but as text at the end of the
  block before ("Top of the listFix the tap"). The device that typed it gives it its block back.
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

## Choosing

Git's way, marks in the text that have to be resolved before anything else works, doesn't suit notes:
most of what's written apart doesn't clash, marks would turn up in search, on published pages and for
agents, and the page would be unusable meanwhile. So the text has both answers, as lines, and the
page remembers beside it which those are (`page/clash`): in a map of its own in the page's document,
so it syncs, also where the server can't read, and an app from before it doesn't see it. The records
point at the text. A line deleted or made the same since is no question any more.

- **Three answers** are one question: records with a line in common belong together.
- **Choosing differently on two devices** deletes both lines, as each removes what the other keeps.
  Every device's choice has an entry of its own beside the records, and one counts for the whole
  question: the one made knowing of the most others, and of two that didn't know of each other, the
  higher peer's. It's the same everywhere, but needn't be the later by the clock. (One value per
  record, the last one winning, wasn't enough: a line with four answers is three records, and each
  device could win some.) A device that chose and finds the answer gone puts it back, so nothing
  waits for one that's closed. When two do that at once, the one's copy goes again, unless someone
  who had it wrote in it. An open review then shows the choice that counts.
- **Who wrote an answer** is worked out from the page's changes (`page/wrote`). The server and the
  sealed entries hold each change to its writer, but the records, and the message of a change that
  wrote an answer again ("moved:"), are text that anyone who can edit the page can write. So those say
  where to look, and a name is shown only if that writer's own typing left a line reading just so, in
  the page as they had it. Asking only whether such a change exists, or whether the line's last letter
  is theirs, isn't enough: a line keeps its writer's letters when someone takes a "not" out of it. For
  an answer from another entry of the day, that entry's changes are looked at, and its writers' names.
- **What a device puts right for a choice** was once taken from the records as well, so they could
  have it delete any line, or write one its person never saw. It acts only for a choice it made
  itself, only on the lines that choice was between, and takes the text from the page's history.
- **Undo** takes back exactly the choice's change (`Page::revert_change`), as an agent's edit is, and
  the question is open again, also for a device that chose meanwhile. If two devices each settle the
  same line apart and both undo it, the lines both wrote again run together, as with any change two
  devices revert. Nothing is lost, and it's rare enough to leave.
- **Two entries for a day** are lined up before they're made one (`page/join`): the same lines first,
  then those that answer the same thing (one not filled in, or the same label), then the rest where
  it was. Added below each other, as at first, a template's headings were there twice.
