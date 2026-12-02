// SPDX-License-Identifier: AGPL-3.0-or-later

//! Check for Updates: which release of Drusite is the newest this app should offer, from the
//! GitHub releases of the repository it was built from.
//!
//! Only releases tagged `v<semver>` count; drafts never do, and pre-releases only on the
//! pre-release channel. The highest version wins (not the newest date), and nothing at or below
//! this app's version is ever offered. The request carries nothing about the person or their
//! notes: a generic user agent and no token.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};
use specta::Type;

/// The repository whose releases are checked. A fork that ships its own builds sets
/// `DRUSITE_RELEASES_REPO` when it builds.
pub const REPO: &str = match option_env!("DRUSITE_RELEASES_REPO") {
    Some(r) => r,
    None => "pranavajk1/drusite",
};

/// Other names this build's releases are published under: the project's repository moves to the
/// `drusitehq` organisation, and GitHub then gives its releases' pages and files there, so a build
/// from before the move must still open them. A fork's build accepts only its own repository.
const ALSO: &[&str] = match option_env!("DRUSITE_RELEASES_REPO") {
    Some(_) => &[],
    None => &["drusitehq/drusite"],
};

/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A semantic version: `1.2.3`, `1.2.3-alpha.7`. Build metadata (`+…`) is ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('v');
        let s = s.split_once('+').map_or(s, |(v, _)| v);
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, p.split('.').map(str::to_owned).collect()),
            None => (s, Vec::new()),
        };
        let mut parts = core.split('.');
        let num = |p: Option<&str>| p.and_then(|x| (!x.is_empty()).then(|| x.parse().ok())?);
        let v = Self {
            major: num(parts.next())?,
            minor: num(parts.next())?,
            patch: num(parts.next())?,
            pre,
        };
        if parts.next().is_some() || v.pre.iter().any(String::is_empty) {
            return None;
        }
        Some(v)
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    /// Whether two versions are the same major.minor: always compatible with each other.
    pub fn same_minor(&self, other: &Self) -> bool {
        self.major == other.major && self.minor == other.minor
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    /// Semver order: a pre-release sorts below its release, and identifiers compare
    /// numerically when both are numbers, else as text, with numbers first.
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let o = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

/// A file attached to a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u32,
}

/// A release of Drusite on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    /// Without the `v`.
    pub version: String,
    pub prerelease: bool,
    /// Its notes, in Markdown.
    pub notes: String,
    /// Its page on GitHub.
    pub url: String,
    /// When it was published, as GitHub says it (RFC 3339).
    pub published: String,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == name)
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    /// This app's version.
    pub current: String,
    /// The release to update to, if there's a newer one on this channel.
    pub update: Option<Release>,
    /// How this platform takes an update: `inApp` (download, install and restart), `download`
    /// (a file to install by hand), or `notes` (nothing to install here: iOS).
    pub install: String,
    /// The file `download` points at, when there is one for this platform.
    pub download: Option<Asset>,
}

/// GitHub's view of a release, the parts read here.
#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// The releases in a GitHub API answer (`GET /repos/{repo}/releases`).
pub fn parse_releases(json: &str) -> Result<Vec<Release>, serde_json::Error> {
    let list: Vec<GitHubRelease> = serde_json::from_str(json)?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = r.tag_name.strip_prefix('v')?;
            Version::parse(v)?;
            Some(Release {
                version: v.to_owned(),
                // A tag with a pre-release part is one, whatever the flag says.
                prerelease: r.prerelease || v.contains('-'),
                notes: r.body.unwrap_or_default(),
                url: r.html_url,
                published: r.published_at.unwrap_or_default(),
                assets: r
                    .assets
                    .into_iter()
                    .map(|a| Asset {
                        name: a.name,
                        url: a.browser_download_url,
                        size: u32::try_from(a.size).unwrap_or(u32::MAX),
                    })
                    .collect(),
            })
        })
        .collect())
}

/// The release to offer: the highest above `current` on the channel. On the stable channel a
/// pre-release is never offered; on the pre-release channel both are.
pub fn choose<'a>(
    releases: &'a [Release],
    current: &str,
    prereleases: bool,
) -> Option<&'a Release> {
    let now = Version::parse(current)?;
    releases
        .iter()
        .filter(|r| prereleases || !r.prerelease)
        .filter_map(|r| Some((Version::parse(&r.version)?, r)))
        .filter(|(v, _)| *v > now)
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, r)| r)
}

/// Whether `url` is one of this repository's pages or files on GitHub: the only links the
/// app opens for Check for Updates.
pub fn is_release_link(url: &str) -> bool {
    let ours = |repo: &str| {
        url.strip_prefix("https://github.com/")
            .and_then(|rest| rest.strip_prefix(repo))
            .is_some_and(|rest| rest.starts_with('/'))
    };
    (ours(REPO) || ALSO.iter().any(|r| ours(r)))
        && !url.contains("..")
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~%?=&+:".contains(&b))
}

/// The platform this build runs on, as the release's files name it. Arch is its own: it takes
/// the release's pacman package rather than the .deb.
pub fn platform() -> &'static str {
    if cfg!(target_os = "linux") && std::path::Path::new("/etc/arch-release").exists() {
        "arch"
    } else if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "other"
    }
}

/// How `release` is taken on this platform, and the file to download when it's by hand.
/// `self_update` says whether this install can update itself (the desktop app's updater is
/// there and works for how it was installed).
pub fn how(release: &Release, platform: &str, self_update: bool) -> (String, Option<Asset>) {
    let v = &release.version;
    let file = |name: String| release.asset(&name).cloned();
    match platform {
        "macos" | "windows" if self_update => ("inApp".into(), None),
        "linux" if self_update => ("inApp".into(), None),
        "macos" => (
            "download".into(),
            file(format!("Drusite-{v}-macos-universal.dmg")),
        ),
        "windows" => (
            "download".into(),
            file(format!("Drusite-{v}-windows-x64-setup.exe")),
        ),
        "linux" => ("download".into(), file(format!("drusite_{v}_amd64.deb"))),
        "arch" => (
            "download".into(),
            file(format!("drusite-{v}-x86_64.pkg.tar.zst")),
        ),
        "android" => ("download".into(), file(format!("drusite-{v}-arm64.apk"))),
        _ => ("notes".into(), None),
    }
}

/// Makes sure TLS has its crypto provider, for HTTP clients that bring none (the updater's).
#[cfg(feature = "ai")]
pub fn tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Checks GitHub for a newer release.
#[cfg(feature = "ai")]
pub async fn check(
    prereleases: bool,
    self_update: bool,
) -> Result<UpdateCheck, crate::api::ApiError> {
    use crate::api::{ApiError, ErrorCode};
    let http = crate::ai::http()?;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let res = http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", concat!("Drusite/", env!("CARGO_PKG_VERSION")))
        .send()
        .await
        .map_err(|e| {
            ApiError::new(
                ErrorCode::Account,
                format!("GitHub couldn't be reached: {e}"),
            )
        })?;
    if !res.status().is_success() {
        return Err(ApiError::new(
            ErrorCode::Account,
            format!("GitHub answered {}", res.status()),
        ));
    }
    let body = res
        .text()
        .await
        .map_err(|e| ApiError::new(ErrorCode::Account, e.to_string()))?;
    let releases = parse_releases(&body).map_err(|e| {
        ApiError::new(
            ErrorCode::Account,
            format!("GitHub's answer didn't make sense: {e}"),
        )
    })?;
    let update = choose(&releases, VERSION, prereleases).cloned();
    let (install, download) = match &update {
        Some(r) => how(r, platform(), self_update),
        None => ("notes".into(), None),
    };
    Ok(UpdateCheck {
        current: VERSION.to_owned(),
        update,
        install,
        download,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_sort_as_semver_says() {
        let order = [
            "0.1.0-alpha.2",
            "0.1.0-alpha.7",
            "0.1.0-alpha.10",
            "0.1.0-beta",
            "0.1.0-rc.1",
            "0.1.0",
            "0.1.1",
            "1.0.0-alpha.1",
            "1.0.0",
            "1.0.1",
            "1.10.0",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("v1.2.3+build.5"), v("1.2.3"));
        for bad in ["", "1", "1.2", "1.2.x", "1.2.3.4", "1.2.3-", "1.2.3-a..b"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
    }

    const ANSWER: &str = r#"[
      {"tag_name": "v1.1.0-beta.1", "draft": false, "prerelease": true, "body": "Beta", "html_url": "https://github.example/r/b1", "published_at": "2026-12-20T00:00:00Z", "assets": []},
      {"tag_name": "v1.2.0", "draft": true, "prerelease": false, "body": "Draft", "html_url": "https://github.example/r/d", "assets": []},
      {"tag_name": "v1.0.1", "draft": false, "prerelease": false, "body": "Fixes", "html_url": "https://github.example/r/101", "published_at": "2026-12-10T00:00:00Z",
       "assets": [{"name": "drusite-1.0.1-arm64.apk", "browser_download_url": "https://github.example/d/apk", "size": 1234}]},
      {"tag_name": "nightly", "draft": false, "prerelease": true, "html_url": "https://github.example/r/n", "assets": []},
      {"tag_name": "v1.0.0", "draft": false, "prerelease": false, "body": "1.0", "html_url": "https://github.example/r/100", "assets": []}
    ]"#;

    #[test]
    fn the_channel_decides_what_is_offered() {
        let all = parse_releases(ANSWER).unwrap();
        // Drafts and tags that aren't versions are skipped.
        assert_eq!(all.len(), 3);
        assert_eq!(choose(&all, "1.0.0", false).unwrap().version, "1.0.1");
        assert_eq!(choose(&all, "1.0.0", true).unwrap().version, "1.1.0-beta.1");
        // Never the same or older.
        assert!(choose(&all, "1.0.1", false).is_none());
        assert!(choose(&all, "2.0.0", true).is_none());
        // An alpha of 1.1 on the stable channel isn't offered 1.0.1.
        assert!(choose(&all, "1.1.0-alpha.1", false).is_none());
        // An alpha of 1.0 is offered the 1.0 releases.
        assert_eq!(
            choose(&all, "1.0.0-alpha.7", false).unwrap().version,
            "1.0.1"
        );
    }

    #[test]
    fn only_release_links_are_opened() {
        assert!(is_release_link(&format!(
            "https://github.com/{REPO}/releases/tag/v1.0.0"
        )));
        assert!(!is_release_link("https://github.com/someone/else/releases"));
        // A repository whose name only starts with ours isn't ours.
        assert!(!is_release_link(&format!(
            "https://github.com/{REPO}-evil/releases"
        )));
        for also in ALSO {
            assert!(is_release_link(&format!(
                "https://github.com/{also}/releases/download/v1.3.1/drusite-1.3.1-arm64.apk"
            )));
            assert!(!is_release_link(&format!(
                "https://github.com/{also}-evil/releases"
            )));
        }
        assert!(!is_release_link(&format!(
            "https://github.com/{REPO}/../../x"
        )));
        assert!(!is_release_link(&format!(
            "http://github.com/{REPO}/releases"
        )));
        assert!(!is_release_link(&format!(
            "https://github.com/{REPO}/\"><x"
        )));
    }

    #[test]
    fn each_platform_takes_an_update_its_own_way() {
        let all = parse_releases(ANSWER).unwrap();
        let r = choose(&all, "1.0.0", false).unwrap();
        assert_eq!(how(r, "macos", true).0, "inApp");
        let (kind, file) = how(r, "android", false);
        assert_eq!(kind, "download");
        assert_eq!(file.unwrap().url, "https://github.example/d/apk");
        assert_eq!(how(r, "ios", false), ("notes".into(), None));
        // A Linux install that can't update itself gets the file, if the release has one.
        assert_eq!(how(r, "linux", false), ("download".into(), None));
        assert_eq!(how(r, "arch", false), ("download".into(), None));
    }
}
