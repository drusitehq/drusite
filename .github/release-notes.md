## 1.2.1

**Encrypted documents can't lose their start any more, and ones that did are repaired.** Right
after 1.2.0 started, a device could report a good snapshot of an encrypted page as missing
changes (it counted edits made after the snapshot), and the server then took the snapshot away
although the log it replaced was already gone. The document was left without its beginning: an
agent's token then failed with "not a Drusite workspace document", and a new device couldn't open
it. Now devices check a snapshot only against what came before it, the server never drops a
snapshot whose log is gone, and a document missing its start asks the next device of yours that
has it for a fresh snapshot. **Update the server and open the app on a device that has the
workspace**: affected documents heal on their own.

**Ask works in end-to-end encrypted workspaces.** It said "Ask your notes isn't available" unless
the device had a model of its own. Now your server's AI answers there as in any workspace: your
device finds the blocks a question needs and sends only those, and the server keeps none of it.
An owner can turn this off for a workspace in Settings → AI (**Let your server's AI read pages
when asked**), and a server with `[e2ee] server_ai = false` never reads any.

**Tokens are easy to copy, and work with any agent.** After **Create token** the token, your
server's MCP address and ready-made configuration each have their own Copy button: the standard
`mcpServers` JSON first, then a Claude Code command and YAML (for Hermes Agent and others). The
token is shown once. [More](https://docs.drusite.pranavajk.com/using/agents.html#tokens)

**Tokens are short cards, and can be rotated.** Each shows its name, Active or Expired, what it may
do, its workspaces, its last four characters, when it expires and when it was last used. **Edit
permissions** opens a dialog, and **Rotate** gives the same token entry a new secret (and, for an
encrypted workspace, new keys) and refuses the old one at once.

**Agent devices are removed.** Agents reach end-to-end encrypted workspaces through your server's
`/mcp` with a token made in the app, so there is one copy of your notes, on your server. The
server signs out any agent device that was enrolled and replaces the keys it held; the
`drusite-agent` image and binaries are no longer published. A config that still sets
`[e2ee] agent_devices` keeps loading.

**The browser version can set up end-to-end encryption and make workspaces.** Setting up
encryption in the web app crashed (a clock the browser doesn't have), and a workspace made there
never reached the server. Both work now.

**An agent beside your server can reach it by its own network name.** `/mcp` answers only
requests addressed to your server's public name, against DNS rebinding; list the others agents
use, such as a container's `drusite:8080`, in `[agents] mcp_hosts`.
[More](https://docs.drusite.pranavajk.com/self-hosting/agents.html)

**Your own AI provider on a private address says so.** A server that calls only public addresses
for people's providers (`[ai.accounts] reach = "public"`, the default) refused a public name that
resolves to a private address, as it should, but said "Couldn't find" the name. It now says the
name is on a private network address and how to allow it: `reach = "any"`.

**Account & sync no longer repeats the versions**: they're in Settings → About.

**Upgrading:** the server first, then the apps. Healing needs both at 1.2.1.

| | |
|---|---|
| macOS | `.dmg` (Apple silicon and Intel) |
| Windows | `-setup.exe` |
| Linux | `.AppImage`; `.deb` (Debian, Ubuntu); `.rpm` (Fedora, openSUSE); `.pkg.tar.zst` (Arch: `sudo pacman -U` it) |
| Android | `.apk` to install; `.aab` is for Google Play |
| iOS | TestFlight |
| Server | the image `ghcr.io/pranavajk1/drusite-server`, and the Helm chart `oci://ghcr.io/pranavajk1/charts/drusite` |

Check the files against `SHA256SUMS`.
