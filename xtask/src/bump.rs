// SPDX-License-Identifier: AGPL-3.0-or-later

//! `cargo xtask bump <version>`: one version for everything (the crates, the server, the apps on
//! every platform, the web app), written everywhere it's kept, then checked the way CI checks it.

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

fn valid(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or_default();
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
}

/// Replaces the first line of `text` starting with `prefix` (after leading spaces) with that
/// prefix and `value`, keeping its indent.
fn set_line(text: &str, prefix: &str, value: &str, after: Option<&str>) -> Result<String> {
    let start = after.and_then(|a| text.find(a)).unwrap_or(0);
    let (head, tail) = text.split_at(start);
    let mut done = false;
    let mut out = String::with_capacity(text.len());
    for line in tail.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if !done && trimmed.starts_with(prefix) {
            let indent = &line[..line.len() - trimmed.len()];
            let end = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("{indent}{prefix}{value}{end}"));
            done = true;
        } else {
            out.push_str(line);
        }
    }
    if !done {
        bail!("no line starting with `{prefix}`");
    }
    Ok(format!("{head}{out}"))
}

pub(crate) fn run(root: &Path, version: &str) -> Result<bool> {
    if !valid(version) {
        bail!("`{version}` isn't a version like 1.2.3 or 1.2.3-beta.1");
    }
    let cargo = root.join("Cargo.toml");
    let text = std::fs::read_to_string(&cargo)?;
    let text = set_line(
        &text,
        "version = ",
        &format!("\"{version}\""),
        Some("[workspace.package]"),
    )
    .context("Cargo.toml")?;
    std::fs::write(&cargo, text)?;

    let tauri = root.join("crates/drusite-app/tauri.conf.json");
    let text = std::fs::read_to_string(&tauri)?;
    let text = set_line(&text, "\"version\": ", &format!("\"{version}\","), None)
        .context("tauri.conf.json")?;
    std::fs::write(&tauri, text)?;

    // The Helm chart's own version and the app it runs; the release workflow sets both from the
    // tag again when it packages.
    let chart = root.join("deploy/helm/drusite/Chart.yaml");
    if chart.exists() {
        let text = std::fs::read_to_string(&chart)?;
        let text = set_line(&text, "version: ", version, None).context("Chart.yaml")?;
        let text = set_line(&text, "appVersion: ", &format!("\"{version}\""), None)
            .context("Chart.yaml")?;
        std::fs::write(&chart, text)?;
    }

    // The README's download links, for a release (a pre-release keeps the last release's).
    if !version.contains('-') {
        let readme = root.join("README.md");
        let text = std::fs::read_to_string(&readme)?;
        std::fs::write(&readme, readme_downloads(&text, version))?;
    }

    // Cargo.lock follows.
    let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["update", "--workspace", "--offline"])
        .current_dir(root)
        .status()?;
    if !status.success() {
        bail!("cargo update --workspace failed");
    }
    let status = Command::new(root.join(".github/scripts/version.sh"))
        .current_dir(root)
        .status()?;
    if !status.success() {
        bail!("the versions don't agree after the bump");
    }
    println!(
        "\nEverything says {version}. Commit it and open a pull request: merging it releases \
         {version} (add the pre-release label first for a pre-release)."
    );
    Ok(true)
}

/// The README with its download links (`…/releases/download/v1.0.0/Drusite-1.0.0-…`) moved to
/// `version`: on each line with such a link, the version it links becomes the new one.
fn readme_downloads(text: &str, version: &str) -> String {
    const MARKER: &str = "/releases/download/v";
    text.split_inclusive('\n')
        .map(|line| {
            let old = line
                .find(MARKER)
                .and_then(|at| line[at + MARKER.len()..].split('/').next());
            match old {
                Some(old) if !old.is_empty() => line.replace(old, version),
                _ => line.to_owned(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_versions_pass() {
        for ok in ["1.0.0", "1.2.3-beta.1", "0.1.0-alpha.8"] {
            assert!(valid(ok), "{ok}");
        }
        for bad in ["1.0", "v1.0.0", "1.0.0 ", "1.x.0", "1.0.0;rm"] {
            assert!(!valid(bad), "{bad}");
        }
    }

    #[test]
    fn the_workspace_version_changes_and_nothing_else() {
        let text = "[package]\nversion = \"9.9.9\"\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        let out = set_line(text, "version = ", "\"1.0.0\"", Some("[workspace.package]")).unwrap();
        assert!(out.contains("[package]\nversion = \"9.9.9\""));
        assert!(out.contains("[workspace.package]\nversion = \"1.0.0\"\nedition"));
    }

    #[test]
    fn readme_links_move_to_the_new_version() {
        let text = "Get it:\n| macOS | [dmg](https://github.com/o/r/releases/download/v1.0.0/Drusite-1.0.0-macos.dmg) |\nVersion 1.0.0 is stable.\n";
        let out = readme_downloads(text, "1.0.1");
        assert!(out.contains("releases/download/v1.0.1/Drusite-1.0.1-macos.dmg"));
        assert!(
            out.contains("Version 1.0.0 is stable."),
            "lines without links stay"
        );
    }
}
