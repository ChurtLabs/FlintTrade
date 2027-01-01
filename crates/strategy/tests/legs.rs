//! Options that a strategy chooses itself: which one, its own stops and
//! prices, and what it pays at its expiry.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::{CandleSize, Expiry, Right};
use flinttrade_strategy::legs::{Legs, OptionContract};
use flinttrade_strategy::orders::{Candle, FillReason, OptionAsk, OrderState, OrderUpdate};
use flinttrade_strategy::plain::{OnPaper, PlainRules, trades};
use flinttrade_strategy::runner::Runner;
use flinttrade_strategy::{StrategyFile, code};
use time::macros::{date, datetime};
use time::{Date, Duration};

/// Sells both at-the-money options on the day's first candle, each with its
/// own stop. Once one is stopped, the other is closed when it is back at
/// what it was sold for.
const STRADDLE: &str = r#"strategy("Straddle", candle="15m", holding="overnight")

def on_candle():
    if position == 0 and new_day:
        sell(lots=1, option=call(0, "week"), stop_percent=30, id="CE")
        sell(lots=1, option=put(0, "week"), stop_percent=30, id="PE")
    if leg_units("CE") == 0 and leg_units("PE") < 0 and leg_price("PE") >= leg_entry_price("PE"):
        close_position("PE")
"#;

fn d(text: &str) -> Decimal {
    text.parse().unwrap()
}

fn read(text: &str) -> StrategyFile {
    let file = code::read(text).expect("a strategy");
    assert_eq!(code::write(&file), text);
    let again = StrategyFile::from_json(&serde_json::to_string(&file).unwrap());
    assert_eq!(again.as_ref(), Ok(&file));
    file
}

/// Candles of 15 minutes from 09:15 on Tuesday 29 December 2026, all at one
/// price unless told.
fn candle(number: i64, prices: [&str; 4]) -> Candle {
    let open_time = datetime!(2026-12-29 09:15 +5:30) + Duration::minutes(15 * number);
    let [open, high, low, close] = prices.map(d);
    Candle {
        open_time: IstDateTime::from_offset(open_time),
        close_time: IstDateTime::from_offset(open_time + Duration::minutes(15)),
        open,
        high,
        low,
        close,
        volume: Decimal::ONE,
    }
}

fn contract(ask: &OptionAsk, expiry: Date) -> Result<(OptionContract, OnPaper), String> {
    let strikes = ["25900", "25950", "26000", "26050", "26100"].map(d);
    let strike = ask.strike(&strikes).ok_or("no_such_option")?;
    let contract = OptionContract {
        name: format!("{strike}{}", ask.right.code()),
        right: ask.right,
        strike,
        expiry,
        lot_size: d("65"),
        tick: Some(d("0.05")),
    };
    Ok((contract, OnPaper))
}

/// Runs a strategy over the underlying's candles. `prices` gives an option's
/// candle by its name and number.
fn run(
    file: &StrategyFile,
    candles: &[Candle],
    expiry: Date,
    prices: impl Fn(&str, usize) -> Option<[&'static str; 4]>,
) -> (Vec<OrderUpdate>, Legs<OnPaper>) {
    let nifty = InstrumentId::new(Exchange::NseIndex, "NIFTY").unwrap();
    let mut runner = Runner::new(file, nifty).expect("it can run");
    let mut legs = Legs::new(PlainRules::of(file, Decimal::ONE, Some(d("100000"))));
    let mut all = Vec::new();
    let mut news = Vec::new();
    for (number, its) in candles.iter().enumerate() {
        news.extend(legs.candle(its, &mut |contract| {
            prices(&contract.name, number).map(|prices| candle(number as i64, prices))
        }));
        let decision = runner
            .on_candle(its, &legs.account(), &news)
            .expect("it runs");
        all.append(&mut news);
        news = legs.submit(its, &decision.requests, &mut |ask| contract(ask, expiry));
    }
    all.append(&mut news);
    (all, legs)
}

fn flat(count: i64, price: &'static str) -> Vec<Candle> {
    (0..count).map(|n| candle(n, [price; 4])).collect()
}

#[test]
fn each_leg_has_its_own_price_and_stop() {
    let file = read(STRADDLE);
    assert!(file.picks_options() && file.can_sell_first());
    // The price is nearest to 26,000. The call doubles in the third candle
    // and is stopped at 130; the put falls and comes back.
    let (updates, mut legs) = run(
        &file,
        &flat(7, "26010"),
        date!(2026 - 12 - 31),
        |name, number| {
            Some(match (name, number) {
                ("26000call", 2) => ["100", "200", "100", "200"],
                ("26000call", _) => ["100"; 4],
                ("26000put", 2 | 3) => ["60"; 4],
                ("26000put", 4) => ["60", "90", "60", "90"],
                ("26000put", 5) => ["91"; 4],
                ("26000put", _) => ["90"; 4],
                _ => panic!("{name}"),
            })
        },
    );
    let trades = trades(&updates);
    let told: Vec<_> = trades
        .iter()
        .map(|t| (t.entry.price, t.exit.price, t.exit.reason, t.exit.units))
        .collect();
    assert_eq!(
        told,
        [
            (d("100"), d("130.0"), FillReason::Stop, d("65")),
            (d("90"), d("91"), FillReason::Close, d("65")),
        ]
    );
    // 30 and 1 rupee lost on 65 units each.
    let account = legs.account();
    assert_eq!(account.equity, Some(d("97985.0")));
    assert!(account.position.is_none() && account.legs.is_empty());
    assert_eq!(legs.legs().len(), 2);
    let chosen: Vec<_> = legs.chosen().iter().map(|(n, c)| (*n, &*c.name)).collect();
    assert_eq!(chosen, [(1, "26000call"), (2, "26000put")]);
}

#[test]
fn an_option_pays_its_worth_when_it_expires() {
    let file = read(
        "strategy(\"Put\", candle=\"15m\", holding=\"overnight\")\n\ndef on_candle():\n    if position == 0 and new_day:\n        buy(lots=2, option=put(-1, \"week\"))\n",
    );
    // In the money by one strike: 26,050. It ends at 26,010 and pays 40.
    let (updates, _) = run(
        &file,
        &flat(26, "26010"),
        date!(2026 - 12 - 29),
        |name, number| {
            assert_eq!(name, "26050put");
            // It is not traded after the first hour.
            (number < 4).then_some(["55"; 4])
        },
    );
    let trades = trades(&updates);
    assert_eq!(trades.len(), 1, "{updates:#?}");
    assert_eq!(
        (
            trades[0].exit.price,
            trades[0].exit.reason,
            trades[0].exit.units
        ),
        (d("40"), FillReason::Expired, d("130"))
    );
}

#[test]
fn a_strike_that_is_not_listed_is_refused() {
    let file = read(
        "strategy(\"Far\", candle=\"15m\", holding=\"overnight\")\n\ndef on_candle():\n    buy(lots=1, option=call(9, \"month\"))\n",
    );
    let (updates, legs) = run(&file, &flat(1, "26010"), date!(2026 - 12 - 29), |_, _| None);
    let refused = OrderState::Refused {
        code: "no_such_option".to_owned(),
    };
    assert_eq!(
        updates,
        [OrderUpdate {
            number: 1,
            state: refused
        }]
    );
    assert!(legs.account().position.is_none());
}

#[test]
fn an_expiry_is_counted_from_the_day() {
    let all = [
        date!(2026 - 12 - 22),
        date!(2026 - 12 - 29),
        date!(2027 - 01 - 05),
        date!(2027 - 01 - 12),
        date!(2027 - 01 - 27),
    ];
    let on = |expiry: Expiry, day| expiry.on(day, &all);
    for (day, wanted) in [
        (date!(2026 - 12 - 22), [0, 1, 1, 4]),
        (date!(2026 - 12 - 23), [1, 2, 1, 4]),
        (date!(2026 - 12 - 29), [1, 2, 1, 4]),
    ] {
        let found = Expiry::ALL.map(|expiry| on(expiry, day));
        assert_eq!(found, wanted.map(|index| Some(all[index])), "{day}");
    }
    assert_eq!(on(Expiry::NextMonth, date!(2027 - 01 - 01)), None);
}

#[test]
fn strikes_are_counted_from_the_nearest() {
    let strikes = ["100", "110", "90", "120"].map(d);
    let ask = |right, strikes, price: &str| OptionAsk {
        right,
        strikes,
        expiry: Expiry::Week,
        price: d(price),
    };
    let strike = |right, count, price| ask(right, count, price).strike(&strikes);
    assert_eq!(strike(Right::Call, 0, "104"), Some(d("100")));
    assert_eq!(strike(Right::Call, 1, "104"), Some(d("110")));
    assert_eq!(strike(Right::Put, 1, "104"), Some(d("90")));
    assert_eq!(strike(Right::Put, -2, "104"), Some(d("120")));
    assert_eq!(strike(Right::Put, 2, "104"), None);
    assert_eq!(strike(Right::Call, 0, "105"), Some(d("100")));
}

#[test]
fn what_an_option_strategy_cannot_say() {
    let head = "strategy(\"X\", candle=\"15m\", holding=\"overnight\")\n\ndef on_candle():\n    ";
    let nifty = || InstrumentId::new(Exchange::NseIndex, "NIFTY").unwrap();
    let mut weekly = read(&format!("{head}buy(lots=1, option=call(0, \"week\"))\n"));
    weekly.prices.candle = CandleSize::Week;
    let problems = Runner::new(&weekly, nifty()).expect_err("weekly candles");
    assert!(
        problems[0].message.contains("a day or less"),
        "{problems:?}"
    );
    for (rules, why) in [
        (
            "buy(lots=1, option=call(0, \"week\"))\n    sell(lots=1)",
            "trade options",
        ),
        ("buy(money=1000, option=call(0, \"week\"))", "lots or units"),
        (
            "buy(lots=1, option=call(0, \"week\"), group=\"A\")",
            "in a group",
        ),
        (
            "buy(lots=1, option=call(0, \"week\"))\n    if close > entry_price:\n        cancel()",
            "leg_entry_price",
        ),
        (
            "buy(lots=1, option=call(0, \"week\"))\n    if leg_units(\"no\") > 0:\n        cancel()",
            "no entry is called",
        ),
        (
            "buy(lots=1)\n    if leg_units(\"buy\") > 0:\n        cancel()",
            "trade an option",
        ),
        ("buy(lots=1, option=call(0, \"day\"))", "next_week"),
        ("buy(lots=1, option=close)", "call(strikes, expiry)"),
    ] {
        let text = format!("{head}{rules}\n");
        let problems = code::read(&text).and_then(|file| Runner::new(&file, nifty()).map(|_| ()));
        let problems = problems.expect_err(rules);
        assert!(
            problems.iter().any(|p| p.message.contains(why)),
            "{rules}: {problems:?}"
        );
    }
}
