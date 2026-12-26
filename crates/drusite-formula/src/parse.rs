// SPDX-License-Identifier: AGPL-3.0-or-later

//! Reading a formula: tokens, then an expression tree.
//!
//! Precedence, loosest first, as Notion has it: `? :`, `or`/`||`, `and`/`&&`, `==` `!=`,
//! `<` `<=` `>` `>=`, `+` `-`, `*` `/` `%`, `^` (right to left, and looser than a sign, so
//! `-2 ^ 2` is 4), the prefix `-` `+` `not` `!`, then calls and methods (`x.f(y)` is
//! `f(x, y)`).
//!
//! A formula is read, checked, computed and dropped by walking its tree, so how deep the tree
//! may go is settled here, for all of them: [`MAX_NESTING`] levels, whether they come from
//! brackets or from a long run of operators.

use std::collections::HashSet;

use crate::Error;
use crate::budget::{MAX_NESTING, MAX_SOURCE, too_deep};

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Text(String),
    Bool(bool),
    List(Vec<Expr>),
    /// A name: a `let` variable, `current`, `index`.
    Name(String),
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Unary {
        op: Unary,
        expr: Box<Expr>,
    },
    Binary {
        op: Binary,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then: Box<Expr>,
        other: Box<Expr>,
    },
}

impl Expr {
    /// The properties of its own row the formula names, each once.
    pub fn own_props(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut left = vec![self];
        while let Some(e) = left.pop() {
            match e {
                Self::Number(_) | Self::Text(_) | Self::Bool(_) | Self::Name(_) => {}
                Self::List(items) => left.extend(items),
                Self::Unary { expr, .. } => left.push(expr),
                Self::Binary {
                    left: a, right: b, ..
                } => left.extend([&**a, &**b]),
                Self::If { cond, then, other } => left.extend([&**cond, &**then, &**other]),
                Self::Call { name, args } => {
                    if let ("prop", [Self::Text(prop)]) = (name.as_str(), args.as_slice())
                        && seen.insert(prop.as_str())
                    {
                        out.push(prop.as_str());
                    }
                    left.extend(args);
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unary {
    Neg,
    Plus,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
    End,
}

const OPS: [&str; 25] = [
    "==", "!=", "<=", ">=", "&&", "||", "+", "-", "*", "/", "%", "^", "<", ">", "!", "?", ":", "(",
    ")", "[", "]", ",", ".", "=", "≠",
];

fn lex(src: &str) -> Result<Vec<(Tok, usize)>, Error> {
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        // Comments: /* … */ and // … to the end of the line.
        if c == '/' && chars.get(i + 1).map(|p| p.1) == Some('*') {
            let rest = &src[at + 2..];
            let end = rest
                .find("*/")
                .ok_or_else(|| Error::syntax(at, "a comment that never ends"))?;
            let stop = at + 2 + end + 2;
            while i < chars.len() && chars[i].0 < stop {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1).map(|p| p.1) == Some('/') {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
            continue;
        }
        if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(|p| p.1.is_ascii_digit()))
        {
            let start = i;
            while i < chars.len() && (chars[i].1.is_ascii_digit() || chars[i].1 == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i].1 == 'e' || chars[i].1 == 'E') {
                let save = i;
                i += 1;
                if i < chars.len() && (chars[i].1 == '+' || chars[i].1 == '-') {
                    i += 1;
                }
                if i < chars.len() && chars[i].1.is_ascii_digit() {
                    while i < chars.len() && chars[i].1.is_ascii_digit() {
                        i += 1;
                    }
                } else {
                    i = save;
                }
            }
            let end = chars.get(i).map_or(src.len(), |p| p.0);
            let text = &src[chars[start].0..end];
            let n = text
                .parse()
                .map_err(|_| Error::syntax(at, format!("not a number: {text}")))?;
            out.push((Tok::Num(n), at));
            continue;
        }
        if c == '"' || c == '\u{201c}' {
            let close = if c == '"' { '"' } else { '\u{201d}' };
            let mut s = String::new();
            i += 1;
            loop {
                let Some(&(_, d)) = chars.get(i) else {
                    return Err(Error::syntax(at, "a text that never ends"));
                };
                i += 1;
                if d == close || (close == '\u{201d}' && d == '"') {
                    break;
                }
                if d == '\\' {
                    let Some(&(_, e)) = chars.get(i) else {
                        return Err(Error::syntax(at, "a text that never ends"));
                    };
                    i += 1;
                    s.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                } else {
                    s.push(d);
                }
            }
            out.push((Tok::Str(s), at));
            continue;
        }
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].1.is_alphanumeric() || chars[i].1 == '_') {
                i += 1;
            }
            let end = chars.get(i).map_or(src.len(), |p| p.0);
            out.push((Tok::Ident(src[chars[start].0..end].to_owned()), at));
            continue;
        }
        let rest = &src[at..];
        let Some(op) = OPS.iter().find(|op| rest.starts_with(**op)) else {
            return Err(Error::syntax(at, format!("unexpected {c:?}")));
        };
        i += op.chars().count();
        out.push((Tok::Op(op), at));
    }
    out.push((Tok::End, src.len()));
    Ok(out)
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    at: usize,
    /// How many expressions are being read, each inside the one before.
    nested: u32,
}

/// An expression, and how many levels its tree has.
struct Tree {
    expr: Expr,
    height: u32,
}

impl Tree {
    const fn leaf(expr: Expr) -> Self {
        Self { expr, height: 1 }
    }

    /// `expr`, made of trees of which the tallest has `tallest` levels.
    fn over(tallest: u32, expr: impl FnOnce() -> Expr) -> Result<Self, Error> {
        if tallest >= MAX_NESTING {
            return Err(too_deep());
        }
        Ok(Self {
            expr: expr(),
            height: tallest + 1,
        })
    }
}

/// Reads a formula.
pub fn parse(src: &str) -> Result<Expr, Error> {
    if src.len() > MAX_SOURCE {
        return Err(Error::new("the formula is too long"));
    }
    let mut p = Parser {
        toks: lex(src)?,
        at: 0,
        nested: 0,
    };
    if p.peek() == &Tok::End {
        return Err(Error::syntax(0, "the formula is empty"));
    }
    let e = p.ternary()?;
    match p.peek() {
        Tok::End => Ok(e.expr),
        _ => Err(Error::syntax(p.pos(), "unexpected text after the formula")),
    }
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.at].0
    }

    fn pos(&self) -> usize {
        self.toks[self.at].1
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.at].0.clone();
        if self.at + 1 < self.toks.len() {
            self.at += 1;
        }
        t
    }

    fn eat_op(&mut self, op: &str) -> bool {
        if matches!(self.peek(), Tok::Op(o) if *o == op) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_word(&mut self, word: &str) -> bool {
        if matches!(self.peek(), Tok::Ident(w) if w == word) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, op: &str) -> Result<(), Error> {
        if self.eat_op(op) {
            Ok(())
        } else {
            Err(Error::syntax(self.pos(), format!("expected {op}")))
        }
    }

    /// Reads what `read` does one level further in: every way the parser comes back to itself
    /// goes through here.
    fn deeper(&mut self, read: fn(&mut Self) -> Result<Tree, Error>) -> Result<Tree, Error> {
        if self.nested >= MAX_NESTING {
            return Err(too_deep());
        }
        self.nested += 1;
        let out = read(self);
        self.nested -= 1;
        out
    }

    fn ternary(&mut self) -> Result<Tree, Error> {
        self.deeper(Self::ternary_here)
    }

    fn ternary_here(&mut self) -> Result<Tree, Error> {
        let cond = self.binary(0)?;
        if !self.eat_op("?") {
            return Ok(cond);
        }
        let then = self.ternary()?;
        self.expect(":")?;
        let other = self.ternary()?;
        let tallest = cond.height.max(then.height).max(other.height);
        Tree::over(tallest, || Expr::If {
            cond: Box::new(cond.expr),
            then: Box::new(then.expr),
            other: Box::new(other.expr),
        })
    }

    /// The operator that comes next, of those read left to right, and how tightly it binds.
    fn operator(&self) -> Option<(Binary, u8)> {
        Some(match self.peek() {
            Tok::Ident(w) if w == "or" => (Binary::Or, 0),
            Tok::Ident(w) if w == "and" => (Binary::And, 1),
            Tok::Op(op) => match *op {
                "||" => (Binary::Or, 0),
                "&&" => (Binary::And, 1),
                "==" | "=" => (Binary::Eq, 2),
                "!=" | "≠" => (Binary::Ne, 2),
                "<=" => (Binary::Le, 3),
                ">=" => (Binary::Ge, 3),
                "<" => (Binary::Lt, 3),
                ">" => (Binary::Gt, 3),
                "+" => (Binary::Add, 4),
                "-" => (Binary::Sub, 4),
                "*" => (Binary::Mul, 5),
                "/" => (Binary::Div, 5),
                "%" => (Binary::Rem, 5),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// Operands and the operators between them that bind at least as tightly as `least`. It
    /// comes back to itself only for a tighter operator, so a few times at most.
    fn binary(&mut self, least: u8) -> Result<Tree, Error> {
        let mut left = self.power()?;
        while let Some((op, binds)) = self.operator()
            && binds >= least
        {
            self.bump();
            let right = self.binary(binds + 1)?;
            left = bin(op, left, right)?;
        }
        Ok(left)
    }

    fn power(&mut self) -> Result<Tree, Error> {
        let base = self.unary()?;
        if self.eat_op("^") {
            let exp = self.deeper(Self::power)?;
            return bin(Binary::Pow, base, exp);
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<Tree, Error> {
        let op = if self.eat_op("-") {
            Unary::Neg
        } else if self.eat_op("+") {
            Unary::Plus
        } else if self.eat_op("!") || self.eat_word("not") {
            Unary::Not
        } else {
            return self.postfix();
        };
        let inner = self.deeper(Self::unary)?;
        Tree::over(inner.height, || Expr::Unary {
            op,
            expr: Box::new(inner.expr),
        })
    }

    fn postfix(&mut self) -> Result<Tree, Error> {
        let mut e = self.primary()?;
        while self.eat_op(".") {
            let at = self.pos();
            let Tok::Ident(name) = self.bump() else {
                return Err(Error::syntax(at, "expected a function name after ."));
            };
            let mut args = vec![e.expr];
            let mut tallest = e.height;
            if self.eat_op("(") {
                let (more, height) = self.args(")")?;
                args.extend(more);
                tallest = tallest.max(height);
            }
            e = Tree::over(tallest, || Expr::Call { name, args })?;
        }
        Ok(e)
    }

    /// Expressions up to `close`, and how many levels the tallest has.
    fn args(&mut self, close: &str) -> Result<(Vec<Expr>, u32), Error> {
        let mut args = Vec::new();
        let mut tallest = 0;
        if self.eat_op(close) {
            return Ok((args, tallest));
        }
        loop {
            let arg = self.ternary()?;
            args.push(arg.expr);
            tallest = tallest.max(arg.height);
            if self.eat_op(close) {
                return Ok((args, tallest));
            }
            self.expect(",")?;
        }
    }

    fn primary(&mut self) -> Result<Tree, Error> {
        let at = self.pos();
        match self.bump() {
            Tok::Num(n) => Ok(Tree::leaf(Expr::Number(n))),
            Tok::Str(s) => Ok(Tree::leaf(Expr::Text(s))),
            Tok::Op("(") => {
                let e = self.ternary()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Op("[") => {
                let (items, tallest) = self.args("]")?;
                Tree::over(tallest, || Expr::List(items))
            }
            Tok::Ident(w) => match w.as_str() {
                "true" => Ok(Tree::leaf(Expr::Bool(true))),
                "false" => Ok(Tree::leaf(Expr::Bool(false))),
                _ if self.eat_op("(") => {
                    let (args, tallest) = self.args(")")?;
                    Tree::over(tallest, || Expr::Call { name: w, args })
                }
                _ => Ok(Tree::leaf(Expr::Name(w))),
            },
            Tok::End => Err(Error::syntax(at, "the formula ends too soon")),
            Tok::Op(op) => Err(Error::syntax(at, format!("unexpected {op}"))),
        }
    }
}

fn bin(op: Binary, left: Tree, right: Tree) -> Result<Tree, Error> {
    Tree::over(left.height.max(right.height), || Expr::Binary {
        op,
        left: Box::new(left.expr),
        right: Box::new(right.expr),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_props_are_those_of_the_row_itself() {
        let e = parse("prop(\"A\") + if([prop(\"B\")].map(prop(\"A\")), -prop(\"C\"), 1)").unwrap();
        let mut names = e.own_props();
        names.sort_unstable();
        assert_eq!(names, ["A", "B", "C"]);
        // Another page's, and a name worked out, aren't.
        assert!(parse("current.prop(\"A\")").unwrap().own_props().is_empty());
    }

    #[test]
    fn precedence() {
        assert_eq!(
            parse("1 + 2 * 3").unwrap(),
            Expr::Binary {
                op: Binary::Add,
                left: Box::new(Expr::Number(1.0)),
                right: Box::new(Expr::Binary {
                    op: Binary::Mul,
                    left: Box::new(Expr::Number(2.0)),
                    right: Box::new(Expr::Number(3.0)),
                }),
            }
        );
        // A sign binds tighter than ^.
        assert!(matches!(
            parse("-2 ^ 2").unwrap(),
            Expr::Binary {
                op: Binary::Pow,
                ..
            }
        ));
        assert!(matches!(
            parse("a.f(b)").unwrap(),
            Expr::Call { name, args } if name == "f" && args.len() == 2
        ));
        assert!(parse("1 +").is_err());
        assert!(parse("").is_err());
        assert!(parse("1 /* note */ + 2").is_ok());
    }
}
