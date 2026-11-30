// SPDX-License-Identifier: AGPL-3.0-or-later

//! The `drusite-server` command line, here rather than in `main.rs` so the CLI reference
//! (`docs/reference/cli/drusite-server.md`) can be generated from it and checked.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "drusite-server", version, about = "The Drusite sync server")]
pub struct Cli {
    /// The config file. Every value can also come from a DRUSITE__SECTION__KEY variable.
    #[arg(long, short, env = "DRUSITE_CONFIG", global = true)]
    pub config: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the server (the default).
    Serve,
    /// Apply pending database migrations, then exit.
    Migrate,
    /// Load and check the configuration, then exit.
    CheckConfig,
    /// Manage accounts from the server.
    #[command(subcommand)]
    Account(AccountCommand),
    /// Master keys for the env and file key sources.
    #[command(subcommand)]
    Keys(KeysCommand),
}

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// Print a one-time sign-in link for an account that has lost its login methods.
    Recover {
        /// The account's email address.
        email: String,
        /// How long the link works.
        #[arg(long, default_value_t = 30)]
        ttl_minutes: i64,
    },
    /// Create an account and print its first sign-in link.
    Create {
        /// The new account's email address. It isn't marked verified until its owner proves it.
        email: String,
        /// The name the apps show for it; its owner can change it.
        #[arg(long, default_value = "")]
        name: String,
        /// How long the first sign-in link works.
        #[arg(long, default_value_t = 24 * 60)]
        ttl_minutes: i64,
    },
}

#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// Print a new master key. Put it first in the key source to rotate: new workspace keys are
    /// wrapped with it. Keep the old ones after it, for the workspace keys they wrapped.
    Generate,
}
