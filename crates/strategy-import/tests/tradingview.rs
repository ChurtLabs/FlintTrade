//! Scripts converted and run on the candles TradingView ran them on, against
//! its own lists of trades. `tradingview/README.md` says where those come from.

mod common;

use common::dec;
use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::CandleSize;
use flinttrade_strategy::orders::Candle;
use flinttrade_strategy_import::compare::{
    Comparison, DifferenceKind, IST_MINUTES, Label, compare, our_trades, read_trade_list,
};
use flinttrade_strategy_import::{Options, pine};

const STEP: &str = "0.00001";

fn candles() -> Vec<Candle> {
    let rows = include_str!("tradingview/candles.csv").lines();
    rows.map(|row| {
        let cells: Vec<&str> = row.split(',').collect();
        let millis = cells[0].parse::<i64>().unwrap() * 1000;
        Candle {
            open_time: IstDateTime::from_unix_millis(millis).unwrap(),
            close_time: IstDateTime::from_unix_millis(millis + 3_600_000).unwrap(),
            open: dec(cells[1]),
            high: dec(cells[2]),
            low: dec(cells[3]),
            close: dec(cells[4]),
            volume: Decimal::ONE,
        }
    })
    .collect()
}

/// Ours and theirs, compared. EURUSD trades in tenths of a unit there.
fn compared(source: &str, list: &str) -> Comparison {
    let import = pine::convert(
        source,
        &Options {
            candle: CandleSize::Minutes(60),
            tick: Some(dec(STEP)),
        },
    );
    assert!(import.report.can_start(), "{:#?}", import.report);
    let candles = candles();
    let updates = common::updates_in_lots(&import, &candles, dec("0.1"));
    let fill = import.strategy.as_ref().unwrap().test.fill;
    let theirs = read_trade_list(list, IST_MINUTES).unwrap().trades;
    let mut ours = our_trades(&updates, &candles, fill);
    // The list ends with the candles.
    ours.truncate(theirs.len().max(ours.len().saturating_sub(1)));
    compare(&theirs, &ours, &candles, Decimal::ZERO)
}

macro_rules! as_tradingview {
    ($($name:ident: $trades:literal),+ $(,)?) => {
        $(#[test]
        fn $name() {
            let found = compared(
                include_str!(concat!("tradingview/", stringify!($name), ".pine")),
                include_str!(concat!("tradingview/", stringify!($name), ".csv")),
            );
            assert_eq!(found.label, Label::Matches, "{found:#?}");
            assert_eq!(found.same, $trades);
        })+
    };
}

as_tradingview!(
    barupdn: 473,
    bollinger: 46,
    keltnerchannel: 18,
    macd: 151,
    rsi: 12,
    slippage_direction: 197,
    slippage_limit: 22,
    supertrend: 47,
);

/// A stop whose price can't be worked out yet is a market order in Pine; here
/// it waits, as the report says.
#[test]
fn channelbreakout() {
    let found = compared(
        include_str!("tradingview/channelbreakout.pine"),
        include_str!("tradingview/channelbreakout.csv"),
    );
    let kinds: Vec<_> = found.differences.iter().map(|d| d.kind).collect();
    assert_eq!(
        kinds,
        [DifferenceKind::OnlyTheirs, DifferenceKind::OnlyOurs]
    );
    assert_eq!(found.same + 1, found.theirs);
}
