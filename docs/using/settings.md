# Settings: device, account and server

Settings belong to one of four places, and that decides who changes them and where they apply.

| Scope | Applies to | Who changes it |
|---|---|---|
| **This device** | This app on this computer or phone, or this browser | You, on that device |
| **Your account** | You, on every device and the web app | You |
| **The workspace** | Everyone in it | Its owners |
| **The server** | Everyone on it | Whoever runs it, in its config file |

## Where each setting lives

| Setting | Scope | Where |
|---|---|---|
| Theme, page outline on or off | This device | Settings → Appearance |
| [Language](#language): the device's, or one you choose | This device | Settings → Language & region |
| [Time zone](#time-zone): the device's, or one you choose | This device | Settings → Language & region |
| Auto-close brackets and quotes | This device | Settings → Editor |
| The Markdown folder | This device, per workspace | Settings → Markdown folder |
| Agents on this computer (local MCP) | This device | Settings → Agents |
| AI providers kept on this device, and their keys | This device | Settings → AI |
| Check for updates automatically, get pre-releases | This device | Settings → About |
| [Notifications](notifications.md), meeting reminders, running in the background, opening at login | This device | Settings → Notifications |
| Your server, signing out, deleting your account | Your account | Settings → Account & sync |
| [Fonts](fonts.md) for the interface, pages and code, and fonts you install | Your account | Settings → Appearance |
| Your keys, recovery key and devices for encrypted workspaces | Your account | Settings → Security |
| AI providers you add to your account, and which model each feature starts with | Your account | Settings → AI |
| Agents connected through your server (tokens, and what each may do) | Your account | Settings → Agents |
| [Calendars](calendars.md) you connect | Your account | Settings → Calendars |
| Journal: where entries go, the template, the week's first day, whether Ask reads it | The workspace's journal, synced | Settings → Journal |
| Name and icon | The workspace | Settings → General |
| The [icon library](pages.md#the-workspaces-icon-library): icons for every page and callout | The workspace | Settings → Icons |
| End-to-end encryption, on or off | The workspace | Settings → General |
| Letting the server's AI read pages when asked (encrypted workspaces) | The workspace | Settings → AI |
| Analytics | The workspace | Settings → AI |
| Extra instructions for [meeting](meetings.md) summaries | The workspace | Settings → AI |
| Invite link, whether editors can invite, whether pages can be shared with guests | The workspace | Settings → Members |
| [Groups](workspaces.md#roles-from-groups) at the sign-in provider that give roles | The workspace | Settings → Members → Groups |
| Which groups each owner may use, and each account's groups (the server's admins) | The server | [Settings → Groups](../self-hosting/groups.md) |
| A provider's SCIM tokens (the server's admins) | The server | [Settings → Groups → Provisioning (SCIM)](../self-hosting/scim.md) |
| [Groups of this workspace](workspaces.md#sharing-a-page-with-a-group), to share pages with | The workspace | Settings → Members → Groups of this workspace |
| AI providers offered to everyone, sign-in methods, who can make accounts, encryption features | The server | [Its config](../reference/config.md) |

Your AI providers are never shared with the other people in a workspace, and their keys never
leave your account (or, for a device's providers, the device).

## Language

Drusite speaks English, India's languages (हिन्दी Hindi, বাংলা Bengali, मराठी Marathi, తెలుగు
Telugu, தமிழ் Tamil, ગુજરાતી Gujarati, ಕನ್ನಡ Kannada, മലയാളം Malayalam, ਪੰਜਾਬੀ Punjabi and ଓଡ଼ିଆ
Odia), Español, Français, Deutsch, Português do Brasil, 日本語, 한국어 and 简体中文. It starts in
your device's language when it has it, and English otherwise: a device in Portugal's Portuguese
gets Brazil's, and one in Traditional Chinese gets English. Dates and numbers follow your device's
region, so British English writes 8 December and American English December 8. To choose another, pick it under **Language** in
Settings → Language & region; Drusite opens again in it. The choice is this device's: a phone and
a laptop can differ.

The language covers Drusite's menus, buttons, settings and messages, and how dates and numbers
are written. What you write is yours and stays as you wrote it, and so do a journal entry's name
("Tuesday, 8 December 2026"), the names Drusite gives the databases it makes, and messages that
come from your server.

## Time zone

Drusite tells time in your device's time zone, and follows it when you travel. To keep one zone
wherever the device is, turn off **Set time zone automatically** in Settings → Language & region
and pick a zone: search by city, region or offset ("Kolkata", "new york", "GMT+5:30").

The zone moves everything that happened at a moment: calendar events and meeting reminders,
version history and Updates, the trash's dates, Ask's chat times, and which day **Today** opens.
Formulas and "today" in database filters use it too. Dates with no time, such as a database
date or a journal day, are what they say in any zone, and so is a time typed into a date
property: it's kept as typed.

It's a choice for this device only. Agents and the Markdown folder don't go through it: where
they read a formula, it's worked out in UTC.

## What the server decides

Whoever runs your server can, in its config:

- choose the sign-in methods, and who can make an account;
- offer AI providers and models to everyone, and allow or stop people adding their own;
- turn features off for everyone: guests, publishing, analytics, agents, encrypted workspaces,
  the server's AI in encrypted workspaces;
- decide whether new workspaces are encrypted, standard, or each person's choice.

The apps show what the server offers. When something is off, the place you'd find it says so.
