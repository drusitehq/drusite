// SPDX-License-Identifier: AGPL-3.0-or-later

//! A formula is data from someone else: whatever it says, computing it ends, in bounded memory
//! and on the stack a server's threads have, and a formula that asks for too much is an error.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use drusite_formula::{
    Budget, Context, Error, PageRef, Type, TypeEnv, Value, check, eval, eval_within, parse,
};
use drusite_model::PageId;
use drusite_model::database::DateTime;

/// What a formula may nest, as the parser has it.
const NESTING: usize = 200;

struct Row;

impl Context for Row {
    fn prop(&self, _: Option<PageId>, name: &str) -> Result<Value, Error> {
        Ok(match name {
            "Tasks" => Value::List(
                (0..1000)
                    .map(|i| {
                        Value::Page(PageRef {
                            id: PageId::new(),
                            title: format!("Task {i}"),
                        })
                    })
                    .collect(),
            ),
            _ => Value::Text("note ".repeat(2000)),
        })
    }

    fn this_page(&self) -> PageRef {
        PageRef {
            id: PageId::new(),
            title: String::new(),
        }
    }

    fn now(&self) -> DateTime {
        DateTime::parse("2026-11-27T12:00").unwrap()
    }

    fn utc_offset(&self) -> i32 {
        0
    }
}

impl TypeEnv for Row {
    fn prop(&self, name: &str) -> Option<Type> {
        Some(match name {
            "Tasks" => Type::List(Box::new(Type::Page)),
            _ => Type::Text,
        })
    }
}

/// Runs `f` on as much stack as a server's worker threads have.
fn on_a_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

/// Every way a formula can nest, `n` times over.
fn nested(n: usize) -> Vec<String> {
    let around = |open: &str, middle: &str, close: &str| {
        format!("{}{middle}{}", open.repeat(n), close.repeat(n))
    };
    vec![
        around("(", "1", ")"),
        around("[", "1", "]"),
        around("-", "1", ""),
        around("not ", "true", ""),
        around("2 ^ ", "1", ""),
        around("abs(", "1", ")"),
        around("if(true, ", "1", ", 2)"),
        around("ifs(false, 0, ", "1", ")"),
        around("true ? ", "1", " : 2"),
        around("false ? 2 : ", "1", ""),
        around("let(a, 1, ", "a", ")"),
        around("map([1], ", "1", ")"),
        around("sort([1], ", "1", ")"),
        around("round(1 + ", "1", ", 2)"),
        around("", "1", " + 1"),
        around("", "1", " * 1"),
        around("", "true", " and true"),
        around("", "true", " == true"),
        around("", "(1)", ".abs()"),
        around("[1].map(if(true, (1 + ", "1", "), 2))"),
    ]
}

/// Everything that walks a formula's tree.
fn walk(src: &str) -> Result<(), Error> {
    let expr = parse(src)?;
    let _ = check(&expr, &Row);
    let _ = eval(&expr, &Row);
    assert!(expr.clone() == expr);
    assert!(!format!("{expr:?}").is_empty());
    Ok(())
}

#[test]
fn a_formula_as_deep_as_may_be_fits_a_small_stack() {
    on_a_small_stack(|| {
        // The deepest of each that reads, found from above.
        let mut deepest = [0; 20];
        for n in (1..=NESTING + 1).rev() {
            for (i, src) in nested(n).iter().enumerate() {
                if deepest[i] == 0 && walk(src).is_ok() {
                    deepest[i] = n;
                }
            }
        }
        // Real formulas nest a few levels; most ways leave room for well over a hundred.
        assert!(deepest.iter().all(|n| *n >= 48), "{deepest:?}");
    });
}

#[test]
fn a_formula_far_too_deep_is_an_error() {
    on_a_small_stack(|| {
        for src in nested(5000).iter().filter(|s| s.len() <= 64 * 1024) {
            let e = parse(src).unwrap_err();
            assert_eq!(e.message, "the formula is nested too deeply", "{src:.40}");
        }
        // However long, a formula is refused before it's read.
        let long = format!("1{}", " + 1".repeat(1_000_000));
        assert_eq!(parse(&long).unwrap_err().message, "the formula is too long");
    });
}

#[test]
fn lists_in_lists_stop_however_flat_the_formula() {
    on_a_small_stack(|| {
        let mut src = "lets(a0, [1]".to_owned();
        for i in 1..3000 {
            src.push_str(&format!(", a{i}, [a{}]", i - 1));
        }
        src.push_str(", a2999)");
        let expr = parse(&src).unwrap();
        assert!(check(&expr, &Row).is_err());
        assert!(eval(&expr, &Row).is_err());
    });
}

/// Formulas that ask for more memory or time than there is.
fn greedy() -> Vec<String> {
    let mega = "repeat(repeat(\"x\", 1000), 1000)";
    let mut doubling = format!("lets(a0, {mega}");
    let mut lists = format!("lets(a0, split({mega}, \"\")");
    for i in 1..40 {
        doubling.push_str(&format!(", a{i}, a{0} + a{0}", i - 1));
        lists.push_str(&format!(", a{i}, concat(a{0}, a{0})", i - 1));
    }
    doubling.push_str(", length(a39))");
    lists.push_str(", length(a39))");
    let many = |each: &str| {
        format!(
            "map(split(repeat(\"x\", 10000), \"\"), {})",
            each.replace("MEGA", mega)
        )
    };
    let spread = |f: &str| {
        format!(
            "lets(a, split(repeat(\"1\", 10000), \"\").map(toNumber(current)), {f}([], 0, 0{}))",
            ", a".repeat(8000)
        )
    };
    vec![
        format!("replaceAll({mega}, \"x\", {mega})"),
        format!("replaceAll({mega}, \"x+\", repeat(\"$0\", 10000))"),
        format!("replace({mega}, \"x+\", repeat(\"$0\", 10000))"),
        format!("join(split({mega}, \"\"), {mega})"),
        doubling,
        lists,
        many("MEGA"),
        many("padStart(\"\", 100000, \"é\")"),
        many("format(MEGA)"),
        many("upper(MEGA)"),
        many("split(MEGA, \"\")"),
        many("MEGA").replacen("map(", "sort(", 1),
        many("map(split(repeat(\"y\", 10000), \"\"), index)"),
        many("length(MEGA + index) > 0").replacen("map(", "filter(", 1),
        many("formatDate(now(), repeat(\"MMMM\", 10000))"),
        many("substring(MEGA, 1)"),
        many("match(MEGA, \"x\")"),
        many("contains(repeat(\"x\", 1000000), \"xy\")"),
        spread("splice"),
        spread("concat").replace("[], 0, 0, ", ""),
        spread("sum").replace("[], 0, 0, ", ""),
        format!("unique(split({mega}, \"\").map(index))"),
        // Every match looks to the end of the text for a better one.
        "length(replaceAll(repeat(repeat(\"A\", 1000), 1000), \".*[^A-Z]|[A-Z]\", \"\"))".into(),
        "test(\"x\", repeat(\"()\", 4000))".into(),
        format!("test({mega}, \"(x?){{1000}}y\")"),
        format!("test(\"x\", {mega})"),
    ]
}

#[test]
fn a_formula_that_asks_for_too_much_is_an_error() {
    for src in greedy() {
        let expr = parse(&src).unwrap();
        let start = Instant::now();
        let out = eval(&expr, &Row);
        let took = start.elapsed();
        // Slow enough for an unoptimised build on a busy machine; without the limits these take
        // hours, or the machine's memory.
        assert!(took < Duration::from_secs(60), "{src:.90}: {took:?}");
        let e = out.map(|v| v.bytes()).unwrap_err();
        assert!(e.at.is_none() && !e.message.is_empty(), "{src:.90}");
        println!("{took:>12?} {:<55} {src:.80}", e.message);
    }
}

#[test]
fn a_formula_that_went_over_leaves_room_for_the_next() {
    let budget = Budget::new(1_000_000_000, 100 << 20);
    let bad = parse(&greedy()[4]).unwrap();
    let good = parse("repeat(repeat(\"x\", 1000), 1000) + \"y\"").unwrap();
    for _ in 0..5 {
        assert!(eval_within(&bad, &Row, &budget).is_err());
        assert!(eval_within(&good, &Row, &budget).is_ok());
    }
}

#[test]
fn formulas_together_stop_when_their_budget_is_gone() {
    let budget = Budget::new(10_000, 1 << 20);
    let expr = parse("sum([1, 2, 3].map(current * 2))").unwrap();
    let ok = (0..1000)
        .take_while(|_| eval_within(&expr, &Row, &budget).is_ok())
        .count();
    assert!((100..1000).contains(&ok), "{ok}");
}

#[test]
fn large_but_real_formulas_compute() {
    let shows = |src: &str| {
        let expr = parse(src).unwrap();
        check(&expr, &Row).unwrap();
        eval(&expr, &Row).unwrap().show()
    };
    // Every one of a thousand linked pages against every other.
    assert_eq!(
        shows("prop(\"Tasks\").map(prop(\"Tasks\").filter(id(current) == \"x\").length()).sum()"),
        "0"
    );
    assert_eq!(
        shows("lets(t, prop(\"Tasks\"), t.map(t.at(index)).unique().length())"),
        "1000"
    );
    // A long note, cleaned up.
    assert_eq!(
        shows("length(replaceAll(prop(\"Note\"), \"\\\\s+\", \"\"))"),
        "8000"
    );
    assert_eq!(shows("length(match(prop(\"Note\"), \"\\\\w+\"))"), "2000");
    assert_eq!(
        shows("replaceAll(\"a-b\", \"(\\\\w)-(\\\\w)\", \"$2-$1\")"),
        "b-a"
    );
    assert_eq!(shows("replace(\"aaa\", \"a\", \"${0}b\")"), "abaa");
    // A sum over a hundred properties, and a choice among fifty.
    assert_eq!(shows(&format!("0{}", " + 1".repeat(150))), "150");
    let choice: String = (0..50)
        .map(|i| format!("length(\"x\") == {i} ? {i} : "))
        .collect();
    assert_eq!(shows(&format!("{choice}99")), "1");
}

/// Every function with every few odd values: an error or a value, but never a panic, which would
/// take whatever was computing it down.
#[test]
fn no_call_panics() {
    const NAMES: &str = "if ifs let lets map filter find findIndex some every count sort empty not \
        and or equal unequal add subtract multiply divide mod pow abs ceil floor sqrt cbrt exp ln \
        log10 log2 sign round pi e max min sum mean average median toNumber format length \
        substring contains test match replace replaceAll lower upper trim repeat padStart padEnd \
        link style unstyle split join concat at first last slice splice reverse unique includes \
        flat now today minute hour day date week month year dateAdd dateSubtract dateBetween \
        dateRange dateStart dateEnd timestamp fromTimestamp formatDate parseDate name email id prop";
    let odd = [
        "0",
        "-1.5",
        "1e300",
        "-1e300",
        "(1 / 0)",
        "(0 / 0)",
        "9223372036854775807",
        "\"\"",
        "\"é1 x\"",
        "\"weeks\"",
        "\"years\"",
        "\"(\"",
        "true",
        "[]",
        "[1, \"a\", now(), [2], empty()]",
        "now()",
        "empty()",
    ];
    let try_it = |src: String| {
        // (`not()` isn't a call.)
        let Ok(expr) = parse(&src) else { return };
        let _ = check(&expr, &Row);
        if let Ok(v) = eval(&expr, &Row) {
            let _ = (v.show(), v.format());
        }
    };
    for name in NAMES.split_whitespace() {
        try_it(format!("{name}()"));
        for a in odd {
            try_it(format!("{name}({a})"));
            for b in odd {
                try_it(format!("{name}({a}, {b})"));
                for c in odd {
                    try_it(format!("{name}({a}, {b}, {c})"));
                }
            }
        }
    }
    for op in ["+", "-", "*", "/", "%", "^", "==", "<", "and"] {
        for (a, b) in odd.iter().flat_map(|a| odd.iter().map(move |b| (a, b))) {
            try_it(format!("{a} {op} {b}"));
        }
    }
    // Sorting things that have no order between them, enough for a sort to notice.
    let mixed = "[3, \"b\", true, empty(), 0 / 0, now(), [1], \"\", -2, false, 1], ".repeat(9);
    try_it(format!("concat({mixed}[]).sort()"));
    try_it(format!("concat({mixed}[]).sort(current)"));
    try_it(format!("median({}1)", "0 / 0, 3, 1, 2, ".repeat(20)));
}

#[test]
fn a_sort_has_one_order_and_empty_counts_as_nothing_of_the_kind_there() {
    let shows = |src: &str| eval(&parse(src).unwrap(), &Row).unwrap().format();
    assert_eq!(shows("[2, empty(), -1, 1].sort()"), "-1,,1,2");
    assert_eq!(shows("[\"b\", empty(), \"a\"].sort()"), ",a,b");
    assert_eq!(shows("[\"b\", 2, \"a\", 1].sort()"), "1,2,a,b");
}
