// SPDX-License-Identifier: AGPL-3.0-or-later

//! Computing a formula for one row.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use drusite_model::PageId;
use drusite_model::database::{DateTime, DateValue};

use crate::budget::{
    Budget, Clock, MAX_LIST_NESTING, Meter, Pattern, STEP_BYTES, list_bytes, measure, too_deep,
};
use crate::parse::{Binary, Expr, Unary};
use crate::{Error, PageRef, Value, date};

/// What a formula can see: the row's properties, the pages it reaches, and the clock.
pub trait Context {
    /// Property `name` of the row (`page` none) or of a page reached through a relation.
    fn prop(&self, page: Option<PageId>, name: &str) -> Result<Value, Error>;
    /// The row itself, for `id()`.
    fn this_page(&self) -> PageRef;
    /// The person's local date and time, for `now()`.
    fn now(&self) -> DateTime;
    /// How many minutes the person's time is ahead of UTC, for timestamps.
    fn utc_offset(&self) -> i32;
}

/// Computes `expr` for the row `ctx` describes.
pub fn eval(expr: &Expr, ctx: &dyn Context) -> Result<Value, Error> {
    eval_within(expr, ctx, &Budget::default())
}

/// Computes `expr` as one of the formulas `budget` is for.
pub fn eval_within(expr: &Expr, ctx: &dyn Context, budget: &Budget) -> Result<Value, Error> {
    let mut ev = Eval {
        ctx,
        meter: Meter::new(budget),
        vars: Vec::new(),
        props: HashMap::new(),
    };
    let v = ev.eval(expr)?;
    // With the variables gone, the value is seldom shared and needn't be copied.
    ev.vars.clear();
    ev.props.clear();
    let v = ev.own(v)?;
    Ok(normalise(v))
}

/// Numbers that aren't (1 / 0) show as nothing, as in Notion.
fn normalise(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_finite() => Value::Empty,
        Value::List(items) => Value::List(items.into_iter().map(normalise).collect()),
        other => other,
    }
}

/// A computed value. A variable's is shared by whatever names it, not copied.
type Held = Rc<Value>;

struct Eval<'a> {
    ctx: &'a dyn Context,
    meter: Meter<'a>,
    vars: Vec<(&'a str, Held)>,
    /// The row's own properties, once read.
    props: HashMap<String, Held>,
}

fn err<T>(message: impl Into<String>) -> Result<T, Error> {
    Err(Error::new(message))
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Empty => "empty",
        Value::Number(_) => "number",
        Value::Text(_) => "text",
        Value::Bool(_) => "boolean",
        Value::Date(_) => "date",
        Value::Person(_) => "person",
        Value::Page(_) => "page",
        Value::List(_) => "list",
    }
}

fn num(v: &Value, what: &str) -> Result<f64, Error> {
    match v {
        Value::Number(n) => Ok(*n),
        Value::Empty => Ok(0.0),
        other => err(format!("{what} needs a number, not a {}", type_name(other))),
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::Text(s) => s.clone(),
        Value::Empty => String::new(),
        other => other.format(),
    }
}

fn boolean(v: &Value, what: &str) -> Result<bool, Error> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Empty => Ok(false),
        other => err(format!(
            "{what} needs a boolean, not a {}",
            type_name(other)
        )),
    }
}

/// A value as a list: its items, none for empty, or itself alone.
fn items(v: &Value) -> &[Value] {
    match v {
        Value::List(l) => l,
        Value::Empty => &[],
        other => std::slice::from_ref(other),
    }
}

fn date_of(v: &Value) -> Option<DateValue> {
    match v {
        Value::Date(d) => Some(*d),
        _ => None,
    }
}

fn int(v: &Value, what: &str) -> Result<i64, Error> {
    Ok(num(v, what)?.trunc() as i64)
}

/// Orders two values of a type that has an order; others are equal.
pub(crate) fn compare(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.partial_cmp(y),
        (Value::Text(x), Value::Text(y)) => Some(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
        (Value::Date(x), Value::Date(y)) => Some(x.start.cmp(&y.start)),
        (Value::Empty, Value::Empty) => Some(Ordering::Equal),
        (Value::Empty, Value::Number(_)) => compare(&Value::Number(0.0), b),
        (Value::Number(_), Value::Empty) => compare(a, &Value::Number(0.0)),
        (Value::Empty, Value::Text(_)) => compare(&Value::Text(String::new()), b),
        (Value::Text(_), Value::Empty) => compare(a, &Value::Text(String::new())),
        (Value::Empty, Value::Bool(_)) => compare(&Value::Bool(false), b),
        (Value::Bool(_), Value::Empty) => compare(a, &Value::Bool(false)),
        _ => None,
    }
}

pub(crate) fn equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal(p, q))
        }
        (Value::Date(x), Value::Date(y)) => x == y,
        (Value::Person(x), Value::Person(y)) => x.id == y.id,
        (Value::Page(x), Value::Page(y)) => x.id == y.id,
        _ => compare(a, b) == Some(Ordering::Equal),
    }
}

/// JavaScript's `parseFloat`: the number at the start of the text, if there is one.
fn parse_float(s: &str) -> Value {
    let s = s.trim_start();
    let mut end = 0;
    let bytes = s.as_bytes();
    let mut seen_digit = false;
    let mut seen_dot = false;
    let mut seen_e = false;
    while end < bytes.len() {
        let c = bytes[end];
        match c {
            b'0'..=b'9' => seen_digit = true,
            b'+' | b'-' if end == 0 || matches!(bytes[end - 1], b'e' | b'E') => {}
            b'.' if !seen_dot && !seen_e => seen_dot = true,
            b'e' | b'E' if seen_digit && !seen_e => seen_e = true,
            _ => break,
        }
        end += 1;
    }
    let mut candidate = &s[..end];
    while !candidate.is_empty() {
        if let Ok(n) = candidate.parse::<f64>() {
            return Value::Number(n);
        }
        candidate = &candidate[..candidate.len() - 1];
    }
    Value::Empty
}

fn chars_slice(s: &str, start: i64, end: Option<i64>) -> String {
    let len = s.chars().count() as i64;
    let clamp = |i: i64| i.clamp(0, len) as usize;
    let (mut a, mut b) = (clamp(start), clamp(end.unwrap_or(len)));
    // substring() swaps its ends, as JavaScript's does.
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    s.chars().skip(a).take(b - a).collect()
}

fn list_index(len: usize, i: i64) -> Option<usize> {
    let len = len as i64;
    let i = if i < 0 { len + i } else { i };
    (0..len).contains(&i).then_some(i as usize)
}

/// A value's kind, by where `sort` puts it among others.
fn rank(v: &Value) -> u8 {
    match v {
        Value::Empty => 0,
        Value::Number(_) => 1,
        Value::Text(_) => 2,
        Value::Bool(_) => 3,
        Value::Date(_) => 4,
        Value::Person(_) | Value::Page(_) | Value::List(_) => 5,
    }
}

/// The order `sort` puts values in, when `first` is the [`rank`] of the first that isn't empty:
/// one order for any mix of them, as sorting needs. An empty one is the zero of that kind; kinds
/// without an order between them go by kind.
fn sort_order(first: Option<u8>) -> impl Fn(&Value, &Value) -> Ordering {
    let empty = first.filter(|r| *r < 4).unwrap_or(0);
    let of = move |v: &Value| match v {
        Value::Empty => empty,
        v => rank(v),
    };
    move |a, b| {
        of(a).cmp(&of(b)).then_with(|| match (a, b) {
            (Value::Number(x), Value::Number(y)) => (x + 0.0).total_cmp(&(y + 0.0)),
            (Value::Empty, Value::Number(y)) => 0.0_f64.total_cmp(&(y + 0.0)),
            (Value::Number(x), Value::Empty) => (x + 0.0).total_cmp(&0.0),
            _ => compare(a, b).unwrap_or(Ordering::Equal),
        })
    }
}

fn numbers(args: &[Value], what: &str, out: &mut Vec<f64>) -> Result<(), Error> {
    for a in args {
        match a {
            Value::List(items) => numbers(items, what, out)?,
            Value::Empty => {}
            other => out.push(num(other, what)?),
        }
    }
    Ok(())
}

fn median(mut v: Vec<f64>) -> Value {
    if v.is_empty() {
        return Value::Empty;
    }
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    Value::Number(if v.len().is_multiple_of(2) {
        f64::midpoint(v[mid - 1], v[mid])
    } else {
        v[mid]
    })
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

fn date_value(d: DateTime) -> Value {
    Value::Date(DateValue {
        start: d,
        end: None,
    })
}

impl<'a> Eval<'a> {
    fn eval(&mut self, e: &'a Expr) -> Result<Held, Error> {
        let budget = self.meter.budget;
        let _nested = budget.enter(1)?;
        self.meter.step(1)?;
        match e {
            Expr::Number(n) => self.made(Value::Number(*n)),
            Expr::Text(s) => {
                self.meter.room(s.len() as u64)?;
                self.made(Value::Text(s.clone()))
            }
            Expr::Bool(b) => self.made(Value::Bool(*b)),
            Expr::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    let v = self.eval(i)?;
                    out.push(self.own(v)?);
                }
                self.made_list(out)
            }
            Expr::Name(n) => {
                self.meter.step(self.vars.len() as u64 / 16)?;
                match self.vars.iter().rev().find(|(name, _)| name == n) {
                    Some((_, v)) => Ok(v.clone()),
                    None => err(format!("{n} isn't defined here")),
                }
            }
            Expr::Unary { op, expr } => {
                let v = self.eval(expr)?;
                self.made(match op {
                    Unary::Neg => Value::Number(-num(&v, "-")?),
                    Unary::Plus => Value::Number(num(&v, "+")?),
                    Unary::Not => Value::Bool(!boolean(&v, "not")?),
                })
            }
            Expr::If { cond, then, other } => {
                if boolean(&*self.eval(cond)?, "if")? {
                    self.eval(then)
                } else {
                    self.eval(other)
                }
            }
            Expr::Binary { op, left, right } => {
                let a = self.eval(left)?;
                // These two need their right side only when the left one doesn't settle it.
                let settles = match op {
                    Binary::And => Some(("and", false)),
                    Binary::Or => Some(("or", true)),
                    _ => None,
                };
                if let Some((what, settled)) = settles {
                    let v = boolean(&a, what)?;
                    let v = if v == settled {
                        v
                    } else {
                        boolean(&*self.eval(right)?, what)?
                    };
                    return self.made(Value::Bool(v));
                }
                let b = self.eval(right)?;
                self.takes(&[&a, &b])?;
                self.made(binary(*op, &a, &b)?)
            }
            Expr::Call { name, args } => self.call(name, args),
        }
    }

    /// Counts a value just computed. What could be far larger than what it came from is
    /// counted before it is made, too.
    fn made(&self, v: Value) -> Result<Held, Error> {
        let (bytes, nesting) = measure(&v);
        if nesting > MAX_LIST_NESTING {
            return Err(too_deep());
        }
        self.meter.make(bytes)?;
        Ok(Rc::new(v))
    }

    /// Counts a list whose items are counted already.
    fn made_list(&self, items: Vec<Value>) -> Result<Held, Error> {
        self.meter.make(list_bytes(items.len()))?;
        let v = Value::List(items);
        let (bytes, nesting) = measure(&v);
        self.meter.read(bytes)?;
        if nesting > MAX_LIST_NESTING {
            return Err(too_deep());
        }
        Ok(Rc::new(v))
    }

    fn copy(&self, v: &Value) -> Result<Value, Error> {
        self.meter.make(measure(v).0)?;
        Ok(v.clone())
    }

    /// The value itself, copied only when something else holds it too.
    fn own(&self, v: Held) -> Result<Value, Error> {
        Rc::try_unwrap(v).or_else(|v| self.copy(&v))
    }

    /// Counts reading `args`, and checks there's room to make as much again.
    fn takes(&self, args: &[&Value]) -> Result<(), Error> {
        let mut total = 0;
        for a in args {
            let bytes = measure(a).0;
            self.meter.step(bytes / STEP_BYTES)?;
            total += bytes;
        }
        self.meter.room(total)
    }

    /// Runs `body` once per item of the list `args[0]`, with `current` and `index` set, until
    /// `step` gives a value.
    fn each(
        &mut self,
        args: &'a [Expr],
        what: &str,
        mut step: impl FnMut(&Self, usize, &Value, Held) -> Result<Option<Value>, Error>,
    ) -> Result<Option<Value>, Error> {
        let [over, body, ..] = args else {
            return err(format!("{what}() needs a list and an expression"));
        };
        let over = self.eval(over)?;
        for (i, item) in items(&over).iter().enumerate() {
            let current = Rc::new(self.copy(item)?);
            self.vars.push(("current", current));
            self.vars.push(("index", Rc::new(Value::Number(i as f64))));
            let out = self.eval(body);
            self.vars.truncate(self.vars.len() - 2);
            if let Some(done) = step(self, i, item, out?)? {
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// `let` and `lets`: each name bound in turn, then the last expression.
    fn bind(&mut self, name: &str, args: &'a [Expr]) -> Result<Held, Error> {
        let Some((body, binds)) = args.split_last() else {
            return err(format!("{name}() needs a name, a value and an expression"));
        };
        if binds.len() % 2 != 0 || binds.is_empty() {
            return err(format!("{name}() needs a name, a value and an expression"));
        }
        for pair in binds.as_chunks::<2>().0 {
            let Expr::Name(var) = &pair[0] else {
                return err(format!("{name}() names its variables with plain words"));
            };
            let v = self.eval(&pair[1])?;
            self.vars.push((var, v));
        }
        self.eval(body)
    }

    /// The functions that run an expression for each item of a list; none when `name` isn't one.
    fn over_list(&mut self, name: &str, args: &'a [Expr]) -> Option<Result<Held, Error>> {
        Some(match name {
            "map" => self.map(args),
            "filter" => self.filter(args),
            "find" | "findIndex" | "some" | "every" => self.first_that(name, args),
            "count" if args.len() == 2 => self.count(args),
            "sort" if args.len() == 2 => self.sort_by(args),
            _ => return None,
        })
    }

    fn map(&mut self, args: &'a [Expr]) -> Result<Held, Error> {
        let mut out = Vec::new();
        self.each(args, "map", |ev, _, _, v| {
            out.push(ev.own(v)?);
            Ok(None)
        })?;
        self.made_list(out)
    }

    fn filter(&mut self, args: &'a [Expr]) -> Result<Held, Error> {
        let mut out = Vec::new();
        self.each(args, "filter", |ev, _, item, keep| {
            if boolean(&keep, "filter()")? {
                out.push(ev.copy(item)?);
            }
            Ok(None)
        })?;
        self.made_list(out)
    }

    /// `find`, `findIndex`, `some` and `every`: they stop at the first item that settles it.
    fn first_that(&mut self, name: &str, args: &'a [Expr]) -> Result<Held, Error> {
        let found = self.each(args, name, |ev, i, item, hit| {
            let hit = matches!(*hit, Value::Bool(true));
            if hit == (name == "every") {
                return Ok(None);
            }
            Ok(Some(match name {
                "find" => ev.copy(item)?,
                "findIndex" => Value::Number(i as f64),
                _ => Value::Bool(hit),
            }))
        })?;
        self.made(found.unwrap_or(match name {
            "find" => Value::Empty,
            "findIndex" => Value::Number(-1.0),
            _ => Value::Bool(name == "every"),
        }))
    }

    fn count(&mut self, args: &'a [Expr]) -> Result<Held, Error> {
        let mut n = 0.0;
        self.each(args, "count", |_, _, _, hit| {
            if matches!(*hit, Value::Bool(true)) {
                n += 1.0;
            }
            Ok(None)
        })?;
        self.made(Value::Number(n))
    }

    fn sort_by(&mut self, args: &'a [Expr]) -> Result<Held, Error> {
        let mut keyed = Vec::new();
        self.each(args, "sort", |ev, _, item, key| {
            keyed.push((key, ev.copy(item)?));
            Ok(None)
        })?;
        let bytes = keyed.iter().map(|(k, _)| measure(k).0).sum();
        self.sorts(keyed.len(), bytes)?;
        let order = sort_order(keyed.iter().map(|(k, _)| rank(k)).find(|r| *r > 0));
        keyed.sort_by(|a, b| order(&a.0, &b.0));
        self.made_list(keyed.into_iter().map(|(_, v)| v).collect())
    }

    /// Counts sorting `n` values that hold `bytes`.
    fn sorts(&self, n: usize, bytes: u64) -> Result<(), Error> {
        let rounds = u64::from(usize::BITS - n.leading_zeros());
        self.meter
            .step((n as u64 + bytes / STEP_BYTES).saturating_mul(rounds))
    }

    /// Everything here is on the stack once per level of a nested formula, so what doesn't
    /// compute an argument is in [`Self::apply`].
    fn call(&mut self, name: &str, args: &'a [Expr]) -> Result<Held, Error> {
        // The functions that decide which of their arguments to compute.
        match name {
            "if" => {
                let [c, t, o] = args else {
                    return err("if() needs a condition and two values");
                };
                return if boolean(&*self.eval(c)?, "if")? {
                    self.eval(t)
                } else {
                    self.eval(o)
                };
            }
            "ifs" => {
                let (pairs, rest) = args.as_chunks::<2>();
                for [cond, value] in pairs {
                    if boolean(&*self.eval(cond)?, "ifs")? {
                        return self.eval(value);
                    }
                }
                return match rest {
                    [other] => self.eval(other),
                    _ => self.made(Value::Empty),
                };
            }
            "let" | "lets" => {
                let before = self.vars.len();
                let out = self.bind(name, args);
                self.vars.truncate(before);
                return out;
            }
            _ => {}
        }
        if let Some(v) = self.over_list(name, args) {
            return v;
        }
        let mut held = Vec::with_capacity(args.len());
        for a in args {
            held.push(self.eval(a)?);
        }
        if name == "prop" {
            return self.prop(&held);
        }
        self.apply(name, &held)
    }

    fn prop(&mut self, args: &[Held]) -> Result<Held, Error> {
        let (page, name) = match args {
            [name] => (None, name),
            [page, name] => (Some(page), name),
            _ => {
                return err(format!("prop() takes 1 to 2 arguments, not {}", args.len()));
            }
        };
        let Value::Text(name) = &**name else {
            return err("prop() needs a property's name, in quotes");
        };
        let page = match page.map(|p| &**p) {
            None => None,
            Some(Value::Page(page)) => Some(page.id),
            Some(Value::Empty) => return self.made(Value::Empty),
            Some(_) => return err("prop() needs a property's name, in quotes"),
        };
        if page.is_none()
            && let Some(v) = self.props.get(name)
        {
            return Ok(v.clone());
        }
        let v = self.made(self.ctx.prop(page, name)?)?;
        if page.is_none() {
            self.props.insert(name.clone(), v.clone());
        }
        Ok(v)
    }

    /// `test`, `match`, `replace` and `replaceAll`.
    fn search(&self, name: &str, s: &str, pattern: &str, with: &str) -> Result<Value, Error> {
        let p = self.meter.pattern(pattern)?;
        self.meter.may_search(&p, s)?;
        let mut clock = Clock::start();
        let out = match name {
            "test" => Value::Bool(p.re.is_match(s)),
            "match" => {
                let mut out = Vec::new();
                let mut bytes = 0;
                for m in p.re.find_iter(s) {
                    bytes += list_bytes(1) + m.len() as u64;
                    self.meter.step(1)?;
                    self.meter.room(bytes)?;
                    clock.count(&self.meter)?;
                    out.push(Value::Text(m.as_str().to_owned()));
                }
                Value::List(out)
            }
            _ => Value::Text(self.replace(&p, s, with, name == "replaceAll", &mut clock)?),
        };
        clock.count(&self.meter)?;
        Ok(out)
    }

    fn replace(
        &self,
        p: &Pattern,
        s: &str,
        with: &str,
        all: bool,
        clock: &mut Clock,
    ) -> Result<String, Error> {
        // Each `$` can stand for as much as the whole match.
        let groups = with.matches('$').count() as u64;
        let mut out = String::new();
        let mut done = 0;
        let mut put = |upto: std::ops::Range<usize>, fill: &dyn Fn(&mut String)| {
            let most = (upto.start - done) as u64
                + with.len() as u64
                + groups.saturating_mul(upto.len() as u64);
            self.meter.read(most)?;
            self.meter.room(most.saturating_add(out.len() as u64))?;
            clock.count(&self.meter)?;
            out.push_str(&s[done..upto.start]);
            fill(&mut out);
            done = upto.end;
            Ok::<_, Error>(())
        };
        let limit = if all { usize::MAX } else { 1 };
        if groups == 0 {
            for m in p.re.find_iter(s).take(limit) {
                put(m.range(), &|out| out.push_str(with))?;
            }
        } else {
            for c in p.re.captures_iter(s).take(limit) {
                put(c.get_match().range(), &|out| c.expand(with, out))?;
            }
        }
        self.meter.room((out.len() + s.len() - done) as u64)?;
        out.push_str(&s[done..]);
        Ok(out)
    }

    /// The functions that take values, whatever computed them.
    #[inline(never)]
    #[allow(clippy::too_many_lines)]
    fn apply(&self, name: &str, held: &[Held]) -> Result<Held, Error> {
        let a: Vec<&Value> = held.iter().map(|v| &**v).collect();
        let a = a.as_slice();
        // These look at one item, or at how many there are, and not through the whole list.
        if !(matches!(name, "at" | "first" | "last" | "count" | "empty" | "id")
            || (name == "length" && matches!(a, [Value::List(_)])))
        {
            self.takes(a)?;
        }
        self.made(self.value(name, a)?)
    }

    #[allow(clippy::too_many_lines)]
    fn value(&self, name: &str, a: &[&Value]) -> Result<Value, Error> {
        let arity = |min: usize, max: usize| -> Result<(), Error> {
            if a.len() < min || a.len() > max {
                let want = if min == max {
                    format!("{min}")
                } else {
                    format!("{min} to {max}")
                };
                return err(format!("{name}() takes {want} arguments, not {}", a.len()));
            }
            Ok(())
        };
        let n = |i: usize| num(a[i], name);
        let t = |i: usize| text(a[i]);
        let offset = self.ctx.utc_offset();
        Ok(match name {
            "empty" => {
                arity(0, 1)?;
                match a.first() {
                    None => Value::Empty,
                    Some(v) => Value::Bool(v.is_empty()),
                }
            }
            "not" => {
                arity(1, 1)?;
                Value::Bool(!boolean(a[0], name)?)
            }
            "and" => Value::Bool(
                a.iter()
                    .map(|v| boolean(v, name))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .all(|b| b),
            ),
            "or" => Value::Bool(
                a.iter()
                    .map(|v| boolean(v, name))
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .any(|b| b),
            ),
            "equal" => {
                arity(2, 2)?;
                Value::Bool(equal(a[0], a[1]))
            }
            "unequal" => {
                arity(2, 2)?;
                Value::Bool(!equal(a[0], a[1]))
            }
            "add" => {
                arity(2, 2)?;
                return binary(Binary::Add, a[0], a[1]);
            }
            "subtract" => {
                arity(2, 2)?;
                return binary(Binary::Sub, a[0], a[1]);
            }
            "multiply" => {
                arity(2, 2)?;
                return binary(Binary::Mul, a[0], a[1]);
            }
            "divide" => {
                arity(2, 2)?;
                return binary(Binary::Div, a[0], a[1]);
            }
            "mod" => {
                arity(2, 2)?;
                return binary(Binary::Rem, a[0], a[1]);
            }
            "pow" => {
                arity(2, 2)?;
                return binary(Binary::Pow, a[0], a[1]);
            }
            "abs" | "ceil" | "floor" | "sqrt" | "cbrt" | "exp" | "ln" | "log10" | "log2"
            | "sign" => {
                arity(1, 1)?;
                let x = n(0)?;
                Value::Number(match name {
                    "abs" => x.abs(),
                    "ceil" => x.ceil(),
                    "floor" => x.floor(),
                    "sqrt" => x.sqrt(),
                    "cbrt" => x.cbrt(),
                    "exp" => x.exp(),
                    "ln" => x.ln(),
                    "log10" => x.log10(),
                    "log2" => x.log2(),
                    _ => {
                        if x > 0.0 {
                            1.0
                        } else if x < 0.0 {
                            -1.0
                        } else {
                            x
                        }
                    }
                })
            }
            "round" => {
                arity(1, 2)?;
                let x = n(0)?;
                let places = if a.len() == 2 { n(1)?.trunc() } else { 0.0 };
                let scale = 10f64.powf(places);
                let r = js_round(x * scale) / scale;
                // -0 shows as 0.
                Value::Number(if r == 0.0 { 0.0 } else { r })
            }
            "pi" => Value::Number(std::f64::consts::PI),
            "e" => Value::Number(std::f64::consts::E),
            "max" | "min" | "sum" | "mean" | "average" | "median" => {
                let v = {
                    let mut out = Vec::new();
                    for x in a {
                        numbers(std::slice::from_ref(*x), name, &mut out)?;
                    }
                    out
                };
                match name {
                    "sum" => Value::Number(v.iter().sum()),
                    "median" => median(v),
                    _ if v.is_empty() => Value::Empty,
                    "max" => Value::Number(v.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
                    "min" => Value::Number(v.iter().copied().fold(f64::INFINITY, f64::min)),
                    _ => Value::Number(v.iter().sum::<f64>() / v.len() as f64),
                }
            }
            "toNumber" => {
                arity(1, 1)?;
                match a[0] {
                    Value::Number(x) => Value::Number(*x),
                    Value::Bool(b) => Value::Number(if *b { 1.0 } else { 0.0 }),
                    Value::Text(s) => parse_float(s),
                    Value::Date(d) => Value::Number(date::timestamp(d.start, offset)),
                    Value::Empty => Value::Empty,
                    other => return err(format!("toNumber() can't read a {}", type_name(other))),
                }
            }
            "format" => {
                arity(1, 1)?;
                Value::Text(a[0].format())
            }
            "length" => {
                arity(1, 1)?;
                match a[0] {
                    Value::List(l) => Value::Number(l.len() as f64),
                    Value::Text(s) => Value::Number(s.chars().count() as f64),
                    Value::Empty => Value::Number(0.0),
                    other => {
                        return err(format!(
                            "length() needs text or a list, not a {}",
                            type_name(other)
                        ));
                    }
                }
            }
            "substring" => {
                arity(2, 3)?;
                let end = if a.len() == 3 {
                    Some(int(a[2], name)?)
                } else {
                    None
                };
                Value::Text(chars_slice(&t(0), int(a[1], name)?, end))
            }
            "contains" => {
                arity(2, 2)?;
                match a[0] {
                    Value::List(l) => Value::Bool(l.iter().any(|v| equal(v, a[1]))),
                    _ => Value::Bool(t(0).contains(&t(1))),
                }
            }
            "test" | "match" => {
                arity(2, 2)?;
                self.search(name, &t(0), &t(1), "")?
            }
            "replace" | "replaceAll" => {
                arity(3, 3)?;
                self.search(name, &t(0), &t(1), &t(2))?
            }
            "lower" => {
                arity(1, 1)?;
                Value::Text(t(0).to_lowercase())
            }
            "upper" => {
                arity(1, 1)?;
                Value::Text(t(0).to_uppercase())
            }
            "trim" => {
                arity(1, 1)?;
                Value::Text(t(0).trim().to_owned())
            }
            "repeat" => {
                arity(2, 2)?;
                let times = usize::try_from(int(a[1], name)?.clamp(0, 10_000)).unwrap_or(0);
                let s = t(0);
                if s.len().saturating_mul(times) > 1_000_000 {
                    return err("repeat() would make too long a text");
                }
                self.meter.room((s.len() * times) as u64)?;
                Value::Text(s.repeat(times))
            }
            "padStart" | "padEnd" => {
                arity(2, 3)?;
                let s = t(0);
                let target = usize::try_from(int(a[1], name)?.clamp(0, 100_000)).unwrap_or(0);
                let pad = if a.len() == 3 { t(2) } else { " ".to_owned() };
                let have = s.chars().count();
                if have >= target || pad.is_empty() {
                    Value::Text(s)
                } else {
                    self.meter.read(4 * target as u64)?;
                    self.meter.room((s.len() + 4 * target) as u64)?;
                    let fill: String = pad.chars().cycle().take(target - have).collect();
                    Value::Text(if name == "padStart" {
                        fill + &s
                    } else {
                        s + &fill
                    })
                }
            }
            "link" => {
                arity(2, 2)?;
                Value::Text(t(0))
            }
            "style" | "unstyle" => {
                if a.is_empty() {
                    return err(format!("{name}() needs text"));
                }
                Value::Text(t(0))
            }
            "split" => {
                arity(1, 2)?;
                let s = t(0);
                let sep = if a.len() == 2 { t(1) } else { String::new() };
                let parts = if sep.is_empty() {
                    s.chars().count()
                } else {
                    s.matches(sep.as_str()).count() + 1
                };
                self.meter.room(s.len() as u64 + list_bytes(parts))?;
                Value::List(if sep.is_empty() {
                    s.chars().map(|c| Value::Text(c.to_string())).collect()
                } else {
                    s.split(sep.as_str())
                        .map(|p| Value::Text(p.to_owned()))
                        .collect()
                })
            }
            "join" => {
                arity(1, 2)?;
                let sep = if a.len() == 2 { t(1) } else { String::new() };
                let mut out = String::new();
                for (i, v) in items(a[0]).iter().enumerate() {
                    let v = text(v);
                    let more = v.len() + if i > 0 { sep.len() } else { 0 };
                    self.meter.read(more as u64)?;
                    self.meter.room((out.len() + more) as u64)?;
                    if i > 0 {
                        out.push_str(&sep);
                    }
                    out.push_str(&v);
                }
                Value::Text(out)
            }
            "concat" => Value::List(a.iter().flat_map(|v| items(v)).cloned().collect()),
            "at" => {
                arity(2, 2)?;
                let l = items(a[0]);
                list_index(l.len(), int(a[1], name)?).map_or(Value::Empty, |i| l[i].clone())
            }
            "first" | "last" => {
                arity(1, 1)?;
                let l = items(a[0]);
                let item = if name == "first" { l.first() } else { l.last() };
                item.cloned().unwrap_or(Value::Empty)
            }
            "slice" => {
                arity(2, 3)?;
                match a[0] {
                    Value::Text(s) => {
                        let len = s.chars().count();
                        let start = int(a[1], name)?;
                        let end = if a.len() == 3 {
                            int(a[2], name)?
                        } else {
                            len as i64
                        };
                        let fix = |i: i64| if i < 0 { (len as i64 + i).max(0) } else { i };
                        let (s0, e0) = (fix(start), fix(end));
                        if s0 >= e0 {
                            Value::Text(String::new())
                        } else {
                            Value::Text(chars_slice(s, s0, Some(e0)))
                        }
                    }
                    other => {
                        let l = items(other);
                        let len = l.len() as i64;
                        let fix = |i: i64| (if i < 0 { len + i } else { i }).clamp(0, len) as usize;
                        let start = fix(int(a[1], name)?);
                        let end = if a.len() == 3 {
                            fix(int(a[2], name)?)
                        } else {
                            l.len()
                        };
                        Value::List(if start < end {
                            l[start..end].to_vec()
                        } else {
                            Vec::new()
                        })
                    }
                }
            }
            "splice" => {
                if a.len() < 3 {
                    return err("splice() needs a list, a start and a count");
                }
                let mut l = items(a[0]).to_vec();
                let len = l.len() as i64;
                let s = int(a[1], name)?;
                let start = (if s < 0 { len + s } else { s }).clamp(0, len) as usize;
                let count = usize::try_from(int(a[2], name)?.max(0)).unwrap_or(0);
                let end = start.saturating_add(count).min(l.len());
                l.splice(start..end, a[3..].iter().map(|v| (*v).clone()));
                Value::List(l)
            }
            "sort" => {
                arity(1, 1)?;
                let mut l = items(a[0]).to_vec();
                self.sorts(l.len(), measure(a[0]).0)?;
                l.sort_by(sort_order(items(a[0]).iter().map(rank).find(|r| *r > 0)));
                Value::List(l)
            }
            "reverse" => {
                arity(1, 1)?;
                let mut l = items(a[0]).to_vec();
                l.reverse();
                Value::List(l)
            }
            "unique" => {
                arity(1, 1)?;
                let mut out: Vec<Value> = Vec::new();
                for v in items(a[0]) {
                    // Each is compared with every one kept so far.
                    let cost = 1 + measure(v).0 / STEP_BYTES;
                    self.meter
                        .step((out.len() as u64 / 4).saturating_mul(cost))?;
                    if !out.iter().any(|o| equal(o, v)) {
                        out.push(v.clone());
                    }
                }
                Value::List(out)
            }
            "includes" => {
                arity(2, 2)?;
                Value::Bool(items(a[0]).iter().any(|v| equal(v, a[1])))
            }
            "flat" => {
                arity(1, 1)?;
                Value::List(items(a[0]).iter().flat_map(items).cloned().collect())
            }
            "count" => {
                arity(1, 1)?;
                Value::Number(items(a[0]).len() as f64)
            }
            "now" => date_value(self.ctx.now()),
            "today" => date_value(DateTime::day(self.ctx.now().day)),
            "minute" | "hour" | "day" | "date" | "week" | "month" | "year" => {
                arity(1, 1)?;
                let Some(d) = date_of(a[0]) else {
                    return Ok(Value::Empty);
                };
                let p = date::to_primitive(d.start);
                Value::Number(f64::from(match name {
                    "minute" => i32::from(p.minute()),
                    "hour" => i32::from(p.hour()),
                    // 1 is Monday, 7 Sunday.
                    "day" => i32::from(p.weekday().number_from_monday()),
                    "date" => i32::from(p.day()),
                    "week" => i32::from(p.iso_week()),
                    "month" => i32::from(u8::from(p.month())),
                    _ => p.year(),
                }))
            }
            "dateAdd" | "dateSubtract" => {
                arity(3, 3)?;
                let Some(d) = date_of(a[0]) else {
                    return Ok(Value::Empty);
                };
                let Some(unit) = date::unit(&t(2)) else {
                    return err(format!("{name}() doesn't know the unit {:?}", t(2)));
                };
                let amount = if name == "dateAdd" { n(1)? } else { -n(1)? };
                date::add(d.start, amount, unit).map_or(Value::Empty, date_value)
            }
            "dateBetween" => {
                arity(3, 3)?;
                let (Some(x), Some(y)) = (date_of(a[0]), date_of(a[1])) else {
                    return Ok(Value::Empty);
                };
                let Some(unit) = date::unit(&t(2)) else {
                    return err(format!("dateBetween() doesn't know the unit {:?}", t(2)));
                };
                date::between(x.start, y.start, unit).map_or(Value::Empty, Value::Number)
            }
            "dateRange" => {
                arity(2, 2)?;
                match (date_of(a[0]), date_of(a[1])) {
                    (Some(x), Some(y)) => Value::Date(DateValue {
                        start: x.start,
                        end: Some(y.end.unwrap_or(y.start)),
                    }),
                    (Some(x), None) => Value::Date(x),
                    _ => Value::Empty,
                }
            }
            "dateStart" | "dateEnd" => {
                arity(1, 1)?;
                match date_of(a[0]) {
                    Some(d) if name == "dateEnd" => date_value(d.end.unwrap_or(d.start)),
                    Some(d) => date_value(d.start),
                    None => Value::Empty,
                }
            }
            "timestamp" => {
                arity(1, 1)?;
                match date_of(a[0]) {
                    Some(d) => Value::Number(date::timestamp(d.start, offset)),
                    None => Value::Empty,
                }
            }
            "fromTimestamp" => {
                arity(1, 1)?;
                date::from_timestamp(n(0)?, offset).map_or(Value::Empty, date_value)
            }
            "formatDate" => {
                arity(2, 3)?;
                match date_of(a[0]) {
                    Some(d) => {
                        let pattern = t(1);
                        // A letter of it can become a month's name or a whole timestamp.
                        self.meter.read(16 * pattern.len() as u64)?;
                        self.meter.room(16 * pattern.len() as u64)?;
                        Value::Text(date::format(d.start, &pattern))
                    }
                    None => Value::Empty,
                }
            }
            "parseDate" => {
                arity(1, 1)?;
                match DateTime::parse(&t(0)) {
                    Some(d) => date_value(d),
                    None => return err(format!("parseDate() can't read {:?}", t(0))),
                }
            }
            "name" | "email" => {
                arity(1, 1)?;
                let pick = |v: &Value| match v {
                    Value::Person(p) if name == "name" => Value::Text(p.name.clone()),
                    Value::Person(p) => p.email.clone().map_or(Value::Empty, Value::Text),
                    _ => Value::Empty,
                };
                match a[0] {
                    Value::List(l) => Value::List(l.iter().map(pick).collect()),
                    other => pick(other),
                }
            }
            "id" => {
                arity(0, 1)?;
                let id = match a.first() {
                    None => self.ctx.this_page().id,
                    Some(Value::Page(p)) => p.id,
                    Some(Value::Person(p)) => return Ok(Value::Text(p.id.clone())),
                    Some(_) => return Ok(Value::Empty),
                };
                Value::Text(id.as_uuid().simple().to_string())
            }
            _ => return err(format!("Notion has no function called {name}()")),
        })
    }
}

fn binary(op: Binary, a: &Value, b: &Value) -> Result<Value, Error> {
    use Binary as B;
    Ok(match op {
        B::Add => match (a, b) {
            (Value::Text(_), _) | (_, Value::Text(_)) => Value::Text(text(a) + &text(b)),
            (Value::List(x), Value::List(y)) => Value::List(x.iter().chain(y).cloned().collect()),
            _ => Value::Number(num(a, "+")? + num(b, "+")?),
        },
        B::Sub => Value::Number(num(a, "-")? - num(b, "-")?),
        B::Mul => Value::Number(num(a, "*")? * num(b, "*")?),
        B::Div => Value::Number(num(a, "/")? / num(b, "/")?),
        B::Rem => Value::Number(num(a, "%")? % num(b, "%")?),
        B::Pow => Value::Number(num(a, "^")?.powf(num(b, "^")?)),
        B::Eq => Value::Bool(equal(a, b)),
        B::Ne => Value::Bool(!equal(a, b)),
        B::Lt | B::Le | B::Gt | B::Ge => {
            let Some(order) = compare(a, b) else {
                return Ok(Value::Bool(false));
            };
            Value::Bool(match op {
                B::Lt => order == Ordering::Less,
                B::Le => order != Ordering::Greater,
                B::Gt => order == Ordering::Greater,
                _ => order != Ordering::Less,
            })
        }
        B::And | B::Or => unreachable!("decided before both sides are computed"),
    })
}
