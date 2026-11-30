// SPDX-License-Identifier: AGPL-3.0-or-later

//! `drusite agent`: the agent device's command line (see the library's docs).

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use drusite_agent::{enroll, enrolled, run, store_key};
use url::Url;

#[derive(Debug, Parser)]
#[command(name = "drusite", version, about = "Drusite, headless")]
struct Cli {
    #[command(subcommand)]
    command: Top,
}

#[derive(Debug, Subcommand)]
enum Top {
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
enum AgentCommand {
    /// Spends an enrollment code from Settings → Agents, and waits to be approved.
    Enroll {
        /// The Drusite server, e.g. https://notes.example.com
        server: Url,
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
        #[arg(long, env = "DRUSITE_AGENT_CODE")]
        code: Option<String>,
    },
}

#[tokio::main]
async fn main() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let Top::Agent {
        command,
        data,
        store_key_file,
    } = Cli::parse().command;
    let result = match command {
        AgentCommand::Enroll { server, code } => {
            match store_key(&data, store_key_file.as_deref(), true) {
                Ok(key) => enroll::enroll(&data, &key, &server, &code).await,
                Err(e) => Err(e),
            }
        }
        AgentCommand::Status => enrolled(&data).map(|me| {
            println!(
                "{} · {} · reads {} workspace{} · {}",
                me.name,
                me.server,
                me.workspaces.len(),
                if me.workspaces.len() == 1 { "" } else { "s" },
                if me.write { "can edit" } else { "read only" }
            );
        }),
        AgentCommand::Run {
            listen,
            address,
            server,
            code,
        } => {
            let first = enrolled(&data).is_err();
            let ready = match (first, server, code) {
                (true, Some(server), Some(code)) => {
                    match store_key(&data, store_key_file.as_deref(), true) {
                        Ok(key) => enroll::enroll(&data, &key, &server, &code).await,
                        Err(e) => Err(e),
                    }
                }
                _ => Ok(()),
            };
            match (
                ready,
                store_key(&data, store_key_file.as_deref(), false),
                enrolled(&data),
            ) {
                (Ok(()), Ok(key), Ok(me)) => run::run(&data, &key, me, &listen, &address).await,
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
            }
        }
    };
    if let Err(e) = result {
        eprintln!("drusite agent: {e}");
        std::process::exit(1);
    }
}
