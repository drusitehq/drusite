# Meeting notes

Record a meeting, or upload a recording, and get a page with a **summary**, **decisions**,
**action items** and the **transcript**, plus your own notes.

## Starting one

- **Meetings** in the sidebar, then **New meeting** (on phones, the + by Meetings in the drawer);
- a page's "…" menu → **Record a meeting**;
- **Meeting notes** in a page's `/` menu, which also links to the meeting from there.

The start sheet asks: **Record** or **Upload a file**; which model **transcribes** and which
**summarises** (your defaults first); and the language. One line says where the audio and the
transcript will go, by provider, before anything is recorded.

On desktops, **Also record the computer's sound** mixes in the other side of a call on
headphones (macOS asks for Screen & System Audio Recording the first time).

## While it records

The meeting page opens with a recording bar: the time, a level meter, **Pause** and **Stop**.
Type in the **Notes** tab as you go; the summary uses your notes as a hint and never changes
them.

| Platform | With the screen locked or the app hidden |
|---|---|
| macOS, Windows, Linux | Keeps recording |
| iPhone and iPad | Keeps recording; a phone call pauses it |
| Android | Keeps recording, with a notification you can stop it from |
| A browser | The tab must stay open; phone browsers stop when you switch apps |

If the app stops while recording, the recording is kept: next time it offers to **Transcribe it**
or **Delete** it.

Uploads can be `m4a`, `mp3`, `wav`, `flac` or `ogg` audio, or `mp4` or `mov` video (only its sound
is kept).

## The page

Meetings live in a **Meetings** database, made the first time you record, with Date, Attendees,
Duration and Status. Each meeting page has three tabs:

- **Summary**: a few paragraphs, **Decisions**, and **Action items** as to-dos. **Add to a task
  board…** turns the action items into rows of a database you pick.
- **Notes**: what you typed.
- **Transcript**: the audio player, then the transcript with timestamps; click one to play from
  there. Speakers are labelled when the model gives them.

When it's done, the title becomes a short one the summary suggests, unless you renamed the page.
**Summarise again** (the "…" menu) can use another model; your notes and the transcript are never
replaced. **Settings → AI → Extra instructions for summaries** adds your own instructions to
every summary in the workspace ("Use British spelling").

## Where it runs

With your server's or your account's models, transcription runs on the server, so you can close
the app. With a model kept on the device, it runs on the device, which must stay open. The status
bar shows each step (uploading, transcribing part 3 of 7, writing the summary), and a failed step
can be tried again, or with another model. The audio is never thrown away by a failure.

Recordings are attachments, so your server's size limit applies: about six hours at the default.
