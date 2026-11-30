// SPDX-License-Identifier: AGPL-3.0-or-later

//! Which links in a page the apps will open, outside Drusite, when the person clicks one.
//!
//! Pages can come from anyone: an import, a shared workspace, an agent. So the apps open only
//! web pages and email addresses (`http`, `https`, `mailto`), never a `file:` path, a custom
//! scheme that starts another program, or `javascript:`. The UI shows the address before it
//! opens, and opens it only on the person's own click.

use url::Url;

/// The schemes a link in a page may open with.
pub const WEB_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

/// `url` as the apps would open it, or `None` if they won't.
///
/// A web address needs a host and may not carry a user name or password before it
/// (`https://bank.example@evil.example/` reads as one site and goes to another).
pub fn web_link(url: &str) -> Option<Url> {
    let parsed = Url::parse(url.trim()).ok()?;
    match parsed.scheme() {
        "http" | "https" => {
            let ok = parsed.host_str().is_some_and(|h| !h.is_empty())
                && parsed.username().is_empty()
                && parsed.password().is_none();
            ok.then_some(parsed)
        }
        "mailto" => (!parsed.path().is_empty()).then_some(parsed),
        _ => None,
    }
}

/// Whether the apps would open `url`.
pub fn is_web_link(url: &str) -> bool {
    web_link(url).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_web_pages_and_email() {
        for url in [
            "https://docs.drusite.pranavajk.com/using/pages.html",
            "http://example.com",
            "HTTPS://Example.com/a?b=c#d",
            "  https://example.com/  ",
            "mailto:someone@example.com",
            "mailto:someone@example.com?subject=Hi",
        ] {
            assert!(is_web_link(url), "{url} should open");
        }
    }

    #[test]
    fn refuses_everything_else() {
        for url in [
            "",
            "example.com",
            "/relative/path",
            "drusite:page/01J0000000000000000000000",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "ftp://example.com/",
            "vscode://file/etc/passwd",
            "tel:+15555550100",
            "smb://server/share",
            "http://",
            "https://user:pass@example.com/",
            "https://bank.example@evil.example/",
            "mailto:",
        ] {
            assert!(!is_web_link(url), "{url} should be refused");
        }
    }
}
