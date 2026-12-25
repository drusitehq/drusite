# Calendars

Connect your calendars to see what's coming up in the sidebar and on Home, under **Upcoming
events**, and to take notes for a meeting with one click.

## Connecting a calendar

**Settings → Calendars**, then one of:

- **Google Calendar** or **Outlook and Microsoft 365**: you sign in at Google or Microsoft in your
  browser, and allow Drusite to read your calendars. The browser may ask you to sign in to Drusite
  first, so that nobody else can connect yours to their account. Your server's admin has to set these up first
  ([Calendars](../self-hosting/calendars.md)); until then, the buttons are greyed out.
- **Nextcloud**: type your Nextcloud's address and sign in there. Nextcloud gives Drusite a password
  of its own, which you can revoke in Nextcloud (Settings → Security).
- **Other CalDAV**: iCloud, Fastmail, or any CalDAV server, with its address, your user name and an
  app password.
- **By address**: a calendar you subscribe to (`webcal://…` or an `.ics` address), such as a school
  term calendar, or Google's and Outlook's secret iCal address.

Each connection lists its calendars; switch off the ones you don't want to see. **Look for new
calendars** picks up ones you've added since, and **Disconnect** removes the connection and what it
signed in with.

Connections belong to your account, so all your devices show the same calendars. Drusite only reads
them, never changes them.

## Upcoming events

The sidebar shows the next three events of the next two weeks, with when they are. **View all**
lists everything in those two weeks, by day, with **Join** beside events that have a video call.
Times are in your device's time zone, or the one chosen in Settings → Language & region
([Time zone](settings.md#time-zone)); an all-day event stays on its date wherever you are.

## Meeting notes from an event

Click an event to open its meeting notes: a page in your Meetings database with the event's title,
its date and time, its attendees, and the event (and its video call link). Click the same event
again later and you're back on the same page. Record or upload the meeting there as any meeting
([Meeting notes](meetings.md)).

## Privacy

Your server fetches your events when your device asks, and passes them on; it keeps none of them.
What it signs in to your calendars with is kept encrypted in your account. Meeting notes are pages
like any other: in an end-to-end encrypted workspace, they're encrypted on your device.
