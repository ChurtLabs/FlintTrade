//! Reading another platform's trade list and comparing it trade by trade.

mod common;

use std::fmt::Write as _;

use common::{candles, dec, options, our_updates, their_trades};
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::Side;
use flinttrade_strategy_import::compare::{
    Comparison, DifferenceKind, IST_MINUTES, Label, ListedTrade, Reason, compare, our_trades,
    read_trade_list,
};
use flinttrade_strategy_import::pine;

const NEW: &str = "\u{feff}Trade #,Type,Date and time,Signal,Price INR,Position size (qty),Position size (value),Net P&L INR
2,Exit long,2026-01-02 09:30,Close position order,\"1,010.5\",3,3031.5,31.5
2,Entry long,2026-01-01 09:45,Long,1000,3,3000,31.5
1,Exit short,2026-01-01 09:45,Long,1000,1,1000,-5
1,Entry short,2026-01-01 09:30,Short,995,1,995,-5
3,Exit long,2026-01-02 15:15,Open,1020,2,2040,3
3,Entry long,2026-01-02 10:00,Long,1015,2,2030,3
";

const OLD: &str = "Trade #;Type;Signal;Date/Time;Price;Contracts;Profit
1;Entry Long;Long;2026-01-01 09:30;995,;1;
";

fn at(millis: i64) -> IstDateTime {
    IstDateTime::from_unix_millis(millis).unwrap()
}

/// 1 January 2026, 09:15 IST.
const OPEN: i64 = 1_767_239_100_000;

#[test]
fn a_trade_list_is_read_in_any_order_and_open_trades_are_left_out() {
    let list = read_trade_list(NEW, IST_MINUTES).unwrap();
    assert_eq!(list.still_open, 1);
    assert_eq!(
        list.trades,
        [
            ListedTrade {
                side: Side::Sell,
                units: dec("1"),
                entry_time: at(OPEN + 900_000),
                entry_price: dec("995"),
                exit_time: at(OPEN + 1_800_000),
                exit_price: dec("1000"),
            },
            ListedTrade {
                side: Side::Buy,
                units: dec("3"),
                entry_time: at(OPEN + 1_800_000),
                entry_price: dec("1000"),
                exit_time: at(OPEN + 86_400_000 + 900_000),
                exit_price: dec("1010.5"),
            },
        ]
    );
    // The same times on a chart set to UTC.
    let utc = read_trade_list(NEW, 0).unwrap();
    assert_eq!(utc.trades[0].entry_time, at(OPEN + 900_000 + 19_800_000));
}

#[test]
fn an_older_lists_open_trade_has_no_price() {
    let text = "Trade #,Type,Signal,Date/Time,Price,Contracts,Profit
1,Entry Long,Long,2026-01-01 09:30,995,1,5
1,Exit Long,Short,2026-01-01 09:45,1000,1,5
2,Entry Short,Short,2026-01-01 09:45,1000,,
2,Exit Short,Open,,,,
";
    let list = read_trade_list(text, IST_MINUTES).unwrap();
    assert_eq!((list.trades.len(), list.still_open), (1, 1));
}

#[test]
fn a_time_that_names_its_zone_needs_no_other() {
    let text = NEW
        .replace("2026-01-01 09:30", "2026-01-01T04:00:00+0000")
        .replace("2026-01-01 09:45", "2025-12-31T23:15:00-05:00");
    assert_eq!(
        read_trade_list(&text, IST_MINUTES).unwrap(),
        read_trade_list(NEW, IST_MINUTES).unwrap()
    );
}

#[test]
fn a_file_that_is_not_a_trade_list_says_what_is_wrong() {
    for (text, why) in [
        ("", "empty"),
        ("a,b\n1,2\n", "no column for"),
        (OLD, "line 2: \"995,\" is not a number"),
        (
            &NEW.replace("2026-01-02 09:30", "02/01/26"),
            "line 2: \"02/01/26\" is not a date",
        ),
        (
            &NEW.replace("2,Entry long,2026-01-01 09:45,Long,1000,3,3000,31.5\n", ""),
            "trade 2 has no entry",
        ),
    ] {
        let error = read_trade_list(text, IST_MINUTES)
            .expect_err(text)
            .to_string();
        assert!(error.contains(why), "{error}");
    }
}

fn trade(entry: usize, exit: usize, price: &str) -> ListedTrade {
    let candles = candles();
    ListedTrade {
        side: Side::Buy,
        units: dec("1"),
        entry_time: candles[entry].open_time,
        entry_price: dec(price),
        exit_time: candles[exit].open_time,
        exit_price: dec(price),
    }
}

fn compared(theirs: &[ListedTrade], ours: &[ListedTrade]) -> Comparison {
    compare(theirs, ours, &candles(), dec("0.05"))
}

fn ten() -> Vec<ListedTrade> {
    (1..=10).map(|n| trade(n * 10, n * 10 + 4, "100")).collect()
}

#[test]
fn the_same_trades_match() {
    let found = compared(&ten(), &ten());
    assert_eq!(found.label, Label::Matches);
    assert_eq!((found.same, found.theirs, found.ours), (10, 10, 10));
    assert!(found.differences.is_empty());
    // A step of the price is rounding, not a difference.
    let mut near = ten();
    near[3].exit_price = dec("100.05");
    assert_eq!(compared(&ten(), &near).label, Label::Matches);
}

#[test]
fn one_trade_that_differs_is_named() {
    let mut ours = ten();
    ours[4].exit_price = dec("101");
    let found = compared(&ten(), &ours);
    assert_eq!(found.label, Label::MatchesExcept);
    assert_eq!(found.same, 9);
    assert_eq!(found.differences.len(), 1);
    assert_eq!(found.differences[0].kind, DifferenceKind::ExitPrice);
    assert_eq!(found.differences[0].theirs, Some(ten()[4].clone()));
    assert_eq!(found.reason, Some(Reason::InsideCandle));

    ours[4] = trade(50, 60, "100");
    assert_eq!(
        compared(&ten(), &ours).differences[0].kind,
        DifferenceKind::ExitTime
    );
    ours[4] = ten()[4].clone();
    ours[4].units = dec("2");
    let found = compared(&ten(), &ours);
    assert_eq!(found.differences[0].kind, DifferenceKind::Units);
    assert_eq!(found.reason, Some(Reason::Size));
}

#[test]
fn equal_profit_from_other_trades_does_not_match() {
    let ours: Vec<_> = (1..=10)
        .map(|n| trade(n * 10 + 5, n * 10 + 7, "100"))
        .collect();
    let found = compared(&ten(), &ours);
    assert_eq!(found.label, Label::DoesNotMatch);
    assert_eq!(found.same, 0);
    assert_eq!(found.differences.len(), 20);
    assert_eq!(found.differences[0].kind, DifferenceKind::OnlyTheirs);
}

#[test]
fn a_likely_reason_is_given() {
    let later: Vec<_> = (1..=10)
        .map(|n| trade(n * 10 + 1, n * 10 + 5, "100"))
        .collect();
    let found = compared(&ten(), &later);
    assert_eq!(found.label, Label::DoesNotMatch);
    assert_eq!(found.reason, Some(Reason::OneCandleApart));
    assert_eq!(found.differences.len(), 10);
    assert_eq!(found.differences[0].kind, DifferenceKind::EntryTime);

    let mut first = ten();
    first.insert(0, trade(2, 4, "100"));
    let found = compared(&first, &ten());
    assert_eq!(found.label, Label::MatchesExcept);
    assert_eq!(found.reason, Some(Reason::Start));

    let dearer: Vec<_> = (1..=10).map(|n| trade(n * 10, n * 10 + 4, "102")).collect();
    assert_eq!(compared(&ten(), &dearer).reason, Some(Reason::Prices));
}

#[test]
fn a_chart_in_another_time_zone_is_recognised() {
    // The list was read as Indian time, but the chart showed UTC.
    let theirs: Vec<_> = ten()
        .into_iter()
        .map(|mut trade| {
            let earlier = |time: IstDateTime| at(time.unix_millis() - 19_800_000);
            trade.entry_time = earlier(trade.entry_time);
            trade.exit_time = earlier(trade.exit_time);
            trade
        })
        .collect();
    let found = compared(&theirs, &ten());
    assert_eq!(found.reason, Some(Reason::TimeZone { minutes: 330 }));
    assert_ne!(found.label, Label::Matches);
}

#[test]
fn trades_outside_the_prices_are_not_judged() {
    let mut theirs = ten();
    theirs[0].entry_time = at(OPEN - 86_400_000);
    let found = compared(&theirs, &ten()[1..]);
    assert_eq!(found.outside, 1);
    assert_eq!(found.label, Label::Matches);
    let found = compared(&theirs[..1], &[]);
    assert_eq!(found.label, Label::NotCompared);
    assert_eq!(compared(&[], &ten()).label, Label::NotCompared);
}

/// Writes a run of the script in PineWASM as a trade list.
fn listed(script: &str) -> String {
    let candles = candles();
    let mut text = "Trade #,Type,Date/Time,Signal,Price,Quantity\n".to_owned();
    let when = |index: usize| {
        let time = candles[index].open_time;
        let (date, clock) = (time.date(), time.time());
        format!("{date} {:02}:{:02}", clock.hour(), clock.minute())
    };
    for (index, trade) in their_trades(script).iter().enumerate() {
        let (entry, entry_price, exit, exit_price, units) = trade;
        let number = index + 1;
        writeln!(
            text,
            "{number},Exit long,{},x,{exit_price},{units}",
            when(*exit)
        )
        .unwrap();
        writeln!(
            text,
            "{number},Entry long,{},x,{entry_price},{units}",
            when(*entry)
        )
        .unwrap();
    }
    text
}

#[test]
fn an_import_is_compared_with_a_trade_list() {
    let candles = candles();
    for (script, source) in [
        ("larger_candles", include_str!("pine/larger_candles.pine")),
        ("same_close", include_str!("pine/same_close.pine")),
        ("partial_exits", include_str!("pine/partial_exits.pine")),
    ] {
        let import = pine::convert(source, &options());
        let theirs = read_trade_list(&listed(script), IST_MINUTES).unwrap();
        let file = import.strategy.as_ref().unwrap();
        let ours = our_trades(&our_updates(&import, &candles), &candles, file.test.fill);
        let found = compare(&theirs.trades, &ours, &candles, dec("0.05"));
        assert_eq!(found.label, Label::Matches, "{found:#?}");
        assert!(found.same > 5);
    }
}
