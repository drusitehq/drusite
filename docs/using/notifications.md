# Notifications and running in the background

Drusite tells you about two things: **meetings** coming up in your connected
[calendars](calendars.md), and **a new device asking for your keys** for
[encrypted workspaces](encryption.md). Settings → Notifications chooses, on each device, whether it
may notify, how early meeting reminders come, and on computers whether Drusite keeps running when
its window is closed.

## Meeting reminders

A few minutes before each timed event (2 by default; at the start, or 1, 5, 10 or 15 minutes
before), Drusite shows the event's title, its time and its call:

- **Join and transcribe**: opens the call (Zoom, Google Meet, Microsoft Teams, Webex or any other
  link in the event), opens the event's [meeting notes](meetings.md), making them the first time,
  and starts transcribing into them.
- From the menu beside it: **Transcribe only**, **Join only**, **Snooze 5 minutes** and
  **Dismiss**. An event without a call link offers Transcribe and Snooze.

On a Mac, Windows or Linux computer the reminder comes as a system notification with these
buttons, and as a panel at the top of the screen, over whatever is open. Android shows three
buttons at most: Join and transcribe, Join only and Snooze; tapping the notification opens the
meeting notes, where Start transcribing is. On a phone or tablet it's
a notification; in the browser, a card at the top of the page. Each event's reminder comes once;
Snooze brings it back five minutes later. On a computer, a reminder left unanswered goes away 10
minutes after the meeting starts. Turn reminders off, or change how early they come, under
Settings → Notifications → Meeting reminders.

## A new device asking for your keys

When a device you signed in on asks for your keys, every device that has them lists the request
until it's approved, rejected, cancelled on the asking device, or runs out (after 30 minutes):

- a popup on any device that's open, saying which device asks, what it runs on and when it asked;
- a row in the sidebar, "A device is asking for your keys", that leads to the list;
- the list itself, in Settings → Security → Devices asking for your keys;
- a system notification when Drusite isn't the app in front. Clicking it opens the request.

**Not now** (or closing the popup) only puts the popup away: the request stays in the list, for
this or any other device to approve or reject. See [Encrypted workspaces](encryption.md#adding-a-device)
for comparing the codes.

## Running in the background (computers)

With **Keep running when the window is closed** on (the default), closing Drusite's window leaves
it in the menu bar (macOS) or the system tray (Windows, Linux), so reminders and requests still
come. Its menu lists the upcoming meetings (each with Join and transcribe, Join only, Transcribe only
and Open meeting notes; Transcribe and Open meeting notes without a call link), devices asking for
your keys, Open Drusite, Notification settings…, and Quit Drusite. Clicking Drusite in
the Dock or starting it again brings the window back.

**Open at login** starts Drusite in the menu bar or tray when you log in, without a window.

On Linux the tray needs a desktop that has one: KDE does, and GNOME does with the AppIndicator
extension. Without one, closing the window quits, and Settings says so.

## What each device can do

Drusite is self-hosted, so it doesn't send your account's activity through Apple's or Google's push
services. What that means on each platform:

| | Meeting reminders | Requests from a new device |
|---|---|---|
| **Mac, Windows, Linux** | Always, while Drusite runs (in the menu bar or tray when its window is closed) | Always, while Drusite runs |
| **iPhone, iPad** | Always: scheduled with iOS ahead of time, so they come with Drusite closed | While Drusite is open. iOS doesn't let an app without a push service look for them in the background |
| **Android** | Always: scheduled with Android ahead of time, so they come with Drusite closed. On time when Drusite may set exact alarms (Settings → Apps → Drusite → Alarms & reminders), otherwise within a few minutes. They're set again after the phone restarts | While Drusite is open or was just used. Android stops apps in the background |
| **Browser** | While a Drusite tab is open | While a Drusite tab is open |

Reminders are scheduled from the events Drusite last fetched (the next two weeks, refreshed every
few minutes while it's open), so an event added on another device reaches a phone the next time
Drusite opens there. The asking device always says to open Drusite on a device that has your keys.

Notifications need the system's permission: Settings → Notifications → Allow notifications asks
for it. If you turned them off in the system's settings, Drusite says so there, and reminders and
requests still show inside the app.
