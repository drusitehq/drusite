// SPDX-License-Identifier: AGPL-3.0-or-later

//! Drusite's repo tooling. Run it with `cargo xtask <command>`.
//!
//! - `budgets`: the performance budgets CI enforces. Each check exits non-zero when its budget
//!   is broken, which fails the build.
//! - `bindings`: the UI's TypeScript types for the Core API.
//! - `docs`: the docs' generated reference pages, and the checks that keep the rest current.
//! - `launch`: starts the desktop app with the system's key store and checks its store opens.

mod bindings;
mod budgets;
mod bump;
mod canvas;
mod keystroke;
mod launch;
mod mem;
mod ram;
mod spawn;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};

const USAGE: &str = "\
usage: cargo xtask budgets [all|keystroke|canvas|ram] [options]
       cargo xtask bindings [--check]
       cargo xtask bump <version>
       cargo xtask docs [--check]
       cargo xtask launch [--app <path>]

bindings       writes the UI's TypeScript types for the Core API (--check: fail if stale)
bump           sets one version everywhere (Cargo.toml, tauri.conf.json, the iOS Info.plist,
               the Helm chart, Cargo.lock, the README and the Helm guides)
docs           writes the generated reference pages in docs/reference/ (config, CLI), then checks
               every page against the code (--check: only check, as CI does)
launch         starts the desktop app on a new data folder with the system's key store, twice,
               and checks its store opens each time (--app: the binary; default: builds it)

  keystroke    the cost of one keystroke in a 10,000-block page
  canvas       moving 100 shapes and adding a note on a 1,000-shape canvas
  ram          idle RAM of the desktop app, all processes, 1,000-page workspace, one page open
  all          both (the default)

options for ram:
  --app <path>       the app binary to measure (default: builds and runs drusite-app)
  --settle <secs>    how long to let the app go idle after it reports ready (default: 10)
  --env KEY=VALUE    an environment variable for the app (repeatable), for experiments
  --report-only      report the RAM figure without enforcing the budget";

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("\nbudget check failed: at least one budget is broken");
            ExitCode::FAILURE
        }
        Err(err) => {
            eprintln!("xtask: {err:#}");
            ExitCode::from(2)
        }
    }
}

/// Returns whether every budget that ran is within its limit.
fn run() -> Result<bool> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("budgets") => {}
        Some("bindings") => {
            let check = match args.next().as_deref() {
                Some("--check") => true,
                None => false,
                Some(other) => bail!("unknown argument `{other}`\n\n{USAGE}"),
            };
            return bindings::run(check);
        }
        Some("bump") => {
            let version = args.next().context("bump needs a version, like 1.0.0")?;
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            return bump::run(&root, &version);
        }
        Some("docs") => {
            let check = match args.next().as_deref() {
                Some("--check") => true,
                None => false,
                Some(other) => bail!("unknown argument `{other}`\n\n{USAGE}"),
            };
            return docs(check);
        }
        Some("launch") => {
            let app = match args.next().as_deref() {
                Some("--app") => Some(PathBuf::from(args.next().context("--app needs a path")?)),
                None => None,
                Some(other) => bail!("unknown argument `{other}`\n\n{USAGE}"),
            };
            return launch::run(app);
        }
        Some("-h" | "--help" | "help") | None => {
            println!("{USAGE}");
            return Ok(true);
        }
        Some(other) => bail!("unknown command `{other}`\n\n{USAGE}"),
    }

    let mut which = "all".to_owned();
    let mut ram_opts = ram::Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "all" | "keystroke" | "canvas" | "ram" => which = arg,
            "--app" => {
                ram_opts.app = Some(PathBuf::from(args.next().context("--app needs a path")?))
            }
            "--settle" => {
                let secs = args.next().context("--settle needs a number of seconds")?;
                ram_opts.settle_secs =
                    secs.parse().context("--settle needs a number of seconds")?;
            }
            "--env" => {
                let pair = args.next().context("--env needs KEY=VALUE")?;
                let (k, v) = pair.split_once('=').context("--env needs KEY=VALUE")?;
                ram_opts.envs.push((k.to_owned(), v.to_owned()));
            }
            "--report-only" => ram_opts.report_only = true,
            other => bail!("unknown argument `{other}`\n\n{USAGE}"),
        }
    }

    let mut report = budgets::Report::default();
    if which == "all" || which == "keystroke" {
        keystroke::check(&mut report)?;
    }
    if which == "all" || which == "canvas" {
        canvas::check(&mut report)?;
    }
    if which == "all" || which == "ram" {
        ram::check(&mut report, &ram_opts)?;
    }
    report.finish()
}

/// Runs `crates/drusite-server/tests/docs.rs`, which generates the reference pages and checks
/// every page against the code; without `check`, it writes the generated pages first.
fn docs(check: bool) -> Result<bool> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut command = std::process::Command::new(cargo);
    command.args(["test", "--package", "drusite-server", "--test", "docs"]);
    if !check {
        command.env("DRUSITE_BLESS_DOCS", "1");
    }
    let status = command.status().context("running cargo test")?;
    if !status.success() {
        bail!("the docs don't match the code; the test output above says where");
    }
    Ok(true)
}
