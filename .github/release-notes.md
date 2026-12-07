## 1.6.4

**Meetings, redone: Start transcribing on every meeting page, and a summary when you ask for
one.** Also: long names in a table no longer run under the Open button, and the apps now tell
you when there's an update.

- **Start transcribing, on the meeting itself.** Every meeting page, including ones made from a
  calendar event, has **Start transcribing** beside its Summary, Notes and Transcript tabs. It
  records into that page: the page's "…" → **Start transcribing** does too, and only a page that
  isn't a meeting makes a new one. While it records, the tab bar shows the time and a level
  meter, with **Pause**, **Resume** and **Stop**. Each recording goes into the Transcript tab with
  its transcript under it; recording again adds another. **Upload a recording…** (the sliders
  beside the button) transcribes a file into the meeting.
- **Summarize is a button.** Nothing is summarized by itself any more: on the Summary tab,
  **Summarize** writes the summary, decisions and action items from the transcript and your
  notes, and **Regenerate** writes it again (it asks first, since it replaces your edits).
- **Attendees are people now,** with their names and emails from the calendar: the first few and
  **+N** on the page, and all of them, with **Copy all**, in a click. **Duration** is a duration,
  **Status** a status (Not started, Recording, Transcribing, Transcribed, Summarizing, Done,
  Failed), and **Event** a link to the calendar event, with the **Video call** beside it.
  Meetings databases made before 1.6.4 change to these types the first time an updated app opens
  one, values and all.
- **Fixed: a long name in a table ran under the row's Open button.** The name now fades out
  before it, as in Notion, and nothing moves when the button shows.
- **Fixed: the apps never said a new version was out.** They checked once a day, only when they
  started, so an app left open never heard of a release. They now check a few seconds after they
  start, every four hours while open, and when you come back to them; an **Update available**
  notice offers **Install and restart** (or **Download** on Android), and the sidebar keeps saying
  so until it's installed. iPhone and iPad update from the App Store or TestFlight, and no longer
  check GitHub at all.

**Upgrading:** update the server first. Apps before 1.6.4 still transcribe and summarize at once
on a 1.6.4 server. Once an updated app has opened a meetings database, apps before 1.6.4 don't
show its Duration, and can't set its Attendees or Status: update every device.

## 1.6.3

**Nothing hides behind Android's navigation bar any more.** On tablets with a taskbar or the
three-button bar, and on phones in landscape, the app now keeps clear of the system's bars.

- **Fixed: the account button was under the navigation bar on Android tablets.** With three-button
  navigation, or a tablet's taskbar showing, the sidebar's last row (who you're signed in as, and
  whether you're synced) was faded out behind the bar or hidden by it. The sidebar now ends above
  the bar, and its colour runs on underneath it.
- **The same for everything else at the screen's edges:** the end of a page, a canvas's toolbar,
  the Ask panel's question box, Updates, dialogs, menus and messages near the bottom. The Ask panel
  beside a page no longer puts its header under the status bar.
- **Phones in landscape** keep the sidebar, the top bar's buttons and a canvas's controls clear of
  the camera cutout on one side and the navigation bar on the other.
- **It follows the device as it changes:** turning it, switching between gesture and three-button
  navigation, a taskbar shown or hidden, the keyboard opening. With the keyboard up, the formatting
  bar sits right on it.

Android's WebView doesn't always tell a page where its bars are, so the app now passes their sizes
in itself. On iPad the sidebar's last row also keeps clear of the home indicator now; iPhone is
unchanged.
