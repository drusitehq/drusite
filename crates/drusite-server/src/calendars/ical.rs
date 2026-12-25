// SPDX-License-Identifier: AGPL-3.0-or-later

//! iCalendar (RFC 5545), as far as a list of upcoming events needs it: the events of a feed or a
//! CalDAV calendar, with their times in their own zones, recurring ones expanded within a range
//! (RRULE's DAILY, WEEKLY, MONTHLY and YEARLY with INTERVAL, COUNT, UNTIL, BYDAY, BYMONTHDAY and
//! BYMONTH; EXDATE; and changed or cancelled occurrences by RECURRENCE-ID).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan, ZonedDateTime};

/// The most events read from one calendar.
const MAX_EVENTS: usize = 100_000;
/// The longest identifier, title, place or address kept, and description looked through (for a
/// video call's link), in bytes.
const MAX_TEXT: usize = 8 * 1024;
const MAX_DESCRIPTION: usize = 64 * 1024;

/// A calendar asks for more than [`Budget`] allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("This calendar has more events than Drusite can show.")]
pub struct TooMuch;

/// How much a request's calendars may expand into, all together. A few lines of text can stand
/// for billions of days (a rule's lists multiply, and each occurrence repeats its event), so it's
/// counted as it's worked out, not once it's done. Real calendars stay far below it.
#[derive(Debug)]
pub struct Budget {
    /// Days looked at.
    days: AtomicU64,
    /// Occurrences, and the bytes of what they repeat.
    occurrences: AtomicU64,
    bytes: AtomicU64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            days: AtomicU64::new(5_000_000),
            occurrences: AtomicU64::new(50_000),
            bytes: AtomicU64::new(32 * 1024 * 1024),
        }
    }
}

fn spend(left: &AtomicU64, n: usize) -> Result<(), TooMuch> {
    let n = u64::try_from(n).unwrap_or(u64::MAX);
    left.try_update(Ordering::Relaxed, Ordering::Relaxed, |l| l.checked_sub(n))
        .map(|_| ())
        .map_err(|_| TooMuch)
}

/// When an event starts or ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum When {
    /// A whole day (an all-day event's).
    Day(Date),
    /// A moment.
    At(Timestamp),
}

/// One occurrence of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub uid: String,
    pub title: String,
    pub start: When,
    pub end: When,
    pub location: Option<String>,
    /// Shared: every occurrence has the same.
    pub description: Option<Arc<str>>,
    pub url: Option<String>,
    /// (name, email).
    pub attendees: Vec<(Option<String>, Option<String>)>,
}

/// A property line: its name, parameters and value.
#[derive(Debug, Clone)]
struct Prop {
    name: String,
    params: HashMap<String, String>,
    value: String,
}

/// The lines of a calendar, unfolded, one at a time.
fn lines(text: &str) -> impl Iterator<Item = Cow<'_, str>> {
    let mut raw = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .filter(|l| !l.is_empty())
        .peekable();
    std::iter::from_fn(move || {
        let mut line = Cow::Borrowed(raw.next()?);
        while let Some(rest) = raw.peek().and_then(|l| l.strip_prefix([' ', '\t'])) {
            line.to_mut().push_str(rest);
            raw.next();
        }
        Some(line)
    })
}

/// `s`, cut to `max` bytes.
fn clipped(mut s: String, max: usize) -> String {
    if s.len() > max {
        s.truncate(s.floor_char_boundary(max));
        s.shrink_to_fit();
    }
    s
}

fn prop(line: &str) -> Option<Prop> {
    // The value starts at the first colon outside a quoted parameter.
    let mut quoted = false;
    let mut split = None;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (head, value) = line.split_at(split?);
    let mut parts = head.split(';');
    let name = parts.next()?.trim().to_ascii_uppercase();
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((
                k.trim().to_ascii_uppercase(),
                v.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: value[1..].to_owned(),
    })
}

/// A text value, unescaped.
fn text(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A zone by its TZID: an IANA name, or one of the Windows names Outlook writes.
fn zone(tzid: Option<&str>) -> TimeZone {
    let Some(id) = tzid.map(|t| t.trim().trim_start_matches('/')) else {
        return TimeZone::UTC;
    };
    if let Ok(tz) = TimeZone::get(id) {
        return tz;
    }
    let iana = match id {
        "Pacific Standard Time" => "America/Los_Angeles",
        "Mountain Standard Time" => "America/Denver",
        "Central Standard Time" => "America/Chicago",
        "Eastern Standard Time" => "America/New_York",
        "GMT Standard Time" => "Europe/London",
        "W. Europe Standard Time" => "Europe/Berlin",
        "Romance Standard Time" => "Europe/Paris",
        "Central Europe Standard Time" => "Europe/Budapest",
        "India Standard Time" => "Asia/Kolkata",
        "China Standard Time" => "Asia/Shanghai",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "AUS Eastern Standard Time" => "Australia/Sydney",
        "UTC" | "Coordinated Universal Time" => "UTC",
        _ => "",
    };
    TimeZone::get(iana).unwrap_or(TimeZone::UTC)
}

/// A start or end: a date, a UTC time (`…Z`), or a time in `TZID`'s zone (or floating: UTC).
fn when(p: &Prop) -> Option<(When, TimeZone)> {
    when_in(&p.params, &p.value)
}

fn when_in(params: &HashMap<String, String>, value: &str) -> Option<(When, TimeZone)> {
    let v = value.trim();
    let tz = zone(params.get("TZID").map(String::as_str));
    if params
        .get("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"))
        || v.len() == 8
    {
        let d = Date::strptime("%Y%m%d", v).ok()?;
        return Some((When::Day(d), tz));
    }
    if let Some(utc) = v.strip_suffix('Z') {
        let dt = DateTime::strptime("%Y%m%dT%H%M%S", utc).ok()?;
        let ts = dt.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
        return Some((When::At(ts), tz));
    }
    let dt = DateTime::strptime("%Y%m%dT%H%M%S", v).ok()?;
    Some((
        When::At(dt.to_zoned_datetime(tz.clone()).ok()?.timestamp()),
        tz,
    ))
}

/// A DURATION value (`PT1H30M`, `P1D`, `-PT15M`).
fn duration(v: &str) -> Option<jiff::SignedDuration> {
    let v = v.trim();
    let (neg, v) = match v.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let v = v.strip_prefix('P')?;
    let mut secs: i64 = 0;
    let mut num = String::new();
    let mut in_time = false;
    for c in v.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => num.push(c),
            unit => {
                let n: i64 = num.parse().ok()?;
                num.clear();
                let unit: i64 = match (unit, in_time) {
                    ('W', _) => 7 * 86_400,
                    ('D', _) => 86_400,
                    ('H', true) => 3_600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
                secs = secs.checked_add(n.checked_mul(unit)?)?;
            }
        }
    }
    Some(jiff::SignedDuration::from_secs(if neg {
        -secs
    } else {
        secs
    }))
}

/// A VEVENT, before it's expanded.
#[derive(Debug, Clone, Default)]
struct Vevent {
    uid: String,
    title: String,
    start: Option<(When, TimeZone)>,
    end: Option<When>,
    duration: Option<jiff::SignedDuration>,
    location: Option<String>,
    description: Option<Arc<str>>,
    url: Option<String>,
    attendees: Vec<(Option<String>, Option<String>)>,
    cancelled: bool,
    rrule: Option<String>,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
}

impl Vevent {
    /// What one occurrence repeats, in bytes.
    fn size(&self) -> usize {
        let len = |s: &Option<String>| s.as_ref().map_or(0, String::len);
        let people: usize = self
            .attendees
            .iter()
            .map(|(name, email)| 48 + len(name) + len(email))
            .sum();
        256 + self.uid.len() + self.title.len() + len(&self.location) + len(&self.url) + people
    }

    /// The occurrence from `start` to `end`.
    fn at(&self, start: When, end: When, budget: &Budget) -> Result<Occurrence, TooMuch> {
        spend(&budget.occurrences, 1)?;
        spend(&budget.bytes, self.size())?;
        Ok(Occurrence {
            uid: self.uid.clone(),
            title: self.title.clone(),
            start,
            end,
            location: self.location.clone(),
            description: self.description.clone(),
            url: self.url.clone(),
            attendees: self.attendees.clone(),
        })
    }
}

fn events(text_: &str) -> Result<Vec<Vevent>, TooMuch> {
    let mut out = Vec::new();
    let mut current: Option<Vevent> = None;
    let mut depth = 0; // Inside a component of the event (VALARM): ignored.
    for line in lines(text_) {
        let Some(p) = prop(&line) else { continue };
        match (
            p.name.as_str(),
            p.value.trim().to_ascii_uppercase().as_str(),
        ) {
            ("BEGIN", "VEVENT") if current.is_none() => current = Some(Vevent::default()),
            ("BEGIN", _) if current.is_some() => depth += 1,
            ("END", "VEVENT") if depth == 0 => {
                // One with no time is nothing to show, unless it takes an occurrence away.
                if let Some(e) = current.take()
                    && (e.start.is_some() || e.recurrence_id.is_some())
                {
                    if out.len() >= MAX_EVENTS {
                        return Err(TooMuch);
                    }
                    out.push(e);
                }
            }
            ("END", _) if depth > 0 => depth -= 1,
            _ => {
                let Some(e) = current.as_mut().filter(|_| depth == 0) else {
                    continue;
                };
                match p.name.as_str() {
                    "UID" => e.uid = clipped(p.value.trim().to_owned(), MAX_TEXT),
                    "SUMMARY" => e.title = clipped(text(&p.value), MAX_TEXT),
                    "DTSTART" => e.start = when(&p),
                    "DTEND" => e.end = when(&p).map(|w| w.0),
                    "DURATION" => e.duration = duration(&p.value),
                    "LOCATION" => {
                        e.location =
                            Some(clipped(text(&p.value), MAX_TEXT)).filter(|s| !s.trim().is_empty())
                    }
                    "DESCRIPTION" => {
                        e.description = Some(clipped(text(&p.value), MAX_DESCRIPTION))
                            .filter(|s| !s.trim().is_empty())
                            .map(Arc::from)
                    }
                    "URL" => e.url = Some(clipped(p.value.trim().to_owned(), MAX_TEXT)),
                    "STATUS" => e.cancelled = p.value.trim().eq_ignore_ascii_case("CANCELLED"),
                    "RRULE" => e.rrule = Some(p.value.trim().to_owned()),
                    "EXDATE" => {
                        e.exdates.extend(
                            p.value
                                .split(',')
                                .filter_map(|v| when_in(&p.params, v))
                                .map(|(w, _)| w),
                        );
                    }
                    "RECURRENCE-ID" => e.recurrence_id = when(&p).map(|w| w.0),
                    "ATTENDEE" => {
                        let email = p
                            .value
                            .trim()
                            .strip_prefix("mailto:")
                            .or_else(|| p.value.trim().strip_prefix("MAILTO:"))
                            .map(str::to_owned);
                        let name = p.params.get("CN").cloned().filter(|n| !n.trim().is_empty());
                        if name.is_some() || email.is_some() {
                            e.attendees.push((name, email));
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(out)
}

/// RRULE parts.
#[derive(Debug, Default)]
struct Rule {
    freq: String,
    interval: i64,
    count: Option<usize>,
    until: Option<When>,
    by_day: Vec<(Option<i8>, Weekday)>,
    by_month_day: Vec<i8>,
    by_month: Vec<i8>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

fn rule(s: &str, tz: &TimeZone) -> Option<Rule> {
    let mut r = Rule {
        interval: 1,
        ..Rule::default()
    };
    for part in s.split(';') {
        let (k, v) = part.split_once('=')?;
        match k.trim().to_ascii_uppercase().as_str() {
            "FREQ" => r.freq = v.trim().to_ascii_uppercase(),
            "INTERVAL" => r.interval = v.trim().parse().ok().filter(|n: &i64| *n > 0)?,
            "COUNT" => r.count = v.trim().parse().ok(),
            "UNTIL" => {
                let p = Prop {
                    name: "UNTIL".into(),
                    params: HashMap::new(),
                    value: v.to_owned(),
                };
                r.until = when(&p).map(|(w, _)| match w {
                    // A floating UNTIL is in the event's zone.
                    When::At(t) if !v.ends_with('Z') => DateTime::strptime("%Y%m%dT%H%M%S", v)
                        .ok()
                        .and_then(|dt| dt.to_zoned_datetime(tz.clone()).ok())
                        .map_or(When::At(t), |z| When::At(z.timestamp())),
                    w => w,
                });
            }
            "BYDAY" => {
                for d in v.split(',') {
                    let d = d.trim().to_ascii_uppercase();
                    let (n, day) = d.split_at(d.len().saturating_sub(2));
                    let ord = if n.is_empty() {
                        None
                    } else {
                        Some(n.parse().ok()?)
                    };
                    r.by_day.push((ord, weekday(day)?));
                }
            }
            "BYMONTHDAY" => {
                r.by_month_day = v.split(',').filter_map(|n| n.trim().parse().ok()).collect()
            }
            "BYMONTH" => r.by_month = v.split(',').filter_map(|n| n.trim().parse().ok()).collect(),
            _ => {}
        }
    }
    // Each once: the lists multiply with each other, and a repeat adds nothing.
    let mut seen = HashSet::new();
    r.by_day.retain(|d| seen.insert(*d));
    r.by_month_day.sort_unstable();
    r.by_month_day.dedup();
    r.by_month.sort_unstable();
    r.by_month.dedup();
    matches!(r.freq.as_str(), "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY").then_some(r)
}

/// The days of `month` (its first day) that are `wd`, the `ord`th (from the end if negative),
/// or all of them.
fn weekdays_in(first: Date, last: Date, ord: Option<i8>, wd: Weekday) -> Vec<Date> {
    let mut all = Vec::new();
    let mut d = first;
    loop {
        if d.weekday() == wd {
            all.push(d);
        }
        if d >= last {
            break;
        }
        match d.tomorrow() {
            Ok(next) => d = next,
            Err(_) => break,
        }
    }
    match ord {
        None => all,
        Some(n) if n > 0 => all
            .get(usize::try_from(n - 1).unwrap_or(usize::MAX))
            .copied()
            .into_iter()
            .collect(),
        Some(n) => {
            let back = usize::from(n.unsigned_abs());
            all.len()
                .checked_sub(back)
                .and_then(|i| all.get(i))
                .copied()
                .into_iter()
                .collect()
        }
    }
}

fn month_days(first: Date, days: &[i8]) -> Vec<Date> {
    let len = first.days_in_month();
    days.iter()
        .filter_map(|&d| {
            let day = if d < 0 { len + d + 1 } else { d };
            (1..=len)
                .contains(&day)
                .then(|| first.with().day(day).build().ok())
                .flatten()
        })
        .collect()
}

/// The days a rule puts an occurrence on, from `start` on, until `last` or its own end, at most
/// `max` of them.
fn days(
    r: &Rule,
    start: Date,
    last: Date,
    max: usize,
    budget: &Budget,
) -> Result<Vec<Date>, TooMuch> {
    let mut out = Vec::new();
    let mut period = 0i64;
    let mut seen = 0usize;
    let month_ok = |d: &Date| r.by_month.is_empty() || r.by_month.contains(&d.month());
    let day_ok = |d: &Date| r.by_day.is_empty() || r.by_day.iter().any(|(_, w)| *w == d.weekday());
    // How far the period is from the first one, in `unit`s; none past what a date can be.
    let steps = |period: i64, unit: i64| period.checked_mul(r.interval)?.checked_mul(unit);
    while out.len() < max && period < 5_000 {
        spend(&budget.days, 1)?;
        let mut candidates: Vec<Date> = match r.freq.as_str() {
            "DAILY" => {
                let d = steps(period, 1)
                    .and_then(|n| Span::new().try_days(n).ok())
                    .and_then(|s| start.checked_add(s).ok());
                let Some(d) = d else { break };
                vec![d]
                    .into_iter()
                    .filter(|d| month_ok(d) && day_ok(d))
                    .collect()
            }
            "WEEKLY" => {
                let monday = start
                    .checked_sub(i64::from(start.weekday().to_monday_zero_offset()).days())
                    .ok()
                    .and_then(|m| {
                        let by = Span::new().try_days(steps(period, 7)?).ok()?;
                        m.checked_add(by).ok()
                    });
                let Some(monday) = monday else { break };
                spend(&budget.days, 7)?;
                let wanted: Vec<Weekday> = if r.by_day.is_empty() {
                    vec![start.weekday()]
                } else {
                    r.by_day.iter().map(|(_, w)| *w).collect()
                };
                (0..7)
                    .filter_map(|i| monday.checked_add(i.days()).ok())
                    .filter(|d| wanted.contains(&d.weekday()) && month_ok(d))
                    .collect()
            }
            "MONTHLY" | "YEARLY" => {
                let months: Vec<Date> = if r.freq == "MONTHLY" {
                    let first = steps(period, 1)
                        .and_then(|n| Span::new().try_months(n).ok())
                        .and_then(|s| start.first_of_month().checked_add(s).ok());
                    let Some(first) = first else { break };
                    vec![first].into_iter().filter(|d| month_ok(d)).collect()
                } else {
                    let year = steps(period, 1)
                        .and_then(|n| Span::new().try_years(n).ok())
                        .and_then(|s| start.first_of_year().checked_add(s).ok());
                    let Some(year) = year else { break };
                    let wanted: Vec<i8> = if r.by_month.is_empty() {
                        vec![start.month()]
                    } else {
                        r.by_month.clone()
                    };
                    wanted
                        .iter()
                        .filter_map(|m| year.with().month(*m).build().ok())
                        .collect()
                };
                let mut ds = Vec::new();
                for first in months {
                    let last_day = first.last_of_month();
                    if !r.by_month_day.is_empty() {
                        spend(&budget.days, r.by_month_day.len())?;
                        ds.extend(
                            month_days(first, &r.by_month_day)
                                .into_iter()
                                .filter(|d| day_ok(d)),
                        );
                    } else if !r.by_day.is_empty() {
                        for (ord, wd) in &r.by_day {
                            spend(&budget.days, 31)?;
                            ds.extend(weekdays_in(first, last_day, *ord, *wd));
                        }
                    } else {
                        ds.extend(month_days(first, &[start.day()]));
                    }
                }
                ds
            }
            _ => break,
        };
        candidates.sort();
        candidates.dedup();
        for d in candidates {
            if d < start {
                continue;
            }
            if d > last || r.count.is_some_and(|c| seen >= c) {
                return Ok(out);
            }
            seen += 1;
            out.push(d);
        }
        period += 1;
        if out.last().is_some_and(|d| *d > last) {
            break;
        }
    }
    Ok(out)
}

fn date_of(w: When, tz: &TimeZone) -> Date {
    match w {
        When::Day(d) => d,
        When::At(t) => t.to_zoned_datetime(tz.clone()).date(),
    }
}

fn shift(w: When, by: jiff::SignedDuration) -> When {
    match w {
        When::At(t) => When::At(t.checked_add(by).unwrap_or(t)),
        When::Day(d) => When::Day(
            Span::new()
                .try_days(by.as_hours().div_euclid(24))
                .ok()
                .and_then(|s| d.checked_add(s).ok())
                .unwrap_or(d),
        ),
    }
}

fn overlaps(start: When, end: When, from: Timestamp, to: Timestamp) -> bool {
    let at = |w: When| match w {
        When::At(t) => t,
        When::Day(d) => d
            .to_zoned_datetime(TimeZone::UTC)
            .map_or(Timestamp::UNIX_EPOCH, |z| z.timestamp()),
    };
    at(start) < to && at(end) > from
}

/// The occurrences of the events in `calendar` that overlap `from`–`to`, in start order, within
/// what's left of `budget`.
pub fn occurrences(
    calendar: &str,
    from: Timestamp,
    to: Timestamp,
    budget: &Budget,
) -> Result<Vec<Occurrence>, TooMuch> {
    let all = events(calendar)?;
    // Changed or cancelled occurrences, by their series and the start they replace.
    let mut overrides: HashMap<(String, When), Vevent> = HashMap::new();
    let mut series = Vec::new();
    for e in all {
        match e.recurrence_id {
            Some(r) => {
                overrides.insert((e.uid.clone(), r), e);
            }
            None => series.push(e),
        }
    }
    let mut out = Vec::new();
    let mut used: HashSet<(String, When)> = HashSet::new();
    for e in series {
        let Some((start, tz)) = e.start.clone() else {
            continue;
        };
        let length = match (e.end, e.duration, start) {
            (Some(end), _, _) => match (start, end) {
                (When::At(a), When::At(b)) => b.duration_since(a),
                (When::Day(a), When::Day(b)) => {
                    jiff::SignedDuration::from_hours(24 * i64::from((b - a).get_days()))
                }
                _ => jiff::SignedDuration::ZERO,
            },
            (None, Some(d), _) => d,
            (None, None, When::Day(_)) => jiff::SignedDuration::from_hours(24),
            (None, None, When::At(_)) => jiff::SignedDuration::ZERO,
        };
        let starts: Vec<When> = match e.rrule.as_deref().and_then(|r| rule(r, &tz)) {
            None => vec![start],
            Some(r) => {
                let last = date_of(When::At(to), &tz);
                let last = match r.until {
                    Some(u) => last.min(date_of(u, &tz)),
                    None => last,
                };
                let first = date_of(start, &tz);
                days(&r, first, last, 2_000, budget)?
                    .into_iter()
                    .filter_map(|d| match start {
                        When::Day(_) => Some(When::Day(d)),
                        When::At(t) => {
                            // The same wall-clock time on each day, in the event's zone.
                            let local: ZonedDateTime = t.to_zoned_datetime(tz.clone());
                            d.to_datetime(local.time())
                                .to_zoned_datetime(tz.clone())
                                .ok()
                                .map(|z| When::At(z.timestamp()))
                        }
                    })
                    .filter(|w| match (r.until, w) {
                        (Some(When::At(u)), When::At(t)) => *t <= u,
                        _ => true,
                    })
                    .collect()
            }
        };
        let excluded: HashSet<When> = e.exdates.iter().copied().collect();
        for s in starts {
            if excluded.contains(&s) || excluded.contains(&When::Day(date_of(s, &tz))) {
                continue;
            }
            let key = (e.uid.clone(), s);
            if let Some(o) = overrides.get(&key) {
                used.insert(key);
                if o.cancelled {
                    continue;
                }
                out.extend(single(o, from, to, budget)?);
                continue;
            }
            if e.cancelled {
                continue;
            }
            let end = shift(s, length);
            if overlaps(s, end, from, to) {
                out.push(e.at(s, end, budget)?);
            }
        }
    }
    // Changed occurrences whose series isn't here (a CalDAV server's expansion sends them alone).
    for (key, o) in overrides {
        if used.contains(&key) || o.cancelled {
            continue;
        }
        out.extend(single(&o, from, to, budget)?);
    }
    let order = |w: &When| match w {
        When::At(t) => *t,
        When::Day(d) => d
            .to_zoned_datetime(TimeZone::UTC)
            .map_or(Timestamp::UNIX_EPOCH, |z| z.timestamp()),
    };
    out.sort_by(|a, b| {
        order(&a.start)
            .cmp(&order(&b.start))
            .then(a.title.cmp(&b.title))
    });
    Ok(out)
}

/// One event as it is, if it overlaps the range.
fn single(
    e: &Vevent,
    from: Timestamp,
    to: Timestamp,
    budget: &Budget,
) -> Result<Option<Occurrence>, TooMuch> {
    let Some((start, _)) = e.start.clone() else {
        return Ok(None);
    };
    let end = match (e.end, e.duration) {
        (Some(end), _) => end,
        (None, Some(d)) => shift(start, d),
        (None, None) => match start {
            When::Day(d) => When::Day(d.tomorrow().unwrap_or(d)),
            w => w,
        },
    };
    if !overlaps(start, end, from, to) {
        return Ok(None);
    }
    e.at(start, end, budget).map(Some)
}

/// The calendar's own name (`X-WR-CALNAME`), if it has one.
pub fn name(calendar: &str) -> Option<String> {
    lines(calendar)
        .filter_map(|l| prop(&l))
        .find(|p| p.name == "X-WR-CALNAME")
        .map(|p| text(&p.value))
        .filter(|n| !n.trim().is_empty())
}

/// Whether `text` looks like a calendar at all.
pub fn is_calendar(text: &str) -> bool {
    text.trim_start_matches('\u{feff}')
        .trim_start()
        .to_ascii_uppercase()
        .starts_with("BEGIN:VCALENDAR")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn occurrences(calendar: &str, from: Timestamp, to: Timestamp) -> Vec<Occurrence> {
        super::occurrences(calendar, from, to, &Budget::default()).unwrap()
    }

    fn calendar(event: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\nSUMMARY:X\n{event}\nEND:VEVENT\nEND:VCALENDAR\n"
        )
    }

    #[test]
    fn a_rules_lists_dont_multiply() {
        // Fifteen thousand of each would be 225 million days, every year.
        let feed = calendar(&format!(
            "DTSTART;VALUE=DATE:20260101\nRRULE:FREQ=YEARLY;BYMONTH={};BYMONTHDAY={}",
            vec!["12"; 15_000].join(","),
            vec!["24"; 15_000].join(","),
        ));
        let got = occurrences(
            &feed,
            ts("2026-12-01T00:00:00Z"),
            ts("2027-01-01T00:00:00Z"),
        );
        let starts: Vec<When> = got.iter().map(|o| o.start).collect();
        assert_eq!(starts, [When::Day(Date::new(2026, 12, 24).unwrap())]);
    }

    #[test]
    fn expanding_stops_at_the_budget() {
        let range = (ts("2026-12-01T00:00:00Z"), ts("2027-01-31T00:00:00Z"));
        // Every weekday of every month from long ago, in one short rule.
        let days: Vec<String> = (1..=5)
            .flat_map(|n| ["MO", "TU", "WE", "TH", "FR"].map(|d| format!("{n}{d}")))
            .collect();
        let slow = calendar(&format!(
            "DTSTART;VALUE=DATE:16000101\nRRULE:FREQ=MONTHLY;BYDAY={}",
            days.join(",")
        ))
        .replace("END:VCALENDAR\n", "");
        let refused = super::occurrences(&slow.repeat(100), range.0, range.1, &Budget::default());
        assert_eq!(refused.unwrap_err(), TooMuch);
        // Every occurrence repeats a long title.
        let long = calendar(&format!(
            "DTSTART;VALUE=DATE:20261201\nRRULE:FREQ=DAILY\nSUMMARY:{}",
            "x".repeat(MAX_TEXT)
        ))
        .replace("END:VCALENDAR\n", "");
        let refused = super::occurrences(&long.repeat(200), range.0, range.1, &Budget::default());
        assert_eq!(refused.unwrap_err(), TooMuch);
        // A busy real calendar isn't near it: 500 daily events of five years' standing.
        let busy =
            calendar("DTSTART:20220101T090000Z\nRRULE:FREQ=DAILY").replace("END:VCALENDAR\n", "");
        assert_eq!(
            occurrences(&busy.repeat(500), range.0, range.0 + 24.hours()).len(),
            500
        );
    }

    #[test]
    fn numbers_out_of_range_end_a_rule() {
        let from = ts("2026-12-01T00:00:00Z");
        let to = ts("2027-01-31T00:00:00Z");
        for freq in ["DAILY", "WEEKLY", "MONTHLY", "YEARLY"] {
            let feed = calendar(&format!(
                "DTSTART;VALUE=DATE:20261202\nDURATION:P9000000000000000000W\n\
                 RRULE:FREQ={freq};INTERVAL=9223372036854775807"
            ));
            assert_eq!(occurrences(&feed, from, to).len(), 1, "{freq}");
        }
        let feed = calendar(
            "DTSTART;VALUE=DATE:20261202\nDURATION:P9000000000000D\nRRULE:FREQ=MONTHLY;BYDAY=-128MO,1TU",
        );
        assert_eq!(occurrences(&feed, from, to).len(), 1);
    }

    const FEED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Family\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nSUMMARY:Stand-up\\, daily\r\nDTSTART;TZID=Europe/London:20261130T093000\r\n\
DTEND;TZID=Europe/London:20261130T094500\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;COUNT=6\r\n\
EXDATE;TZID=Europe/London:20261202T093000\r\nATTENDEE;CN=\"Ada L\";ROLE=REQ-PARTICIPANT:mailto:ada@example.com\r\n\
LOCATION:Room 1\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nSUMMARY:not the event\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:standup\r\nRECURRENCE-ID;TZID=Europe/London:20261204T093000\r\nSUMMARY:Stand-up (moved)\r\n\
DTSTART;TZID=Europe/London:20261204T110000\r\nDTEND;TZID=Europe/London:20261204T111500\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:holiday\r\nSUMMARY:Holiday\r\nDTSTART;VALUE=DATE:20261225\r\nDTEND;VALUE=DATE:20261227\r\n\
DESCRIPTION:Join at https://meet.example.com/x\\nBring food\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:bills\r\nSUMMARY:Pay bills\r\nDTSTART:20261201T170000Z\r\nDURATION:PT30M\r\n\
RRULE:FREQ=MONTHLY;BYDAY=-1FR\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:gone\r\nSUMMARY:Cancelled\r\nSTATUS:CANCELLED\r\nDTSTART:20261201T100000Z\r\nEND:VEVENT\r\n\
END:VCALENDAR\r\n";

    #[test]
    fn a_feed_expands_into_its_occurrences() {
        let got = occurrences(FEED, ts("2026-11-30T00:00:00Z"), ts("2027-01-31T00:00:00Z"));
        let titles: Vec<(&str, When)> = got.iter().map(|o| (o.title.as_str(), o.start)).collect();
        let at = |s: &str| When::At(ts(s));
        assert_eq!(
            titles,
            [
                ("Stand-up, daily", at("2026-11-30T09:30:00Z")),
                // Wednesday the 2nd is excluded; Friday the 4th moved to 11:00.
                ("Stand-up (moved)", at("2026-12-04T11:00:00Z")),
                ("Stand-up, daily", at("2026-12-07T09:30:00Z")),
                ("Stand-up, daily", at("2026-12-09T09:30:00Z")),
                ("Stand-up, daily", at("2026-12-11T09:30:00Z")),
                // A whole day comes first on its day.
                ("Holiday", When::Day(Date::new(2026, 12, 25).unwrap())),
                ("Pay bills", at("2026-12-25T17:00:00Z")),
                ("Pay bills", at("2027-01-29T17:00:00Z")),
            ]
        );
        let first = &got[0];
        assert_eq!(first.end, at("2026-11-30T09:45:00Z"));
        assert_eq!(
            first.attendees,
            [(Some("Ada L".into()), Some("ada@example.com".into()))]
        );
        assert_eq!(first.location.as_deref(), Some("Room 1"));
        let holiday = got.iter().find(|o| o.title == "Holiday").unwrap();
        assert_eq!(holiday.end, When::Day(Date::new(2026, 12, 27).unwrap()));
        assert!(
            holiday
                .description
                .as_deref()
                .unwrap()
                .contains("meet.example.com/x\nBring")
        );
        assert_eq!(name(FEED).as_deref(), Some("Family"));
    }

    #[test]
    fn summer_time_keeps_the_wall_clock_time() {
        let feed = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:a\nSUMMARY:Gym\nDTSTART;TZID=America/New_York:20270301T070000\n\
DTEND;TZID=America/New_York:20270301T080000\nRRULE:FREQ=DAILY;INTERVAL=7;UNTIL=20270316T120000Z\nEND:VEVENT\nEND:VCALENDAR\n";
        let got = occurrences(feed, ts("2027-02-01T00:00:00Z"), ts("2027-04-01T00:00:00Z"));
        let starts: Vec<When> = got.iter().map(|o| o.start).collect();
        assert_eq!(
            starts,
            [
                When::At(ts("2027-03-01T12:00:00Z")),
                When::At(ts("2027-03-08T12:00:00Z")),
                // After the clocks change on 14 March, 7:00 is 11:00 UTC.
                When::At(ts("2027-03-15T11:00:00Z")),
            ]
        );
    }

    #[test]
    fn yearly_and_month_days_and_windows_zones() {
        let feed = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:b\nSUMMARY:Birthday\nDTSTART;VALUE=DATE:20200229\n\
RRULE:FREQ=YEARLY\nEND:VEVENT\nBEGIN:VEVENT\nUID:c\nSUMMARY:Rent\nDTSTART;TZID=Pacific Standard Time:20261201T090000\n\
RRULE:FREQ=MONTHLY;BYMONTHDAY=1,-1;COUNT=3\nEND:VEVENT\nEND:VCALENDAR\n";
        let got = occurrences(feed, ts("2026-11-01T00:00:00Z"), ts("2029-03-31T00:00:00Z"));
        let rent: Vec<When> = got
            .iter()
            .filter(|o| o.title == "Rent")
            .map(|o| o.start)
            .collect();
        assert_eq!(
            rent,
            [
                When::At(ts("2026-12-01T17:00:00Z")),
                When::At(ts("2026-12-31T17:00:00Z")),
                When::At(ts("2027-01-01T17:00:00Z")),
            ]
        );
        // Only leap years have 29 February.
        let birthdays: Vec<When> = got
            .iter()
            .filter(|o| o.title == "Birthday")
            .map(|o| o.start)
            .collect();
        assert_eq!(birthdays, [When::Day(Date::new(2028, 2, 29).unwrap())]);
    }

    #[test]
    fn folded_lines_and_escapes() {
        let feed = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:d\r\nSUMMARY:A very long\r\n  title\\; with parts\r\n\
DTSTART:20261201T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR";
        let got = occurrences(feed, ts("2026-12-01T00:00:00Z"), ts("2026-12-02T00:00:00Z"));
        assert_eq!(got[0].title, "A very long title; with parts");
        assert!(is_calendar(feed));
        assert!(!is_calendar("<html>"));
    }
}
