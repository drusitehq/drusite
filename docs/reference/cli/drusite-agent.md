<!-- Generated from the command's own definition by `cargo xtask docs`. Don't edit this page: change the doc comments in the code, then run it again. CI fails when the two disagree. -->

# `drusite agent`

The agent device, in the `ghcr.io/pranavajk1/drusite-agent` image and the `drusite-agent-<version>-<target>` release archives. Its stores are encrypted with a key from `DRUSITE_AGENT_STORE_KEY` (64 hex digits), the file `--store-key-file` names, or, failing both, one `enroll` makes in the data folder. See [Agents: MCP and agent devices](../../self-hosting/agents.md).

## `drusite`

Drusite, headless

```text
drusite <COMMAND>
```

## `drusite agent`

The agent device: serves MCP for end-to-end encrypted workspaces

```text
drusite agent [OPTIONS] <COMMAND>
```

| Argument | Environment | Default | What it does |
|---|---|---|---|
| `--data <DATA>` | `DRUSITE_AGENT_DATA` | `drusite-agent` | Where it keeps its stores and settings |
| `--store-key-file <STORE_KEY_FILE>` | `DRUSITE_AGENT_STORE_KEY_FILE` |  | A file holding the stores' key (64 hex digits) |

## `drusite agent enroll`

Spends an enrollment code from Settings → Agents, and waits to be approved

```text
drusite agent enroll [OPTIONS] --code <CODE> <SERVER>
```

| Argument | Environment | Default | What it does |
|---|---|---|---|
| `<SERVER>` (required) |  |  | The Drusite server, e.g. https://notes.example.com |
| `--code <CODE>` (required) | `DRUSITE_AGENT_CODE` |  | The one-time enrollment code from Settings → Agents (good for 15 minutes) |

## `drusite agent status`

What this agent device is: its server, its name and what it may read

```text
drusite agent status [OPTIONS]
```

## `drusite agent run`

Syncs what it was given and serves MCP

```text
drusite agent run [OPTIONS] --address <ADDRESS>
```

| Argument | Environment | Default | What it does |
|---|---|---|---|
| `--listen <LISTEN>` | `DRUSITE_AGENT_LISTEN` | `127.0.0.1:8790` | Where to listen |
| `--address <ADDRESS>` (required) | `DRUSITE_AGENT_ADDRESS` |  | Where agents reach it, as they'll name it: its MCP endpoint is `<address>/mcp` |
| `--server <SERVER>` | `DRUSITE_AGENT_SERVER` |  | For a first start (a container's): the server and an enrollment code, to enroll first if this data folder isn't enrolled yet. Ignored once it is |
| `--code <CODE>` | `DRUSITE_AGENT_CODE` |  | With `--server`, for a first start: the one-time enrollment code from Settings → Agents |

