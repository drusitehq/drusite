// SPDX-License-Identifier: AGPL-3.0-or-later

//! Checking a provider's address as typed, with messages that say what's wrong and how to fix
//! it. The UI's in-memory core (`ui/src/core/address.ts`) gives the same messages.

use url::Url;

/// What's wrong with an address, and the address that was probably meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressProblem {
    pub message: String,
    pub suggestion: Option<String>,
}

impl std::fmt::Display for AddressProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn problem(message: impl Into<String>, suggestion: Option<String>) -> AddressProblem {
    AddressProblem {
        message: message.into(),
        suggestion,
    }
}

/// Checks an address typed for a provider: `https://` or `http://`, a host, no spaces.
pub fn check_address(typed: &str) -> Result<Url, AddressProblem> {
    let s = typed.trim();
    if s.is_empty() {
        return Err(problem(
            "Type the provider's address, such as https://example.com/v1.",
            None,
        ));
    }
    if s.chars().any(char::is_whitespace) {
        return Err(problem("The address has a space in it.", None));
    }
    let lower = s.to_ascii_lowercase();
    for scheme in ["https", "http"] {
        // "https//host", "https:/host", "https:host"
        for broken in [
            format!("{scheme}//"),
            format!("{scheme}:/"),
            format!("{scheme}:"),
        ] {
            if lower.starts_with(&broken) && !lower.starts_with(&format!("{scheme}://")) {
                let rest = s[broken.len()..].trim_start_matches('/');
                let fixed = format!("{scheme}://{rest}");
                let what = if broken.ends_with("//") {
                    format!("The address is missing a colon after {scheme}.")
                } else {
                    format!("The address needs two slashes after {scheme}:.")
                };
                return Err(problem(
                    format!("{what} Did you mean {fixed}?"),
                    Some(fixed),
                ));
            }
        }
    }
    match lower.split_once("://") {
        Some(("https" | "http", _)) => {}
        Some(_) => {
            return Err(problem("Addresses start with https:// or http://.", None));
        }
        None => {
            let fixed = format!("https://{}", s.trim_start_matches('/'));
            return Err(problem(
                format!("Addresses start with https:// or http://. Did you mean {fixed}?"),
                Some(fixed),
            ));
        }
    }
    let url = Url::parse(s).map_err(|_| {
        problem(
            format!("“{s}” isn't a web address. Addresses look like https://example.com/v1."),
            None,
        )
    })?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(problem(
            "The address has no server name after https://.",
            None,
        ));
    }
    Ok(url)
}

/// Whether a plain-http address goes over the internet, where a key would travel unencrypted.
pub fn unencrypted_warning(url: &Url) -> Option<&'static str> {
    if url.scheme() != "http" {
        return None;
    }
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Some(url::Host::Domain(d)) => {
            let d = d.to_ascii_lowercase();
            d == "localhost"
                || !d.contains('.')
                || [
                    ".local",
                    ".lan",
                    ".internal",
                    ".home.arpa",
                    ".svc",
                    ".localhost",
                ]
                .iter()
                .any(|s| d.ends_with(s))
                || d.ends_with(".cluster.local")
        }
        None => true,
    };
    (!local).then_some(
        "Your key will be sent unencrypted. Use https:// unless this is on your own network.",
    )
}

/// Whether a host name only means something inside its own network (a cluster, a home
/// network), so another network can't find it.
pub fn is_network_only_name(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    [
        ".cluster.local",
        ".svc",
        ".internal",
        ".lan",
        ".local",
        ".home.arpa",
    ]
    .iter()
    .any(|s| h.ends_with(s))
        || (!h.contains('.') && h != "localhost" && h.parse::<std::net::IpAddr>().is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(s: &str) -> AddressProblem {
        match check_address(s) {
            Err(e) => e,
            Ok(u) => panic!("{s} was taken as {u}"),
        }
    }

    #[test]
    fn mistakes_are_named_and_fixed() {
        let e = err("https//ai.example.com/v1");
        assert_eq!(
            e.message,
            "The address is missing a colon after https. Did you mean https://ai.example.com/v1?"
        );
        assert_eq!(e.suggestion.as_deref(), Some("https://ai.example.com/v1"));
        assert_eq!(
            err("http:/localhost:11434/v1").suggestion.as_deref(),
            Some("http://localhost:11434/v1")
        );
        let e = err("ai.example.com/v1");
        assert!(
            e.message
                .starts_with("Addresses start with https:// or http://.")
        );
        assert_eq!(e.suggestion.as_deref(), Some("https://ai.example.com/v1"));
        assert_eq!(
            err("ftp://x.example").message,
            "Addresses start with https:// or http://."
        );
        assert_eq!(
            err("https://ai.example.com /v1").message,
            "The address has a space in it."
        );
        assert!(check_address("https://ai.example.com/v1").is_ok());
        assert!(check_address(" http://localhost:11434/v1 ").is_ok());
        assert!(check_address("HTTPS://Example.com").is_ok());
    }

    #[test]
    fn warnings_and_network_only_names() {
        let u = |s: &str| Url::parse(s).unwrap_or_else(|e| panic!("{e}"));
        assert!(unencrypted_warning(&u("http://api.example.com/v1")).is_some());
        assert!(unencrypted_warning(&u("http://localhost:11434/v1")).is_none());
        assert!(unencrypted_warning(&u("http://192.168.1.5:8000/v1")).is_none());
        assert!(unencrypted_warning(&u("http://gateway.ai.svc.cluster.local:4000/v1")).is_none());
        assert!(unencrypted_warning(&u("https://api.example.com/v1")).is_none());
        assert!(is_network_only_name("gateway.ai.svc.cluster.local"));
        assert!(is_network_only_name("nas.lan"));
        assert!(is_network_only_name("ollama"));
        assert!(!is_network_only_name("api.openai.com"));
        assert!(!is_network_only_name("localhost"));
    }
}
