// SPDX-License-Identifier: AGPL-3.0-or-later

//! The `drusite agent` command line, here rather than in `main.rs` so the CLI reference
//! (`docs/reference/cli/drusite-agent.md`) can be generated from it and checked.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use url::Url;

#[derive(Debug, Parser)]
#[command(name = "drusite", version, about = "Drusite, headless")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Top,
}

#[derive(Debug, Subcommand)]
pub enum Top {
    /// The agent device: serves MCP for end-to-end encrypted workspaces.
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
        /// Where it keeps its stores and settings.
        #[arg(
            long,
            env = "DRUSITE_AGENT_DATA",
            default_value = "drusite-agent",
            global = true
        )]
        data: PathBuf,
        /// A file holding the stores' key (64 hex digits).
        #[arg(long, env = "DRUSITE_AGENT_STORE_KEY_FILE", global = true)]
        store_key_file: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Spends an enrollment code from Settings → Agents, and waits to be approved.
    Enroll {
        /// The Drusite server, e.g. https://notes.example.com
        server: Url,
        /// The one-time enrollment code from Settings → Agents (good for 15 minutes).
        #[arg(long, env = "DRUSITE_AGENT_CODE")]
        code: String,
    },
    /// What this agent device is: its server, its name and what it may read.
    Status,
    /// Syncs what it was given and serves MCP.
    Run {
        /// Where to listen.
        #[arg(long, env = "DRUSITE_AGENT_LISTEN", default_value = "127.0.0.1:8790")]
        listen: String,
        /// Where agents reach it, as they'll name it: its MCP endpoint is `<address>/mcp`.
        #[arg(long, env = "DRUSITE_AGENT_ADDRESS")]
        address: Url,
        /// For a first start (a container's): the server and an enrollment code, to enroll
        /// first if this data folder isn't enrolled yet. Ignored once it is.
        #[arg(long, env = "DRUSITE_AGENT_SERVER")]
        server: Option<Url>,
        /// With `--server`, for a first start: the one-time enrollment code from Settings →
        /// Agents.
        #[arg(long, env = "DRUSITE_AGENT_CODE")]
        code: Option<String>,
    },
}
