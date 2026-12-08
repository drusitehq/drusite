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
| Auto-closing Markdown and brackets | This device | Settings → Editor |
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
| Journal: where entries go, the template, the week's first day, whether Ask reads it | The workspace's journal, synced | Settings → Journal |
| Name and icon | The workspace | Settings → General |
| The [icon library](pages.md#the-workspaces-icon-library): icons for every page and callout | The workspace | Settings → Icons |
| End-to-end encryption, on or off | The workspace | Settings → General |
| Letting the server's AI read pages when asked (encrypted workspaces) | The workspace | Settings → AI |
| Analytics | The workspace | Settings → AI |
| Invite link, whether editors can invite, whether pages can be shared with guests | The workspace | Settings → Members |
| AI providers offered to everyone, sign-in methods, who can make accounts, encryption features | The server | [Its config](../reference/config.md) |

Your AI providers are never shared with the other people in a workspace, and their keys never
leave your account (or, for a device's providers, the device).

## What the server decides

Whoever runs your server can, in its config:

- choose the sign-in methods, and who can make an account;
- offer AI providers and models to everyone, and allow or stop people adding their own;
- turn features off for everyone: guests, publishing, analytics, agents, encrypted workspaces,
  the server's AI in encrypted workspaces;
- decide whether new workspaces are encrypted, standard, or each person's choice.

The apps show what the server offers. When something is off, the place you'd find it says so.
