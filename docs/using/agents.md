# Agents and MCP

Agents can read your notes and, if you allow it, add to and edit them, through
the Model Context Protocol (MCP). They **never delete anything for good**: at most, if you allow
it, they move pages to the trash, where you can restore them. Journal entries stay read-only to
them unless you allow more, and everything they change is listed in **Settings → Agents → What
agents changed**, where you can undo it.

An agent acts as you: it reaches only what you can, and never more than you allowed.

## Two ways to connect one

| Way | For | Works while |
|---|---|---|
| **Through your server** | Standard workspaces, and encrypted ones with a token made in the app | Always |
| **On this computer** | Whatever the desktop app has open, for agents on the same computer | The app is open |

Either way there is one copy of your notes, on your server (and your own devices). Nothing is
copied anywhere for an agent.

Any agent that speaks MCP over Streamable HTTP connects: Claude Code, Claude Desktop, Cursor,
VS Code, Codex, Hermes Agent, or your own. Drusite gives it an address and, where it can't sign
in with a browser, a token. Nothing here is specific to one agent.

### Through your server

Settings → Agents → **Through your server** shows your server's MCP address,
`https://notes.example.com/mcp`, with a **Copy address** button.

An agent that can sign in through a browser (OAuth) needs only that address. The first time it
connects, your browser opens your server's sign-in, then asks what the agent may do:

- which workspace it can see;
- read only, or read and edit (never more than your role);
- whether it may edit journal entries;
- whether it may move pages to the trash;
- whether it may publish pages to the web.

### Tokens

For an agent that can't open a browser, such as a bot on a server, create a token: **Settings →
Agents → Tokens → Create token**. Give it a name, pick its workspaces, what it may do (as above),
and how many days it lasts.

The token is then shown **once**, in a dialog with each part on its own:

- **Token**, with **Copy token**. Drusite keeps only a fingerprint of it, so it can't show it again.
- **Server address** (`<your server>/mcp`), with **Copy address**.
- **MCP configuration**, ready to paste, with its own Copy button:
  - **MCP JSON**, the standard `mcpServers` file most clients read (Claude Desktop, Cursor,
    VS Code, Windsurf and others):

    ```json
    {
      "mcpServers": {
        "drusite": {
          "type": "streamable-http",
          "url": "https://notes.example.com/mcp",
          "headers": { "Authorization": "Bearer dra_…" }
        }
      }
    }
    ```

  - **Claude Code**: `claude mcp add --transport http drusite https://notes.example.com/mcp --header "Authorization: Bearer dra_…"`
  - **YAML**, for clients configured in YAML, such as Hermes Agent's `config.yaml`:

    ```yaml
    mcp_servers:
      drusite:
        url: "https://notes.example.com/mcp"
        headers:
          Authorization: "Bearer dra_…"
    ```

For any other client: the address is the MCP endpoint, its transport is Streamable HTTP, and every
request carries the header `Authorization: Bearer <token>`.

Each token is listed as a card: its name, **Active** or **Expired**, what it may do, its
workspaces, its last four characters (`••••x7Qa`), when it expires, when it was created and when
it was last used. Its buttons:

- **Edit permissions**: read only or read and edit, journal entries, trash and publishing. It
  takes effect on the agent's next call. (A token's workspaces and expiry stay as they were made:
  create a new one to change those.)
- **Rotate**: a new token for the same entry, with the same name, permissions, workspaces and
  expiry. The old token stops working at once. The new one is shown once, as above: give it to the
  agent. Rotate when a token may have leaked, or as a habit.
- **Revoke**: the token stops working at once. An agent that signed in through a browser has
  **Disconnect** instead, and no Rotate (it has no token of yours to replace).

The account page, `/account` → Agents, can make a token too, for standard workspaces only.

#### A token for an encrypted workspace

Your server can't read an [encrypted workspace](encryption.md) on its own. When you tick one for a
token in the app, your device puts the workspace's key in the token itself. The agent then uses it
exactly as a standard workspace, through your server, and there's still only one copy of your
notes: the encrypted one on the server. The server opens the workspace only while the agent is
using it, keeps nothing readable, and searches by opening and scanning the pages each time (it's
slower; there's no index to keep).

- The token reads what everyone in the workspace can, not your private pages.
- Its edits are signed like a device's, and listed in What agents changed, where any member's
  device can undo them. What a call changed is encrypted too, so your server can't make a device undo
  anything else. Calls from before Drusite 0.14.1 can't be undone this way; version history can restore
  the page.
- When the workspace's key changes, your devices give the token the new one, for the workspaces you
  picked and no other. A token made before Drusite 0.14.1 doesn't get it: Settings → Agents says so, and
  **Rotate** gives you one that does. Revoking it takes its
  keys away at once, and the workspace gets a new key.
- Rotating it makes new keys for the new token (as making one does), takes the old token's away,
  and gives the workspace a new key, so the old token can't read anything written after.
- Everyone in the workspace sees that the token can read it, and whose it is.
- If you let it publish, publishing a page puts a readable copy of that page on your server: that's
  what publishing is.

What it trusts: whoever holds the token can read that workspace, and so could whoever runs your
server while the agent uses it. Keep tokens to the workspaces an agent needs, and revoke or rotate
one you no longer trust.

### On this computer

Settings → Agents → **On this computer** → **Let agents on this computer connect**. Drusite then
serves MCP at `http://127.0.0.1:47321/mcp` while it's open, from the app's own data. The browser
can't do this.

Under the switch are the agents connected here, each with what it may do, when it was last used,
and **Disconnect**; with none yet, it says so. To connect one, choose **Connect an agent…**, give
it a name, pick **Read only** or **Read, add and edit pages** (and, for the latter, whether it may
edit journal entries too), and choose **Connect**. Its token is then shown once, in the same
dialog as a server token's, and the agent is listed. **Cancel** closes the form and connects
nothing.

## What agents can do

Agents can do what you can do by hand, each with a tool of its own. What changes notes needs
an agent allowed to edit; the journal, the trash and publishing each need your leave too.

| Tool | |
|---|---|
| `list_workspaces`, `list_pages` | See your workspaces and their page tree (with icons, and which pages are databases, canvases or templates) |
| `read_page`, `read_journal` | Read a page, or a day's journal entry, as Markdown: its tags, properties, icon, cover and description in the frontmatter (and `drusite-template: true` on a template), each block with its reference |
| `read_file` | Open a picture or file on a page, named as `read_page` shows it (`drusite:file/…`): a picture comes back as an image the agent can see (a HEIC one, as a Mac or iPhone saves them, as a JPEG made from it), a text file as its text |
| `search` | Search by words (and by meaning, where there's an embedding model), by [tags](pages.md#tags), or both |
| `list_tags`, `set_page_tags` | See the tags there are and how many pages have each, and set a page's |
| `create_page` | Make a page or a canvas, with an icon and a description, at the top level or under a page |
| `append_to_page`, `insert_blocks` | Add to the end of a page, or at a place in it |
| `replace_blocks`, `replace_section`, `delete_blocks` | Change part of a page: some blocks, or what's under a heading |
| `update_page` | Send a whole page back, edited |
| `rename_page`, `move_page`, `duplicate_page` | Rename, move (under another page, or to the top), and copy pages |
| `set_page_property`, `set_page_icon`, `set_page_cover`, `set_page_description` | One property (of any [type a page can have](pages.md#properties); an option that isn't there yet is made), the icon (an emoji, an icon of the workspace's [library](pages.md#the-workspaces-icon-library) as `:name:`, or a picture on the page), the cover (a gradient, or a picture on the page, moved up or down), the description |
| `list_page_properties` | See the [properties](pages.md#properties) pages have of their own, with their types and options |
| `set_page_template` | Mark a page or a database's row as a [template](journal.md#templates), or take the mark off |
| `delete_page`, `list_trash`, `restore_page` | Move a page to the trash, see the trash, and bring a page back: only if you allowed the trash |
| `query_database` | Read a database through one of its views. What the view filters, sorts and groups by is said in words, with names in place of IDs: an option, a person, a related row. "Today" in a filter is the day in UTC unless the agent gives your time zone |
| `create_database` | Make a database, with its properties, or the tasks template |
| `add_row`, `update_row`, `set_row_value`, `delete_row` | Add rows, change their values (several, or one), and move a row to the trash. A row an agent adds or changes shows that agent in Created by and Last edited by |
| `add_property`, `update_property`, `delete_property` | A database's properties: add one of any type, rename it, change its type or its options, take it out |
| `add_view`, `update_view`, `delete_view` | A database's views: table, board, calendar, list or gallery, with a [filter](#filters-an-agent-writes), sorts, grouping, hidden groups and the properties shown. Changing a view keeps what the agent didn't name: the widths you gave its columns, the groups you hid |
| `write_journal` | Write in a day's journal entry, made from your [template](journal.md#templates) if the day has none: only if you allowed the journal |
| `read_canvas`, `add_canvas_shapes`, `update_canvas_shape`, `delete_canvas_shapes` | Read a canvas, and draw notes, shapes, connectors, frames and page cards on it |
| `publish_page` | Publish a page, only if you allowed it |

### Filters an agent writes

A view an agent filters is the view you would have made in the app: the filter shows there, rule
by rule, and you can change it. So an agent's conditions are held to the same rules as yours. Each
takes the operators of its property's type, and a value where the operator needs one. One that
doesn't fit is refused, and the agent is told which do.

| A property that holds | Takes | Compared with |
|---|---|---|
| Text, a URL, an email, a phone number | `contains`, `not_contains`, `equals`, `not_equals`, `starts_with`, `ends_with` | Text |
| A number, an ID | `equals`, `not_equals`, `greater`, `less`, `greater_or_equal`, `less_or_equal` | A number, with a point for a decimal (`0.6`) and commas only between thousands (`1,000`); an ID also as its cell shows it (`TASK-12`) |
| A checkbox | `equals`, `not_equals` | `true` or `false`, in any case, bare or as text |
| A select, a status | `equals`, `not_equals` | An option's name; for a status also `to_do`, `in_progress` or `complete`, for every option of that group |
| A multi-select | `contains`, `not_contains` | An option's name |
| People, Created by, Last edited by | `contains`, `not_contains` for people; `equals`, `not_equals` for the other two | A person, by name or email, among the people the database's rows name; or anyone, by email |
| A relation | `contains`, `not_contains` | A row of the related database, by title or page ID |
| A date, Created time, Last edited time | `equals`, `before`, `after`, `on_or_before`, `on_or_after`, `between` | A day (`2026-03-01`), or `today`, `tomorrow`, `yesterday`, `one_week_ago`, `one_week_from_now`, `one_month_ago`, `one_month_from_now`; `between` takes a first and a last day |
| The same | `past_week`, `past_month`, `past_year`, `this_week`, `this_month`, `this_year`, `next_week`, `next_month`, `next_year` | Nothing |
| Files | `is_empty`, `is_not_empty` | Nothing |

Every type but a checkbox also takes `is_empty` and `is_not_empty`. A formula or a rollup takes the
operators of what it works out: a number, a date, a checkbox, or else text. The conditions must
all hold, or (`match: "any"`) any one of them.

The groups a view hides are named the same way, by what heads them: an option, a person, a
month (`January 2026` or `2026-01`), or `No value` for the rows without one. A name no group has
is refused, with the groups there are. A board always groups its rows, so an agent can change
what a board groups by but not stop it grouping.

Pages reach agents in the [Markdown folder's dialect](markdown-folder.md): a line linking to a
page is an embed of the page, and a mention is a link titled `mention`. An agent writes either the
same way. A page made with `create_page` or `create_database`, or moved with `move_page`, is in the
sidebar under its parent and adds no line to its text, as one made from the app's sidebar.

```markdown
![Garden](drusite:page/<id>)

Water the [Garden](drusite:page/<id> "mention") at dusk.
```

A table is a GFM pipe table, its reference on a line of its own after it, and any tool that takes
Markdown (`append_to_page`, `insert_blocks`, `replace_blocks`, `replace_section`, `update_page`,
`write_journal`, `create_page`) makes a table block from one. Its cells hold inline Markdown:
formatting, links and mentions.

```markdown
| Key | For |
| --- | --- |
| `ALPHA_TOKEN` | the database |
| `BETA_TOKEN` | search, through [Gateway](drusite:page/<id> "mention") |

^<block id>
```

A page you [locked](pages.md#locking-a-page) is read-only to agents too: `read_page` shows
`drusite-locked: true`, and any tool that would change it says it's locked and changes nothing.
A locked database still takes rows (`add_row`), as it does in the app, but not property or view
changes, nor a change to a relation on another database that would add or take out a column here.
Unlock it in the app to let an agent change it. A journal entry is named after its day,
so renaming one is refused too; setting its Date moves it and renames it.

Without your leave to edit the journal, an agent can't get at its entries by way of something
else either: moving a page that holds them to the trash or out of it, copying one with its
subpages, taking out or retyping a column of the journal. Its Date and Mood keep their types
whoever asks.

Every tool works the same in an end-to-end encrypted workspace, through a token that carries its
key. Nothing an agent does deletes anything for good: pages and rows go to the trash, and a
property or blocks taken out come back with Undo.

## Seeing and undoing what they did

**Settings → Agents → What agents changed** lists each change with its agent, and an **Undo**
for each, newest first under a heading for each day, 20 to a page (**Older** and **Newer** go
through them). Above the list:

- **Search** finds changes by their words: a page's title, or what was done ("replaced",
  "created"). Every word must be there; case and accents don't matter.
- **Agent** shows one agent's changes.
- **When**: today, the past 7 or 30 days, or any time (in your time zone).
- **Status**: changes that can still be undone, or those already undone.

**Clear filters** shows them all again. Version history shows agents' edits as "(agent) for (you)".
Disconnecting an agent ends its access at once.
