//! Option strategies of several legs, and the wheel, on made-up days.

use std::collections::BTreeMap;

use flinttrade_backtest::replay::spread::{
    Away, Chain, Contract, Costs, Ended, Leave, Leg, Plan, Shape, Skipped, play,
};
use flinttrade_backtest::replay::wheel::{Step, Wheel, turn};
use flinttrade_backtest::replay::{Brokerage, Candle, PlayError, Slippage};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use time::macros::{date, time};
use time::{Date, Duration, Time};

const MONDAY: Date = date!(2026 - 06 - 01);
const TUESDAY: Date = date!(2026 - 06 - 02);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

/// A candle that opens and closes at the given prices.
fn candle(day: Date, at: Time, minutes: i64, open: &str, close: &str) -> Candle {
    let open_at = IstDateTime::new(day, at);
    let end_at = IstDateTime::from_offset(open_at.as_offset() + Duration::minutes(minutes));
    Candle {
        open_at,
        end_at,
        known_at: end_at,
        bar: Bar {
            open: d(open),
            high: d(open).max(d(close)),
            low: d(open).min(d(close)),
            close: d(close),
            volume: Some(d("100000")),
            oi: None,
        },
    }
}

/// Half-hour candles from 09:15, each opening where the last one closed.
fn half_hours(day: Date, prices: &[&str]) -> Vec<Candle> {
    prices
        .windows(2)
        .zip(0..)
        .map(|(pair, index)| {
            let at = time!(09:15) + Duration::minutes(30 * index);
            candle(day, at, 30, pair[0], pair[1])
        })
        .collect()
}

/// An option's candles and what it settled at.
type Kept = (Vec<Candle>, Option<Decimal>);

#[derive(Default)]
struct MadeUp {
    prices: Vec<Candle>,
    expiries: Vec<Date>,
    step: Decimal,
    lot: u64,
    share: bool,
    contracts: BTreeMap<(Date, Decimal, bool), Kept>,
}

impl MadeUp {
    fn of(prices: Vec<Candle>, expiries: &[Date]) -> Self {
        Self {
            prices,
            expiries: expiries.to_vec(),
            step: d("100"),
            lot: 10,
            ..Self::default()
        }
    }

    fn with(
        mut self,
        expiry: Date,
        strike: &str,
        kind: InstrumentKind,
        candles: Vec<Candle>,
        settled: Option<&str>,
    ) -> Self {
        self.contracts.insert(
            (expiry, d(strike), kind == InstrumentKind::Call),
            (candles, settled.map(d)),
        );
        self
    }
}

impl Chain for MadeUp {
    type Error = PlayError;

    fn prices(&self) -> &[Candle] {
        &self.prices
    }

    fn expiry(&mut self, on: Date, days_left: i64) -> Result<Option<Date>, PlayError> {
        let found = self
            .expiries
            .iter()
            .find(|&&day| (day - on).whole_days() >= days_left);
        Ok(found.copied())
    }

    fn strike(
        &mut self,
        _on: Date,
        _expiry: Date,
        near: Decimal,
        up: i32,
    ) -> Result<Option<Decimal>, PlayError> {
        Ok(Some(
            ((near / self.step).round() + Decimal::from(up)) * self.step,
        ))
    }

    fn contract(
        &mut self,
        _days: (Date, Date),
        expiry: Date,
        strike: Decimal,
        kind: InstrumentKind,
    ) -> Result<Option<Contract>, PlayError> {
        let key = (expiry, strike, kind == InstrumentKind::Call);
        let Some((candles, settled)) = self.contracts.get(&key) else {
            return Ok(None);
        };
        let code = if key.2 { "CE" } else { "PE" };
        let underlying = if self.share { "SBIN" } else { "NIFTY" };
        Ok(Some(Contract {
            instrument: Instrument {
                id: InstrumentId::new(Exchange::Nfo, &format!("{strike}{code}")).expect("id"),
                symbol: format!("{underlying}02JUN26{strike}{code}"),
                underlying: underlying.into(),
                kind,
                expiry: Some(expiry),
                strike: Some(strike),
                tick_size: d("0.05"),
                settlement: Some(if self.share {
                    SettlementKind::Delivery
                } else {
                    SettlementKind::Cash
                }),
                lots: LotSchedule::fixed(date!(2026 - 01 - 01), LotTerms::per_unit(self.lot)),
                broker_quantities: Vec::new(),
            },
            candles: candles.clone(),
            settled: *settled,
        }))
    }
}

fn costs() -> Costs {
    Costs {
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        multiple: 1,
    }
}

fn plan(legs: Vec<Leg>, leave: Leave) -> Plan {
    Plan {
        legs,
        days_left: 0,
        enter: time!(09:45),
        leave,
        stop: None,
        target: None,
        trail: None,
    }
}

const ATM: Away = Away::Strikes(0);

fn straddle_day(call: &[&str], put: &[&str]) -> MadeUp {
    MadeUp::of(
        half_hours(MONDAY, &["24990", "25010", "25030", "25040", "25050"]),
        &[TUESDAY],
    )
    .with(
        TUESDAY,
        "25000",
        InstrumentKind::Call,
        half_hours(MONDAY, call),
        Some("25120"),
    )
    .with(
        TUESDAY,
        "25000",
        InstrumentKind::Put,
        half_hours(MONDAY, put),
        Some("25120"),
    )
}

#[test]
fn a_short_straddle_sells_at_the_entry_and_buys_back_at_the_leave_time() {
    let mut chain = straddle_day(
        &["100", "110", "105", "90", "80"],
        &["120", "100", "95", "85", "70"],
    );
    let plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 2),
        Leave::At(time!(10:45)),
    );
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert_eq!(result.rounds.len(), 1);
    let round = &result.rounds[0];
    // Sold at 09:45 for 110 and 100, bought back at 10:45 for 90 and 85.
    assert_eq!(round.premium, d("4200"));
    assert_eq!(round.gross, d("700"));
    assert_eq!(round.ended, Ended::Time);
    assert_eq!(round.opened_at, IstDateTime::new(MONDAY, time!(09:45)));
    assert_eq!(round.closed_at, IstDateTime::new(MONDAY, time!(10:45)));
    assert!(round.charges > Decimal::ZERO);
    assert_eq!(round.net, round.gross - round.charges);
    assert_eq!(result.net(), round.net);
    // One round proves nothing.
    assert_eq!(result.luck(), 1.0);
    // Nobody told the brokerage, and the result says so, for all four fills.
    assert_eq!(result.brokerage_left_out, 4);
}

#[test]
fn the_strike_comes_from_a_price_known_at_the_entry() {
    // The index jumps to 25,300 in the candle that opens at the entry.
    let mut chain = straddle_day(&["100"; 5], &["100"; 5]);
    chain.prices = half_hours(MONDAY, &["24990", "25010", "25300", "25300", "25300"]);
    let plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 1),
        Leave::At(time!(10:45)),
    );
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert_eq!(result.rounds.len(), 1);
    assert_eq!(result.rounds[0].legs[0].strike, d("25000"));
}

#[test]
fn a_stop_is_seen_when_a_candle_ends_and_trades_at_the_next_opening() {
    // At 10:15 both have risen to 150, past a quarter of the premium.
    let mut chain = straddle_day(
        &["100", "100", "150", "130", "130"],
        &["100", "100", "150", "130", "130"],
    );
    // The next candle opens higher still.
    for (candles, _) in chain.contracts.values_mut() {
        candles[2].bar.open = d("160");
        candles[2].bar.high = d("160");
    }
    let mut plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 1),
        Leave::At(time!(10:45)),
    );
    plan.stop = Some(d("0.25"));
    let round = &play(&plan, &costs(), &mut chain).expect("plays").rounds[0];
    assert_eq!(round.ended, Ended::Stop);
    assert_eq!(round.closed_at, IstDateTime::new(MONDAY, time!(10:15)));
    assert_eq!(round.gross, d("-1200"));
}

#[test]
fn a_target_and_a_trail_leave_early_too() {
    let chain = || {
        straddle_day(
            &["100", "100", "60", "75", "75"],
            &["100", "100", "60", "75", "75"],
        )
    };
    let mut plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 1),
        Leave::At(time!(11:00)),
    );
    plan.target = Some(d("0.3"));
    let round = &play(&plan, &costs(), &mut chain()).expect("plays").rounds[0];
    assert_eq!((round.ended, round.gross), (Ended::Target, d("800")));
    plan.target = None;
    plan.trail = Some(d("0.1"));
    let round = &play(&plan, &costs(), &mut chain()).expect("plays").rounds[0];
    assert_eq!((round.ended, round.gross), (Ended::Trail, d("500")));
}

#[test]
fn a_condor_held_to_expiry_settles_every_leg_and_loses_no_more_than_its_wings() {
    let flat = |price: &'static str| half_hours(MONDAY, &[price; 5]);
    let mut chain = MadeUp::of(
        [
            half_hours(MONDAY, &["25000"; 5]),
            half_hours(TUESDAY, &["25000"; 5]),
        ]
        .concat(),
        &[TUESDAY],
    )
    .with(
        TUESDAY,
        "25100",
        InstrumentKind::Call,
        flat("50"),
        Some("25900"),
    )
    .with(
        TUESDAY,
        "25300",
        InstrumentKind::Call,
        flat("20"),
        Some("25900"),
    )
    .with(
        TUESDAY,
        "24900",
        InstrumentKind::Put,
        flat("50"),
        Some("25900"),
    )
    .with(
        TUESDAY,
        "24700",
        InstrumentKind::Put,
        flat("20"),
        Some("25900"),
    );
    let legs = Shape::IronCondor.legs(Away::Strikes(1), Away::Strikes(3), 1);
    let mut plan = plan(legs, Leave::Expiry);
    plan.days_left = 1;
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert_eq!(result.rounds.len(), 1);
    let round = &result.rounds[0];
    assert_eq!(round.ended, Ended::Expiry);
    assert_eq!(round.premium, d("600"));
    // 200 points between the strikes less the 60 taken in, ten units.
    assert_eq!(round.gross, d("-1400"));
    assert_eq!(round.closed_at.date(), TUESDAY);
}

#[test]
fn a_day_without_a_price_for_every_leg_is_left_out_and_counted() {
    let mut chain = straddle_day(&["100"; 5], &["100"; 5]);
    let put = (TUESDAY, d("25000"), false);
    chain.contracts.get_mut(&put).expect("there").0[1]
        .bar
        .volume = Some(Decimal::ZERO);
    let plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 1),
        Leave::At(time!(10:45)),
    );
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert!(result.rounds.is_empty());
    assert_eq!(result.skipped.get(&Skipped::NoPrice), Some(&1));
    chain.contracts.remove(&put);
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert_eq!(result.skipped.get(&Skipped::NoContract), Some(&1));
}

#[test]
fn an_expiry_with_no_known_settlement_is_left_out_not_guessed() {
    let mut chain = straddle_day(&["100"; 5], &["100"; 5]);
    for (_, settled) in chain.contracts.values_mut() {
        *settled = None;
    }
    let plan = plan(Shape::ShortStraddle.legs(ATM, ATM, 1), Leave::Expiry);
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert!(result.rounds.is_empty());
    assert_eq!(result.skipped.get(&Skipped::NoSettlement), Some(&1));
}

#[test]
fn a_leg_that_stops_trading_is_closed_at_its_last_price_and_counted() {
    let mut chain = straddle_day(&["100"; 5], &["100"; 5]);
    let call = (TUESDAY, d("25000"), true);
    chain.contracts.get_mut(&call).expect("there").0.truncate(2);
    let plan = plan(
        Shape::ShortStraddle.legs(ATM, ATM, 1),
        Leave::At(time!(10:45)),
    );
    let result = play(&plan, &costs(), &mut chain).expect("plays");
    assert_eq!(result.rounds.len(), 1);
    assert_eq!(result.untraded_closes, 1);
}

#[test]
fn every_shape_has_the_right_legs_and_silly_plans_are_refused() {
    use InstrumentKind::{Call, Put};
    let of = |shape: Shape| {
        shape
            .legs(Away::Strikes(1), Away::Strikes(3), 1)
            .into_iter()
            .map(|leg| (leg.side, leg.kind, leg.away))
            .collect::<Vec<_>>()
    };
    let (near, far) = (Away::Strikes(1), Away::Strikes(3));
    assert_eq!(
        of(Shape::ShortStrangle),
        [(Side::Sell, Call, near), (Side::Sell, Put, near)]
    );
    assert_eq!(
        of(Shape::LongStraddle),
        [(Side::Buy, Call, ATM), (Side::Buy, Put, ATM)]
    );
    assert_eq!(
        of(Shape::BullPutSpread),
        [(Side::Buy, Put, far), (Side::Sell, Put, near)]
    );
    assert_eq!(
        of(Shape::BearCallSpread),
        [(Side::Buy, Call, far), (Side::Sell, Call, near)]
    );
    assert_eq!(
        of(Shape::BullCallSpread),
        [(Side::Buy, Call, near), (Side::Sell, Call, far)]
    );
    assert_eq!(
        of(Shape::BearPutSpread),
        [(Side::Buy, Put, near), (Side::Sell, Put, far)]
    );
    assert_eq!(of(Shape::IronFly).len(), 4);
    assert_eq!(
        of(Shape::JadeLizard),
        [
            (Side::Buy, Call, far),
            (Side::Sell, Put, near),
            (Side::Sell, Call, near)
        ]
    );
    // One bought for every two sold.
    let lots = |shape: Shape| {
        let legs = shape.legs(near, far, 3);
        legs.iter().map(|leg| leg.lots).collect::<Vec<_>>()
    };
    assert_eq!(lots(Shape::CallRatioSpread), [3, 6]);
    assert_eq!(lots(Shape::PutRatioSpread), [3, 6]);
    assert_eq!(
        of(Shape::Butterfly),
        [
            (Side::Buy, Call, Away::Strikes(-1)),
            (Side::Buy, Call, near),
            (Side::Sell, Call, ATM)
        ]
    );
    assert_eq!(lots(Shape::Butterfly), [3, 3, 6]);

    let mut chain = straddle_day(&["100"; 5], &["100"; 5]);
    for bad in [
        plan(Vec::new(), Leave::Expiry),
        plan(Shape::ShortStraddle.legs(ATM, ATM, 0), Leave::Expiry),
        plan(
            Shape::ShortStraddle.legs(ATM, ATM, 1),
            Leave::At(time!(09:30)),
        ),
        Plan {
            stop: Some(Decimal::ZERO),
            ..plan(Shape::ShortStraddle.legs(ATM, ATM, 1), Leave::Expiry)
        },
    ] {
        assert!(matches!(
            play(&bad, &costs(), &mut chain),
            Err(PlayError::Setting(_))
        ));
    }
}

fn day_candle(day: Date, open: &str, close: &str) -> Candle {
    candle(day, time!(09:15), 375, open, close)
}

fn share() -> Instrument {
    Instrument {
        id: InstrumentId::new(Exchange::Nse, "1").expect("id"),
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

#[test]
fn the_wheel_takes_the_shares_at_the_strike_and_sells_them_through_a_call() {
    let (first, second) = (date!(2026 - 06 - 04), date!(2026 - 06 - 11));
    let days: Vec<Candle> = [
        (date!(2026 - 06 - 01), "1000", "1000"),
        (date!(2026 - 06 - 02), "1000", "1000"),
        (date!(2026 - 06 - 03), "990", "960"),
        (first, "950", "940"),
        (date!(2026 - 06 - 05), "945", "950"),
        (date!(2026 - 06 - 08), "960", "1000"),
        (date!(2026 - 06 - 10), "1010", "1050"),
        (second, "1060", "1080"),
    ]
    .iter()
    .map(|&(day, open, close)| day_candle(day, open, close))
    .collect();
    let mut chain = MadeUp {
        share: true,
        step: d("50"),
        ..MadeUp::of(days, &[first, second])
    }
    .with(
        first,
        "950",
        InstrumentKind::Put,
        vec![day_candle(date!(2026 - 06 - 02), "20", "18")],
        Some("940"),
    )
    .with(
        second,
        "1000",
        InstrumentKind::Call,
        vec![day_candle(date!(2026 - 06 - 05), "15", "12")],
        Some("1080"),
    );
    let wheel = Wheel {
        share: share(),
        capital: d("10000"),
        put_away: d("0.05"),
        call_away: d("0.05"),
        enter: time!(09:15),
        days_left: 2,
        least_premium: d("0.01"),
        stop: None,
    };
    let result = turn(&wheel, &costs(), &mut chain).expect("turns");
    let steps: Vec<_> = result
        .steps
        .iter()
        .map(|done| (done.step, done.price))
        .collect();
    assert_eq!(
        steps,
        [
            (Step::SoldPut, d("20")),
            (Step::TookShares, d("950")),
            (Step::SoldCall, d("15")),
            (Step::GaveShares, d("1000")),
        ]
    );
    // 200 and 150 of premium, and 50 a share on ten shares.
    assert_eq!(result.net + result.charges, d("850"));
    // Ten shares bought at the first opening are worth 800 more, less costs.
    assert!(result.holding > d("750") && result.holding < d("800"));
}

#[test]
fn a_covered_call_is_never_written_below_what_the_shares_cost() {
    let (first, second) = (date!(2026 - 06 - 04), date!(2026 - 06 - 11));
    let days: Vec<Candle> = [
        (date!(2026 - 06 - 01), "1000", "1000"),
        (date!(2026 - 06 - 02), "1000", "1000"),
        (first, "800", "800"),
        (date!(2026 - 06 - 05), "800", "800"),
        (second, "800", "800"),
    ]
    .iter()
    .map(|&(day, open, close)| day_candle(day, open, close))
    .collect();
    let mut chain = MadeUp {
        share: true,
        step: d("50"),
        ..MadeUp::of(days, &[first, second])
    }
    .with(
        first,
        "950",
        InstrumentKind::Put,
        vec![day_candle(date!(2026 - 06 - 02), "20", "18")],
        Some("800"),
    )
    .with(
        second,
        "850",
        InstrumentKind::Call,
        vec![day_candle(date!(2026 - 06 - 05), "15", "12")],
        Some("800"),
    );
    let wheel = Wheel {
        share: share(),
        capital: d("10000"),
        put_away: d("0.05"),
        call_away: d("0.05"),
        enter: time!(09:15),
        days_left: 2,
        least_premium: d("0.01"),
        stop: None,
    };
    let result = turn(&wheel, &costs(), &mut chain).expect("turns");
    assert_eq!(result.steps.len(), 2);
    assert_eq!(result.shares, 10);
    // Still held, and counted at the last close: 150 a share down, 200 in.
    assert_eq!(result.net + result.charges, d("-1300"));
    assert!(result.skipped.contains_key(&Skipped::NoContract));
}

#[test]
fn a_put_the_money_does_not_cover_is_not_sold() {
    let first = date!(2026 - 06 - 04);
    let days: Vec<Candle> = [date!(2026 - 06 - 01), date!(2026 - 06 - 02)]
        .iter()
        .map(|&day| day_candle(day, "1000", "1000"))
        .collect();
    let mut chain = MadeUp {
        share: true,
        step: d("50"),
        ..MadeUp::of(days, &[first])
    }
    .with(
        first,
        "950",
        InstrumentKind::Put,
        vec![day_candle(date!(2026 - 06 - 02), "20", "18")],
        Some("940"),
    );
    let wheel = Wheel {
        share: share(),
        capital: d("9000"),
        put_away: d("0.05"),
        call_away: d("0.05"),
        enter: time!(09:15),
        days_left: 2,
        least_premium: d("0.01"),
        stop: None,
    };
    let result = turn(&wheel, &costs(), &mut chain).expect("turns");
    assert!(result.steps.is_empty());
    assert_eq!(result.skipped.get(&Skipped::NoMoney), Some(&1));
}
