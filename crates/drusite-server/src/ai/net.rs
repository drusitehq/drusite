// SPDX-License-Identifier: AGPL-3.0-or-later

//! The HTTP clients the server calls AI providers with, and other addresses people give it (their
//! calendars).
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

/// What every client for addresses people give starts from: names resolve only within `reach`.
/// An address written as an IP doesn't go through the resolver, so [`refused`] has to be asked
/// too, before each request.
fn reaching(reach: Reach) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder().connect_timeout(Duration::from_secs(10));
    match reach {
        Reach::Any => builder,
        Reach::Public => builder.dns_resolver(Arc::new(PublicOnly)),
    }
}

/// A client for providers in people's accounts.
pub fn account_client(reach: Reach) -> reqwest::Result<reqwest::Client> {
    reaching(reach)
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// A client for addresses people give, or a server they gave names in turn. It checks each one
/// against its reach as the request is made, and each redirect, so there's no calling one that
/// was only checked long ago, or never.
#[derive(Debug, Clone)]
pub struct Outbound {
    client: reqwest::Client,
    reach: Reach,
}

impl Outbound {
    pub fn new(reach: Reach, agent: &str) -> reqwest::Result<Self> {
        let client = reaching(reach)
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 5 {
                    attempt.error("too many redirects")
                } else if let Some(why) = refused(attempt.url(), reach) {
                    attempt.error(why)
                } else {
                    attempt.follow()
                }
            }))
            // The address itself may be the secret: a redirect's target isn't told it.
            .referer(false)
            .user_agent(agent)
            .build()?;
        Ok(Self { client, reach })
    }

    /// A request to `url`, or `None` if it's out of reach.
    pub fn request(&self, method: reqwest::Method, url: &Url) -> Option<reqwest::RequestBuilder> {
        refused(url, self.reach)
            .is_none()
            .then(|| self.client.request(method, url.clone()))
    }
}

/// Whether a request failed because the address, or what its name resolved to, is out of reach.
pub fn was_refused(error: &reqwest::Error) -> bool {
    let mut cause: Option<&dyn std::error::Error> = Some(error);
    while let Some(e) = cause {
        if e.to_string().contains(PRIVATE) {
            return true;
        }
        cause = e.source();
    }
    false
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
        Box::pin(async move { only_public(tokio::net::lookup_host((host.as_str(), 0)).await?) })
    }
}

/// The public addresses of those a name resolved to, or the refusal when there are none.
fn only_public(
    found: impl Iterator<Item = SocketAddr>,
) -> Result<Addrs, Box<dyn std::error::Error + Send + Sync>> {
    let found: Vec<SocketAddr> = found.filter(|a| is_public(a.ip())).collect();
    if found.is_empty() {
        return Err(PRIVATE.into());
    }
    Ok(Box::new(found.into_iter()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name that resolves to this machine, as a public-looking name can on a home network
    /// (split DNS), through the public-only filter.
    struct ResolvesPrivately;

    impl Resolve for ResolvesPrivately {
        fn resolve(&self, _: Name) -> Resolving {
            Box::pin(async { only_public(std::iter::once(SocketAddr::from(([127, 0, 0, 1], 0)))) })
        }
    }

    /// Refused while resolving, it's reported as the private address it is, not as a name that
    /// can't be found.
    #[tokio::test]
    async fn a_public_name_on_a_private_address_says_why_it_is_refused() {
        let client = reqwest::Client::builder()
            .dns_resolver(Arc::new(ResolvesPrivately))
            .build()
            .unwrap();
        let base = Url::parse("https://ai.example.com/v1").unwrap();
        assert!(refused(&base, Reach::Public).is_none(), "it looks public");
        let provider = drusite_ai::Provider::new(
            client,
            drusite_ai::Kind::OpenAiCompatible,
            Some(&base),
            None,
        )
        .unwrap();
        let said = provider.models().await.unwrap_err().to_string();
        assert!(
            said.contains("ai.example.com is on a private network address")
                && said.contains("reach = \"any\""),
            "{said}"
        );
    }

    /// The same for the other addresses people give, which are checked as they're called too.
    #[tokio::test]
    async fn outbound_calls_go_only_within_reach() {
        let get =
            |out: &Outbound, u: &str| out.request(reqwest::Method::GET, &Url::parse(u).unwrap());
        let out = Outbound::new(Reach::Public, "test").unwrap();
        assert!(get(&out, "http://10.0.0.1/").is_none());
        assert!(get(&out, "http://169.254.169.254/latest/").is_none());
        // Past that check, a name that resolves here is refused as it's resolved.
        let error = out
            .client
            .get("http://localhost:9/")
            .send()
            .await
            .unwrap_err();
        assert!(was_refused(&error), "{error:?}");
        let out = Outbound::new(Reach::Any, "test").unwrap();
        assert!(get(&out, "http://10.0.0.1/").is_some());
    }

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
