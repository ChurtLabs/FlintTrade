//! What must hold for any prices and any strategy.

use flinttrade_backtest::replay::{
    Brokerage, Candle, Margin, Order, Quantity, Replay, Request, Setup, Slippage, Validity, View,
};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::Fee;
use proptest::prelude::*;
use time::Duration;
use time::macros::{date, time};

fn ticks(count: i64) -> Decimal {
    Decimal::new(count * 5, 2)
}

/// Candles over several days from steps in ticks, ten to a day.
fn candles(steps: &[(i64, i64, i64, i64)]) -> Vec<Candle> {
    let mut last = 2_000;
    steps
        .iter()
        .enumerate()
        .map(|(index, &(gap, body, up, down))| {
            let open = (last + gap).max(100);
            let close = (open + body).max(100);
            last = close;
            let first = IstDateTime::new(date!(2026 - 06 - 01), time!(09:15));
            let index = i64::try_from(index).expect("small");
            let open_at = IstDateTime::from_offset(
                first.as_offset() + Duration::days(index / 10) + Duration::minutes(index % 10 * 5),
            );
            let end_at = IstDateTime::from_offset(open_at.as_offset() + Duration::minutes(5));
            Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open: ticks(open),
                    high: ticks(open.max(close) + up),
                    low: ticks((open.min(close) - down).max(1)),
                    close: ticks(close),
                    volume: Some(Decimal::from(500)),
                    oi: None,
                },
            }
        })
        .collect()
}

fn setup(product: Product, slip: u32) -> Setup {
    Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, "1").expect("id"),
            symbol: "SBIN".into(),
            underlying: "SBIN".into(),
            kind: InstrumentKind::Equity,
            expiry: None,
            strike: None,
            tick_size: ticks(1),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
            broker_quantities: Vec::new(),
        },
        product,
        fund: None,
        capital: Decimal::from(20_000),
        margin: Margin::Full,
        brokerage: Brokerage::Own(Fee {
            pct: Some(Decimal::new(3, 2)),
            ..Fee::flat(Decimal::from(20))
        }),
        slippage: Slippage {
            fraction: Decimal::new(5, 4),
            ticks: slip,
        },
        square_off: Some(time!(15:15)),
        settlement_price: None,
        cost_multiple: 1,
        late_candles: 0,
        trade_from: None,
        rules_on: None,
        perpetual: None,
        facts: Default::default(),
    }
}

/// One made-up decision: what to do, how much, how far away.
type Move = (u8, u64, i64, bool);

fn requests(view: &View<'_>, moves: &[Move]) -> Vec<Request> {
    let at = view.candles().len() - 1;
    let (what, units, away, buy) = moves[at % moves.len()];
    let close = view.candles()[at].bar.close;
    let (side, sign) = if buy {
        (Side::Buy, 1)
    } else {
        (Side::Sell, -1)
    };
    let id = format!("o{at}");
    let units = Quantity::Units(units);
    let past = |steps: i64| close + ticks(sign * steps);
    let mut order = match what {
        0 => Order::market(&id, side, units),
        1 => Order::limit(&id, side, units, past(-away)),
        2 => Order::stop(&id, side, units, past(away)),
        3 => Order::stop_limit(&id, side, units, past(away), past(away + 2)),
        4 => {
            let mut order = Order::limit(&id, side, units, past(-away));
            order.stop = Some(past(-away - 10));
            order.target = Some(past(10));
            order
        }
        5 => {
            let mut order = Order::market(&id, side, units);
            order.stop = Some(past(-away));
            order.target = Some(past(away));
            order
        }
        6 => return vec![Request::Close(id)],
        7 => return vec![Request::CancelAll],
        _ => return Vec::new(),
    };
    if away % 2 == 0 {
        order.validity = Validity::UntilCancelled;
    }
    vec![Request::Place(order)]
}

fn steps() -> impl Strategy<Value = Vec<(i64, i64, i64, i64)>> {
    prop::collection::vec((-30..30_i64, -40..40_i64, 0..30_i64, 0..30_i64), 2..60)
}

fn moves() -> impl Strategy<Value = Vec<Move>> {
    prop::collection::vec((0..10_u8, 1..120_u64, 1..40_i64, any::<bool>()), 1..40)
}

fn product() -> impl Strategy<Value = Product> {
    prop_oneof![Just(Product::Mis), Just(Product::Cnc)]
}

proptest! {
    #[test]
    fn the_books_balance(steps in steps(), moves in moves(), product in product(), slip in 0..4_u32) {
        let candles = candles(&steps);
        let setup = setup(product, slip);
        let replay =
            Replay::run(&setup, &candles, &mut |view: &View<'_>| requests(view, &moves))
                .expect("replay");
        let held = |upto: usize| -> i64 {
            replay.fills[..upto]
                .iter()
                .map(|fill| fill.side.sign() * i64::try_from(fill.units).expect("small"))
                .sum()
        };
        let mut flow = Decimal::ZERO;
        for (index, fill) in replay.fills.iter().enumerate() {
            flow -= Decimal::from(fill.side.sign()) * fill.price * Decimal::from(fill.units);
            prop_assert!(fill.units > 0 && fill.price > Decimal::ZERO);
            prop_assert!(index == 0 || replay.fills[index - 1].at <= fill.at);
            if product == Product::Cnc {
                prop_assert!(held(index + 1) >= 0, "delivery is never short");
            }
        }
        let all = held(replay.fills.len());
        let charges: Decimal = replay.fills.iter().map(|fill| fill.charges).sum();
        let last = candles.last().expect("candle").bar.close;
        prop_assert_eq!(replay.charges, charges);
        prop_assert_eq!(replay.net, flow + Decimal::from(all) * last - charges);
        prop_assert_eq!(replay.equity.len(), candles.len());
        let open = replay
            .open
            .map_or(0, |open| open.side.sign() * i64::try_from(open.units).expect("small"));
        prop_assert_eq!(open, all);
        if product == Product::Mis {
            prop_assert_eq!(all, 0, "intraday ends flat");
        }
        if all == 0 {
            let net: Decimal = replay.trades.iter().map(|trade| trade.net).sum();
            prop_assert_eq!(net, replay.net);
        }
    }

    #[test]
    fn every_price_was_there_to_be_had(steps in steps(), moves in moves(), product in product()) {
        // With no slippage every fill lies inside a candle that opened after
        // the order was made.
        let candles = candles(&steps);
        let mut setup = setup(product, 0);
        setup.slippage = Slippage::NONE;
        let replay =
            Replay::run(&setup, &candles, &mut |view: &View<'_>| requests(view, &moves))
                .expect("replay");
        for fill in &replay.fills {
            let candle = candles
                .iter()
                .find(|candle| candle.open_at == fill.at || candle.end_at == fill.at)
                .expect("candle");
            // A fill's time may be one candle's end and the next one's open.
            let near = candles
                .iter()
                .filter(|other| other.open_at == fill.at || other.end_at == fill.at);
            prop_assert!(
                near.clone().any(|c| c.bar.low <= fill.price && fill.price <= c.bar.high),
                "{:?} at {:?}", fill, candle
            );
            let made = replay.updates.iter().find(|update| update.id == fill.order);
            if let Some(made) = made {
                prop_assert!(made.at <= fill.at);
            }
        }
    }

    #[test]
    fn later_prices_never_change_the_past(
        steps in steps(),
        other in steps(),
        moves in moves(),
        product in product(),
        cut in 1..50_usize,
    ) {
        let cut = cut.min(steps.len() - 1);
        let mut changed = steps[..cut].to_vec();
        changed.extend(other.iter().copied().cycle().take(steps.len() - cut));
        let run = |steps: &[(i64, i64, i64, i64)]| {
            Replay::run(&setup(product, 1), &candles(steps), &mut |view: &View<'_>| {
                requests(view, &moves)
            })
            .expect("replay")
        };
        let (one, two) = (run(&steps), run(&changed));
        prop_assert_eq!(&one.equity[..cut], &two.equity[..cut]);
    }
}
