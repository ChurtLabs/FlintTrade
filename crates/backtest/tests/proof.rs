//! Proof: tests on later dates, the count of tries, the sealed period and the
//! eight checks.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_backtest::proof::{
    Case, CheckKind, Dates, FoldPlan, Marks, RecordError, Seal, SplitError, TryRecord, Version,
    examine, folds, sealed_check, trades_needed, walk_forward,
};
use flinttrade_backtest::replay::{
    Brokerage, Candle, Margin, Order, Quantity, Request, Setup, Slippage, View,
};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use time::macros::{date, time};
use time::{Date, Duration};

/// The first of the weekdays the made-up candles cover.
const START: Date = date!(2025 - 01 - 01);
const PER_DAY: usize = 20;

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn weekdays(count: usize) -> Vec<Date> {
    let mut day = START;
    let mut days = Vec::new();
    while days.len() < count {
        if day.weekday().number_from_monday() <= 5 {
            days.push(day);
        }
        day = day.next_day().expect("day");
    }
    days
}

/// Fifteen-minute candles whose opens are `price(day, candle)` in paise, each
/// closing at the next one's open.
fn candles(days: &[Date], price: impl Fn(usize, usize) -> i64) -> Vec<Candle> {
    let mut out = Vec::new();
    for (at, &day) in days.iter().enumerate() {
        for candle in 0..PER_DAY {
            let first = IstDateTime::new(day, time!(09:15));
            let open_at =
                IstDateTime::from_offset(first.as_offset() + Duration::minutes(15 * candle as i64));
            let end_at = IstDateTime::from_offset(open_at.as_offset() + Duration::minutes(15));
            let open = Decimal::new(price(at, candle), 2);
            let close = Decimal::new(price(at, candle + 1), 2);
            out.push(Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open,
                    high: open.max(close),
                    low: open.min(close),
                    close,
                    volume: Some(d("1000000")),
                    oi: None,
                },
            });
        }
    }
    out
}

/// A small, repeatable wobble in paise.
fn noise(day: usize, candle: usize) -> i64 {
    let mixed =
        (day as u64 * 7_919 + candle as u64 * 104_729 + 13).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    ((mixed >> 40) % 41) as i64 * 5 - 100
}

/// Every day the price jumps up between candles 6 and 10.
fn morning_rise(days: &[Date], rise: i64) -> Vec<Candle> {
    candles(days, |day, candle| {
        let risen = (candle.clamp(6, 10) - 6) as i64;
        100_000 + risen * rise + noise(day, candle)
    })
}

fn case(candles: Vec<Candle>) -> Case {
    Case {
        setup: Setup {
            instrument: Instrument {
                id: InstrumentId::new(Exchange::Nse, "3045").expect("id"),
                symbol: "SBIN".into(),
                underlying: "SBIN".into(),
                kind: InstrumentKind::Equity,
                expiry: None,
                strike: None,
                tick_size: d("0.05"),
                settlement: Some(SettlementKind::Delivery),
                lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
                broker_quantities: Vec::new(),
            },
            product: Product::Mis,
            fund: None,
            capital: d("1000000"),
            margin: Margin::Full,
            brokerage: Brokerage::LeftOut,
            slippage: Slippage::NONE,
            square_off: Some(time!(15:15)),
            settlement_price: None,
            cost_multiple: 1,
            late_candles: 0,
            trade_from: None,
            rules_on: None,
            perpetual: None,
            facts: BTreeMap::new(),
        },
        candles,
    }
}

/// Buys at the open of candle `from` of each day and sells at the open of
/// candle `to`.
fn daily(name: &str, side: Side, from: usize, to: usize) -> Version {
    Version::new(name, move |_: &Instrument| {
        move |view: &View<'_>| {
            let seen = view.candles().len();
            match seen % PER_DAY {
                at if at == from => vec![Request::Place(Order::market(
                    &format!("in{seen}"),
                    side,
                    Quantity::Units(100),
                ))],
                at if at == to => vec![Request::Close(format!("out{seen}"))],
                _ => Vec::new(),
            }
        }
    })
}

/// Keeps the record in memory.
#[derive(Default)]
struct Memory {
    tried: BTreeSet<(String, String)>,
    opened: BTreeSet<String>,
}

impl TryRecord for Memory {
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError> {
        for version in versions {
            self.tried.insert((playbook.into(), (*version).into()));
        }
        Ok(self.tried.iter().filter(|(of, _)| of == playbook).count() as u64)
    }

    fn open_sealed(&mut self, playbook: &str, _: &str, _: Date) -> Result<(), RecordError> {
        if self.opened.insert(playbook.into()) {
            Ok(())
        } else {
            Err(RecordError::AlreadyOpened)
        }
    }
}

fn plan() -> FoldPlan {
    FoldPlan {
        train_days: 40,
        gap_days: 2,
        test_days: 20,
        anchored: false,
    }
}

fn marks() -> Marks {
    Marks {
        random_draws: 199,
        ..Marks::default()
    }
}

// Splitting by date.

#[test]
fn each_test_comes_after_its_training_with_a_gap_between() {
    let days = weekdays(100);
    let folds = folds(&days, &plan()).expect("folds");
    assert_eq!(folds.len(), 3);
    let place = |day: Date| days.iter().position(|d| *d == day).expect("a day");
    for (at, fold) in folds.iter().enumerate() {
        assert_eq!(place(fold.train.from), 20 * at);
        assert_eq!(place(fold.train.to), 20 * at + 39);
        assert_eq!(place(fold.test.from), 20 * at + 42);
    }
    // The last test takes the days that are left.
    assert_eq!(
        folds[2].test,
        Dates {
            from: days[82],
            to: days[99]
        }
    );
}

#[test]
fn an_anchored_plan_trains_on_everything_before_the_gap() {
    let days = weekdays(100);
    let plan = FoldPlan {
        anchored: true,
        ..plan()
    };
    let folds = folds(&days, &plan).expect("folds");
    assert!(folds.iter().all(|fold| fold.train.from == days[0]));
    assert_eq!(folds[2].train.to, days[79]);
}

#[test]
fn a_plan_without_a_gap_or_enough_days_is_refused() {
    let days = weekdays(100);
    let no_gap = FoldPlan {
        gap_days: 0,
        ..plan()
    };
    assert_eq!(folds(&days, &no_gap), Err(SplitError::NoGap));
    assert_eq!(folds(&days[..42], &plan()), Err(SplitError::TooFewDays));
    let backwards: Vec<Date> = days.iter().rev().copied().collect();
    assert_eq!(folds(&backwards, &plan()), Err(SplitError::OutOfOrder));
}

// Walking forward.

#[test]
fn a_walk_picks_on_the_earlier_dates_and_trades_only_the_later_ones() {
    let days = weekdays(100);
    let cases = [case(morning_rise(&days, 100))];
    let versions = [
        daily("late", Side::Buy, 12, 16),
        daily("morning", Side::Buy, 6, 10),
        daily("short", Side::Sell, 6, 10),
    ];
    let mut record = Memory::default();
    let walk = walk_forward("rise", &cases, &versions, &plan(), &mut record).expect("walk");
    assert_eq!(walk.tries, 3, "every version counts, not only the best");
    assert!(walk.picks.iter().all(|pick| pick.version == 1));
    let outcome = walk.outcome(&cases, &versions).expect("outcome");
    assert_eq!(outcome.trades.len(), 20 + 20 + 18);
    assert!(
        outcome
            .trades
            .iter()
            .all(|trade| trade.opened_at.date() >= days[42])
    );
    assert!(outcome.daily.keys().all(|day| *day >= days[42]));
    let from_trades: Decimal = outcome.trades.iter().map(|trade| trade.net).sum();
    assert_eq!(outcome.net, from_trades);
    assert_eq!(
        outcome.daily.values().copied().sum::<Decimal>(),
        outcome.net
    );
}

#[test]
fn prices_after_the_training_dates_do_not_change_the_pick() {
    let days = weekdays(62);
    let versions = [
        daily("up", Side::Buy, 6, 10),
        daily("down", Side::Sell, 6, 10),
    ];
    let pick = |later: i64| {
        // The rise turns into a fall once training ends.
        let candles = candles(&days, |day, candle| {
            let risen = (candle.clamp(6, 10) - 6) as i64;
            100_000 + risen * if day < 40 { 100 } else { later } + noise(day, candle)
        });
        let walk = walk_forward(
            "p",
            &[case(candles)],
            &versions,
            &plan(),
            &mut Memory::default(),
        );
        walk.expect("walk").picks[0].version
    };
    assert_eq!(pick(100), 0);
    assert_eq!(pick(-100), 0);
}

#[test]
fn tries_add_up_over_time_and_the_same_version_counts_once() {
    let days = weekdays(62);
    let cases = [case(morning_rise(&days, 100))];
    let mut record = Memory::default();
    let mut tries = |name: &str, versions: &[Version]| {
        walk_forward(name, &cases, versions, &plan(), &mut record)
            .expect("walk")
            .tries
    };
    let (a, b) = (daily("a", Side::Buy, 6, 10), daily("b", Side::Buy, 7, 10));
    assert_eq!(tries("one", std::slice::from_ref(&a)), 1);
    assert_eq!(tries("one", &[a.clone(), b.clone()]), 2);
    assert_eq!(tries("two", &[b]), 1, "each playbook has its own count");
}

// The checks.

#[test]
fn a_real_repeating_edge_passes_every_check() {
    let days = weekdays(142);
    let cases = [case(morning_rise(&days, 200))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("afternoon", Side::Buy, 12, 16);
    let mut record = Memory::default();
    let walk = walk_forward("rise", &cases, &versions, &plan(), &mut record).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    let failed: Vec<_> = report.failed().collect();
    // Entering two candles late still catches half the rise.
    assert_eq!(failed, [], "{report:?}");
    assert_eq!(report.checks.len(), 8);
}

/// The same rules as a strategy file and in code are the same version of a
/// playbook, whatever is done to them.
#[test]
fn a_strategy_file_is_examined_like_code() {
    let days = weekdays(142);
    let cases = [case(morning_rise(&days, 200))];
    let text = "strategy(\"Morning\", candle=\"15m\", holding=\"intraday\")\n\ndef on_candle():\n    if close_time == \"10:45\":\n        buy(units=100)\n    if close_time == \"11:45\":\n        close_position()\n";
    let file = flinttrade_strategy::code::read(text).expect("file");
    let simple = daily("afternoon", Side::Buy, 12, 16);
    let report = |version: Version| {
        let versions = [version];
        let mut record = Memory::default();
        let walk = walk_forward("rise", &cases, &versions, &plan(), &mut record).expect("walk");
        examine(&walk, &cases, &versions, &simple, &marks()).expect("report")
    };
    let of_file = report(Version::of_file("morning", file));
    assert!(of_file.passed(), "{of_file:?}");
    assert_eq!(of_file, report(daily("morning", Side::Buy, 6, 10)));
}

#[test]
fn trades_on_plain_noise_do_not_pass() {
    let days = weekdays(142);
    let cases = [case(candles(&days, |day, candle| {
        100_000 + noise(day, candle)
    }))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let walk =
        walk_forward("noise", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!(!report.passed());
    // Its trades show that it loses, so more of them would add nothing.
    assert_eq!(report.trades_needed, None, "{report:?}");
    assert!(report.trades >= marks().fewest_trades);
    assert!(
        report
            .failed()
            .all(|failed| failed != CheckKind::EnoughTrades)
    );
    let strict = Marks {
        fewest_trades: report.trades + 1,
        ..marks()
    };
    let few = examine(&walk, &cases, &versions, &simple, &strict).expect("report");
    assert!(few.failed().any(|failed| failed == CheckKind::EnoughTrades));
    for check in [CheckKind::ManyTries, CheckKind::ProfitAfterCosts] {
        assert!(
            report.failed().any(|failed| failed == check),
            "{check:?}: {report:?}"
        );
    }
}

#[test]
fn an_edge_smaller_than_twice_the_costs_fails_double_costs() {
    let days = weekdays(142);
    let cases = [case(morning_rise(&days, 12))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let walk =
        walk_forward("thin", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!(report.net > Decimal::ZERO, "{report:?}");
    assert!(report.net_double_costs < Decimal::ZERO, "{report:?}");
    assert!(
        report
            .failed()
            .any(|failed| failed == CheckKind::DoubleCosts)
    );
}

#[test]
fn a_rise_that_any_entry_would_have_caught_is_not_a_good_entry() {
    let days = weekdays(142);
    // Up all day, every day: buying at any time makes about the same.
    let cases = [case(candles(&days, |day, candle| {
        100_000 + 100 * candle as i64 + noise(day, candle)
    }))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let walk =
        walk_forward("drift", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    let failed: Vec<_> = report.failed().collect();
    assert!(failed.contains(&CheckKind::RandomEntries), "{report:?}");
    assert!(!report.beats_simple, "{report:?}");
    assert!(!report.passed());
}

/// A slow strategy's winners are often still open when a round ends. Left
/// out, only its losers would be judged.
#[test]
fn a_trade_still_open_when_a_round_ends_is_judged_at_the_last_price() {
    let days = weekdays(100);
    let mut case = case(candles(&days, |day, candle| {
        100_000 + 200 * day as i64 + noise(day, candle)
    }));
    case.setup.product = Product::Cnc;
    let last = |to: Date| {
        let mut of_day = case.candles.iter().filter(|c| c.open_at.date() == to);
        of_day.next_back().expect("candle").bar.close
    };
    let ends = [last(days[61]), last(days[81]), last(days[99])];
    let hold = Version::new("hold", |_: &Instrument| {
        |view: &View<'_>| match view.position() {
            None => vec![Request::Place(Order::market(
                &format!("in{}", view.candles().len()),
                Side::Buy,
                Quantity::Units(100),
            ))],
            Some(_) => Vec::new(),
        }
    });
    let (cases, versions) = ([case], [hold]);
    let walk =
        walk_forward("hold", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let outcome = walk.outcome(&cases, &versions).expect("outcome");
    assert_eq!((outcome.trades.len(), outcome.unfinished), (3, 3));
    let exits: Vec<_> = outcome.trades.iter().map(|trade| trade.exit).collect();
    assert_eq!(exits, ends);
    let from_trades: Decimal = outcome.trades.iter().map(|trade| trade.net).sum();
    assert_eq!(outcome.net, from_trades);
    assert!(outcome.net > Decimal::ZERO);
}

/// Half the days fall and half rise, all before candle 6, and stay there.
/// Buying after a fall and selling after a rise earns nothing. A random entry
/// earlier on the same day, in the same direction, would walk into the move
/// that chose the direction, and make nothing look like skill.
#[test]
fn random_entries_do_not_know_which_way_the_day_went() {
    let days = weekdays(142);
    let falls = |day: usize| day.is_multiple_of(2);
    let cases = [case(candles(&days, |day, candle| {
        let moved = 200 * candle.min(5) as i64;
        100_000 + if falls(day) { -moved } else { moved }
    }))];
    let against = Version::new("against the morning", |_: &Instrument| {
        |view: &View<'_>| {
            let seen = view.candles().len();
            let (day, at) = (seen / PER_DAY, seen % PER_DAY);
            let side = if day.is_multiple_of(2) {
                Side::Buy
            } else {
                Side::Sell
            };
            match at {
                6 => vec![Request::Place(Order::market(
                    &format!("in{seen}"),
                    side,
                    Quantity::Units(100),
                ))],
                10 => vec![Request::Close(format!("out{seen}"))],
                _ => Vec::new(),
            }
        }
    });
    let versions = [against];
    let simple = daily("hold", Side::Buy, 1, 19);
    let walk =
        walk_forward("fade", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!(
        (0.1..=0.9).contains(&report.random_share),
        "{}",
        report.random_share
    );
}

#[test]
fn a_gain_that_came_in_one_half_only_fails_both_periods() {
    let days = weekdays(142);
    let cases = [case(candles(&days, |day, candle| {
        let risen = (candle.clamp(6, 10) - 6) as i64;
        100_000 + risen * if day < 92 { 300 } else { -20 } + noise(day, candle)
    }))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let walk =
        walk_forward("half", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!(report.net > Decimal::ZERO);
    assert!(
        report
            .failed()
            .any(|failed| failed == CheckKind::BothPeriods),
        "{report:?}"
    );
}

#[test]
fn trades_held_overnight_over_several_contracts_are_tested_too() {
    let days = weekdays(142);
    // All of the rise comes between one day's close and the next open.
    let all = candles(&days, |day, candle| {
        100_000 + 1_000 * day as i64 + noise(day, candle)
    });
    let (first, second) = all.split_at(92 * PER_DAY);
    let cases = [first, second].map(|part| {
        let mut case = case(part.to_vec());
        case.setup.product = Product::Cnc;
        case
    });
    let overnight = Version::new("overnight", |_: &Instrument| {
        |view: &View<'_>| {
            let last = view.candles()[view.candles().len() - 1];
            let clock = last.open_at.time();
            let id = view.candles().len();
            match view.position() {
                None if clock == time!(13:30) => vec![Request::Place(Order::market(
                    &format!("in{id}"),
                    Side::Buy,
                    Quantity::Units(100),
                ))],
                Some(_) if clock == time!(9:30) => vec![Request::Close(format!("out{id}"))],
                _ => Vec::new(),
            }
        }
    });
    let versions = [overnight];
    let simple = daily("afternoon", Side::Buy, 12, 16);
    let walk =
        walk_forward("night", &cases, &versions, &plan(), &mut Memory::default()).expect("walk");
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!(report.trades > 90, "{report:?}");
    assert!(report.random_share <= 0.05, "{report:?}");
    assert!(report.net > Decimal::ZERO, "{report:?}");
    assert!(report.beats_simple, "{report:?}");
}

#[test]
fn more_tries_raise_the_pass_mark() {
    let days = weekdays(142);
    let cases = [case(morning_rise(&days, 200))];
    let versions = [daily("morning", Side::Buy, 6, 10)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let mut record = Memory::default();
    let before: Vec<String> = (0..99).map(|at| format!("failed idea {at}")).collect();
    let before: Vec<&str> = before.iter().map(String::as_str).collect();
    record.record("rise", &before).expect("record");
    let walk = walk_forward("rise", &cases, &versions, &plan(), &mut record).expect("walk");
    assert_eq!(walk.tries, 100);
    let report = examine(&walk, &cases, &versions, &simple, &marks()).expect("report");
    assert!((report.luck_mark - 0.05 / 100.0).abs() < 1e-15);
}

#[test]
fn the_same_input_gives_the_same_report() {
    let days = weekdays(82);
    let cases = [case(morning_rise(&days, 60))];
    let versions = [daily("a", Side::Buy, 6, 10), daily("b", Side::Buy, 5, 9)];
    let simple = daily("hold", Side::Buy, 1, 19);
    let run = || {
        let walk = walk_forward("p", &cases, &versions, &plan(), &mut Memory::default());
        examine(&walk.expect("walk"), &cases, &versions, &simple, &marks()).expect("report")
    };
    assert_eq!(run(), run());
}

/// The plan's own table: an 80% chance to see the edge at a 5% test.
#[test]
fn smaller_edges_need_more_trades() {
    let needed: Vec<_> = [0.3, 0.2, 0.1, 0.05].map(trades_needed).to_vec();
    assert_eq!(needed, [Some(69), Some(155), Some(619), Some(2474)]);
    assert_eq!(trades_needed(0.0), None);
    assert_eq!(trades_needed(-0.1), None);
}

// The sealed period.

#[test]
fn the_sealed_period_opens_once_for_a_playbook() {
    let days = weekdays(100);
    let sealed_from = days[80];
    let all = vec![case(morning_rise(&days, 200))];
    let (open, seal) = Seal::close(all, sealed_from);
    assert!(
        open[0]
            .candles
            .iter()
            .all(|candle| candle.open_at.date() < sealed_from)
    );
    let version = daily("morning", Side::Buy, 6, 10);
    let simple = daily("afternoon", Side::Buy, 12, 16);
    let mut record = Memory::default();
    let result = sealed_check("rise", &seal, &version, &simple, &mut record).expect("sealed");
    assert!(result.passed, "{result:?}");
    assert_eq!(result.trades, 20);
    let again = sealed_check("rise", &seal, &version, &simple, &mut record);
    assert!(again.is_err(), "a second look is refused");
    assert!(sealed_check("other", &seal, &version, &simple, &mut record).is_ok());
}
