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

    // The iOS app's Info.plist, which every iOS build rewrites from tauri.conf.json: kept in step
    // here, so a build leaves the committed file as it found it.
    let plist = root.join("crates/drusite-app/gen/apple/drusite-app_iOS/Info.plist");
    if plist.exists() {
        let text = std::fs::read_to_string(&plist)?;
        std::fs::write(&plist, plist_versions(&text, version)?)?;
    }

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
        // And the docs that name the current release, so the site says which version it's for
        // and copying a command installs this release.
        for page in DOCS_NAMING_THE_RELEASE {
            let path = root.join(page);
            if path.exists() {
                let text = std::fs::read_to_string(&path)?;
                std::fs::write(&path, doc_versions(&text, version))?;
            }
        }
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

/// An Info.plist with its two versions (`CFBundleShortVersionString`, `CFBundleVersion`) moved to
/// `version`'s numbers alone, as iOS takes them (1.2.3 for 1.2.3-beta.1).
fn plist_versions(text: &str, version: &str) -> Result<String> {
    let numbers = version.split(['-', '+']).next().unwrap_or(version);
    let mut text = text.to_owned();
    for key in ["CFBundleShortVersionString", "CFBundleVersion"] {
        let after = format!("<key>{key}</key>");
        text = set_line(
            &text,
            "<string>",
            &format!("{numbers}</string>"),
            Some(&after),
        )
        .with_context(|| format!("Info.plist's {key}"))?;
    }
    Ok(text)
}

/// The README with its download links (`…/releases/download/v1.0.0/Drusite-1.0.0-…`) moved to
/// `version`: on each line with such a link, the version it links becomes the new one. So does
/// the line naming the release above them ("Drusite 1.0.0. Every release is…"), which once
/// stayed at 1.0.0 for every release after it.
fn readme_downloads(text: &str, version: &str) -> String {
    const MARKER: &str = "/releases/download/v";
    const NAMED: &str = "Drusite ";
    text.split_inclusive('\n')
        .map(|line| {
            let linked = line
                .find(MARKER)
                .and_then(|at| line[at + MARKER.len()..].split('/').next());
            let named = line
                .strip_prefix(NAMED)
                .and_then(|rest| rest.split(' ').next())
                .map(|word| word.trim_end_matches('.'))
                .filter(|word| valid(word));
            match linked.or(named) {
                Some(old) if !old.is_empty() => line.replace(old, version),
                _ => line.to_owned(),
            }
        })
        .collect()
}

/// The docs pages that name the current release: the docs' home page ("These docs are for
/// **Drusite 1.8**"), and the self-hosting and API pages' commands and examples. Until 1.8.0 only
/// the Helm commands moved, so the home page said 1.3 for five releases.
const DOCS_NAMING_THE_RELEASE: [&str; 8] = [
    "docs/README.md",
    "docs/self-hosting/README.md",
    "docs/self-hosting/docker-compose.md",
    "docs/self-hosting/helm.md",
    "docs/self-hosting/upgrades.md",
    "docs/self-hosting/observability.md",
    "docs/reference/api.md",
    "docs/self-hosting/releases.md",
];

/// What comes before a full version (1.2.3) that names the current release in those pages: a
/// Helm command's `--version 1.2.3`, `DRUSITE_VERSION=1.2.3`, the chart's address, "chart 1.2.3
/// runs server 1.2.3", `{"version":"1.2.3"}` from `/api/v1/version`, "tagged with its version
/// (`1.2.3`)", and the update channels' "Exactly one version … | `1.2.3`".
const BEFORE_A_VERSION: [&str; 9] = [
    "--version ",
    "DRUSITE_VERSION=",
    "charts/drusite:",
    "chart ",
    "server ",
    "\"version\":\"",
    "\"version\": \"",
    "its version (`",
    "when you choose | `",
];

/// What comes before a minor version (1.2) that names the current release: "These docs are for
/// **Drusite 1.2**", "moves `1.2`, `1` and `latest`", and the update channels' "Every patch of
/// 1.2 | `1.2`" (a table cell that is a minor version alone).
const BEFORE_A_MINOR: [&str; 4] = ["**Drusite ", "moves `", "patch of ", "| `"];

/// `text` with every version after one of [`BEFORE_A_VERSION`] moved to `version`, and every
/// minor version after one of [`BEFORE_A_MINOR`] to its minor. Anything else that looks like a
/// version (what changed in 1.6.2, say) stays.
fn doc_versions(text: &str, version: &str) -> String {
    let minor = version.split('.').take(2).collect::<Vec<_>>().join(".");
    let text = after(text, &BEFORE_A_VERSION, |word| {
        valid(word).then_some(version)
    });
    after(&text, &BEFORE_A_MINOR, |word| {
        valid_minor(word).then_some(minor.as_str())
    })
}

/// A version's first two parts alone, such as 1.2.
fn valid_minor(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// `text` with the word after each of `prefixes` replaced by what `with` gives for it, if it
/// gives anything. A word is the run of letters, digits, `.`, `-` and `+` after the prefix, less
/// a full stop that ends a sentence.
fn after<'a>(text: &str, prefixes: &[&str], with: impl Fn(&str) -> Option<&'a str>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let next = prefixes
            .iter()
            .filter_map(|p| rest.find(p).map(|at| (at, p.len())))
            .min();
        let Some((at, len)) = next else { break };
        let (head, tail) = rest.split_at(at + len);
        out.push_str(head);
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || ".-+".contains(c)))
            .unwrap_or(tail.len());
        let word = tail[..end].trim_end_matches('.');
        match with(word) {
            Some(new) => {
                out.push_str(new);
                rest = &tail[word.len()..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    out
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
    fn the_ios_versions_move_and_nothing_else() {
        let text = "\t<key>CFBundlePackageType</key>\n\t<string>APPL</string>\n\t<key>CFBundleShortVersionString</key>\n\t<string>1.6.2</string>\n\t<key>CFBundleVersion</key>\n\t<string>1.6.2</string>\n";
        let out = plist_versions(text, "1.9.0-beta.1").unwrap();
        assert!(out.contains("<key>CFBundlePackageType</key>\n\t<string>APPL</string>"));
        assert!(out.contains("<key>CFBundleShortVersionString</key>\n\t<string>1.9.0</string>"));
        assert!(out.contains("<key>CFBundleVersion</key>\n\t<string>1.9.0</string>"));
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

    #[test]
    fn helm_commands_install_the_new_release() {
        let text = "helm install drusite oci://x/drusite \\\n  --version 1.3.3 -n drusite\nhelm upgrade d oci://x --version 1.3.3 -n d\ncurl --version $V\n";
        let out = doc_versions(text, "1.8.0");
        assert_eq!(out.matches("--version 1.8.0 ").count(), 2);
        assert!(
            out.contains("curl --version $V"),
            "a flag without a version stays"
        );
    }

    #[test]
    fn the_readme_line_naming_the_release_moves_too() {
        let text = "## Download\n\nDrusite 1.7.1. Every release is on the releases page.\nDrusite is a notes app.\n";
        let out = readme_downloads(text, "1.8.0");
        assert!(out.contains("Drusite 1.8.0. Every release is on the releases page."));
        assert!(
            out.contains("Drusite is a notes app."),
            "prose about Drusite stays"
        );
    }

    #[test]
    fn the_docs_naming_the_release_move_and_history_stays() {
        let text = "These docs are for **Drusite 1.3**. Since 1.6.2 keys are sealed.\n\
            echo DRUSITE_VERSION=1.3.3 > .env\n\
            The chart's version is the server's: chart 1.3.3 runs server 1.3.3 unless\n\
            cosign verify ghcr.io/drusitehq/charts/drusite:1.3.3 \\\n\
            | `/api/v1/version` | `{\"version\":\"1.3.3\",\"protocol\":2}` |\n\
            | `GET /api/v1/version` | `{\"version\": \"1.3.3\", \"protocol\": 2}` |\n\
            Each release is tagged with its version (`1.3.3`). A release also moves `1.3`, `1` and `latest`\n\
            Patch releases (1.2.0 → 1.2.1). Apps before 1.6.4 ask for both. An older server says so.\n\
            Nothing named **Drusite apps** moves, nor a server 1.3.3.\n\
            | Every patch of 1.3 | `1.3` |\n\
            | Exactly one version, upgraded when you choose | `1.3.0` (or pin a digest) |\n";
        let out = doc_versions(text, "1.8.0");
        assert!(out.contains("for **Drusite 1.8**. Since 1.6.2 keys"));
        assert!(out.contains("DRUSITE_VERSION=1.8.0 > .env"));
        assert!(out.contains("chart 1.8.0 runs server 1.8.0 unless"));
        assert!(out.contains("charts/drusite:1.8.0 \\"));
        assert!(out.contains("{\"version\":\"1.8.0\",\"protocol\":2}"));
        assert!(out.contains("{\"version\": \"1.8.0\", \"protocol\": 2}"));
        assert!(out.contains("its version (`1.8.0`). A release also moves `1.8`, `1`"));
        assert!(out.contains("Patch releases (1.2.0 → 1.2.1). Apps before 1.6.4 ask"));
        assert!(out.contains("| Every patch of 1.8 | `1.8` |"));
        assert!(out.contains("when you choose | `1.8.0` (or pin"));
        assert!(
            out.contains("**Drusite apps** moves, nor a server 1.8.0."),
            "a full stop ends the version"
        );
    }
}
