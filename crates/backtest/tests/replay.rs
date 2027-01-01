//! The replay: a strategy sees only finished candles, its orders fill only on
//! later ones, and every fill pays that day's charges.

use std::cell::RefCell;

use flinttrade_backtest::replay::{
    Brokerage, Candle, Cause, KnownSeries, Margin, Order, OrderState, Perpetual, PlayError,
    Quantity, Refusal, Replay, Request, Setup, Slippage, Validity, View, find_peek,
};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotRevision, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::Fee;
use time::macros::{date, time};
use time::{Date, Duration, Time};

const DAY: Date = date!(2026 - 06 - 01);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(day: Date, clock: Time) -> IstDateTime {
    IstDateTime::new(day, clock)
}

fn later(from: IstDateTime, minutes: i64) -> IstDateTime {
    IstDateTime::from_offset(from.as_offset() + Duration::minutes(minutes))
}

/// Five-minute candles from 09:15 on `day`, known the moment they end.
fn candles_on(day: Date, rows: &[[&str; 4]]) -> Vec<Candle> {
    rows.iter()
        .enumerate()
        .map(|(index, [open, high, low, close])| {
            let open_at = later(at(day, time!(09:15)), 5 * index as i64);
            let end_at = later(open_at, 5);
            Candle {
                open_at,
                end_at,
                known_at: end_at,
                bar: Bar {
                    open: d(open),
                    high: d(high),
                    low: d(low),
                    close: d(close),
                    volume: Some(d("100000")),
                    oi: None,
                },
            }
        })
        .collect()
}

fn flat(day: Date, price: &str, count: usize) -> Vec<Candle> {
    candles_on(day, &vec![[price; 4]; count])
}

fn share() -> Instrument {
    Instrument {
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
    }
}

fn option(kind: InstrumentKind, expiry: Date) -> Instrument {
    Instrument {
        id: InstrumentId::new(Exchange::Nfo, "50001").expect("id"),
        symbol: if kind == InstrumentKind::Call {
            "NIFTY02JUN2625000CE".into()
        } else {
            "NIFTY02JUN2625000PE".into()
        },
        underlying: "NIFTY".into(),
        kind,
        expiry: Some(expiry),
        strike: Some(d("25000")),
        tick_size: d("0.05"),
        settlement: Some(SettlementKind::Cash),
        lots: LotSchedule::fixed(date!(2026 - 01 - 01), LotTerms::per_unit(65)),
        broker_quantities: Vec::new(),
    }
}

fn setup(instrument: Instrument, product: Product) -> Setup {
    Setup {
        instrument,
        product,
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
        facts: Default::default(),
    }
}

fn market(id: &str, side: Side, units: u64) -> Order {
    Order::market(id, side, Quantity::Units(units))
}

/// A strategy that makes the given requests after the given candles (0 is
/// the first candle).
fn script(steps: Vec<(usize, Vec<Request>)>) -> impl FnMut(&View<'_>) -> Vec<Request> {
    move |view: &View<'_>| {
        let seen = view.candles().len() - 1;
        steps
            .iter()
            .filter(|(index, _)| *index == seen)
            .flat_map(|(_, requests)| requests.clone())
            .collect()
    }
}

fn place(order: Order) -> Request {
    Request::Place(order)
}

fn state<'a>(replay: &'a Replay, id: &str) -> &'a OrderState {
    &replay
        .updates
        .iter()
        .rev()
        .find(|update| update.id == id)
        .unwrap_or_else(|| panic!("no update for {id}"))
        .state
}

// A result worked by hand, to the paisa.

#[test]
fn a_known_trade_repeats_to_the_paisa_with_that_days_charges() {
    let candles = candles_on(
        DAY,
        &[
            ["799", "800", "798", "799"],
            ["800", "806", "799", "805"],
            ["805", "809", "804", "809"],
            ["810", "812", "808", "811"],
        ],
    );
    let mut setup = setup(share(), Product::Mis);
    setup.brokerage = Brokerage::Own(Fee {
        pct: Some(d("0.03")),
        ..Fee::flat(d("20"))
    });
    let run = || {
        Replay::run(
            &setup,
            &candles,
            &mut script(vec![
                (0, vec![place(market("in", Side::Buy, 100))]),
                (2, vec![place(market("out", Side::Sell, 100))]),
            ]),
        )
        .expect("replay")
    };
    let replay = run();
    // Buy 80,000: brokerage 20, stamp 2.40, exchange 2.46, SEBI 0.08, GST 4.06.
    assert_eq!(replay.fills[0].price, d("800"));
    assert_eq!(replay.fills[0].at, candles[1].open_at);
    assert_eq!(replay.fills[0].charges, d("29.00"));
    // Sell 81,000: brokerage 20, STT 20.25, exchange 2.49, SEBI 0.08, GST 4.06.
    assert_eq!(replay.fills[1].price, d("810"));
    assert_eq!(replay.fills[1].charges, d("46.88"));
    assert_eq!(replay.trades.len(), 1);
    assert_eq!(replay.trades[0].gross, d("1000"));
    assert_eq!(replay.trades[0].charges, d("75.88"));
    assert_eq!(replay.trades[0].net, d("924.12"));
    assert_eq!(replay.net, d("924.12"));
    assert_eq!(replay.equity.last().expect("equity").1, d("1000924.12"));
    assert_eq!(replay, run(), "the same run gives the same answer");
}

/// One purchase sold in two parts at the same price, so only costs show.
fn costs(product: Product, brokerage: Brokerage, day: Date) -> Replay {
    let mut setup = setup(share(), product);
    setup.brokerage = brokerage;
    Replay::run(
        &setup,
        &flat(day, "1000", 6),
        &mut script(vec![
            (0, vec![place(market("in", Side::Buy, 100))]),
            (2, vec![place(market("out", Side::Sell, 60))]),
            (3, vec![place(market("rest", Side::Sell, 40))]),
        ]),
    )
    .expect("replay")
}

fn published(broker: &str) -> Brokerage {
    Brokerage::Published {
        broker: broker.into(),
        plan: None,
    }
}

#[test]
fn brokerage_that_is_not_known_is_counted_as_left_out() {
    let none = costs(Product::Mis, Brokerage::LeftOut, DAY);
    assert_eq!((none.brokerage_left_out, none.later_brokerage), (3, 0));
    let nobody = costs(Product::Mis, published("nobody"), DAY);
    assert_eq!(nobody.brokerage_left_out, 3);
    assert_eq!(nobody.charges, none.charges);
    let free = costs(Product::Mis, Brokerage::Own(Fee::flat(d("0"))), DAY);
    assert_eq!(free.brokerage_left_out, 0);
    assert_eq!(free.charges, none.charges);
}

#[test]
fn a_brokers_published_price_is_charged_and_dated() {
    use flinttrade_core::orders::brokerage::{BrokerSegment, Channel, broker_rate};
    let rate = broker_rate("zerodha", None, BrokerSegment::Intraday, Channel::Api)
        .expect("table")
        .expect("price");
    let old = costs(Product::Mis, published("zerodha"), DAY);
    let own = costs(Product::Mis, Brokerage::Own(rate.fee), DAY);
    assert_eq!(old.charges, own.charges);
    assert!(DAY < rate.read_on);
    assert_eq!((old.brokerage_left_out, old.later_brokerage), (0, 3));
    let new = costs(Product::Mis, published("zerodha"), rate.read_on);
    assert_eq!(new.later_brokerage, 0);
}

#[test]
fn a_fund_pays_its_own_transaction_tax() {
    use flinttrade_core::orders::charges::FundKind;
    let charges = |product, fund| {
        let mut setup = setup(share(), product);
        setup.fund = fund;
        let steps = vec![
            (0, vec![place(market("in", Side::Buy, 100))]),
            (2, vec![place(market("out", Side::Sell, 100))]),
        ];
        Replay::run(&setup, &flat(DAY, "1000", 6), &mut script(steps))
            .expect("replay")
            .charges
    };
    // ₹1,00,000 each way. A share pays 0.1% twice, a fund of shares 0.001%
    // on the sale and a gold fund nothing.
    let share = charges(Product::Cnc, None);
    assert_eq!(
        share - charges(Product::Cnc, Some(FundKind::Equity)),
        d("199")
    );
    assert_eq!(
        share - charges(Product::Cnc, Some(FundKind::Other)),
        d("200")
    );
    // Within the day a fund of shares pays what a share does.
    let share = charges(Product::Mis, None);
    assert_eq!(share, charges(Product::Mis, Some(FundKind::Equity)));
    assert_eq!(
        share - charges(Product::Mis, Some(FundKind::Other)),
        d("25")
    );
}

#[test]
fn sold_shares_leave_the_demat_account_once_a_day() {
    use flinttrade_core::orders::brokerage::{
        BrokerSegment, Channel, Extra, broker_rate, extra_charge,
    };
    let fee = broker_rate("zerodha", None, BrokerSegment::Delivery, Channel::Api)
        .expect("table")
        .expect("price")
        .fee;
    let demat = extra_charge("zerodha", None, Extra::DematSale, DAY)
        .expect("table")
        .expect("price");
    assert!(demat > d("0"));
    let all = costs(Product::Cnc, published("zerodha"), DAY);
    let without = costs(Product::Cnc, Brokerage::Own(fee), DAY);
    assert_eq!(all.charges - without.charges, demat);
}

#[test]
fn a_broker_charges_for_closing_an_intraday_position_itself() {
    use flinttrade_core::orders::brokerage::{Extra, extra_charge};
    let fee = extra_charge("zerodha", None, Extra::AutoSquareOff, DAY)
        .expect("table")
        .expect("price");
    let close = |square_off: Time| {
        let mut setup = setup(share(), Product::Mis);
        setup.brokerage = published("zerodha");
        setup.square_off = Some(square_off);
        Replay::run(
            &setup,
            &flat(DAY, "1000", 4),
            &mut script(vec![(0, vec![place(market("in", Side::Buy, 100))])]),
        )
        .expect("replay")
    };
    let ours = close(time!(09:25));
    let theirs = close(time!(15:15));
    assert_eq!(ours.fills[1].cause, Cause::SquareOff);
    assert_eq!(theirs.fills[1].cause, Cause::DayEnd);
    assert_eq!(theirs.charges - ours.charges, fee);
}

#[test]
fn charges_follow_the_trades_own_date() {
    // STT on an option sale: 0.1% of premium to 31 March 2026, 0.15% after.
    let stt = |day: Date| {
        let mut setup = setup(
            option(InstrumentKind::Call, date!(2026 - 06 - 30)),
            Product::Nrml,
        );
        setup.margin = Margin::PerLot(d("1000"));
        let replay = Replay::run(
            &setup,
            &flat(day, "100", 3),
            &mut script(vec![(0, vec![place(market("s", Side::Sell, 65))])]),
        )
        .expect("replay");
        replay.fills[0].charges
    };
    // 6,500 premium: exchange 2.31, SEBI 0.01, GST 0.42, STT 6.50 or 9.75.
    assert_eq!(stt(date!(2026 - 03 - 30)), d("9.24"));
    assert_eq!(stt(date!(2026 - 04 - 01)), d("12.49"));
}

#[test]
fn charges_older_than_the_table_are_counted_as_estimates() {
    let day = date!(2023 - 06 - 01);
    let count = |day| {
        Replay::run(
            &setup(share(), Product::Mis),
            &flat(day, "100", 3),
            &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
        )
        .expect("replay")
        .estimated_charges
    };
    assert_eq!(count(day), 2, "the entry and the day-end close");
    assert_eq!(count(DAY), 0);
}

// Only what was known.

#[test]
fn a_strategy_never_sees_a_candle_before_it_was_known() {
    let mut candles = flat(DAY, "100", 6);
    // The second candle arrived two candles late.
    candles[1].known_at = candles[3].end_at;
    candles[2].known_at = candles[3].end_at;
    let seen = RefCell::new(Vec::new());
    Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut |view: &View<'_>| {
            assert!(
                view.candles()
                    .iter()
                    .all(|candle| candle.known_at <= view.now())
            );
            seen.borrow_mut().push((view.now(), view.candles().len()));
            Vec::new()
        },
    )
    .expect("replay");
    let ends = |index: usize| candles[index].end_at;
    assert_eq!(
        seen.into_inner(),
        vec![
            (ends(0), 1),
            (ends(3), 2),
            (ends(3), 3),
            (ends(3), 4),
            (ends(4), 5),
            (ends(5), 6)
        ]
    );
}

#[test]
fn an_order_never_fills_on_a_candle_that_had_opened_when_it_was_made() {
    let mut candles = candles_on(
        DAY,
        &[
            ["100", "100", "100", "100"],
            ["200", "200", "200", "200"],
            ["300", "300", "300", "300"],
        ],
    );
    // Known one minute after the next candle opened.
    candles[0].known_at = later(candles[0].end_at, 1);
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[0].price, d("300"));
}

#[test]
fn facts_are_the_version_known_at_the_time() {
    let candles = flat(DAY, "100", 4);
    let quarter = at(date!(2026 - 03 - 31), time!(00:00));
    let mut series = KnownSeries::new();
    series
        .add(quarter, at(date!(2026 - 05 - 20), time!(18:00)), d("10"))
        .expect("first");
    // The company corrected it during the third candle.
    series
        .add(quarter, later(candles[2].open_at, 1), d("7"))
        .expect("correction");
    let mut setup = setup(share(), Product::Mis);
    setup.facts.insert("profit".into(), series);
    let seen = RefCell::new(Vec::new());
    Replay::run(&setup, &candles, &mut |view: &View<'_>| {
        seen.borrow_mut().push(view.fact("profit"));
        assert_eq!(view.fact("nothing"), None);
        Vec::new()
    })
    .expect("replay");
    assert_eq!(
        seen.into_inner(),
        [Some(d("10")), Some(d("10")), Some(d("7")), Some(d("7"))]
    );
}

#[test]
fn a_fact_cannot_be_known_before_the_time_it_describes() {
    let mut series = KnownSeries::new();
    let when = at(DAY, time!(10:00));
    assert!(series.add(when, later(when, -1), d("1")).is_err());
}

#[test]
fn a_strategy_that_reads_ahead_is_caught() {
    let candles = candles_on(
        DAY,
        &[
            ["100", "101", "99", "100"],
            ["100", "103", "99", "102"],
            ["102", "103", "100", "101"],
            ["101", "105", "101", "104"],
            ["104", "104", "99", "100"],
            ["100", "101", "95", "96"],
            ["96", "99", "95", "98"],
            ["98", "99", "97", "98"],
        ],
    );
    let setup = setup(share(), Product::Mis);
    // Buys on candle i when candle i + 1 will close higher.
    let unfair = find_peek(&setup, &candles, 8, |all: &[Candle]| {
        let rises: Vec<bool> = (0..all.len())
            .map(|i| {
                all.get(i + 1)
                    .is_some_and(|next| next.bar.close > all[i].bar.close)
            })
            .collect();
        move |view: &View<'_>| {
            let i = view.candles().len() - 1;
            if rises[i] {
                vec![place(market(&format!("b{i}"), Side::Buy, 1))]
            } else {
                Vec::new()
            }
        }
    })
    .expect("replays");
    assert!(unfair.is_some());
    // Buys when this candle closed higher than the last.
    let fair = find_peek(&setup, &candles, 8, |_: &[Candle]| {
        |view: &View<'_>| match view.candles() {
            [.., before, now] if now.bar.close > before.bar.close => {
                vec![place(market(
                    &format!("b{}", view.candles().len()),
                    Side::Buy,
                    1,
                ))]
            }
            _ => Vec::new(),
        }
    })
    .expect("replays");
    assert_eq!(fair, None);
}

#[test]
fn a_rare_look_ahead_is_caught_with_few_cuts() {
    // One jump in 150 candles, bought on the candle before it.
    let mut candles = flat(DAY, "100", 150);
    let jump = 110;
    candles[jump].bar = Bar {
        high: d("120"),
        close: d("120"),
        ..candles[jump].bar
    };
    let mut setup = setup(share(), Product::Mis);
    setup.square_off = Some(time!(23:55));
    let found = find_peek(&setup, &candles, 3, |all: &[Candle]| {
        let before = all
            .windows(2)
            .position(|pair| pair[1].bar.close > pair[0].bar.close);
        move |view: &View<'_>| {
            if Some(view.candles().len() - 1) == before {
                vec![place(market("a", Side::Buy, 1))]
            } else {
                Vec::new()
            }
        }
    })
    .expect("replays");
    assert_eq!(found.map(|peek| peek.candle), Some(jump - 1));
}

#[test]
fn hiding_the_rest_of_a_day_is_not_mistaken_for_a_peek() {
    // Fair, but its decisions depend on the position it holds.
    let candles = flat(DAY, "100", 12);
    let found = find_peek(
        &setup(share(), Product::Mis),
        &candles,
        11,
        |_: &[Candle]| {
            |view: &View<'_>| {
                let id = view.candles().len().to_string();
                if view.position().is_some() {
                    vec![Request::Close(id)]
                } else {
                    vec![place(market(&id, Side::Buy, 1))]
                }
            }
        },
    )
    .expect("replays");
    assert_eq!(found, None);
}

#[test]
fn lots_follow_the_size_in_force_that_day() {
    let mut nifty = option(InstrumentKind::Call, date!(2026 - 06 - 30));
    nifty.lots = LotSchedule::new(vec![
        LotRevision {
            effective_from: date!(2026 - 01 - 01),
            terms: LotTerms::per_unit(75),
        },
        LotRevision {
            effective_from: DAY,
            terms: LotTerms::per_unit(65),
        },
    ])
    .expect("schedule");
    let units = |day| {
        Replay::run(
            &setup(nifty.clone(), Product::Nrml),
            &flat(day, "10", 3),
            &mut script(vec![(
                0,
                vec![place(Order::market("a", Side::Buy, Quantity::Lots(2)))],
            )]),
        )
        .expect("replay")
        .fills[0]
            .units
    };
    assert_eq!(units(date!(2026 - 05 - 29)), 150);
    assert_eq!(units(DAY), 130);

    let part = Replay::run(
        &setup(nifty, Product::Nrml),
        &flat(DAY, "10", 3),
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 75))])]),
    )
    .expect("replay");
    assert_eq!(state(&part, "a"), &OrderState::Refused(Refusal::PartLot));
}

// How orders fill.

fn one_order(rows: &[[&str; 4]], order: Order) -> Replay {
    Replay::run(
        &setup(share(), Product::Mis),
        &candles_on(DAY, rows),
        &mut script(vec![(0, vec![place(order)])]),
    )
    .expect("replay")
}

#[test]
fn a_limit_fills_only_when_the_price_goes_through_it() {
    let limit = || Order::limit("a", Side::Buy, Quantity::Units(1), d("99"));
    let touch = one_order(&[["100"; 4], ["100", "101", "99", "100"]], limit());
    assert!(touch.fills.is_empty(), "touching is not trading");
    let through = one_order(&[["100"; 4], ["100", "101", "98.95", "100"]], limit());
    assert_eq!(through.fills[0].price, d("99"));
    let gap = one_order(&[["100"; 4], ["97", "98", "96", "97"]], limit());
    assert_eq!(gap.fills[0].price, d("97"), "a better open is taken");
}

#[test]
fn a_stop_past_the_open_fills_at_the_open_not_the_stop() {
    let stop = || Order::stop("a", Side::Buy, Quantity::Units(1), d("105"));
    let gap = one_order(&[["100"; 4], ["110", "111", "109", "110"]], stop());
    assert_eq!(gap.fills[0].price, d("110"));
    let inside = one_order(&[["100"; 4], ["100", "106", "99", "104"]], stop());
    assert_eq!(inside.fills[0].price, d("105"));
}

#[test]
fn a_stop_limit_jumped_over_waits_instead_of_filling() {
    let order = || Order::stop_limit("a", Side::Buy, Quantity::Units(1), d("105"), d("106"));
    let rows = [
        ["100"; 4],
        ["110", "111", "109", "110"],
        ["108", "109", "104", "105"],
    ];
    let replay = one_order(&rows, order());
    // Set off by the jump, then filled as a limit on the next candle.
    assert_eq!(replay.fills[0].price, d("106"));
    assert_eq!(replay.fills[0].at, later(at(DAY, time!(09:15)), 15));
    let straight = one_order(&[["100"; 4], ["100", "106", "99", "104"]], order());
    assert_eq!(straight.fills[0].price, d("105"));
}

#[test]
fn slippage_goes_against_the_trader_and_lands_on_a_tick() {
    let mut setup = setup(share(), Product::Mis);
    setup.slippage = Slippage {
        fraction: d("0.001"),
        ticks: 1,
    };
    let candles = flat(DAY, "100.10", 4);
    let run = |setup: &Setup| {
        Replay::run(
            setup,
            &candles,
            &mut script(vec![
                (0, vec![place(market("in", Side::Buy, 10))]),
                (1, vec![place(market("out", Side::Sell, 10))]),
            ]),
        )
        .expect("replay")
    };
    let once = run(&setup);
    // 100.10 moves by 0.1001 to 100.2001, up to 100.25; down to 99.95.
    assert_eq!(once.fills[0].price, d("100.25"));
    assert_eq!(once.fills[1].price, d("99.95"));
    assert_eq!(once.slippage, d("3.00"));
    setup.cost_multiple = 2;
    let twice = run(&setup);
    assert_eq!(twice.fills[0].price, d("100.35"));
    assert_eq!(
        twice.fills[0].charges,
        once.fills[0].charges + once.fills[0].charges
    );
}

#[test]
fn late_candles_hold_every_order_back() {
    let candles = candles_on(DAY, &[["100"; 4], ["101"; 4], ["102"; 4], ["103"; 4]]);
    let mut setup = setup(share(), Product::Mis);
    setup.late_candles = 2;
    let replay = Replay::run(
        &setup,
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[0].price, d("103"));
}

#[test]
fn an_order_larger_than_the_candles_trading_waits() {
    let mut candles = candles_on(DAY, &[["100"; 4], ["101"; 4], ["102"; 4], ["103"; 4]]);
    candles[1].bar.volume = Some(d("0"));
    candles[2].bar.volume = Some(d("49"));
    candles[3].bar.volume = Some(d("50"));
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 50))])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[0].price, d("103"));
}

#[test]
fn a_stop_set_off_in_a_thin_candle_is_not_forgotten() {
    let mut candles = candles_on(
        DAY,
        &[
            ["100"; 4],
            ["100"; 4],
            ["100", "100", "94", "100"],
            ["99"; 4],
        ],
    );
    candles[2].bar.volume = Some(d("5"));
    let mut order = market("in", Side::Buy, 50);
    order.stop = Some(d("95"));
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![(0, vec![place(order)])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[1].cause, Cause::Stop);
    assert_eq!(replay.fills[1].price, d("99"), "sold at the next open");
}

/// Candles on `DAY`, with nothing traded in those listed.
fn quiet(rows: &[[&str; 4]], empty: &[usize]) -> Vec<Candle> {
    let mut candles = candles_on(DAY, rows);
    for &at in empty {
        candles[at].bar.volume = Some(d("0"));
    }
    candles
}

#[test]
fn a_candle_with_no_trades_does_not_count_as_a_late_one() {
    let candles = quiet(
        &[["100"; 4], ["100"; 4], ["100"; 4], ["103"; 4], ["104"; 4]],
        &[1, 2],
    );
    let mut setup = setup(share(), Product::Mis);
    setup.late_candles = 1;
    let replay = Replay::run(
        &setup,
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[0].price, d("104"));
}

#[test]
fn a_candle_with_no_trades_sets_off_no_stop() {
    // The empty candle repeats a price under the stop; the next trade is
    // above it.
    let mut order = market("in", Side::Buy, 1);
    order.stop = Some(d("95"));
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &quiet(&[["100"; 4], ["100"; 4], ["94"; 4], ["101"; 4]], &[2]),
        &mut script(vec![(0, vec![place(order)])]),
    )
    .expect("replay");
    assert_eq!(replay.fills[1].cause, Cause::DayEnd);
    assert_eq!(replay.fills[1].price, d("101"));
    assert_eq!(replay.untraded_closes, 0);
}

#[test]
fn a_day_order_lapses_after_a_day_with_no_trades() {
    let mut candles = quiet(&[["100"; 4], ["100"; 4]], &[1]);
    candles.extend(candles_on(date!(2026 - 06 - 02), &[["100"; 4], ["100"; 4]]));
    let replay = Replay::run(
        &setup(share(), Product::Cnc),
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
    )
    .expect("replay");
    assert!(replay.fills.is_empty());
    assert_eq!(
        replay.updates.last().expect("update").state,
        OrderState::Lapsed
    );
}

#[test]
fn the_square_off_waits_for_a_trade_and_a_day_without_one_is_counted() {
    let rows = [["100"; 4], ["100"; 4], ["100"; 4], ["90"; 4]];
    let mut setup = setup(share(), Product::Mis);
    setup.square_off = Some(time!(09:25));
    let run = |empty: &[usize]| {
        Replay::run(
            &setup,
            &quiet(&rows, empty),
            &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
        )
        .expect("replay")
    };
    let waited = run(&[2]);
    assert_eq!(waited.fills[1].cause, Cause::SquareOff);
    assert_eq!(waited.fills[1].price, d("90"));
    assert_eq!(waited.untraded_closes, 0);
    // Nothing traded again that day: closed at the last price known, and
    // said so.
    let stuck = run(&[2, 3]);
    assert_eq!(stuck.fills[1].cause, Cause::DayEnd);
    assert_eq!(stuck.untraded_closes, 1);
}

// Stops and targets.

fn bracket(stop: &str, target: &str) -> Order {
    let mut order = market("in", Side::Buy, 1);
    order.stop = Some(d(stop));
    order.target = Some(d(target));
    order
}

#[test]
fn a_stop_and_a_target_in_one_candle_count_as_the_stop() {
    let both = one_order(
        &[
            ["100"; 4],
            ["100", "101", "99", "100"],
            ["100", "111", "94", "100"],
        ],
        bracket("95", "110"),
    );
    assert_eq!(both.trades[0].gross, d("-5"));
    assert_eq!(both.assumed_worst, 1);
    assert_eq!(both.fills.len(), 2, "the target is cancelled");

    let target = one_order(
        &[
            ["100"; 4],
            ["100", "101", "99", "100"],
            ["100", "111", "96", "100"],
        ],
        bracket("95", "110"),
    );
    assert_eq!(target.trades[0].gross, d("10"));
    assert_eq!(target.assumed_worst, 0);
}

#[test]
fn the_stop_works_from_the_entry_candle_on() {
    let replay = one_order(
        &[["100"; 4], ["100", "101", "94", "100"], ["100"; 4]],
        bracket("95", "110"),
    );
    assert_eq!(replay.trades[0].gross, d("-5"));
}

#[test]
fn a_jump_past_the_stop_on_entry_closes_at_the_open() {
    // Bought at 90 on the jump; a stop at 95 was already passed.
    let replay = one_order(
        &[["100"; 4], ["90", "92", "89", "91"], ["91"; 4]],
        bracket("95", "110"),
    );
    assert_eq!(replay.fills[1].cause, Cause::Stop);
    assert_eq!(replay.fills[1].price, d("90"));
}

#[test]
fn an_entry_inside_a_candle_may_stop_out_there_but_not_win_there() {
    let mut order = Order::limit("in", Side::Buy, Quantity::Units(1), d("99"));
    order.stop = Some(d("95"));
    order.target = Some(d("103"));
    let rows = [["100"; 4], ["100", "104", "98", "100"], ["100"; 4]];
    let replay = one_order(&rows, order.clone());
    assert_eq!(replay.fills[1].price, d("100"), "closed at the day's end");
    let rows = [["100"; 4], ["100", "104", "94", "100"], ["100"; 4]];
    let replay = one_order(&rows, order);
    assert_eq!(replay.fills[1].price, d("95"));
}

#[test]
fn closing_by_hand_cancels_the_stop() {
    let candles = candles_on(DAY, &[["100"; 4], ["100"; 4], ["101"; 4], ["90"; 4]]);
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![
            (0, vec![place(bracket("95", "110"))]),
            (1, vec![Request::Close("out".into())]),
        ]),
    )
    .expect("replay");
    assert_eq!(replay.fills.len(), 2);
    assert_eq!(replay.trades[0].gross, d("1"));
}

#[test]
fn an_order_to_close_never_opens_a_position() {
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &flat(DAY, "100", 3),
        &mut script(vec![(0, vec![Request::Close("out".into())])]),
    )
    .expect("replay");
    assert!(replay.fills.is_empty());
    assert_eq!(
        state(&replay, "out"),
        &OrderState::Refused(Refusal::NothingToClose)
    );
}

#[test]
fn turning_a_long_into_a_short_makes_two_trades() {
    let candles = candles_on(DAY, &[["100"; 4], ["100"; 4], ["110"; 4], ["105"; 4]]);
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![
            (0, vec![place(market("a", Side::Buy, 10))]),
            (1, vec![place(market("b", Side::Sell, 30))]),
        ]),
    )
    .expect("replay");
    assert_eq!(replay.trades.len(), 2);
    assert_eq!(replay.trades[0].gross, d("100"));
    assert_eq!(
        (replay.trades[1].side, replay.trades[1].units),
        (Side::Sell, 20)
    );
    assert_eq!(replay.trades[1].gross, d("100"));
    let by_trade: Decimal = replay.trades.iter().map(|trade| trade.charges).sum();
    assert_eq!(
        by_trade, replay.charges,
        "no charge is lost or counted twice"
    );
    assert_eq!(replay.net, d("200") - replay.charges);
}

// Rules of the product and the day.

#[test]
fn an_intraday_position_closes_at_the_square_off_time() {
    let mut candles = flat(DAY, "100", 2);
    let open_at = at(DAY, time!(15:15));
    candles.push(Candle {
        open_at,
        end_at: later(open_at, 5),
        known_at: later(open_at, 5),
        bar: Bar {
            open: d("104"),
            ..candles[0].bar
        },
    });
    candles[2].bar.high = d("104");
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 1))])]),
    )
    .expect("replay");
    assert_eq!(replay.trades[0].gross, d("4"));
}

#[test]
fn an_intraday_position_never_stays_overnight() {
    let mut candles = flat(DAY, "100", 3);
    candles.extend(flat(date!(2026 - 06 - 02), "150", 3));
    let steps = || script(vec![(0, vec![place(market("a", Side::Buy, 1))])]);
    let day = Replay::run(&setup(share(), Product::Mis), &candles, &mut steps()).expect("replay");
    assert_eq!(day.trades[0].gross, d("0"));
    let kept = Replay::run(&setup(share(), Product::Cnc), &candles, &mut steps()).expect("replay");
    assert!(kept.trades.is_empty());
    let open = kept.open.expect("still held");
    assert_eq!((open.units, open.average), (1, d("100")));
    assert_eq!(kept.net, d("50") - kept.charges, "valued at the last close");
}

#[test]
fn a_day_order_lapses_and_a_standing_order_does_not() {
    let mut candles = flat(DAY, "100", 2);
    candles.extend(flat(date!(2026 - 06 - 02), "90", 2));
    let run = |validity| {
        let mut order = Order::limit("a", Side::Buy, Quantity::Units(1), d("95"));
        order.validity = validity;
        Replay::run(
            &setup(share(), Product::Cnc),
            &candles,
            &mut script(vec![(0, vec![place(order)])]),
        )
        .expect("replay")
    };
    assert_eq!(state(&run(Validity::Day), "a"), &OrderState::Lapsed);
    assert_eq!(run(Validity::UntilCancelled).fills[0].price, d("90"));
}

#[test]
fn orders_the_market_would_not_take_are_refused_with_a_reason() {
    let refused = |product, order: Order| {
        let replay = Replay::run(
            &setup(share(), product),
            &flat(DAY, "100", 3),
            &mut script(vec![(0, vec![place(order)])]),
        )
        .expect("replay");
        assert!(replay.fills.is_empty());
        match state(&replay, "a") {
            OrderState::Refused(reason) => *reason,
            other => panic!("{other:?}"),
        }
    };
    let limit = |price| Order::limit("a", Side::Buy, Quantity::Units(1), d(price));
    assert_eq!(refused(Product::Mis, limit("99.03")), Refusal::OffTick);
    assert_eq!(refused(Product::Mis, limit("0")), Refusal::BadPrice);
    assert_eq!(
        refused(Product::Mis, market("a", Side::Buy, 0)),
        Refusal::NoQuantity
    );
    assert_eq!(
        refused(Product::Cnc, market("a", Side::Sell, 1)),
        Refusal::ShortDelivery
    );
    assert_eq!(
        refused(Product::Mis, market("a", Side::Buy, 10_001)),
        Refusal::NotEnoughMoney
    );
    let mut wrong_way = limit("100");
    wrong_way.stop = Some(d("101"));
    assert_eq!(refused(Product::Mis, wrong_way), Refusal::BadStop);
}

#[test]
fn an_order_id_is_used_once() {
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &flat(DAY, "100", 4),
        &mut script(vec![
            (0, vec![place(market("a", Side::Buy, 1))]),
            (1, vec![place(market("a", Side::Buy, 1))]),
        ]),
    )
    .expect("replay");
    assert_eq!(
        state(&replay, "a"),
        &OrderState::Refused(Refusal::RepeatedId)
    );
    assert_eq!(replay.fills[0].units, 1);
}

#[test]
fn an_attached_stops_id_belongs_to_its_entry() {
    let mut entry = bracket("95", "110");
    entry.id = "a".into();
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &flat(DAY, "100", 4),
        &mut script(vec![
            (0, vec![place(entry)]),
            (1, vec![place(market("a:stop", Side::Buy, 1))]),
        ]),
    )
    .expect("replay");
    let states: Vec<&OrderState> = replay
        .updates
        .iter()
        .filter(|update| update.id == "a:stop")
        .map(|update| &update.state)
        .collect();
    assert_eq!(
        states,
        [
            &OrderState::Refused(Refusal::RepeatedId),
            &OrderState::Cancelled,
        ],
        "the day's end closes the position and cancels its stop"
    );
}

#[test]
fn a_contract_priced_per_part_of_a_lot_is_valued_by_its_price_units() {
    // Gold: a lot of 1 kg, priced per 10 g, so a rupee of price is 100 a lot.
    let mut gold = option(InstrumentKind::Future, date!(2026 - 06 - 05));
    gold.id = InstrumentId::new(Exchange::Mcx, "9").expect("id");
    gold.symbol = "GOLD05JUN26FUT".into();
    gold.underlying = "GOLD".into();
    gold.strike = None;
    gold.tick_size = d("1");
    gold.lots = LotSchedule::fixed(
        date!(2026 - 01 - 01),
        LotTerms {
            lot_size: 1,
            price_units_per_lot: d("100"),
        },
    );
    let mut setup = setup(gold, Product::Nrml);
    setup.margin = Margin::PerLot(d("900000"));
    let candles = candles_on(DAY, &[["150000"; 4], ["150000"; 4], ["150100"; 4]]);
    let replay = Replay::run(
        &setup,
        &candles,
        &mut script(vec![
            (
                0,
                vec![place(Order::market("a", Side::Buy, Quantity::Lots(1)))],
            ),
            (1, vec![Request::Close("b".into())]),
        ]),
    )
    .expect("replay");
    assert_eq!(replay.trades[0].gross, d("10000"));
}

#[test]
fn a_cancelled_order_does_not_fill() {
    let candles = candles_on(DAY, &[["100"; 4], ["100"; 4], ["90"; 4]]);
    let replay = Replay::run(
        &setup(share(), Product::Mis),
        &candles,
        &mut script(vec![
            (
                0,
                vec![place(Order::limit(
                    "a",
                    Side::Buy,
                    Quantity::Units(1),
                    d("95"),
                ))],
            ),
            (1, vec![Request::Cancel("a".into())]),
        ]),
    )
    .expect("replay");
    assert!(replay.fills.is_empty());
    assert_eq!(state(&replay, "a"), &OrderState::Cancelled);
}

// Expiry.

fn expiring(
    kind: InstrumentKind,
    side: Side,
    settlement: Option<&str>,
) -> Result<Replay, PlayError> {
    let day = date!(2026 - 06 - 02);
    let mut setup = setup(option(kind, day), Product::Nrml);
    setup.margin = Margin::PerLot(d("1000"));
    setup.settlement_price = settlement.map(d);
    Replay::run(
        &setup,
        &flat(day, "100", 3),
        &mut script(vec![(0, vec![place(market("a", side, 65))])]),
    )
}

#[test]
fn an_option_in_the_money_settles_and_the_buyer_pays_the_tax() {
    let long = expiring(InstrumentKind::Call, Side::Buy, Some("25150")).expect("replay");
    let last = long.fills.last().expect("settled");
    assert_eq!(last.price, d("150"));
    // 0.15% of 150 × 65 = 9,750.
    assert_eq!(last.charges, d("14.63"));
    assert_eq!(long.trades[0].gross, d("3250"));
    let short = expiring(InstrumentKind::Call, Side::Sell, Some("25150")).expect("replay");
    assert_eq!(short.fills.last().expect("settled").charges, d("0"));
    assert_eq!(short.trades[0].gross, d("-3250"));
}

#[test]
fn the_tax_on_an_exercised_commodity_option_is_on_its_strike() {
    let day = date!(2026 - 06 - 02);
    let mut gold = option(InstrumentKind::Call, day);
    gold.id = InstrumentId::new(Exchange::Mcx, "500001").expect("id");
    gold.symbol = "GOLD02JUN26150000CE".into();
    gold.underlying = "GOLD".into();
    gold.strike = Some(d("150000"));
    gold.lots = LotSchedule::fixed(date!(2026 - 01 - 01), LotTerms::per_unit(100));
    let mut setup = setup(gold, Product::Nrml);
    setup.capital = d("100000000");
    setup.settlement_price = Some(d("151000"));
    let long = Replay::run(
        &setup,
        &flat(day, "100", 3),
        &mut script(vec![(0, vec![place(market("a", Side::Buy, 100))])]),
    )
    .expect("replay");
    let last = long.fills.last().expect("settled");
    assert_eq!(last.price, d("1000"));
    // 0.0001% of the strike, 1,50,000 × 100, and not of the 1,000 gained.
    assert_eq!(last.charges, d("15"));
}

#[test]
fn an_option_out_of_the_money_expires_worthless() {
    let long = expiring(InstrumentKind::Put, Side::Buy, Some("25150")).expect("replay");
    assert_eq!(long.trades[0].gross, d("-6500"));
    assert_eq!(long.fills.last().expect("settled").charges, d("0"));
}

#[test]
fn a_missing_settlement_price_stops_the_run() {
    assert_eq!(
        expiring(InstrumentKind::Call, Side::Buy, None).expect_err("refused"),
        PlayError::NoSettlementPrice
    );
}

#[test]
fn a_contract_that_settles_by_delivery_stops_the_run_when_held_to_expiry() {
    let day = date!(2026 - 06 - 30);
    let mut stock = option(InstrumentKind::Call, day);
    stock.symbol = "SBIN30JUN26800CE".into();
    stock.underlying = "SBIN".into();
    stock.settlement = Some(SettlementKind::Delivery);
    let mut setup = setup(stock, Product::Nrml);
    setup.settlement_price = Some(d("810"));
    let run = |steps| Replay::run(&setup, &flat(day, "10", 4), &mut script(steps));
    let buy = (0, vec![place(market("a", Side::Buy, 65))]);
    assert_eq!(
        run(vec![buy.clone()]).expect_err("refused"),
        PlayError::DeliverySettlement
    );
    let closed = run(vec![buy, (1, vec![Request::Close("b".into())])]).expect("replay");
    assert!(closed.open.is_none());
}

// Input the replay will not guess about.

#[test]
fn bad_input_is_refused() {
    let run = |setup: &Setup, candles: &[Candle]| {
        Replay::run(setup, candles, &mut |_: &View<'_>| Vec::new()).expect_err("refused")
    };
    let fine = setup(share(), Product::Mis);
    assert_eq!(run(&fine, &[]), PlayError::NoCandles);

    let mut early = flat(DAY, "100", 3);
    early[1].known_at = early[1].open_at;
    assert_eq!(run(&fine, &early), PlayError::KnownTooEarly { candle: 1 });

    let mut overlap = flat(DAY, "100", 3);
    overlap.swap(1, 2);
    assert_eq!(run(&fine, &overlap), PlayError::OutOfOrder { candle: 2 });

    let broken = candles_on(DAY, &[["100", "99", "101", "100"]]);
    assert!(matches!(
        run(&fine, &broken),
        PlayError::BadCandle { candle: 0, .. }
    ));

    let mut index = share();
    index.id = InstrumentId::new(Exchange::NseIndex, "1").expect("id");
    index.kind = InstrumentKind::Index;
    index.settlement = None;
    index.lots = LotSchedule::default();
    assert_eq!(
        run(&setup(index, Product::Mis), &flat(DAY, "100", 3)),
        PlayError::NotTraded
    );

    let mut currency = option(InstrumentKind::Call, date!(2026 - 06 - 30));
    currency.id = InstrumentId::new(Exchange::Cds, "1").expect("id");
    assert!(matches!(
        run(&setup(currency, Product::Nrml), &flat(DAY, "100", 3)),
        PlayError::NoCharges(_)
    ));

    let gone = setup(
        option(InstrumentKind::Call, date!(2026 - 05 - 26)),
        Product::Nrml,
    );
    assert_eq!(
        run(&gone, &flat(DAY, "100", 3)),
        PlayError::AfterExpiry { candle: 0 }
    );

    let mut no_time = fine.clone();
    no_time.square_off = None;
    assert_eq!(run(&no_time, &flat(DAY, "100", 3)), PlayError::NoSquareOff);

    assert_eq!(
        run(&setup(share(), Product::Nrml), &flat(DAY, "100", 3)),
        PlayError::Product(Product::Nrml)
    );
}

// Shares bought with the broker's money.

/// A quarter of the price is the person's own.
fn funded(broker: &str) -> Setup {
    let mut setup = setup(share(), Product::Mtf);
    setup.margin = Margin::Fraction(d("0.25"));
    setup.brokerage = published(broker);
    setup
}

/// Three candles at 100 on each of these days of June 2026.
fn june(days: &[u8]) -> Vec<Candle> {
    let on = |day: &u8| Date::from_calendar_date(2026, time::Month::June, *day).expect("day");
    days.iter()
        .flat_map(|day| flat(on(day), "100", 3))
        .collect()
}

/// What was charged besides the fills.
fn held(replay: &Replay) -> Decimal {
    replay.charges
        - replay
            .fills
            .iter()
            .map(|fill| fill.charges)
            .sum::<Decimal>()
}

#[test]
fn a_loan_costs_interest_for_every_night_the_weekend_included() {
    let buy = (0, vec![place(market("a", Side::Buy, 100))]);
    let sell = |after| (after, vec![Request::Close("b".into())]);
    // Bought on a Thursday and sold on the Monday: four nights of 0.04% of
    // 7,500, and one pledge of 15 and its tax.
    let replay = Replay::run(
        &funded("zerodha"),
        &june(&[4, 5, 8]),
        &mut script(vec![buy.clone(), sell(6)]),
    )
    .expect("replay");
    assert_eq!(held(&replay), d("29.70"));
    let [trade] = &replay.trades[..] else {
        panic!("one trade")
    };
    assert_eq!(trade.charges, replay.charges);
    assert_eq!(replay.net, trade.net);
    assert_eq!(trade.net, -replay.charges);

    // The pledge is taken off again when they are sold.
    let same_day = Replay::run(
        &funded("zerodha"),
        &june(&[4]),
        &mut script(vec![buy, sell(1)]),
    )
    .expect("replay");
    assert_eq!(held(&same_day), d("0"));
    assert_eq!(
        replay.fills[1].charges - same_day.fills[1].charges,
        d("17.70")
    );
}

#[test]
fn a_part_sale_ends_its_part_of_the_loan() {
    let replay = Replay::run(
        &funded("zerodha"),
        &june(&[1, 2, 3, 4]),
        &mut script(vec![
            (0, vec![place(market("a", Side::Buy, 100))]),
            (3, vec![place(market("b", Side::Buy, 100))]),
            (6, vec![place(market("c", Side::Sell, 150))]),
        ]),
    )
    .expect("replay");
    // 3 for 100 shares, 6 for 200, 1.50 for the 50 left, and two pledges.
    assert_eq!(held(&replay), d("45.90"));
    // The sale took shares of both days off pledge.
    let one = Replay::run(
        &funded("zerodha"),
        &june(&[2, 3]),
        &mut script(vec![
            (0, vec![place(market("a", Side::Buy, 150))]),
            (3, vec![place(market("c", Side::Sell, 150))]),
        ]),
    )
    .expect("replay");
    assert_eq!(replay.fills[2].charges - one.fills[1].charges, d("17.70"));
}

#[test]
fn costs_twice_as_high_count_twice_in_a_loan() {
    let mut twice = funded("zerodha");
    twice.cost_multiple = 2;
    let buy = || script(vec![(0, vec![place(market("a", Side::Buy, 100))])]);
    let candles = june(&[1, 2]);
    let once = Replay::run(&funded("zerodha"), &candles, &mut buy()).expect("replay");
    let twice = Replay::run(&twice, &candles, &mut buy()).expect("replay");
    assert_eq!(held(&once), d("20.70"));
    assert_eq!(held(&twice), d("41.40"));
}

#[test]
fn a_loan_nobody_prices_is_refused() {
    let buy = || script(vec![(0, vec![place(market("a", Side::Buy, 100))])]);
    let run = |setup: &Setup| Replay::run(setup, &june(&[1, 2]), &mut buy());
    for broker in ["kotakneo", "delta"] {
        assert_eq!(
            run(&funded(broker)).expect_err("refused"),
            PlayError::NoLoanRate,
            "{broker}"
        );
    }
    let mut own = funded("zerodha");
    own.brokerage = Brokerage::LeftOut;
    assert_eq!(run(&own).expect_err("refused"), PlayError::NoLoanRate);
    for margin in [Margin::Full, Margin::Fraction(d("1.01"))] {
        let mut full = funded("zerodha");
        full.margin = margin;
        assert!(matches!(run(&full), Err(PlayError::Setting(_))));
    }
    // Dhan names no rate for more than ₹5 crore.
    let mut large = funded("dhan");
    large.capital = d("1000000000");
    let mut many = script(vec![(0, vec![place(market("a", Side::Buy, 10_000_000))])]);
    let mut candles = june(&[1, 2]);
    for candle in &mut candles {
        candle.bar.volume = None;
    }
    assert_eq!(
        Replay::run(&large, &candles, &mut many).expect_err("refused"),
        PlayError::NoLoanRate
    );
    // INDmoney's page names no pledge fee, so the costs are too low.
    let replay = run(&funded("indmoney")).expect("replay");
    assert_eq!(replay.brokerage_left_out, 1);
}

#[test]
fn funded_shares_are_never_sold_short() {
    let replay = Replay::run(
        &funded("zerodha"),
        &june(&[1]),
        &mut script(vec![(0, vec![place(market("a", Side::Sell, 100))])]),
    )
    .expect("replay");
    assert_eq!(
        state(&replay, "a"),
        &OrderState::Refused(Refusal::ShortDelivery)
    );
}

// Tests on later dates, and the rules of another day.

#[test]
fn orders_before_the_first_trading_day_are_refused_and_the_strategy_is_told() {
    let next = date!(2026 - 06 - 02);
    let candles = [flat(DAY, "100", 3), flat(next, "100", 3)].concat();
    let mut setup = setup(share(), Product::Mis);
    setup.trade_from = Some(next);
    let replay = Replay::run(
        &setup,
        &candles,
        &mut script(vec![
            (0, vec![place(market("early", Side::Buy, 1))]),
            (3, vec![place(market("ok", Side::Buy, 1))]),
        ]),
    )
    .expect("replay");
    assert_eq!(
        *state(&replay, "early"),
        OrderState::Refused(Refusal::NotYet)
    );
    assert!(matches!(state(&replay, "ok"), OrderState::Filled { .. }));
}

#[test]
fn a_run_can_use_the_lots_and_charges_of_another_day() {
    let old = date!(2024 - 06 - 03);
    let mut contract = option(InstrumentKind::Call, date!(2026 - 06 - 02));
    contract.lots = LotSchedule::new(vec![
        LotRevision {
            effective_from: date!(2024 - 01 - 01),
            terms: LotTerms::per_unit(25),
        },
        LotRevision {
            effective_from: date!(2026 - 01 - 01),
            terms: LotTerms::per_unit(65),
        },
    ])
    .expect("lots");
    let run = |day: Date, rules_on: Option<Date>| {
        let mut setup = setup(contract.clone(), Product::Mis);
        setup.rules_on = rules_on;
        Replay::run(
            &setup,
            &flat(day, "100", 4),
            &mut script(vec![
                (
                    0,
                    vec![place(Order::market("in", Side::Sell, Quantity::Lots(1)))],
                ),
                (1, vec![Request::Close("out".into())]),
            ]),
        )
        .expect("replay")
    };
    let then = run(old, None);
    let now = run(old, Some(DAY));
    assert_eq!(then.fills[0].units, 25);
    assert_eq!(now.fills[0].units, 65);
    assert_eq!(now.charges, run(DAY, None).charges);
    assert_eq!(
        now.fills[0].at.date(),
        old,
        "only the rules move, not the trade"
    );
}

// Crypto perpetuals. A contract is a thousandth of a coin, and a dollar 85
// rupees, so 10 contracts at 100,000 dollars are worth 85,000 rupees.

fn perpetual() -> Setup {
    let mut coin = share();
    coin.id = InstrumentId::new(Exchange::Crypto, "BTCUSD").expect("id");
    coin.symbol = "BTCUSD".into();
    coin.underlying = "BTC".into();
    coin.kind = InstrumentKind::Future;
    coin.settlement = Some(SettlementKind::Cash);
    coin.tick_size = d("0.5");
    let terms = LotTerms {
        price_units_per_lot: d("0.085"),
        ..LotTerms::per_unit(1)
    };
    coin.lots = LotSchedule::fixed(date!(2020 - 01 - 01), terms);
    let mut setup = setup(coin, Product::Nrml);
    setup.margin = Margin::Fraction(d("0.1"));
    setup.perpetual = Some(Perpetual {
        maintenance_pct: d("0.5"),
        funding_every: 8 * 3_600,
        funding: vec![
            (at(DAY, time!(05:30)), d("0.0001")),
            (at(DAY, time!(13:30)), d("-0.0002")),
        ],
    });
    setup
}

/// Hourly candles from 03:30, each `[open, high, low, close]`.
fn hours(rows: &[[&str; 4]]) -> Vec<Candle> {
    let mut candles = candles_on(DAY, rows);
    for (hour, candle) in candles.iter_mut().enumerate() {
        candle.open_at = later(at(DAY, time!(03:30)), 60 * hour as i64);
        candle.end_at = later(candle.open_at, 60);
        candle.known_at = candle.end_at;
    }
    candles
}

fn buy_ten(side: Side) -> Vec<(usize, Vec<Request>)> {
    vec![(0, vec![place(market("a", side, 10))])]
}

#[test]
fn a_perpetual_pays_the_exchanges_fee_and_the_funding() {
    let candles = hours(&[["100000"; 4]; 12]);
    for (side, funding) in [(Side::Buy, "-8.50"), (Side::Sell, "8.50")] {
        // The position is held from 04:30 to 14:30: longs pay 8.50 at 05:30
        // and receive 17 at 13:30.
        let mut steps = buy_ten(side);
        steps.push((10, vec![Request::Close("b".into())]));
        let replay = Replay::run(&perpetual(), &candles, &mut script(steps)).expect("replay");
        let fees: Vec<_> = replay.fills.iter().map(|fill| fill.charges).collect();
        assert_eq!(fees, [d("50.15"), d("50.15")], "0.05% and its tax");
        assert_eq!(held(&replay), d(funding), "{side:?}");
        assert_eq!(replay.net, -replay.charges);
        assert_eq!(replay.trades[0].charges, replay.charges);
    }
}

#[test]
fn a_perpetual_without_margin_left_is_taken_over_and_loses_only_that() {
    let calm = ["100000"; 4];
    // A tenth is the margin and 0.5% must stay: a long ends at 90,500.
    let near = ["100000", "100000", "90500.5", "95000"];
    let over = ["100000", "100000", "90500", "95000"];
    let jump = ["80000", "81000", "79000", "80000"];
    for (row, ends) in [(near, false), (over, true), (jump, true)] {
        let candles = hours(&[calm, calm, row]);
        let mut steps = script(buy_ten(Side::Buy));
        let replay = Replay::run(&perpetual(), &candles, &mut steps).expect("replay");
        assert_eq!(replay.trades.len(), usize::from(ends), "{row:?}");
        if ends {
            let last = replay.fills.last().expect("taken over");
            assert_eq!(last.cause, Cause::Liquidation);
            assert_eq!((last.price, last.charges), (d("90000"), d("0")));
            assert_eq!(replay.trades[0].gross, d("-8500"));
            assert!(replay.open.is_none());
        }
    }
    // A short ends at 109,500.
    let up = ["100000", "109500", "100000", "100000"];
    let mut steps = script(buy_ten(Side::Sell));
    let replay = Replay::run(&perpetual(), &hours(&[calm, calm, up]), &mut steps).expect("replay");
    assert_eq!(replay.trades[0].gross, d("-8500"));
}

#[test]
fn a_stop_nearer_than_the_take_over_comes_first() {
    let calm = ["100000"; 4];
    let fall = ["100000", "100000", "80000", "85000"];
    let mut order = market("a", Side::Buy, 10);
    order.stop = Some(d("95000"));
    let mut steps = script(vec![(0, vec![place(order)])]);
    let replay = Replay::run(&perpetual(), &hours(&[calm, calm, fall]), &mut steps).expect("run");
    assert_eq!(replay.fills.last().expect("closed").cause, Cause::Stop);
}

#[test]
fn a_perpetual_is_refused_without_what_it_needs() {
    let candles = hours(&[["100000"; 4]; 12]);
    let run = |setup: &Setup| {
        Replay::run(setup, &candles, &mut script(buy_ten(Side::Buy))).expect_err("refused")
    };
    let mut unknown = perpetual();
    unknown.perpetual.as_mut().expect("terms").funding.pop();
    assert_eq!(run(&unknown), PlayError::NoFundingRate);
    let mut full = perpetual();
    full.margin = Margin::Full;
    assert!(matches!(run(&full), PlayError::Setting(_)));
    let mut bare = perpetual();
    bare.perpetual = None;
    assert!(matches!(run(&bare), PlayError::Setting(_)));
    let mut shares = setup(share(), Product::Cnc);
    shares.perpetual = perpetual().perpetual;
    assert!(matches!(run(&shares), PlayError::Setting(_)));
    let mut intraday = perpetual();
    intraday.product = Product::Mis;
    assert_eq!(run(&intraday), PlayError::Product(Product::Mis));
}
