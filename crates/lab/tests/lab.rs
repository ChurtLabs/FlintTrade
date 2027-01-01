//! Tests on a workspace's kept prices see only what was known, and a
//! deliberately unfair test is caught.

use flinttrade_agent::forecast::{Hours, questions};
use flinttrade_backtest::replay::spread::{Away, Costs, Leave, Plan, Shape, Skipped, play};
use flinttrade_backtest::replay::{
    Brokerage, Candle, Margin, Order, Quantity, Replay, Request, Setup, Slippage, Validity, View,
    find_peek,
};
use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::nse_delivery::Delivery;
use flinttrade_core::data::nse_events::{Event, EventKind};
use flinttrade_core::data::nse_settlement::Settlement;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::instrument::{
    Instrument, InstrumentId, InstrumentKind, LotSchedule, LotTerms, SettlementKind,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::expiry_history::Cycle;
use flinttrade_lab::{Ask, IndexOptions, Lab, LabError, LevelFrom, Pick, PickedOption};
use flinttrade_store::candles::{Candles, Downloaded, Series};
use flinttrade_store::delivery::Deliveries;
use flinttrade_store::events::Events;
use flinttrade_store::settlement::Settlements;
use tempfile::TempDir;
use time::macros::{date, time};
use time::{Date, Duration, Time};

const SHARE: &str = "NSE:INE002A01018";
const DAY: Date = date!(2026 - 06 - 01);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn minute() -> BarInterval {
    BarInterval::from_code("1m").expect("a minute")
}

fn five() -> BarInterval {
    BarInterval::from_code("5m").expect("five minutes")
}

fn later(from: IstDateTime, minutes: i64) -> IstDateTime {
    IstDateTime::from_offset(from.as_offset() + Duration::minutes(minutes))
}

/// `count` minutes from 09:15 at prices that rise and fall by turns.
fn minutes(day: Date, count: i64) -> Vec<Downloaded> {
    let open = IstDateTime::new(day, time!(09:15));
    let price = |at: i64| Decimal::from(1000 + (at * 37 + at * at) % 11);
    (0..count)
        .map(|at| {
            let (from, to) = (price(at), price(at + 1));
            Downloaded {
                open_at: later(open, at),
                end_at: later(open, at + 1),
                bar: Bar {
                    open: from,
                    high: from.max(to),
                    low: from.min(to),
                    close: to,
                    volume: Some(Decimal::from(1000)),
                    oi: None,
                },
            }
        })
        .collect()
}

fn scaled(candles: &[Downloaded], by: &str) -> Vec<Downloaded> {
    let by = d(by);
    candles
        .iter()
        .map(|candle| {
            let price = |old: Decimal| (old / by).round_dp(2);
            let bar = candle.bar;
            Downloaded {
                bar: Bar {
                    open: price(bar.open),
                    high: price(bar.high),
                    low: price(bar.low),
                    close: price(bar.close),
                    volume: bar.volume.map(|volume| volume * by),
                    oi: None,
                },
                ..*candle
            }
        })
        .collect()
}

fn save(folder: &TempDir, interval: BarInterval, at: IstDateTime, candles: &[Downloaded]) {
    let day = candles[0].open_at.date();
    let series = Series {
        contract: SHARE,
        interval,
        source: "upstox",
    };
    Candles::open(folder.path())
        .expect("a store")
        .save(series, (day, day), at, candles)
        .expect("kept");
}

fn ask(interval: BarInterval, as_of: IstDateTime) -> Ask<'static> {
    Ask {
        contract: SHARE,
        interval,
        days: (DAY, DAY),
        as_of,
    }
}

fn after(days: i64, clock: Time) -> IstDateTime {
    IstDateTime::new(DAY + Duration::days(days), clock)
}

fn share() -> Setup {
    Setup {
        instrument: Instrument {
            id: InstrumentId::new(Exchange::Nse, "2885").expect("id"),
            symbol: "RELIANCE".into(),
            underlying: "RELIANCE".into(),
            kind: InstrumentKind::Equity,
            expiry: None,
            strike: None,
            tick_size: Decimal::new(5, 2),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(date!(2020 - 01 - 01), LotTerms::per_unit(1)),
            broker_quantities: Vec::new(),
        },
        product: Product::Mis,
        fund: None,
        capital: Decimal::from(100_000),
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

fn buy(view: &View<'_>) -> Vec<Request> {
    vec![Request::Place(Order {
        id: format!("b{}", view.candles().len()),
        side: Side::Buy,
        order_type: OrderType::Market,
        quantity: Quantity::Units(1),
        price: None,
        trigger: None,
        validity: Validity::Day,
        stop: None,
        target: None,
        reduce_only: false,
    })]
}

#[test]
fn minutes_become_the_candles_a_playbook_reads() {
    let folder = TempDir::new().expect("folder");
    let kept = minutes(DAY, 375);
    save(&folder, minute(), after(5, time!(12:00)), &kept);
    let lab = Lab::open(folder.path()).expect("a lab");
    let found = lab
        .history(ask(five(), after(9, time!(9:00))))
        .expect("candles");
    assert_eq!(found.candles.len(), 75);
    let (first, part) = (&found.candles[0], &kept[..5]);
    assert_eq!(first.open_at, IstDateTime::new(DAY, time!(09:15)));
    assert_eq!(first.end_at, IstDateTime::new(DAY, time!(09:20)));
    assert_eq!(first.known_at, first.end_at);
    assert_eq!(
        (first.bar.open, first.bar.close),
        (part[0].bar.open, part[4].bar.close)
    );
    assert_eq!(Some(first.bar.high), part.iter().map(|c| c.bar.high).max());
    assert_eq!(Some(first.bar.low), part.iter().map(|c| c.bar.low).min());
    assert_eq!(first.bar.volume, Some(Decimal::from(5000)));

    // Read as of 10:07 that day: the candle still running is not there.
    let then = lab
        .history(ask(five(), IstDateTime::new(DAY, time!(10:07))))
        .expect("candles");
    assert_eq!(then.candles, found.candles[..10]);
}

#[test]
fn a_day_never_downloaded_stops_the_test() {
    let folder = TempDir::new().expect("folder");
    save(
        &folder,
        minute(),
        after(5, time!(12:00)),
        &minutes(DAY, 375),
    );
    let lab = Lab::open(folder.path()).expect("a lab");
    let mut two = ask(five(), after(9, time!(9:00)));
    two.days.1 = DAY + Duration::DAY;
    let missing = lab.history(two);
    let next = DAY + Duration::DAY;
    assert!(
        matches!(missing, Err(LabError::NotDownloaded { from, to }) if (from, to) == (next, next))
    );
}

#[test]
fn a_split_rescales_the_past_and_a_correction_stays_out() {
    let folder = TempDir::new().expect("folder");
    let kept = minutes(DAY, 375);
    save(&folder, minute(), after(1, time!(12:00)), &kept);
    let mut again = scaled(&kept, "5");
    // One candle was corrected as well.
    again[100].bar.high = d("230");
    let split = after(30, time!(9:00));
    save(&folder, minute(), split, &again);
    let lab = Lab::open(folder.path()).expect("a lab");

    let before = lab
        .history(ask(minute(), later(split, -1)))
        .expect("candles");
    assert_eq!((before.rescaled, before.corrected), (0, 0));
    assert_eq!(before.candles[7].bar, kept[7].bar);

    let now = lab.history(ask(minute(), split)).expect("candles");
    assert_eq!((now.rescaled, now.corrected), (374, 1));
    assert_eq!(now.candles[7].bar, again[7].bar);
    assert_eq!(
        now.candles[100].bar.high,
        (kept[100].bar.high / d("5")).round_dp(2)
    );
    assert!(now.candles.iter().all(|c| c.known_at == c.end_at));
}

#[test]
fn a_corrected_candle_is_used_as_first_told() {
    let folder = TempDir::new().expect("folder");
    let kept = minutes(DAY, 375);
    save(&folder, minute(), after(1, time!(12:00)), &kept);
    let mut again = kept.clone();
    again[3].bar.close = d("1500");
    again[3].bar.high = d("1500");
    again[4].bar.volume = Some(d("5"));
    save(&folder, minute(), after(2, time!(12:00)), &again);
    // A daily candle whose close alone was put right.
    let day = Downloaded {
        open_at: IstDateTime::new(DAY, Time::MIDNIGHT),
        end_at: IstDateTime::new(DAY, time!(15:30)),
        bar: kept[0].bar,
    };
    save(&folder, BarInterval::DAY, after(1, time!(12:00)), &[day]);
    let mut fixed = day;
    fixed.bar.high = d("1100");
    save(&folder, BarInterval::DAY, after(2, time!(12:00)), &[fixed]);

    let lab = Lab::open(folder.path()).expect("a lab");
    let as_of = after(3, time!(12:00));
    let found = lab.history(ask(minute(), as_of)).expect("candles");
    assert_eq!((found.rescaled, found.corrected), (0, 1));
    assert_eq!(found.candles[3].bar, kept[3].bar);
    assert_eq!(found.candles[4].bar, kept[4].bar);
    let days = lab.history(ask(BarInterval::DAY, as_of)).expect("a candle");
    assert_eq!(days.corrected, 1);
    assert_eq!(days.candles[0].bar, day.bar);
}

#[test]
fn a_candle_holds_its_own_open_and_close() {
    let folder = TempDir::new().expect("folder");
    let mut kept = minutes(DAY, 375);
    let bar = &mut kept[0].bar;
    (bar.open, bar.close) = (d("1020"), d("990"));
    (bar.high, bar.low) = (d("1012.5"), d("1000"));
    save(&folder, minute(), after(1, time!(12:00)), &kept);
    let lab = Lab::open(folder.path()).expect("a lab");
    let found = lab
        .history(ask(minute(), after(3, time!(12:00))))
        .expect("candles");
    assert_eq!((found.stretched, found.corrected), (1, 0));
    let bar = found.candles[0].bar;
    assert_eq!((bar.high, bar.low), (d("1020"), d("990")));
    assert_eq!(found.candles[1].bar, kept[1].bar);
}

#[test]
fn a_test_that_reads_ahead_is_caught() {
    let folder = TempDir::new().expect("folder");
    save(
        &folder,
        minute(),
        after(5, time!(12:00)),
        &minutes(DAY, 375),
    );
    let lab = Lab::open(folder.path()).expect("a lab");
    let found = lab
        .history(ask(five(), after(9, time!(9:00))))
        .expect("candles");
    let setup = share();
    // Works out beforehand, from the whole file, where the price rises next.
    let unfair = find_peek(&setup, &found.candles, 8, |all: &[Candle]| {
        let rises: Vec<bool> = (0..all.len())
            .map(|at| {
                all.get(at + 1)
                    .is_some_and(|next| next.bar.close > all[at].bar.close)
            })
            .collect();
        move |view: &View<'_>| {
            if view.position().is_none() && rises[view.candles().len() - 1] {
                buy(view)
            } else {
                Vec::new()
            }
        }
    })
    .expect("replays");
    assert!(unfair.is_some());
    let fair = find_peek(&setup, &found.candles, 8, |_: &[Candle]| {
        |view: &View<'_>| match view.candles() {
            [.., before, now] if view.position().is_none() && now.bar.close > before.bar.close => {
                buy(view)
            }
            _ => Vec::new(),
        }
    })
    .expect("replays");
    assert_eq!(fair, None);
}

#[test]
fn an_evening_figure_is_not_seen_that_day() {
    let folder = TempDir::new().expect("folder");
    let next = DAY + Duration::DAY;
    save(
        &folder,
        minute(),
        after(5, time!(12:00)),
        &minutes(DAY, 375),
    );
    save(
        &folder,
        minute(),
        after(5, time!(12:00)),
        &minutes(next, 375),
    );
    let mut store = Deliveries::open(folder.path()).expect("a store");
    let row = |delivered| Delivery {
        symbol: "RELIANCE".into(),
        series: "EQ".into(),
        traded: 1000,
        delivered: Some(delivered),
    };
    store
        .save(DAY, after(5, time!(12:00)), &[row(400)])
        .expect("kept");
    store
        .save(DAY, after(6, time!(12:00)), &[row(900)])
        .expect("kept");
    let lab = Lab::open(folder.path()).expect("a lab");
    let as_of = after(9, time!(9:00));
    let mut asked = ask(five(), as_of);
    asked.days.1 = next;
    let candles = lab.history(asked).expect("candles").candles;
    let mut setup = share();
    let facts = lab
        .delivered("RELIANCE", (DAY, next), as_of)
        .expect("figures");
    setup.facts.insert("delivered".into(), facts);
    let mut seen = Vec::new();
    Replay::run(&setup, &candles, &mut |view: &View<'_>| {
        seen.push((view.now().date(), view.fact("delivered")));
        Vec::new()
    })
    .expect("a replay");
    assert_eq!(seen.len(), 150);
    for (day, share) in seen {
        // The next day has the first figure, not the one corrected later.
        let expected = (day == next).then(|| d("0.4"));
        assert_eq!(share, expected);
    }
}

#[test]
fn an_option_settles_at_the_final_level_with_that_days_lot() {
    let folder = TempDir::new().expect("folder");
    let row = |contract: &str, lot, level: Option<&str>| Settlement {
        contract: contract.into(),
        price: d("10"),
        lot,
        final_level: level.map(d),
        underlying: Some(d("26000")),
    };
    let nse = "NFO:NIFTY:2026-06-02:26000:CE";
    let bse = "BFO:SENSEX:2026-06-02:84000:CE";
    let expiry = DAY + Duration::DAY;
    let morning = after(2, time!(9:00));
    let mut store = Settlements::open(folder.path()).expect("a store");
    store
        .save(DAY, morning, &[row(nse, 75, None)])
        .expect("kept");
    store
        .save(expiry, morning, &[row(nse, 65, Some("25919.5"))])
        .expect("kept");
    let mut store = Settlements::open_bse(folder.path()).expect("a store");
    store
        .save(expiry, morning, &[row(bse, 20, Some("84111.1"))])
        .expect("kept");
    let lab = Lab::open(folder.path()).expect("a lab");
    let level = |contract, at| lab.final_level(contract, expiry, at).expect("read");
    assert_eq!(level(nse, morning), Some(d("25919.5")));
    assert_eq!(level(bse, morning), Some(d("84111.1")));
    assert_eq!(level(nse, IstDateTime::new(expiry, time!(16:00))), None);
    let lots = lab.lots(nse, (DAY, expiry), morning).expect("lots");
    let units = |day| lots.on(day).map(|terms| terms.lot_size);
    assert_eq!((units(DAY), units(expiry)), (Some(75), Some(65)));
    assert_eq!(units(DAY - Duration::DAY), None);
}

#[test]
fn the_days_a_fall_is_no_loss_are_named() {
    let folder = TempDir::new().expect("folder");
    let event = |kind, day, purpose: &str| Event {
        symbol: "RELIANCE".into(),
        kind,
        day: Some(day),
        record_day: None,
        moved_from: None,
        purpose: purpose.into(),
    };
    let (one, two) = (DAY + Duration::DAY, DAY + Duration::days(2));
    let mut store = Events::open(folder.path()).expect("a store");
    store
        .save(
            DAY,
            after(1, time!(9:00)),
            &[
                event(EventKind::Action, one, "FVSPLT FRM RS 10 TO RS 2"),
                event(EventKind::Action, two, "SCHEME OF ARRANGEMENT"),
                event(EventKind::Meeting, two, "RESULTS"),
            ],
        )
        .expect("kept");
    let lab = Lab::open(folder.path()).expect("a lab");
    let breaks = lab
        .breaks("RELIANCE", (DAY, two), after(9, time!(9:00)))
        .expect("breaks");
    assert_eq!(breaks.len(), 1);
    assert_eq!(breaks[&two], ["SCHEME OF ARRANGEMENT"]);
}

#[test]
fn the_forecaster_reads_the_same_candles() {
    let folder = TempDir::new().expect("folder");
    let last = DAY + Duration::days(29);
    for number in 0..30 {
        let day = DAY + Duration::days(number);
        save(
            &folder,
            minute(),
            after(60, time!(12:00)),
            &minutes(day, 375),
        );
    }
    let lab = Lab::open(folder.path()).expect("a lab");
    let mut all = ask(five(), after(61, time!(9:00)));
    all.days.1 = last;
    let candles = lab.history(all).expect("candles").candles;
    let asked = questions("RELIANCE", &candles, &Hours::nse_cash(), None);
    assert_eq!(asked.len(), 8 * 6);
}

#[test]
fn the_closing_auction_is_in_no_intraday_candle() {
    let folder = TempDir::new().expect("folder");
    // Until 15:40, as a share with an auction has them.
    let kept = minutes(DAY, 385);
    save(&folder, minute(), after(5, time!(12:00)), &kept);
    let option = "NFO:NIFTY:2026-06-02:26000:CE";
    let mut store = Candles::open(folder.path()).expect("a store");
    let series = Series {
        contract: option,
        interval: minute(),
        source: "upstox",
    };
    store
        .save(series, (DAY, DAY), after(5, time!(12:00)), &kept)
        .expect("kept");
    drop(store);
    let lab = Lab::open(folder.path()).expect("a lab");
    let read = |contract, code| {
        let mut asked = ask(
            BarInterval::from_code(code).expect("a length"),
            after(9, time!(9:00)),
        );
        asked.contract = contract;
        lab.history(asked).expect("candles").candles
    };
    let last = |candles: Vec<Candle>| candles.last().expect("some").bar;
    assert_eq!(read(SHARE, "1m").len(), 375);
    assert_eq!(last(read(SHARE, "1m")), kept[374].bar);
    // The half hour from 15:15 holds a quarter of trading and no auction.
    let half = last(read(SHARE, "30m"));
    assert_eq!(half.close, kept[374].bar.close);
    assert_eq!(half.volume, Some(d("15000")));
    // Options trade on after 15:30 and have no auction.
    assert_eq!(read(option, "1m").len(), 385);
}

#[test]
fn an_index_has_no_candles_after_its_shares_closed() {
    let folder = TempDir::new().expect("folder");
    for index in ["NSE_INDEX:Nifty 50", "BSE_INDEX:SENSEX"] {
        let mut store = Candles::open(folder.path()).expect("a store");
        let series = Series {
            contract: index,
            interval: minute(),
            source: "upstox",
        };
        store
            .save(
                series,
                (DAY, DAY),
                after(5, time!(12:00)),
                &minutes(DAY, 385),
            )
            .expect("kept");
        drop(store);
        let lab = Lab::open(folder.path()).expect("a lab");
        let mut asked = ask(minute(), after(9, time!(9:00)));
        asked.contract = index;
        assert_eq!(lab.history(asked).expect("candles").candles.len(), 375);
    }
}

const INDEX: &str = "NSE_INDEX:NIFTY";

fn pick(cycle: Cycle) -> Pick<'static> {
    Pick {
        underlying: "NIFTY",
        index: INDEX,
        exchange: Exchange::Nfo,
        cycle,
        strike: d("26000.0"),
        kind: InstrumentKind::Call,
    }
}

fn picked(lab: &Lab, cycle: Cycle, on: Date, holidays: &[Date]) -> PickedOption {
    let as_of = IstDateTime::new(date!(2027 - 01 - 01), time!(9:00));
    lab.option(pick(cycle), on, holidays, as_of)
        .expect("read")
        .expect("an option")
}

#[test]
fn an_option_expires_on_the_day_of_its_own_time() {
    let folder = TempDir::new().expect("folder");
    let lab = Lab::open(folder.path()).expect("a lab");
    let expiry = |cycle, on| picked(&lab, cycle, on, &[]).expiry;
    // Thursdays until August 2025, Tuesdays since.
    let (old, new) = (date!(2025 - 07 - 28), date!(2026 - 06 - 03));
    assert_eq!(expiry(Cycle::Weekly, old), date!(2025 - 07 - 31));
    assert_eq!(expiry(Cycle::Weekly, new), date!(2026 - 06 - 09));
    assert_eq!(expiry(Cycle::Monthly, old), date!(2025 - 07 - 31));
    assert_eq!(expiry(Cycle::Monthly, new), date!(2026 - 06 - 30));
    // The month's last expiry has passed, into the next year.
    let late = date!(2025 - 12 - 31);
    assert_eq!(expiry(Cycle::Monthly, late), date!(2026 - 01 - 27));
    let holiday = date!(2026 - 06 - 09);
    let moved = picked(&lab, Cycle::Weekly, new, &[holiday]);
    assert_eq!(moved.expiry, date!(2026 - 06 - 08));
    assert_eq!(moved.contract, "NFO:NIFTY:2026-06-08:26000:CE");
    assert_eq!(moved.instrument.expiry, Some(moved.expiry));
    assert_eq!(moved.instrument.symbol, "NIFTY08JUN2626000CE");
    assert_eq!(moved.settled, None);
    let as_of = after(0, time!(9:00));
    let mut future = pick(Cycle::Weekly);
    future.kind = InstrumentKind::Future;
    let refused = lab.option(future, new, &[], as_of);
    assert!(matches!(refused, Err(LabError::NotAnIndexOption)));
    // Bank Nifty has had no weekly options since November 2024.
    let mut bank = pick(Cycle::Weekly);
    bank.underlying = "BANKNIFTY";
    assert_eq!(lab.option(bank, new, &[], as_of).expect("read"), None);
}

#[test]
fn an_option_settles_by_the_best_figure_kept() {
    let folder = TempDir::new().expect("folder");
    let keep = |interval, day: Date, candles: &[Downloaded]| {
        let series = Series {
            contract: INDEX,
            interval,
            source: "upstox",
        };
        let at = IstDateTime::new(day + Duration::DAY, time!(9:00));
        Candles::open(folder.path())
            .expect("a store")
            .save(series, (day, day), at, candles)
            .expect("kept");
    };
    let (june, december) = (date!(2026 - 06 - 02), date!(2026 - 12 - 29));
    let mut day = minutes(june, 1);
    day[0].open_at = IstDateTime::new(june, Time::MIDNIGHT);
    day[0].end_at = IstDateTime::new(june, time!(15:30));
    keep(BarInterval::DAY, june, &day);
    keep(minute(), june, &minutes(june, 375));
    let mut last = minutes(december, 375);
    for candle in &mut last {
        candle.bar.volume = Some(Decimal::ZERO);
    }
    keep(minute(), december, &last);
    let read = |on| {
        let lab = Lab::open(folder.path()).expect("a lab");
        picked(&lab, Cycle::Weekly, on, &[])
    };
    // The index's close was the level in June.
    assert_eq!(
        read(june).settled,
        Some((day[0].bar.close, LevelFrom::Close))
    );
    // In late December it no longer was, and only the minutes tell.
    let half = &last[345..];
    let typical: Decimal = half
        .iter()
        .map(|c| (c.bar.high + c.bar.low + c.bar.close) / d("3"))
        .sum();
    let average = (typical / d("30")).round_dp(2);
    assert_eq!(read(december).settled, Some((average, LevelFrom::Estimate)));
    // The exchange's own figure comes first, with that day's lot.
    let row = Settlement {
        contract: "NFO:NIFTY:2026-12-29:26000:CE".into(),
        price: d("10"),
        lot: 65,
        final_level: Some(d("26010.5")),
        underlying: None,
    };
    let at = IstDateTime::new(december + Duration::DAY, time!(9:00));
    Settlements::open(folder.path())
        .expect("a store")
        .save(december, at, &[row])
        .expect("kept");
    let told = read(december);
    assert_eq!(told.settled, Some((d("26010.5"), LevelFrom::Exchange)));
    let lot = told.instrument.lots.on(december).map(|t| t.lot_size);
    assert_eq!(lot, Some(65));

    // And the replay settles a bought call at it.
    let open = IstDateTime::new(december, time!(09:15));
    let bar = |price: i64| Bar {
        open: Decimal::from(price),
        high: Decimal::from(price),
        low: Decimal::from(price),
        close: Decimal::from(price),
        volume: Some(Decimal::from(1000)),
        oi: None,
    };
    let candles: Vec<Candle> = (0..3)
        .map(|at| Candle {
            open_at: later(open, at),
            end_at: later(open, at + 1),
            known_at: later(open, at + 1),
            bar: bar(5),
        })
        .collect();
    let mut setup = share();
    setup.instrument = told.instrument;
    setup.product = Product::Nrml;
    setup.square_off = None;
    setup.settlement_price = told.settled.map(|(level, _)| level);
    let mut bought = |view: &View<'_>| match view.candles().len() {
        1 => buy(view)
            .into_iter()
            .map(|request| match request {
                Request::Place(mut order) => {
                    order.quantity = Quantity::Lots(1);
                    Request::Place(order)
                }
                other => other,
            })
            .collect(),
        _ => Vec::new(),
    };
    let result = Replay::run(&setup, &candles, &mut bought).expect("a run");
    assert_eq!(result.trades.len(), 1);
    assert_eq!(result.trades[0].exit, d("10.5"));
}

#[test]
fn a_straddle_plays_on_the_kept_options_and_says_which_days_it_lacks() {
    let folder = TempDir::new().expect("folder");
    let (monday, tuesday) = (date!(2026 - 06 - 01), date!(2026 - 06 - 02));
    let names = [
        "NFO:NIFTY:2026-06-02:1000:CE",
        "NFO:NIFTY:2026-06-02:1000:PE",
    ];
    let keep = |contract: &str, day: Date| {
        let series = Series {
            contract,
            interval: minute(),
            source: "upstox",
        };
        let at = after(5, time!(12:00));
        Candles::open(folder.path())
            .expect("a store")
            .save(series, (day, day), at, &minutes(day, 375))
            .expect("kept");
    };
    for day in [monday, tuesday] {
        keep(INDEX, day);
    }
    for name in names {
        keep(name, monday);
    }
    Settlements::open(folder.path())
        .expect("a store")
        .save(
            monday,
            after(1, time!(20:00)),
            &names.map(|name| Settlement {
                contract: name.into(),
                price: d("10"),
                lot: 65,
                final_level: None,
                underlying: None,
            }),
        )
        .expect("kept");

    let lab = Lab::open(folder.path()).expect("a lab");
    let options = IndexOptions {
        underlying: "NIFTY",
        index: INDEX,
        exchange: Exchange::Nfo,
        cycle: Cycle::Weekly,
        gap: d("50"),
        interval: minute(),
        holidays: &[],
    };
    let mut chain = lab
        .index_options(options, (monday, tuesday), after(9, time!(9:00)))
        .expect("a chain");
    let at = Away::Strikes(0);
    let plan = Plan {
        legs: Shape::ShortStraddle.legs(at, at, 1),
        days_left: 0,
        enter: time!(9:20),
        leave: Leave::At(time!(15:15)),
        stop: None,
        target: None,
        trail: None,
    };
    let costs = Costs {
        brokerage: Brokerage::LeftOut,
        slippage: Slippage::NONE,
        multiple: 1,
    };
    let result = play(&plan, &costs, &mut chain).expect("plays");
    assert_eq!(result.rounds.len(), 1);
    let round = &result.rounds[0];
    assert_eq!(round.opened_at, IstDateTime::new(monday, time!(9:20)));
    assert_eq!(round.closed_at, IstDateTime::new(monday, time!(15:15)));
    assert_eq!(round.legs[0].units, 65);
    // Tuesday's options were never downloaded.
    assert_eq!(result.skipped.get(&Skipped::NoContract), Some(&1));
}
