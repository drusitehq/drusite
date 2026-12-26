# Meeting notes

A meeting page has three tabs, **Summary**, **Notes** and **Transcript**, and a **Start
transcribing** button beside them. Record the meeting (or upload a recording) and its transcript
goes into the page; press **Summarize** when you want a summary, with **decisions** and **action
items**, written from the transcript and your notes.

## Making one

- Open an event from **Upcoming events** in the sidebar or on [Home](pages.md#home): its meeting
  page is made the first time, with the event's time, its attendees and a link to it (and to its
  video call);
- **Meetings** in the sidebar, then **+** (**New meeting**);
- **Meeting** under **Start something** on Home;
- a page's "…" menu → **Record a meeting**, on a page that isn't a meeting;
- **Meeting notes** in a page's `/` menu, which also links to the meeting from there;
- **Join and transcribe** on a [meeting reminder](notifications.md#meeting-reminders), which opens the
  call and the event's meeting page, and starts transcribing there.

Made from outside a meeting, a new meeting page is made and opened, and recording starts in it.

## Recording

On a meeting page, **Start transcribing** (or the page's "…" → **Start transcribing**) records
into that page; it never makes another. The first time, it reminds you to tell everyone you're
recording. While it records, the end of the tab bar shows a red dot, the time and a level meter,
with **Pause** (then **Resume**) and **Stop**; "…" there throws the recording away. The **Notes**
tab opens so you can type as you go.

**Stop** saves the recording at the end of the **Transcript** tab and transcribes it under it.
Recording again adds another recording, with its own transcript under it (the button says
**Resume transcribing** then).

The sliders beside the button set which model **transcribes**, which **summarizes**, and the
language (kept on this device), and say where the audio goes, by provider. **Upload a
recording…** there transcribes a file into the page instead. On desktops, **Record the
computer's sound** mixes in the other side of a call on headphones (macOS asks for Screen & System
Audio Recording the first time).

| Platform | With the screen locked or the app hidden |
|---|---|
| macOS, Windows, Linux | Keeps recording |
| iPhone and iPad | Keeps recording; a phone call pauses it |
| Android | Keeps recording, with a notification you can stop it from |
| A browser | The tab must stay open; phone browsers stop when you switch apps |

If the app stops while recording, the recording is kept: next time it offers to **Transcribe it**
(into its meeting) or **Delete** it.

Uploads can be `m4a`, `mp3`, `wav`, `flac`, `ogg` or `opus` audio, or `webm`, `mp4` or `mov` video
(only its sound is kept).

## Summarizing

Nothing is summarized by itself. On the **Summary** tab, **Summarize** writes a few paragraphs,
**Decisions**, and **Action items** as to-dos, from the transcript and your notes. The tab bar says
**Summarizing…** as soon as you press it, with **Stop**, or why it couldn't start. Once there's a
summary the button says **Regenerate**, which asks first: a new summary replaces this one, with any
changes you made to it. Your notes and the transcript are never changed.

Models don't always answer in the shape they're asked for. A summary is read from whatever shape
the model wrote it in; an answer that holds none is asked for once more, and if the second holds
none either, the meeting says the summary couldn't be written, rather than putting the model's
raw answer on the page. Summarize again, or choose another model for summaries.

The first summary also names the meeting, unless you renamed the page, and fills in **Attendees**
from the names it heard when the calendar gave none. **Settings → AI → Extra instructions for
summaries** adds your own instructions to every summary in the workspace ("Use British
spelling").

In an [end-to-end encrypted workspace](encryption.md), a transcript or summary your server makes goes
into the page on the device that asked for it, so keep the app on that one open, or open it again.

## The Meetings database

Meetings are rows of a **Meetings** database, made the first time:

- **Date**: when it is, from the calendar or when you started it;
- **Attendees**: people, with their emails. The page shows the first few and **+N**; click for all
  of them, with **Copy all** and a field to add someone;
- **Duration**: how long its recordings are;
- **Status**: Not started, Recording, Transcribing, Transcribed, Summarizing, Done, or Failed;
- **Event** and **Video call**: links to the calendar event and its call.

Meetings databases made before 0.7.4 had all of these as text; they change to these types the
first time a 0.7.4 app opens one, values and all.

## Where it runs

With your server's or your account's models, transcribing and summarizing run on the server, so
you can close the app. With a model kept on the device, they run on the device, which must stay
open. The tab bar shows each step (saving, uploading, transcribing part 3 of 7, summarizing), with
**Stop**; a failed step says why, with **Try again**, and the sliders can choose another model. The
audio is never thrown away by a failure.

Recordings are attachments, so your server's size limit applies: about six hours at the default.
