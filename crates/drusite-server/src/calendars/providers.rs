// SPDX-License-Identifier: AGPL-3.0-or-later

//! Talking to calendar services: Google Calendar and Microsoft Graph (OAuth), CalDAV (Nextcloud,
//! iCloud, Fastmail, Radicale…), and calendar feeds (webcal/ICS). Each lists its calendars and
//! the events in a range, as [`Event`]s.

use std::sync::Arc;

use jiff::Timestamp;
use quick_xml::events::Event as Xml;
use reqwest::{Client, Method, Response, StatusCode};
use serde::Deserialize;
use tokio::sync::Semaphore;
use url::{Host, Url};

use super::ical::{self, Budget, TooMuch, When};
use crate::ai::net::{Outbound, was_refused};

/// The longest answer read, in bytes. A feed of many years of events is a few megabytes.
const MAX_ANSWER: usize = 16 * 1024 * 1024;
/// How deep a CalDAV answer's XML may nest (they go about ten deep), and how many elements and
/// attributes it may have.
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 300_000;
/// The most calendars one account shows.
const MAX_CALENDARS: usize = 500;

/// An event, as the apps get it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// Stable across fetches: the calendar, the event, and which occurrence.
    pub id: String,
    pub title: String,
    /// RFC 3339 for a time; `YYYY-MM-DD` for an all-day event.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: Option<String>,
    pub attendees: Vec<Attendee>,
    /// A video call's address, when the event has one.
    pub meeting_url: Option<String>,
    /// The event in its own calendar's app, when there is one.
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attendee {
    pub name: Option<String>,
    pub email: Option<String>,
}

/// A calendar an account has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The provider's ID for it (Google's, Graph's, or a CalDAV collection's address).
    pub remote: String,
    pub name: String,
    /// `#rrggbb`, when the provider says.
    pub color: Option<String>,
}

/// Why a call to a provider failed, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderError {
    /// The sign-in or password stopped working: connect again.
    #[error("{0}")]
    SignIn(String),
    #[error("{0}")]
    Failed(String),
}

fn failed(e: impl std::fmt::Display) -> ProviderError {
    ProviderError::Failed(e.to_string())
}

impl From<TooMuch> for ProviderError {
    fn from(e: TooMuch) -> Self {
        failed(e)
    }
}

/// An address the server's settings keep it from calling.
pub(super) const OUT_OF_REACH: &str = "That address is on a private network, and this server only \
     calls public addresses. Its admin can allow private ones with [calendars] reach = \"any\".";

/// Why a request failed, in words. Never `reqwest`'s own, which name the address: a feed's is as
/// good as a password, and this goes to the log and the database.
pub(super) fn no_answer(who: &str, e: &reqwest::Error) -> ProviderError {
    if was_refused(e) {
        return failed(OUT_OF_REACH);
    }
    let why = if e.is_timeout() {
        "it took too long"
    } else if e.is_connect() {
        "no connection could be made"
    } else if e.is_redirect() {
        "it redirects too many times"
    } else {
        "the connection failed"
    };
    failed(format!("{who} didn't answer: {why}."))
}

/// An answer's body, up to [`MAX_ANSWER`].
async fn body(mut r: Response) -> Result<Vec<u8>, ProviderError> {
    let too_long = || failed("The calendar's answer is too long to read.");
    let length = usize::try_from(r.content_length().unwrap_or(0)).unwrap_or(usize::MAX);
    if length > MAX_ANSWER {
        return Err(too_long());
    }
    let mut out = Vec::with_capacity(length);
    while let Some(part) = r.chunk().await.map_err(|e| no_answer("The calendar", &e))? {
        if out.len() + part.len() > MAX_ANSWER {
            return Err(too_long());
        }
        out.extend_from_slice(&part);
    }
    Ok(out)
}

async fn text(r: Response) -> Result<String, ProviderError> {
    let body = body(r).await?;
    Ok(String::from_utf8(body)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

pub(super) async fn json<T: serde::de::DeserializeOwned>(r: Response) -> Result<T, ProviderError> {
    serde_json::from_slice(&body(r).await?).map_err(failed)
}

/// Runs `f`, which reads what a calendar answered, off the async threads and only a couple at a
/// time on the whole server: how much work and memory it takes is up to the calendar.
async fn reading<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ProviderError> + Send + 'static,
) -> Result<T, ProviderError> {
    static ROOM: Semaphore = Semaphore::const_new(2);
    let place = ROOM.acquire().await.map_err(failed)?;
    tokio::task::spawn_blocking(move || {
        // Kept until it's done, even if whoever asked has gone.
        let _place = place;
        f()
    })
    .await
    .map_err(|_| failed("The calendar couldn't be read."))?
}

/// A video call's address in free text: the first Meet, Zoom, Teams, Webex or Jitsi link.
pub fn meeting_link(text: &str) -> Option<String> {
    const HOSTS: [&str; 6] = [
        "meet.google.com",
        "zoom.us",
        "teams.microsoft.com",
        "teams.live.com",
        "webex.com",
        "meet.jit.si",
    ];
    text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"')
        .filter(|w| w.starts_with("https://"))
        .find(|w| {
            Url::parse(w)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .is_some_and(|h| {
                    HOSTS
                        .iter()
                        .any(|x| h == *x || h.ends_with(&format!(".{x}")))
                })
        })
        .map(|w| w.trim_end_matches(['.', ',', ')', ';']).to_owned())
}

fn rfc3339(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn from_occurrence(prefix: &str, o: ical::Occurrence) -> Event {
    let (start, all_day) = match o.start {
        When::Day(d) => (d.to_string(), true),
        When::At(t) => (rfc3339(t), false),
    };
    let end = match o.end {
        When::Day(d) => d.to_string(),
        When::At(t) => rfc3339(t),
    };
    let meeting_url = o
        .url
        .as_deref()
        .and_then(meeting_link)
        .or_else(|| o.location.as_deref().and_then(meeting_link))
        .or_else(|| o.description.as_deref().and_then(meeting_link));
    Event {
        id: format!("{prefix}:{}:{start}", o.uid),
        title: if o.title.trim().is_empty() {
            "Untitled event".to_owned()
        } else {
            o.title
        },
        start,
        end,
        all_day,
        location: o.location,
        attendees: o
            .attendees
            .into_iter()
            .map(|(name, email)| Attendee { name, email })
            .collect(),
        meeting_url,
        link: o.url.filter(|u| u.starts_with("https://")),
    }
}

// ---- XML, as CalDAV answers in it ----------------------------------------------------------------

/// An element: its local name, text, and children.
#[derive(Debug, Default, Clone)]
pub(crate) struct Node {
    pub(crate) name: String,
    /// Attributes, by local name.
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) text: String,
    pub(crate) children: Vec<Node>,
}

/// An element, counted against `left` with its attributes.
fn element(e: &quick_xml::events::BytesStart<'_>, left: &mut usize) -> Result<Node, ProviderError> {
    let mut count = || {
        *left = left
            .checked_sub(1)
            .ok_or_else(|| failed("the server's answer is too long to read"))?;
        Ok::<(), ProviderError>(())
    };
    count()?;
    let mut attrs = Vec::new();
    // Without its check for repeats, which looks at every attribute before for each one.
    for a in e.attributes().with_checks(false).filter_map(Result::ok) {
        count()?;
        attrs.push((a.key.local_name().as_ref().to_owned(), a.value.to_string()));
    }
    Ok(Node {
        name: e.local_name().as_ref().to_owned(),
        attrs,
        ..Node::default()
    })
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn all(&self, name: &str) -> impl Iterator<Item = &Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The first element called `name` anywhere below.
    fn find(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|c| {
            if c.name == name {
                Some(c)
            } else {
                c.find(name)
            }
        })
    }
}

pub(crate) fn parse_xml(xml: &str) -> Result<Node, ProviderError> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut stack: Vec<Node> = vec![Node::default()];
    let mut left = MAX_NODES;
    loop {
        match reader
            .read_event()
            .map_err(|e| failed(format!("the server's answer isn't XML: {e}")))?
        {
            Xml::Start(e) => {
                // Looking through a tree, and freeing it, takes a call per level.
                if stack.len() > MAX_DEPTH {
                    return Err(failed("the server's answer nests too deep to read"));
                }
                stack.push(element(&e, &mut left)?);
            }
            Xml::Empty(e) => {
                let node = element(&e, &mut left)?;
                if let Some(top) = stack.last_mut() {
                    top.children.push(node);
                }
            }
            Xml::End(_) => {
                if stack.len() > 1 {
                    let done = stack.pop().unwrap_or_default();
                    if let Some(top) = stack.last_mut() {
                        top.children.push(done);
                    }
                }
            }
            Xml::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text
                        .push_str(&t.xml_content(quick_xml::XmlVersion::Implicit1_0));
                }
            }
            Xml::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.into_inner());
                }
            }
            Xml::GeneralRef(r) => {
                if let Some(top) = stack.last_mut() {
                    let c = match r.resolve_char_ref() {
                        Ok(Some(c)) => Some(c),
                        _ => match &*r {
                            "amp" => Some('&'),
                            "lt" => Some('<'),
                            "gt" => Some('>'),
                            "quot" => Some('"'),
                            "apos" => Some('\''),
                            _ => None,
                        },
                    };
                    top.text.extend(c);
                }
            }
            Xml::Eof => break,
            _ => {}
        }
    }
    Ok(stack.into_iter().next().unwrap_or_default())
}

// ---- CalDAV -------------------------------------------------------------------------------------

/// Whether the password someone gave for the server at `typed` may go to `to`, which that server
/// named. To the same origin, or over https to the same host or one in the same domain: iCloud's
/// `caldav.icloud.com` sends each account on to its own `p42-caldav.icloud.com`.
pub(super) fn same_service(typed: &Url, to: &Url) -> bool {
    if typed.origin() == to.origin() {
        return true;
    }
    if to.scheme() != "https" {
        return false;
    }
    let (Some(Host::Domain(typed)), Some(Host::Domain(to))) = (typed.host(), to.host()) else {
        return typed.host() == to.host();
    };
    // The domain a host is in, unless that's a bare suffix such as `com` or `co.uk`.
    let domain = match typed.split_once('.') {
        Some((_, rest)) => match rest.split('.').collect::<Vec<_>>().as_slice() {
            [_] => typed,
            [second, top] if top.len() == 2 && second.len() <= 3 => typed,
            _ => rest,
        },
        None => typed,
    };
    to == domain
        || to
            .strip_suffix(domain)
            .is_some_and(|sub| sub.ends_with('.'))
}

/// How to reach a CalDAV account.
#[derive(Debug, Clone)]
pub struct Dav<'a> {
    pub http: &'a Outbound,
    /// The address the person gave: their password goes only there (see [`same_service`]).
    pub base: Url,
    pub username: &'a str,
    pub password: &'a str,
}

impl Dav<'_> {
    async fn call(
        &self,
        method: &str,
        url: &Url,
        depth: &str,
        body: String,
    ) -> Result<(Url, String), ProviderError> {
        let method = Method::from_bytes(method.as_bytes()).map_err(failed)?;
        let host = url.host_str().unwrap_or("The server");
        // Every address but the first is one the server named, now or when it was saved.
        if !same_service(&self.base, url) {
            return Err(failed(format!(
                "{} sends Drusite on to {host} for its calendars, and your password isn't for \
                 there. Connect with that server's own address instead.",
                self.base.host_str().unwrap_or("The server")
            )));
        }
        let response = self
            .http
            .request(method, url)
            .ok_or_else(|| failed(OUT_OF_REACH))?
            .basic_auth(self.username, Some(self.password))
            .header("Depth", depth)
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(body)
            .send()
            .await
            .map_err(|e| no_answer(host, &e))?;
        let status = response.status();
        let at = response.url().clone();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(ProviderError::SignIn(
                "The server didn't accept the user name and password. With Nextcloud, use an app password (Settings → Security).".to_owned(),
            ));
        }
        if !status.is_success() {
            return Err(failed(format!("{host} answered {status}")));
        }
        Ok((at, text(response).await?))
    }

    /// The account's calendars: the principal, its calendar home, the calendars in it.
    pub async fn calendars(&self) -> Result<Vec<Found>, ProviderError> {
        let principal_body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#;
        let (at, xml) = self
            .call("PROPFIND", &self.base, "0", principal_body.to_owned())
            .await?;
        let principal = reading(move || href_in(&xml, "current-user-principal"))
            .await?
            .ok_or_else(|| failed("That address isn't a CalDAV server (it named no account)."))?;
        let principal = at.join(&principal).map_err(failed)?;
        let home_body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-home-set/></d:prop></d:propfind>"#;
        let (at, xml) = self
            .call("PROPFIND", &principal, "0", home_body.to_owned())
            .await?;
        let home = reading(move || href_in(&xml, "calendar-home-set"))
            .await?
            .ok_or_else(|| failed("The CalDAV server named no calendars."))?;
        let home = at.join(&home).map_err(failed)?;
        let list_body = r#"<?xml version="1.0"?><d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:a="http://apple.com/ns/ical/"><d:prop><d:resourcetype/><d:displayname/><a:calendar-color/><c:supported-calendar-component-set/></d:prop></d:propfind>"#;
        let (at, xml) = self
            .call("PROPFIND", &home, "1", list_body.to_owned())
            .await?;
        reading(move || listed(&at, &xml)).await
    }

    /// The events of calendar `remote` (its address) from `from` to `to`, expanded by the server
    /// where it can.
    pub async fn events(
        &self,
        remote: &str,
        prefix: &str,
        from: Timestamp,
        to: Timestamp,
        budget: &Arc<Budget>,
    ) -> Result<Vec<Event>, ProviderError> {
        let url = Url::parse(remote).map_err(failed)?;
        let f = from.strftime("%Y%m%dT%H%M%SZ").to_string();
        let t = to.strftime("%Y%m%dT%H%M%SZ").to_string();
        let body = format!(
            r#"<?xml version="1.0"?><c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-data><c:expand start="{f}" end="{t}"/></c:calendar-data></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{f}" end="{t}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
        );
        let (_, xml) = self.call("REPORT", &url, "1", body).await?;
        let (prefix, budget) = (prefix.to_owned(), Arc::clone(budget));
        reading(move || {
            let mut out = Vec::new();
            let root = parse_xml(&xml)?;
            let mut stack = vec![&root];
            while let Some(n) = stack.pop() {
                if n.name == "calendar-data" {
                    out.extend(
                        ical::occurrences(&n.text, from, to, &budget)?
                            .into_iter()
                            .map(|o| from_occurrence(&prefix, o)),
                    );
                }
                stack.extend(n.children.iter());
            }
            Ok(out)
        })
        .await
    }
}

/// The address in the property `name` of a CalDAV answer.
fn href_in(xml: &str, name: &str) -> Result<Option<String>, ProviderError> {
    Ok(parse_xml(xml)?
        .find(name)
        .and_then(|p| p.find("href"))
        .map(|h| h.text.trim().to_owned()))
}

/// The calendars of events in the answer from the calendar home at `at`.
fn listed(at: &Url, xml: &str) -> Result<Vec<Found>, ProviderError> {
    let mut out = Vec::new();
    for r in parse_xml(xml)?
        .find("multistatus")
        .into_iter()
        .flat_map(|m| m.all("response"))
    {
        let Some(href) = r.child("href").map(|h| h.text.trim().to_owned()) else {
            continue;
        };
        let props: Vec<&Node> = r.all("propstat").filter_map(|p| p.child("prop")).collect();
        let get = |name: &str| props.iter().find_map(|p| p.child(name));
        let is_calendar = get("resourcetype").is_some_and(|t| t.child("calendar").is_some());
        // A calendar of to-dos only isn't one for events.
        let events = get("supported-calendar-component-set").is_none_or(|s| {
            s.children.is_empty()
                || s.all("comp").any(|c| {
                    c.attr("name")
                        .is_some_and(|n| n.eq_ignore_ascii_case("VEVENT"))
                })
        });
        if !is_calendar || !events {
            continue;
        }
        let url = at.join(&href).map_err(failed)?;
        let name = get("displayname")
            .map(|n| n.text.trim().chars().take(200).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                href.trim_end_matches('/')
                    .rsplit('/')
                    .next()
                    .unwrap_or("Calendar")
                    .to_owned()
            });
        let color = get("calendar-color")
            .map(|c| c.text.trim().chars().take(7).collect::<String>())
            .filter(|c| c.starts_with('#') && c.len() == 7);
        out.push(Found {
            remote: url.to_string(),
            name,
            color,
        });
        if out.len() >= MAX_CALENDARS {
            break;
        }
    }
    Ok(out)
}

/// The CalDAV address of a Nextcloud: its `remote.php/dav`.
pub fn nextcloud_dav(base: &Url) -> Result<Url, ProviderError> {
    let mut b = base.clone();
    if !b.path().ends_with('/') {
        b.set_path(&format!("{}/", b.path()));
    }
    b.join("remote.php/dav/").map_err(failed)
}

/// Nextcloud's Login Flow v2: where the person signs in, and how to wait for it.
#[derive(Debug, Clone, Deserialize)]
pub struct LoginFlow {
    pub poll: Poll,
    pub login: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Poll {
    pub token: String,
    pub endpoint: String,
}

/// What Nextcloud gives once the person has signed in: an app password of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginDone {
    pub server: String,
    pub login_name: String,
    pub app_password: String,
}

pub async fn nextcloud_start(http: &Outbound, base: &Url) -> Result<LoginFlow, ProviderError> {
    let mut b = base.clone();
    if !b.path().ends_with('/') {
        b.set_path(&format!("{}/", b.path()));
    }
    let url = b.join("index.php/login/v2").map_err(failed)?;
    let r = http
        .request(Method::POST, &url)
        .ok_or_else(|| failed(OUT_OF_REACH))?
        .header("User-Agent", "Drusite")
        .send()
        .await
        .map_err(|e| no_answer("Nextcloud", &e))?;
    if !r.status().is_success() {
        return Err(failed(format!(
            "That doesn't look like a Nextcloud (it answered {}).",
            r.status()
        )));
    }
    json(r)
        .await
        .map_err(|_| failed("That doesn't look like a Nextcloud."))
}

/// The app password, once the person has signed in; `None` while they haven't.
pub async fn nextcloud_poll(
    http: &Outbound,
    poll: &Poll,
) -> Result<Option<LoginDone>, ProviderError> {
    let endpoint = Url::parse(&poll.endpoint).map_err(failed)?;
    let r = http
        .request(Method::POST, &endpoint)
        .ok_or_else(|| failed(OUT_OF_REACH))?
        .form(&[("token", poll.token.as_str())])
        .send()
        .await
        .map_err(|e| no_answer("Nextcloud", &e))?;
    match r.status() {
        StatusCode::NOT_FOUND => Ok(None),
        s if s.is_success() => Ok(Some(json(r).await?)),
        s => Err(failed(format!("Nextcloud answered {s}"))),
    }
}

// ---- Calendar feeds -----------------------------------------------------------------------------

/// A feed's address as an `https` (or `http`) URL: `webcal://` reads as `https://`.
pub fn feed_url(typed: &str) -> Result<Url, ProviderError> {
    let t = typed.trim();
    let t = if let Some(rest) = t
        .strip_prefix("webcals://")
        .or_else(|| t.strip_prefix("webcal://"))
    {
        format!("https://{rest}")
    } else {
        t.to_owned()
    };
    let url = Url::parse(&t)
        .map_err(|_| failed("That isn't a calendar's address (https://… or webcal://…)."))?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(failed(
            "A calendar's address starts with https:// or webcal://.",
        ));
    }
    Ok(url)
}

/// A feed's text, checked to be a calendar.
pub async fn feed(http: &Outbound, url: &Url) -> Result<String, ProviderError> {
    let r = http
        .request(Method::GET, url)
        .ok_or_else(|| failed(OUT_OF_REACH))?
        .header("Accept", "text/calendar, */*;q=0.5")
        .send()
        .await
        .map_err(|e| no_answer(url.host_str().unwrap_or("The calendar"), &e))?;
    if r.status() == StatusCode::UNAUTHORIZED || r.status() == StatusCode::FORBIDDEN {
        return Err(ProviderError::SignIn(
            "The calendar's address doesn't work any more; subscribe again with its new one."
                .to_owned(),
        ));
    }
    if !r.status().is_success() {
        return Err(failed(format!(
            "The calendar's address answered {}",
            r.status()
        )));
    }
    let text = text(r).await?;
    if !ical::is_calendar(&text) {
        return Err(failed(
            "That address doesn't give a calendar (an .ics feed).",
        ));
    }
    Ok(text)
}

/// The events in a feed's `text`, for each calendar in `prefixes`.
pub async fn feed_events(
    text: String,
    prefixes: Vec<String>,
    from: Timestamp,
    to: Timestamp,
    budget: &Arc<Budget>,
) -> Result<Vec<Vec<Event>>, ProviderError> {
    let budget = Arc::clone(budget);
    reading(move || {
        prefixes
            .iter()
            .map(|prefix| {
                Ok(ical::occurrences(&text, from, to, &budget)?
                    .into_iter()
                    .map(|o| from_occurrence(prefix, o))
                    .collect())
            })
            .collect()
    })
    .await
}

// ---- Google -------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct GList<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    #[serde(rename = "nextPageToken")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GCalendar {
    id: String,
    summary: Option<String>,
    summary_override: Option<String>,
    background_color: Option<String>,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GEvent {
    id: String,
    status: Option<String>,
    summary: Option<String>,
    location: Option<String>,
    description: Option<String>,
    html_link: Option<String>,
    hangout_link: Option<String>,
    start: Option<GTime>,
    end: Option<GTime>,
    #[serde(default)]
    attendees: Vec<GAttendee>,
    conference_data: Option<GConference>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GTime {
    date: Option<String>,
    date_time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GAttendee {
    email: Option<String>,
    display_name: Option<String>,
    #[serde(default)]
    resource: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GConference {
    #[serde(default)]
    entry_points: Vec<GEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GEntry {
    entry_point_type: Option<String>,
    uri: Option<String>,
}

async fn bearer_json<T: serde::de::DeserializeOwned>(
    http: &Client,
    url: Url,
    token: &str,
    prefer_utc: bool,
) -> Result<T, ProviderError> {
    let mut req = http.get(url).bearer_auth(token);
    if prefer_utc {
        req = req.header("Prefer", "outlook.timezone=\"UTC\"");
    }
    let r = req
        .send()
        .await
        .map_err(|e| no_answer("The calendar", &e))?;
    if r.status() == StatusCode::UNAUTHORIZED {
        return Err(ProviderError::SignIn(
            "The calendar's sign-in stopped working; connect it again.".to_owned(),
        ));
    }
    if !r.status().is_success() {
        return Err(failed(format!("the calendar answered {}", r.status())));
    }
    json(r).await
}

/// A timestamp from RFC 3339 (with or without fractional seconds or an offset).
fn instant(s: &str) -> Option<Timestamp> {
    s.parse::<Timestamp>().ok().or_else(|| {
        s.parse::<jiff::civil::DateTime>()
            .ok()
            .and_then(|d| d.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok())
            .map(|z| z.timestamp())
    })
}

/// Google's API.
pub const GOOGLE_API: &str = "https://www.googleapis.com";
/// Microsoft Graph.
pub const GRAPH_API: &str = "https://graph.microsoft.com";

pub async fn google_calendars(
    http: &Client,
    api: &str,
    token: &str,
) -> Result<Vec<Found>, ProviderError> {
    let url = Url::parse(&format!(
        "{api}/calendar/v3/users/me/calendarList?maxResults=250"
    ))
    .map_err(failed)?;
    let list: GList<GCalendar> = bearer_json(http, url, token, false).await?;
    let mut out: Vec<(bool, Found)> = list
        .items
        .into_iter()
        .map(|c| {
            (
                c.primary,
                Found {
                    name: c
                        .summary_override
                        .or(c.summary)
                        .unwrap_or_else(|| c.id.clone()),
                    remote: c.id,
                    color: c.background_color,
                },
            )
        })
        .collect();
    out.sort_by_key(|(primary, _)| !primary);
    Ok(out.into_iter().map(|(_, f)| f).collect())
}

pub async fn google_events(
    http: &Client,
    api: &str,
    token: &str,
    calendar: &str,
    prefix: &str,
    from: Timestamp,
    to: Timestamp,
) -> Result<Vec<Event>, ProviderError> {
    let mut out = Vec::new();
    let mut page: Option<String> = None;
    for _ in 0..10 {
        let mut url = Url::parse(&format!("{api}/calendar/v3/calendars/")).map_err(failed)?;
        url.path_segments_mut()
            .map_err(|()| failed("bad URL"))?
            .pop_if_empty()
            .push(calendar)
            .push("events");
        url.query_pairs_mut()
            .append_pair("timeMin", &rfc3339(from))
            .append_pair("timeMax", &rfc3339(to))
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "startTime")
            .append_pair("maxResults", "250");
        if let Some(p) = &page {
            url.query_pairs_mut().append_pair("pageToken", p);
        }
        let list: GList<GEvent> = bearer_json(http, url, token, false).await?;
        for e in list.items {
            if e.status.as_deref() == Some("cancelled") {
                continue;
            }
            let (Some(s), Some(en)) = (e.start, e.end) else {
                continue;
            };
            let (start, end, all_day) = match (s.date, s.date_time, en.date, en.date_time) {
                (Some(a), _, Some(b), _) => (a, b, true),
                (_, Some(a), _, Some(b)) => match (instant(&a), instant(&b)) {
                    (Some(a), Some(b)) => (rfc3339(a), rfc3339(b), false),
                    _ => continue,
                },
                _ => continue,
            };
            let video = e
                .conference_data
                .and_then(|c| {
                    c.entry_points
                        .into_iter()
                        .find(|p| p.entry_point_type.as_deref() == Some("video"))
                        .and_then(|p| p.uri)
                })
                .or(e.hangout_link)
                .or_else(|| e.location.as_deref().and_then(meeting_link))
                .or_else(|| e.description.as_deref().and_then(meeting_link));
            out.push(Event {
                id: format!("{prefix}:{}", e.id),
                title: e
                    .summary
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Untitled event".to_owned()),
                start,
                end,
                all_day,
                location: e.location,
                attendees: e
                    .attendees
                    .into_iter()
                    .filter(|a| !a.resource)
                    .map(|a| Attendee {
                        name: a.display_name,
                        email: a.email,
                    })
                    .collect(),
                meeting_url: video,
                link: e.html_link,
            });
        }
        match list.next {
            Some(n) => page = Some(n),
            None => break,
        }
    }
    Ok(out)
}

// ---- Microsoft ----------------------------------------------------------------------------------

#[derive(Deserialize)]
struct MList<T> {
    #[serde(default = "Vec::new")]
    value: Vec<T>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MCalendar {
    id: String,
    name: String,
    hex_color: Option<String>,
    #[serde(default)]
    is_default_calendar: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MEvent {
    id: String,
    subject: Option<String>,
    #[serde(default)]
    is_all_day: bool,
    #[serde(default)]
    is_cancelled: bool,
    start: MTime,
    end: MTime,
    location: Option<MLocation>,
    #[serde(default)]
    attendees: Vec<MAttendee>,
    online_meeting: Option<MOnline>,
    web_link: Option<String>,
    body_preview: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MTime {
    date_time: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MLocation {
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MAttendee {
    email_address: Option<MEmail>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct MEmail {
    name: Option<String>,
    address: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MOnline {
    join_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MMe {
    mail: Option<String>,
    user_principal_name: Option<String>,
}

pub async fn microsoft_calendars(
    http: &Client,
    api: &str,
    token: &str,
) -> Result<Vec<Found>, ProviderError> {
    let url = Url::parse(&format!("{api}/v1.0/me/calendars?$top=100")).map_err(failed)?;
    let list: MList<MCalendar> = bearer_json(http, url, token, false).await?;
    let mut out: Vec<(bool, Found)> = list
        .value
        .into_iter()
        .map(|c| {
            (
                c.is_default_calendar,
                Found {
                    remote: c.id,
                    name: c.name,
                    color: c.hex_color.filter(|h| h.starts_with('#') && h.len() == 7),
                },
            )
        })
        .collect();
    out.sort_by_key(|(default, _)| !default);
    Ok(out.into_iter().map(|(_, f)| f).collect())
}

pub async fn microsoft_name(
    http: &Client,
    api: &str,
    token: &str,
) -> Result<String, ProviderError> {
    let url =
        Url::parse(&format!("{api}/v1.0/me?$select=mail,userPrincipalName")).map_err(failed)?;
    let me: MMe = bearer_json(http, url, token, false).await?;
    Ok(me
        .mail
        .or(me.user_principal_name)
        .unwrap_or_else(|| "Microsoft".to_owned()))
}

pub async fn microsoft_events(
    http: &Client,
    api: &str,
    token: &str,
    calendar: &str,
    prefix: &str,
    from: Timestamp,
    to: Timestamp,
) -> Result<Vec<Event>, ProviderError> {
    let mut url = Url::parse(&format!("{api}/v1.0/me/calendars/")).map_err(failed)?;
    url.path_segments_mut()
        .map_err(|()| failed("bad URL"))?
        .pop_if_empty()
        .push(calendar)
        .push("calendarView");
    url.query_pairs_mut()
        .append_pair("startDateTime", &rfc3339(from))
        .append_pair("endDateTime", &rfc3339(to))
        .append_pair("$top", "250")
        .append_pair(
            "$select",
            "id,subject,isAllDay,isCancelled,start,end,location,attendees,onlineMeeting,webLink,bodyPreview",
        );
    let mut out = Vec::new();
    let mut next = Some(url);
    for _ in 0..10 {
        let Some(u) = next.take() else { break };
        let list: MList<MEvent> = bearer_json(http, u, token, true).await?;
        for e in list.value {
            if e.is_cancelled {
                continue;
            }
            let (start, end) = if e.is_all_day {
                (
                    e.start.date_time.chars().take(10).collect(),
                    e.end.date_time.chars().take(10).collect(),
                )
            } else {
                match (instant(&e.start.date_time), instant(&e.end.date_time)) {
                    (Some(a), Some(b)) => (rfc3339(a), rfc3339(b)),
                    _ => continue,
                }
            };
            let location = e
                .location
                .and_then(|l| l.display_name)
                .filter(|l| !l.trim().is_empty());
            out.push(Event {
                id: format!("{prefix}:{}", e.id),
                title: e
                    .subject
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Untitled event".to_owned()),
                start,
                end,
                all_day: e.is_all_day,
                meeting_url: e
                    .online_meeting
                    .and_then(|o| o.join_url)
                    .or_else(|| location.as_deref().and_then(meeting_link))
                    .or_else(|| e.body_preview.as_deref().and_then(meeting_link)),
                location,
                attendees: e
                    .attendees
                    .into_iter()
                    .filter(|a| a.kind.as_deref() != Some("resource"))
                    .filter_map(|a| a.email_address)
                    .map(|m| Attendee {
                        name: m.name,
                        email: m.address,
                    })
                    .collect(),
                link: e.web_link,
            });
        }
        next = list.next.and_then(|n| Url::parse(&n).ok());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn multistatus_reads_with_entities_and_namespaces() {
        let xml = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:cal="urn:ietf:params:xml:ns:caldav">
<d:response><d:href>/dav/cal/</d:href><d:propstat><d:prop><cal:calendar-data>BEGIN:VCALENDAR&#13;
SUMMARY:Tom &amp; Jerry
END:VCALENDAR</cal:calendar-data></d:prop></d:propstat></d:response></d:multistatus>"#;
        let root = parse_xml(xml).unwrap();
        let data = root.find("calendar-data").unwrap();
        assert!(data.text.contains("Tom & Jerry"), "{}", data.text);
        assert!(data.text.contains("VCALENDAR\r\n"), "{:?}", data.text);
        assert_eq!(root.find("href").unwrap().text, "/dav/cal/");
    }

    #[test]
    fn xml_that_nests_or_repeats_without_end_is_refused() {
        let deep = "<a>".repeat(100_000);
        assert!(parse_xml(&deep).unwrap_err().to_string().contains("deep"));
        let closed = format!("{deep}{}", "</a>".repeat(100_000));
        assert!(parse_xml(&closed).is_err());
        let wide = format!("<a>{}</a>", "<b/>".repeat(MAX_NODES + 1));
        assert!(parse_xml(&wide).unwrap_err().to_string().contains("long"));
        let attributes: String = (0..=MAX_NODES).map(|n| format!(" a{n}=\"\"")).collect();
        assert!(parse_xml(&format!("<a{attributes}/>")).is_err());
        let fine = format!("{}{}", "<a>".repeat(20), "</a>".repeat(20));
        assert!(parse_xml(&fine).is_ok());
    }

    #[test]
    fn a_password_stays_with_the_service_it_was_given_for() {
        let ok = |typed: &str, to: &str| {
            same_service(&Url::parse(typed).unwrap(), &Url::parse(to).unwrap())
        };
        for (typed, to) in [
            (
                "https://caldav.icloud.com/",
                "https://p42-caldav.icloud.com:443/1/",
            ),
            ("https://example.com/", "https://dav.example.com/ada/"),
            ("https://dav.example.co.uk/", "https://cal.example.co.uk/"),
            ("http://nas:5232/", "http://nas:5232/ada/"),
            (
                "http://cloud.example.com/",
                "https://cloud.example.com/dav/",
            ),
            ("http://192.168.1.5:8080/", "https://192.168.1.5/dav/"),
        ] {
            assert!(ok(typed, to), "{typed} → {to}");
        }
        for (typed, to) in [
            (
                "https://caldav.icloud.com/",
                "https://icloud.com.evil.example/",
            ),
            ("https://caldav.icloud.com/", "https://evilicloud.com/"),
            ("https://dav.example.com/", "http://dav.example.com/"),
            ("https://dav.example.com/", "http://10.0.0.1/"),
            ("https://example.co.uk/", "https://other.co.uk/"),
            ("https://example.com/", "https://other.com/"),
            ("http://nas:5232/", "http://nas:8080/"),
            ("https://192.0.2.1/", "https://192.0.2.2/"),
        ] {
            assert!(!ok(typed, to), "{typed} → {to}");
        }
    }

    #[test]
    fn video_calls_are_found_in_text() {
        assert_eq!(
            meeting_link("Join: https://acme.zoom.us/j/123?pwd=x. Thanks").as_deref(),
            Some("https://acme.zoom.us/j/123?pwd=x")
        );
        assert_eq!(meeting_link("https://example.com/not-a-call"), None);
        assert_eq!(
            feed_url("webcal://example.com/a.ics").unwrap().as_str(),
            "https://example.com/a.ics"
        );
        assert!(feed_url("ftp://example.com/a.ics").is_err());
    }
}
