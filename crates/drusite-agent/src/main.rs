// SPDX-License-Identifier: AGPL-3.0-or-later

//! `drusite agent`: the agent device's command line (see the library's docs).

use clap::Parser as _;
use drusite_agent::cli::{AgentCommand, Cli, Top};
use drusite_agent::{enroll, enrolled, run, store_key};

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
