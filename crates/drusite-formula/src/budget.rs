// SPDX-License-Identifier: AGPL-3.0-or-later

//! What computing formulas may cost. A formula is data from whoever edits the database, and a
//! short one can ask for any amount of memory or time, so everything it does is counted, and
//! memory is counted before it is taken. A formula that goes over gives an error in its cell,
//! like any other formula that can't be computed.
//!
//! One formula's cost doesn't depend on which others were computed before it: each has its own
//! limits, the same on every device. The [`Budget`] around them bounds all the formulas of one
//! computation together, far above what a real workspace needs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::{Error, Value};

/// How deep a formula may nest, in what is written and in the tree it is read into.
pub(crate) const MAX_NESTING: u32 = 200;
/// The longest formula, in bytes.
pub(crate) const MAX_SOURCE: usize = 64 * 1024;
/// How deep a list may hold lists.
pub(crate) const MAX_LIST_NESTING: u32 = 50;

/// How deep the formulas that lead to each other may nest together: a formula reading a formula
/// property computes it inside its own computation, on one stack.
const MAX_DEPTH: u32 = 300;
/// What one property reading another adds to that, for the calls between the two formulas.
const HOP: u32 = 4;

/// The steps one formula may take on one row. A step is an operation, or [`STEP_BYTES`] of text
/// or list read or copied.
const FORMULA_STEPS: u64 = 20_000_000;
/// The bytes of text and lists one formula may make on one row.
const FORMULA_BYTES: u64 = 64 << 20;
pub(crate) const STEP_BYTES: u64 = 64;

/// The largest compiled regular expressions, tried in turn: the first one a pattern fits says
/// what searching with it can cost.
const PATTERN_SIZES: [usize; 5] = [1 << 12, 1 << 14, 1 << 16, 1 << 18, 1 << 20];
/// The longest regular expression, in bytes.
const PATTERN_SOURCE: usize = 10_000;
/// The most memory a search with one may take, by its size and its groups.
const PATTERN_MEMORY: usize = 32 << 20;
/// The most one search may cost: the text's length times the pattern's size.
const SEARCH: u64 = 40_000_000_000;
/// Compiled patterns kept for the next row.
const PATTERNS_KEPT: usize = 64;

/// What the formulas of one computation may cost together.
#[derive(Debug)]
pub struct Budget {
    steps: Cell<u64>,
    bytes: Cell<u64>,
    depth: Cell<u32>,
    patterns: RefCell<HashMap<String, Rc<Pattern>>>,
}

impl Default for Budget {
    fn default() -> Self {
        Self::new(1_000_000_000, 512 << 20)
    }
}

impl Budget {
    /// `steps` in all, and `bytes` of values held at once.
    pub fn new(steps: u64, bytes: u64) -> Self {
        Self {
            steps: Cell::new(steps),
            bytes: Cell::new(bytes),
            depth: Cell::default(),
            patterns: RefCell::default(),
        }
    }

    /// Counts `steps`; false once there are none left.
    pub fn step(&self, steps: u64) -> bool {
        let left = self.steps.get().checked_sub(steps);
        self.steps.set(left.unwrap_or(0));
        left.is_some()
    }

    /// Counts `bytes` as held until they're given [`back`](Self::back); false, counting nothing,
    /// when there isn't room.
    pub fn hold(&self, bytes: u64) -> bool {
        match self.bytes.get().checked_sub(bytes) {
            Some(left) => {
                self.bytes.set(left);
                true
            }
            None => false,
        }
    }

    pub fn back(&self, bytes: u64) {
        self.bytes.set(self.bytes.get().saturating_add(bytes));
    }

    /// Goes from one property into another it reads, until the guard is dropped.
    pub fn hop(&self) -> Result<Nested<'_>, Error> {
        self.enter(HOP)
    }

    pub(crate) fn enter(&self, levels: u32) -> Result<Nested<'_>, Error> {
        let depth = self.depth.get() + levels;
        if depth > MAX_DEPTH {
            return Err(too_deep());
        }
        self.depth.set(depth);
        Ok(Nested {
            budget: self,
            levels,
        })
    }
}

/// Some levels of nesting, left when this is dropped.
#[derive(Debug)]
pub struct Nested<'a> {
    budget: &'a Budget,
    levels: u32,
}

impl Drop for Nested<'_> {
    fn drop(&mut self) {
        self.budget.depth.set(self.budget.depth.get() - self.levels);
    }
}

pub(crate) fn too_deep() -> Error {
    Error::new("the formula is nested too deeply")
}

/// One formula's own count, inside a computation's.
pub(crate) struct Meter<'a> {
    pub(crate) budget: &'a Budget,
    steps: Cell<u64>,
    bytes: Cell<u64>,
}

impl<'a> Meter<'a> {
    pub(crate) fn new(budget: &'a Budget) -> Self {
        Self {
            budget,
            steps: Cell::new(FORMULA_STEPS),
            bytes: Cell::new(FORMULA_BYTES),
        }
    }

    pub(crate) fn step(&self, steps: u64) -> Result<(), Error> {
        let left = self.steps.get().checked_sub(steps);
        self.steps.set(left.unwrap_or(0));
        if left.is_none() {
            return Err(Error::new("the formula takes too long to compute"));
        }
        if !self.budget.step(steps) {
            return Err(Error::new(
                "the formulas here take too long to compute together",
            ));
        }
        Ok(())
    }

    /// Steps for reading or copying `bytes`.
    pub(crate) fn read(&self, bytes: u64) -> Result<(), Error> {
        self.step(1 + bytes / STEP_BYTES)
    }

    /// Whether `bytes` more could be made, before making them.
    pub(crate) fn room(&self, bytes: u64) -> Result<(), Error> {
        if bytes > self.bytes.get() {
            return Err(Error::new("the formula makes too long a text or list"));
        }
        if bytes > self.budget.bytes.get() {
            return Err(Error::new(
                "the formulas here make too much text to compute together",
            ));
        }
        Ok(())
    }

    /// Counts `bytes` made. They stay counted until the formula is done.
    pub(crate) fn make(&self, bytes: u64) -> Result<(), Error> {
        self.room(bytes)?;
        self.read(bytes)?;
        self.bytes.set(self.bytes.get() - bytes);
        self.budget.hold(bytes);
        Ok(())
    }

    /// The regular expression `pattern`, compiled once for a computation.
    pub(crate) fn pattern(&self, pattern: &str) -> Result<Rc<Pattern>, Error> {
        if let Some(p) = self.budget.patterns.borrow().get(pattern) {
            return Ok(p.clone());
        }
        if pattern.len() > PATTERN_SOURCE {
            return Err(Error::new("too long a regular expression"));
        }
        let mut built = Err(Error::new("too large a regular expression"));
        for size in PATTERN_SIZES {
            self.read(size as u64)?;
            match regex::RegexBuilder::new(pattern).size_limit(size).build() {
                Ok(re) => {
                    built = Ok(Pattern { re, size });
                    break;
                }
                Err(regex::Error::CompiledTooBig(_)) => {}
                Err(e) => return Err(Error::new(format!("not a regular expression: {e}"))),
            }
        }
        let built = built?;
        // A search keeps two places per group for each state, and a state is 24 bytes or more.
        if built.size / 24 * built.re.captures_len() * 16 > PATTERN_MEMORY {
            return Err(Error::new("too many groups in the regular expression"));
        }
        let built = Rc::new(built);
        let mut kept = self.budget.patterns.borrow_mut();
        if kept.len() >= PATTERNS_KEPT {
            kept.clear();
        }
        kept.insert(pattern.to_owned(), built.clone());
        Ok(built)
    }

    /// Refuses a search of `text` for `pattern` that could take seconds by itself.
    pub(crate) fn may_search(&self, pattern: &Pattern, text: &str) -> Result<(), Error> {
        if (text.len() as u64).saturating_mul(pattern.size as u64) > SEARCH {
            return Err(Error::new(
                "too long a text for a regular expression of this size",
            ));
        }
        self.read(text.len() as u64)
    }
}

impl Drop for Meter<'_> {
    fn drop(&mut self) {
        self.budget.back(FORMULA_BYTES - self.bytes.get());
    }
}

/// A compiled regular expression.
#[derive(Debug)]
pub(crate) struct Pattern {
    pub(crate) re: regex::Regex,
    /// The size it compiled within.
    size: usize,
}

/// Counts the time searches take. What one costs depends on how far past its match it had to
/// look, which nothing but the time tells; a search that takes the milliseconds a real one does
/// isn't counted, so a formula still gives the same everywhere.
pub(crate) struct Clock {
    // The browser has no such clock.
    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    since: std::time::Instant,
}

impl Clock {
    pub(crate) fn start() -> Self {
        Self {
            #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
            since: std::time::Instant::now(),
        }
    }

    #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
    pub(crate) fn count(&mut self, meter: &Meter<'_>) -> Result<(), Error> {
        /// About what one step takes.
        const STEP_NANOS: u128 = 50;
        let took = self.since.elapsed();
        if took.as_millis() < 5 {
            return Ok(());
        }
        self.since = std::time::Instant::now();
        meter.step(u64::try_from(took.as_nanos() / STEP_NANOS).unwrap_or(u64::MAX))
    }

    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    #[allow(clippy::unused_self, clippy::unnecessary_wraps)]
    pub(crate) fn count(&mut self, _: &Meter<'_>) -> Result<(), Error> {
        Ok(())
    }
}

/// The bytes a value holds besides itself, and how deep its lists nest.
pub(crate) fn measure(v: &Value) -> (u64, u32) {
    match v {
        Value::Text(s) => (s.len() as u64, 0),
        Value::Person(p) => (
            (p.id.len() + p.name.len() + p.email.as_ref().map_or(0, String::len)) as u64,
            0,
        ),
        Value::Page(p) => (p.title.len() as u64, 0),
        Value::List(items) => {
            let mut bytes = list_bytes(items.len());
            let mut depth = 0;
            for i in items {
                let (b, d) = measure(i);
                bytes += b;
                depth = depth.max(d);
            }
            (bytes, depth + 1)
        }
        Value::Empty | Value::Number(_) | Value::Bool(_) | Value::Date(_) => (0, 0),
    }
}

pub(crate) const fn list_bytes(items: usize) -> u64 {
    (items as u64).saturating_mul(size_of::<Value>() as u64)
}

impl Value {
    /// The bytes it holds in memory, itself included.
    pub fn bytes(&self) -> u64 {
        size_of::<Self>() as u64 + measure(self).0
    }
}
