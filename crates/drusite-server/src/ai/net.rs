// SPDX-License-Identifier: AGPL-3.0-or-later

//! The HTTP clients the server calls AI providers with.
//!
//! Server providers are the owner's own, so they may be anywhere. Providers people add to their
//! account are another matter on a shared server: an address pointing at the server's own
//! network would let anyone use the server to reach it. With `[ai.accounts] reach = "public"`,
//! their client resolves names itself and refuses private, loopback, link-local and other
//! special addresses (so a name that later resolves somewhere private is caught too), refuses
//! such IP addresses written directly, and follows no redirects.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

use crate::config::Reach;

/// A client for a provider the server's owner configured.
pub fn owner_client() -> reqwest::Result<reqwest::Client> {
    // No overall timeout: an answer streams as long as it takes, within [ask] timeout_secs.
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
}

/// A client for providers in people's accounts.
pub fn account_client(reach: Reach) -> reqwest::Result<reqwest::Client> {
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none());
    match reach {
        Reach::Any => builder.build(),
        Reach::Public => builder.dns_resolver(Arc::new(PublicOnly)).build(),
    }
}

/// Why an account provider's address may not be called, if it may not.
pub fn refused(url: &Url, reach: Reach) -> Option<String> {
    if reach == Reach::Any {
        return None;
    }
    let private = match url.host()? {
        Host::Ipv4(ip) => !is_public(IpAddr::V4(ip)),
        Host::Ipv6(ip) => !is_public(IpAddr::V6(ip)),
        Host::Domain(d) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost"
                || [
                    ".localhost",
                    ".local",
                    ".internal",
                    ".lan",
                    ".home.arpa",
                    ".svc",
                ]
                .iter()
                .any(|s| d.ends_with(s))
        }
    };
    private.then(|| PRIVATE.to_owned())
}

pub const PRIVATE: &str = "Your server only calls public addresses for your own providers. Keep \
     this one on this device, or ask the server's owner to allow private addresses ([ai.accounts] \
     reach = \"any\").";

/// Whether an address is on the public internet.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(v4) = ip.to_ipv4_mapped() {
                return is_public_v4(v4);
            }
            let s = ip.segments();
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                // Unique local (fc00::/7) and link-local (fe80::/10).
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                // NAT64 (64:ff9b::/96) can reach IPv4 inside; documentation (2001:db8::/32).
                || (s[0] == 0x64 && s[1] == 0xff9b)
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || ip == Ipv6Addr::UNSPECIFIED)
        }
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // 0.0.0.0/8, carrier-grade NAT 100.64.0.0/10, 192.0.0.0/24, benchmarking 198.18.0.0/15,
        // reserved 240.0.0.0/4.
        || o[0] == 0
        || (o[0] == 100 && (o[1] & 0xc0) == 64)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 198 && (o[1] & 0xfe) == 18)
        || o[0] >= 240)
}

/// Resolves a name and keeps only public addresses.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err(PRIVATE.into());
            }
            let addrs: Addrs = Box::new(found.into_iter());
            Ok(addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses_are_refused() {
        for ip in [
            "10.0.0.1",
            "172.16.4.4",
            "192.168.1.10",
            "127.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
        ] {
            assert!(
                !is_public(ip.parse().unwrap_or_else(|e| panic!("{e}"))),
                "{ip}"
            );
        }
        for ip in ["1.1.1.1", "8.8.8.8", "2606:4700:4700::1111"] {
            assert!(
                is_public(ip.parse().unwrap_or_else(|e| panic!("{e}"))),
                "{ip}"
            );
        }
        let url = |u: &str| Url::parse(u).unwrap_or_else(|e| panic!("{e}"));
        assert!(refused(&url("http://10.1.2.3:4000/v1"), Reach::Public).is_some());
        assert!(refused(&url("http://litellm.ai.svc:4000/v1"), Reach::Public).is_some());
        assert!(refused(&url("http://localhost:11434/v1"), Reach::Public).is_some());
        assert!(refused(&url("https://api.openai.com/v1"), Reach::Public).is_none());
        assert!(refused(&url("http://10.1.2.3:4000/v1"), Reach::Any).is_none());
    }
}
