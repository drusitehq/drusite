## 1.2.0

**Agents can work in end-to-end encrypted workspaces through your server.** An agent connects
to the server's own `/mcp` with a token, exactly as for a standard workspace, and the workspace
stays encrypted with one copy of the notes. Make the token in the app (Settings → Agents → Make
a token): the app locks the workspace's key to that token, so the server can open pages only
while an agent's request carries it, and only the pages that request needs. Nothing readable is
kept: no copy, index or cache. Revoking a token removes its key at once.
[More](https://docs.drusite.pranavajk.com/using/agents.html) ·
[How it's secured](https://docs.drusite.pranavajk.com/security/e2ee.html)

**What an agent may do is up to you, per token:** read only or edit, journal entries, moving
pages to Trash (the new `delete_page` tool, undoable, never a permanent delete) and publishing.
Change them later in Settings → Agents; the server checks them on every call.

**A new install opens on a Welcome page.** In place of an empty Untitled page, a brand-new
account's first workspace gets a short quick start with links to the docs. It's made once, never
again after you delete it, and existing accounts don't get one.

**Links in pages open.** ⌘-click (Ctrl-click) a link, or use the Open button in the small popover
under it, which is also how links open on phones. Only web and mail links open, never other
kinds. [More](https://docs.drusite.pranavajk.com/using/pages.html#links)

**The `/` menu scrolls smoothly** with a wheel, trackpad, finger or the arrow keys, on every
device, instead of jittering and snapping back.

**Dialogs sit over the whole window.** Confirmations opened from Settings, such as turning on
end-to-end encryption, were drawn off to one side with the window half dimmed. They're centred
now, with the window fully dimmed.

**Upgrading:** the server first, then the apps. A token for an encrypted workspace needs a 1.2
server and a 1.2 app to make it. Older apps keep working; if an older app changes a workspace's
key (when someone is removed), its tokens get the new key once a 1.2 device next opens it.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Agent device | `drusite-agent-<version>-<target>`: Linux (x86_64, arm64), macOS (Apple silicon), Windows; or the image `ghcr.io/pranavajk1/drusite-agent` |
| Server | the image `ghcr.io/pranavajk1/drusite-server`, and the Helm chart `oci://ghcr.io/pranavajk1/charts/drusite` |

Check the files against `SHA256SUMS`.
