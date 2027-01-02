//! A strategy comes back unchanged from its code and from its JSON.

mod common;

use common::{flat, instrument, read, strategy};
use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::code;
use flinttrade_strategy::file::{
    Action, Branch, Calculation, CandleSize, Change, Clock, CompareOp, Entry, Exits, Expr, Holding,
    Item, Level, List, MathOp, Part, Protection, Remembered, Setting, SettingKind, SettingValue,
    Side, Size, Step, Trail,
};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::{RunError, Runner, replay};
use proptest::prelude::*;

const EVERYTHING: &str = r#"# A strategy that uses everything.
#
#   Indented, "quoted" and # marked.
strategy("Every \"part\" \\ of it", candle="5m", holding="intraday", instrument="NSE:2885")

fast = setting(9, min=2, max=50, step=1, label="Fast EMA")
# How wide.
width = setting(2.0, min=0.5, max=4.0, step=0.25)
shorts = setting(False)
mode = setting("trend", options=["trend", "range"])
start = setting("09:30")
low_level = setting(-5, min=-10)

trend = ema(close, fast)
# Middle of the band.
middle = (high + low) / 2
odd = -(1) * -2 - (3 - 4) - -trend
# On daily candles.
daily = larger("1d", ema(close, 20))
yesterday = larger("1d", daily[1], previous=True)

count = remember(0)
last_high = remember(None)

# Where the price turned.
levels = list("number")
top_five = list("number")
moments = list("time")

# Always out by 15:15.
exits(stop_percent=1, target=2 * atr(14), trail=atr(14), trail_after_percent=0.5, square_off="15:15", last_entry="14:30", entries_per_day=5, day_loss_percent=2.5, drawdown=5 * width, orders_per_day=20, losing_days=4, open_entries=3)

test(fill="same_close", path="nearest_first", ema_start="first_value", tick=0.05, slippage=3, reversal="when_placed")

# The rules.
def on_candle():
    # Only in a trend.
    if mode == "trend" and time >= start and not (shorts or count > 3):
        buy(lots=1, limit=close - 1, trigger=high, stop_price=low, id="L", group="In")
        count = count + 1
        # Nothing else yet.
    # Otherwise.
    elif (close > trend) == shorts:
        sell(equity_percent=width)
    else:
        for i in range(0, 5):
            if close[i] > high[i + 1]:
                break
            last_high = max(or_else(last_high, high), high[i])
    if new_day:
        pass
        # To do.
    # The newest last.
    levels.add(high)
    levels.insert(0, low - 1)
    levels.replace(-1, list_average(levels))
    if list_size(levels) > 20:
        levels.remove(0)
    top_five.copy(levels, 0, 5)
    top_five.copy(levels, -5)
    top_five.sort(down=True)
    top_five.sort()
    top_five.reverse()
    moments.fill(3, time)
    moments.clear()
    change_now = close if close > open else open if open > low else low
    protect(trail_percent=width, id="L", percent=50, name="Half")
    protect(stop=9, id="L")
    close_position("L", lots=1)
    close_position(total_units=75)
    cancel()
    close_position()
    # The end.
"#;

#[test]
fn everything_comes_back_as_it_was_written() {
    let file = read(EVERYTHING);
    assert_eq!(code::write(&file), EVERYTHING);
    let json = file.to_json().unwrap();
    assert_eq!(StrategyFile::from_json(&json).unwrap(), file);
}

#[test]
fn comments_are_kept_wherever_they_stand() {
    let file = read(
        "# top\nstrategy('A', candle='1d',  # beside\n  holding='overnight')\nx = 1 # one\n\n#rules\ndef on_candle(): # here\n    if x > 0: # why\n        # first\n        y = 2 # second\n      # odd place\n    else: # or\n        y = 3\n# last\n",
    );
    assert_eq!(
        code::write(&file),
        "# top\n# beside\nstrategy(\"A\", candle=\"1d\", holding=\"overnight\")\n\n# one\nx = 1\n\n# rules\n# here\ndef on_candle():\n    # why\n    if x > 0:\n        # first\n        # second\n        y = 2\n    else:\n        # odd place\n        # or\n        y = 3\n    # last\n"
    );
    assert_eq!(read(&code::write(&file)), file);
}

#[test]
fn named_inputs_go_to_their_places() {
    let file = strategy("m = macd(close, signal=5)\n", "    pass");
    assert!(code::write(&file).contains("m = macd(close, 12, 26, 5)"));
}

/// The first problem's place and message.
fn problem(before: &str, rules: &str) -> String {
    let text = format!(
        "strategy(\"T\", candle=\"15m\", holding=\"overnight\")\n{before}\ndef on_candle():\n{rules}\n"
    );
    code::read(&text).expect_err(&text)[0].to_string()
}

#[test]
fn mistakes_are_named_with_their_place() {
    for (before, rules, expected) in [
        ("", "    buy()", "line 4: say how much"),
        (
            "",
            "    buy(lots=1, units=2)",
            "line 4: give the size only one way",
        ),
        (
            "",
            "    buy(lots=1, stop=1, stop_price=2)",
            "line 4: give stop only one way",
        ),
        (
            "",
            "    buy(lots=1, stpo=1)",
            "line 4: buy does not take stpo",
        ),
        ("", "    import os", "line 4: import is not a rule"),
        (
            "",
            "    open(\"/etc/passwd\")",
            "line 4: open is not a rule",
        ),
        (
            "",
            "    x = open(\"a\")",
            "line 4: there is no calculation called open",
        ),
        (
            "",
            "    while True:\n        pass",
            "line 4: repeat with for",
        ),
        (
            "",
            "    if 1 < 2 < 3:\n        pass",
            "line 4: compare two values at a time",
        ),
        ("", "\tbuy(lots=1)", "line 4: indent with spaces"),
        ("", "    buy(lots=1", "a bracket is never closed"),
        (
            "",
            "  pass\n    pass",
            "line 5: this line is indented too far",
        ),
        (
            "",
            "    pass\n  pass",
            "line 5: this line is not indented like",
        ),
        (
            "x = \"a",
            "    pass",
            "line 2: the text has no closing quote",
        ),
        ("x = 1e999", "    pass", "line 2: 1e999 is not a number"),
        (
            "",
            "    x = y",
            "/rules/0/action/set/value: nothing called y",
        ),
        (
            "x = position",
            "    pass",
            "/calculations/0/value: a calculation can only read",
        ),
        (
            "x = y\ny = 1",
            "    pass",
            "/calculations/0/value: nothing called y",
        ),
        (
            "ema = 1",
            "    pass",
            "/calculations/0: ema already means something",
        ),
        (
            "x = 1\nx = 2",
            "    pass",
            "/calculations/1: there are two values called x",
        ),
        (
            "x = setting(5, max=4)",
            "    pass",
            "/settings/0: 5 is above its highest value",
        ),
        (
            "x = ema(close, 0)",
            "    pass",
            "ema's period must be a whole number",
        ),
        (
            "x = ema(close, volume)",
            "    pass",
            "ema's period must be a whole number",
        ),
        ("x = ema(close)", "    pass", "ema takes (source, period)"),
        ("x = close[-1]", "    pass", "look back a whole number"),
        ("x = close[9999]", "    pass", "look back a whole number"),
        (
            "x = close and high",
            "    pass",
            "this needs yes or no, not a number",
        ),
        (
            "x = time > 5",
            "    pass",
            "a time can't be compared with a number",
        ),
        ("x = \"a\" > \"b\"", "    pass", "only numbers and times"),
        (
            "x = remember(close)",
            "    pass",
            "/remembered/0: it must start from",
        ),
        (
            "x = remember(1)",
            "    x = True",
            "x holds a number, not yes or no",
        ),
        (
            "x = remember(1)",
            "    y = ema(x, 5)",
            "can only read prices",
        ),
        ("x = 1", "    x = 2", "x can't be changed by the rules"),
        ("", "    break", "there is no repeat to leave here"),
        ("", "    close_position(\"L\")", "no entry is called \"L\""),
        (
            "",
            "    buy(lots=1)\n    protect(stop=5, total_units=1)",
            "only a close can count units in all",
        ),
        (
            "",
            "    for i in range(0, 3):\n        x = (close * i)[1]",
            "a repeat's counter",
        ),
        (
            "exits(open_entries=0)",
            "    pass",
            "/exits: allow at least one open entry",
        ),
        (
            "exits(trail_price=5)",
            "    pass",
            "/exits/protection: a trailing stop follows",
        ),
        (
            "exits(trail_after=5)",
            "    pass",
            "line 2: trail_after needs a trail",
        ),
        (
            "a = list(\"money\")",
            "    pass",
            "line 2: say what it holds",
        ),
        (
            "a = list(\"number\")",
            "    a.push(1)",
            "line 4: a list has no push",
        ),
        (
            "a = list(\"number\")",
            "    a.insert(1)",
            "line 4: insert needs 2 inputs",
        ),
        (
            "a = list(\"number\")",
            "    a.add(True)",
            "/rules/0/action/change/how/add: this needs a number, not yes or no",
        ),
        (
            "a = list(\"number\")",
            "    a = 1",
            "a can't be changed by the rules",
        ),
        ("a = list(\"number\")", "    x = a", "a is a list"),
        (
            "a = list(\"number\")",
            "    x = list_item(a, 0)[1]",
            "a list has no values on earlier candles",
        ),
        (
            "a = list(\"number\")",
            "    x = crosses(close, list_item(a, 0))",
            "a list has no values on earlier candles",
        ),
        ("", "    a.add(1)", "there is no list called a"),
        ("x = 1", "    y = list_size(x)", "there is no list called x"),
        ("", "    y = list_size(3)", "this needs the name of a list"),
        (
            "a = list(\"word\")",
            "    y = list_total(a)",
            "list_total needs a list of numbers",
        ),
        (
            "a = list(\"word\")",
            "    a.sort()",
            "only numbers and times can be put in order",
        ),
        (
            "a = list(\"word\")\nb = list(\"number\")",
            "    b.copy(a, 0)",
            "both lists must hold the same kind",
        ),
    ] {
        let found = problem(before, rules);
        assert!(found.contains(expected), "{expected:?} is not in {found:?}");
    }
}

#[test]
fn hostile_code_is_refused_without_a_crash() {
    let deep = 100_000;
    let long_sum = vec!["1"; deep].join("+");
    let nested_blocks: String = (1..200)
        .map(|depth| format!("{}if True:\n", " ".repeat(depth * 4)))
        .collect();
    for value in [
        "(".repeat(deep),
        format!("{}1{}", "(".repeat(deep), ")".repeat(deep)),
        "-".repeat(deep),
        format!("close{}", "[0]".repeat(deep)),
        format!("{}True", "not ".repeat(deep)),
        long_sum,
    ] {
        problem(&format!("x = {value}"), "    pass");
    }
    // Each of these reads its input twice, so nesting them doubles the work.
    let doubled = format!("{}close{}", "change(".repeat(38), ")".repeat(38));
    let file = strategy(&format!("x = {doubled}"), "    pass");
    let mut runner = Runner::new(&file, instrument()).unwrap();
    assert_eq!(
        runner.warm_up(&flat(&["100"])[0]),
        Err(RunError::TooMuchWork)
    );
    problem("", &nested_blocks);
    problem("x = close > 0 and\u{0}", "    pass");
    problem("\u{feff}é = 1", "    pass");
    let json = format!(
        r#"{{"format":"flinttrade-strategy","version":1,"name":"x","prices":{{"candle":"1d","holding":"overnight"}},"rules":[{{"action":{{"set":{{"name":"a","value":{}"truth":true{}}}}}}}]}}"#,
        r#"{"not":"#.repeat(deep),
        "}".repeat(deep)
    );
    assert!(StrategyFile::from_json(&json).is_err());
}

#[test]
fn a_newer_file_says_so() {
    let newer = r#"{"format":"flinttrade-strategy","version":2,"anything":"else"}"#;
    let problems = StrategyFile::from_json(newer).unwrap_err();
    assert!(problems[0].message.contains("this file is version 2"));
    let unknown = StrategyFile::new("A", CandleSize::Minutes(5))
        .to_json()
        .unwrap();
    let unknown = unknown.replacen("\"name\"", "\"surprise\": 1, \"name\"", 1);
    assert!(StrategyFile::from_json(&unknown).is_err());
}

#[test]
fn an_optimiser_changes_a_setting_within_its_bounds() {
    let file = read(EVERYTHING);
    let changed = file.with_setting("fast", &SettingValue::Whole(21)).unwrap();
    assert!(code::write(&changed).contains("fast = setting(21, min=2"));
    assert!(file.with_setting("fast", &SettingValue::Whole(51)).is_err());
    assert!(
        file.with_setting("fast", &SettingValue::Number(9.0))
            .is_err()
    );
    assert!(
        file.with_setting("nothing", &SettingValue::Whole(1))
            .is_err()
    );
}

// Random strategies, always of the right kinds, so each one passes its checks.

fn any_number() -> impl Strategy<Value = Expr> {
    prop_oneof![
        any::<f64>()
            .prop_filter("finite", |n| n.is_finite())
            .prop_map(Expr::Number),
        (-100_i32..100).prop_map(|n| Expr::Number(f64::from(n) / 4.0)),
        prop::sample::select(vec!["close", "volume", "position", "calc", "kept", "whole"])
            .prop_map(|name| Expr::Name(name.to_owned())),
        Just(Expr::Missing),
        Just(Expr::Call {
            name: "ema".to_owned(),
            inputs: vec![
                Expr::Name("close".to_owned()),
                Expr::Name("whole".to_owned()),
            ],
        }),
    ]
}

fn boxed(expr: Expr) -> Box<Expr> {
    Box::new(expr)
}

/// A number and a yes or no, each built from both.
fn values() -> impl Strategy<Value = (Expr, Expr)> {
    let leaf = (
        any_number(),
        prop_oneof![
            any::<bool>().prop_map(Expr::Truth),
            Just(Expr::Name("new_day".to_owned())),
            (0_u16..1440).prop_map(|minutes| Expr::Compare {
                op: CompareOp::Below,
                left: boxed(Expr::Name("time".to_owned())),
                right: boxed(Expr::Clock(Clock::from_minutes(minutes).unwrap())),
            }),
            Just(Expr::Compare {
                op: CompareOp::Equal,
                left: boxed(Expr::Name("word".to_owned())),
                right: boxed(Expr::Text("b \"\\ #".to_owned())),
            }),
        ],
    );
    leaf.prop_recursive(5, 40, 4, |inner| {
        let math = prop::sample::select(MathOp::ALL.to_vec());
        let compare = prop::sample::select(CompareOp::ALL.to_vec());
        (inner.clone(), inner.clone(), inner, math, compare, 0..8_u8).prop_map(
            |((a, p), (b, q), (c, r), math, compare, pick)| {
                let number = match pick {
                    0 => Expr::Minus(boxed(a.clone())),
                    1 => Expr::Choose {
                        when: boxed(p.clone()),
                        then: boxed(a.clone()),
                        otherwise: boxed(b.clone()),
                    },
                    2 => Expr::Past {
                        of: boxed(a.clone()),
                        back: boxed(Expr::Number(2.0)),
                    },
                    3 => Expr::Call {
                        name: "max".to_owned(),
                        inputs: vec![a.clone(), b.clone()],
                    },
                    _ => Expr::Math {
                        op: math,
                        left: boxed(a.clone()),
                        right: boxed(b.clone()),
                    },
                };
                let truth = match pick {
                    0 => Expr::Not(boxed(p)),
                    1 => Expr::All(vec![p, q, r]),
                    2 => Expr::Any(vec![p, q]),
                    3 => Expr::All(vec![p, q]),
                    4 => Expr::Choose {
                        when: boxed(p),
                        then: boxed(q),
                        otherwise: boxed(r),
                    },
                    5 => Expr::Compare {
                        op: CompareOp::NotEqual,
                        left: boxed(p),
                        right: boxed(q),
                    },
                    _ => Expr::Compare {
                        op: compare,
                        left: boxed(a),
                        right: boxed(c),
                    },
                };
                (number, truth)
            },
        )
    })
}

fn comments() -> impl Strategy<Value = Option<String>> {
    prop::option::of("[ -~é₹\n]{0,20}")
}

fn level(value: Expr, pick: u8) -> Level {
    match pick % 3 {
        0 => Level::Points(value),
        1 => Level::Percent(value),
        _ => Level::Price(value),
    }
}

fn leaf_step() -> impl Strategy<Value = Step> {
    (values(), values(), comments(), any::<[u8; 4]>()).prop_map(
        |((a, _), (b, _), comment, pick)| {
            let protection = Protection {
                stop: (pick[1] & 1 > 0).then(|| level(a.clone(), pick[2])),
                target: (pick[1] & 2 > 0).then(|| level(b.clone(), pick[3])),
                trail: (pick[1] & 4 > 0).then(|| Trail {
                    by: level(b.clone(), pick[2] % 2),
                    after: (pick[1] & 8 > 0).then(|| level(a.clone(), pick[3])),
                }),
            };
            let id = (pick[2] & 1 > 0).then(|| "L \"1\"".to_owned());
            let part = match pick[2] % 5 {
                0 => Some(Part::Percent(a.clone())),
                1 => Some(Part::Units(a.clone())),
                2 => Some(Part::Lots(a.clone())),
                _ => None,
            };
            let size = match pick[3] % 4 {
                0 => Size::Lots(a.clone()),
                1 => Size::Units(a.clone()),
                2 => Size::Money(a.clone()),
                _ => Size::EquityPercent(a.clone()),
            };
            let action = match pick[0] % 9 {
                7 | 8 => Action::Change {
                    list: "levels".to_owned(),
                    how: match pick[1] % 9 {
                        0 => Change::Add(a),
                        1 => Change::Insert { at: a, value: b },
                        2 => Change::Replace { at: a, value: b },
                        3 => Change::Remove(a),
                        4 => Change::Clear,
                        5 => Change::Fill { times: a, value: b },
                        6 => Change::Copy {
                            of: "levels".to_owned(),
                            from: a,
                            to: (pick[2] & 1 > 0).then_some(b),
                        },
                        7 => Change::Sort {
                            down: pick[2] & 1 > 0,
                        },
                        _ => Change::Reverse,
                    },
                },
                0 => Action::Set {
                    name: "kept".to_owned(),
                    value: a,
                },
                1 | 2 => Action::Enter(Box::new(Entry {
                    side: if pick[1] & 16 > 0 {
                        Side::Buy
                    } else {
                        Side::Sell
                    },
                    size,
                    limit: (pick[1] & 32 > 0).then(|| b.clone()),
                    trigger: (pick[1] & 64 > 0).then_some(b),
                    group: id.clone(),
                    id,
                    option: None,
                    protection,
                })),
                3 if !protection.is_empty() => Action::Protect {
                    name: id.clone(),
                    id,
                    part,
                    protection,
                },
                4 => Action::Cancel { id },
                _ => Action::Close { id, part },
            };
            Step { comment, action }
        },
    )
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let block = prop::collection::vec(leaf_step(), 0..4);
    block.prop_recursive(3, 24, 3, |inner| {
        (
            (values(), values(), comments(), comments()),
            (inner.clone(), inner.clone(), inner),
            prop::option::of("[ -~]{0,12}"),
            0..3_u8,
        )
            .prop_map(
                |(((n, when), (m, other), comment, branch), (then, middle, last), note, pick)| {
                    let mut steps = last.clone();
                    let action = if pick == 0 {
                        let mut body = then;
                        // A leave goes before a closing note.
                        body.insert(0, Action::Leave.into());
                        Action::Repeat {
                            counter: "i".to_owned(),
                            from: n,
                            to: m,
                            body,
                        }
                    } else {
                        Action::If {
                            when,
                            then,
                            otherwise_if: if pick == 1 {
                                vec![Branch {
                                    comment: branch,
                                    when: other,
                                    then: middle,
                                }]
                            } else {
                                Vec::new()
                            },
                            otherwise: last,
                        }
                    };
                    steps.insert(0, Step { comment, action });
                    if let Some(note) = note {
                        let ends_in_note = steps
                            .last()
                            .is_some_and(|step| matches!(step.action, Action::Note(_)));
                        if !ends_in_note {
                            steps.push(Action::Note(note).into());
                        }
                    }
                    steps
                },
            )
    })
}

/// Gives each repeat inside another a counter of its own.
fn name_counters(steps: &mut [Step], depth: usize) {
    for step in steps {
        match &mut step.action {
            Action::Repeat { counter, body, .. } => {
                *counter = format!("i{depth}");
                name_counters(body, depth + 1);
            }
            Action::If {
                then,
                otherwise_if,
                otherwise,
                ..
            } => {
                name_counters(then, depth);
                for branch in otherwise_if {
                    name_counters(&mut branch.then, depth);
                }
                name_counters(otherwise, depth);
            }
            _ => {}
        }
    }
}

fn strategies() -> impl Strategy<Value = StrategyFile> {
    (
        (comments(), comments(), comments()),
        "[!-~é₹]{1,20}",
        steps(),
        (
            any::<i32>(),
            any::<f64>().prop_filter("finite", |n| n.is_finite()),
        ),
        prop::option::of(1_u32..9),
    )
        .prop_map(
            |((top, middle, rules_comment), name, mut rules, (whole, number), most)| {
                name_counters(&mut rules, 0);
                // One entry of each name, so any step may refer to it.
                for id in [None, Some("L \"1\"".to_owned())] {
                    let entry = Entry {
                        side: Side::Buy,
                        size: Size::Units(Expr::Number(1.0)),
                        limit: None,
                        trigger: None,
                        id,
                        group: None,
                        option: None,
                        protection: Protection::default(),
                    };
                    rules.insert(0, Action::Enter(Box::new(entry)).into());
                }
                let setting = |name: &str, comment: Option<String>, kind| Setting {
                    name: name.to_owned(),
                    label: None,
                    comment,
                    kind,
                };
                let mut file = StrategyFile::new(&name, CandleSize::Minutes(15));
                file.prices.holding = Holding::Overnight;
                file.comment = top;
                file.rules_comment = rules_comment;
                file.settings = vec![
                    setting(
                        "whole",
                        middle.clone(),
                        SettingKind::Whole {
                            value: 3,
                            min: Some(-i64::from(whole).abs()),
                            max: None,
                            step: Some(1),
                        },
                    ),
                    setting(
                        "any_number",
                        None,
                        SettingKind::Number {
                            value: number,
                            min: None,
                            max: Some(number),
                            step: None,
                        },
                    ),
                    setting(
                        "word",
                        None,
                        SettingKind::Choice {
                            value: "a".to_owned(),
                            options: vec!["a".to_owned(), "b \"\\ #".to_owned()],
                        },
                    ),
                ];
                file.calculations = vec![Calculation {
                    name: "calc".to_owned(),
                    comment: middle,
                    larger: None,
                    value: Expr::Name("close".to_owned()),
                }];
                file.remembered = vec![Remembered {
                    name: "kept".to_owned(),
                    comment: None,
                    start: Expr::Number(0.0),
                }];
                file.lists = vec![List {
                    name: "levels".to_owned(),
                    comment: None,
                    of: Item::Number,
                }];
                file.exits = Exits {
                    entries_per_day: most,
                    ..Exits::default()
                };
                file.rules = rules;
                file
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_strategy_comes_back_from_code_and_json(file in strategies()) {
        prop_assert_eq!(file.check(), Ok(()));
        let text = code::write(&file);
        let back = code::read(&text);
        prop_assert_eq!(back.as_ref(), Ok(&file), "{}", text);
        let json = file.to_json().unwrap();
        prop_assert_eq!(StrategyFile::from_json(&json), Ok(file));
    }

    #[test]
    fn any_strategy_runs_without_a_crash(file in strategies()) {
        let mut runner = Runner::new(&file, instrument()).unwrap();
        let mut filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, Some(Decimal::ONE_THOUSAND)));
        let candles = flat(&["100", "101", "99.5", "100", "102"]);
        // A random repeat may well be endless; being stopped is the right end.
        match replay(&mut runner, &mut filler, &candles, &mut |_, _, _| {}) {
            Ok(_) | Err(
                RunError::TooMuchWork | RunError::TooManyOrders | RunError::TooManyItems,
            ) => {}
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn any_text_is_read_or_refused(text in "[ -~\n\t]{0,200}") {
        let _ = code::read(&text);
    }

    #[test]
    fn any_change_to_real_code_is_read_or_refused(at in 0..EVERYTHING.len(), with in "[ -~\n]{0,3}") {
        let text = format!("{}{with}{}", &EVERYTHING[..at], &EVERYTHING[at + 1..]);
        if let Ok(file) = code::read(&text) {
            prop_assert_eq!(code::read(&code::write(&file)), Ok(file.clone()));
            prop_assert!(Runner::new(&file, instrument()).is_ok());
        }
    }
}

/// The line of `code` that holds `text`, from 1.
fn line_with(code: &str, text: &str) -> usize {
    code.lines().position(|line| line.contains(text)).unwrap() + 1
}

#[test]
fn every_place_in_the_file_knows_its_line() {
    let (file, lines) = code::read_with_lines(EVERYTHING).unwrap();
    assert_eq!(code::write(&file), EVERYTHING);
    for (place, text) in [
        ("/prices/candle", "strategy("),
        ("/settings/1", "width = setting"),
        ("/calculations/0/value", "trend = ema"),
        ("/remembered/1", "last_high = remember"),
        ("/lists/1", "top_five = list"),
        ("/exits", "exits("),
        ("/test/tick", "test("),
        ("/rules/0", "if mode =="),
        ("/rules/0/action/if/do/0", "buy("),
        ("/rules/0/action/if/otherwise_if/0", "elif"),
        ("/rules/0/action/if/otherwise_if/0/do/0", "sell("),
        ("/rules/0/action/if/otherwise/0", "for i"),
        (
            "/rules/0/action/if/otherwise/0/action/repeat/do/1/action/set/value",
            "last_high = max",
        ),
        ("/rules/5/action/if/do/0", "levels.remove(0)"),
        ("/rules/13", "change_now"),
        ("/rules/19", "    close_position()"),
    ] {
        assert_eq!(
            lines.of(place),
            Some(line_with(EVERYTHING, text)),
            "{place}"
        );
    }
    assert_eq!(lines.of("/"), None);
    assert_eq!(
        lines.at(line_with(EVERYTHING, "buy(")),
        Some("/rules/0/action/if/do/0")
    );
    // A line inside a block, with nothing of its own, belongs to what is
    // before it.
    assert_eq!(lines.at(line_with(EVERYTHING, "# To do")), Some("/rules/1"));
}

#[test]
fn a_mistake_is_shown_at_its_line() {
    let code = "strategy(\"A\", candle=\"1d\", holding=\"overnight\")\n\nfast = ema(clse, 9)\n\ndef on_candle():\n    # why\n    if close > fast:\n        for i in range(0, 3):\n            buy(lots=sizes)\n";
    let lines: Vec<_> = code::read_with_lines(code)
        .unwrap_err()
        .into_iter()
        .map(|mistake| (mistake.line, mistake.message))
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0].0, Some(3));
    assert!(lines[0].1.contains("clse"), "{lines:?}");
    assert_eq!(lines[1].0, Some(9));
    assert!(lines[1].1.contains("sizes"), "{lines:?}");

    let broken = code::read_with_lines(
        "strategy(\"A\", candle=\"1d\", holding=\"overnight\")\ndef on_candle():\n    if close >\n",
    )
    .unwrap_err();
    assert_eq!(broken[0].line, Some(3));
}

#[test]
fn one_value_is_read_and_written_by_itself() {
    for text in [
        "close",
        "ema(close, 9) * 2",
        "close > fast and not (new_day or time < \"09:30\")",
        "-(1)",
        "high if close > open else low",
    ] {
        assert_eq!(code::write_value(&code::read_value(text).unwrap()), text);
    }
    assert_eq!(code::read_value(" 40 ").unwrap(), Expr::Number(40.0));
    for text in ["", "close >", "close open", "x = 1", "close\nopen", "# a"] {
        assert!(code::read_value(text).is_err(), "{text:?}");
    }
}
