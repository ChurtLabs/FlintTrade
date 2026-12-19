//! One-minute candles from decoded quotes.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{FNO_OPEN, fno_segment_close};
use flinttrade_feed::candle::{Candle, CandleBuilder};
use flinttrade_feed::model::{Detail, InstrumentId, Quote};
use time::macros::{date, time};
use time::{Date, Duration, Time};

/// Friday 18 Dec 2026, an ordinary F&O session.
const DAY: Date = date!(2026 - 12 - 18);
const KEY: &str = "NFO:35000";

fn id(text: &str) -> InstrumentId {
    text.parse().expect("instrument")
}

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(time: Time) -> IstDateTime {
    IstDateTime::new(DAY, time)
}

fn quote(
    key: &str,
    exchange: Exchange,
    when: IstDateTime,
    price: &str,
    volume: Option<u64>,
) -> Quote {
    let instrument: InstrumentId = key.parse().expect("instrument");
    assert_eq!(instrument.exchange(), exchange);
    Quote {
        instrument,
        detail: Some(Detail::Depth),
        last_price: Some(d(price)),
        last_quantity: Some(1),
        last_traded_at: Some(when),
        previous_close: None,
        volume,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    }
}

fn fo(when: Time, price: &str, volume: u64) -> Quote {
    quote(KEY, Exchange::Nfo, at(when), price, Some(volume))
}

#[test]
fn builds_a_minute_from_its_trades() {
    let mut builder = CandleBuilder::default();
    builder.baseline(&fo(time!(10:29:50), "100.00", 10_000));
    assert_eq!(builder.push(&fo(time!(10:30:01), "100.10", 10_075)), None);
    assert_eq!(builder.push(&fo(time!(10:30:20), "100.40", 10_150)), None);
    assert_eq!(builder.push(&fo(time!(10:30:35), "99.95", 10_300)), None);
    assert_eq!(
        builder.push(&fo(time!(10:30:59.999), "100.20", 10_375)),
        None
    );
    let closed = builder
        .push(&fo(time!(10:31:00), "100.25", 10_400))
        .expect("the 10:30 minute closes");
    assert_eq!(
        closed,
        Candle {
            instrument: id(KEY),
            start: at(time!(10:30)),
            open: d("100.10"),
            high: d("100.40"),
            low: d("99.95"),
            close: d("100.20"),
            volume: 375,
        }
    );
    let building = builder.building(&id(KEY)).expect("the 10:31 minute");
    assert_eq!(
        (building.start, building.open, building.volume),
        (at(time!(10:31)), d("100.25"), 25)
    );
}

#[test]
fn the_first_total_is_only_a_starting_point() {
    let mut builder = CandleBuilder::default();
    builder.push(&fo(time!(11:00:05), "50.00", 900_000));
    builder.push(&fo(time!(11:00:30), "50.05", 900_150));
    let closed = builder
        .close_through(at(time!(11:01)))
        .pop()
        .expect("closed");
    assert_eq!(closed.volume, 150);
}

#[test]
fn a_falling_total_or_a_new_day_starts_again() {
    let mut builder = CandleBuilder::default();
    builder.push(&fo(time!(11:00:05), "50.00", 1_000));
    builder.push(&fo(time!(11:00:10), "50.00", 400));
    builder.push(&fo(time!(11:00:20), "50.00", 450));
    assert_eq!(builder.building(&id(KEY)).map(|c| c.volume), Some(50));

    let next_day = IstDateTime::new(date!(2026 - 12 - 21), time!(10:00:01));
    let closed = builder
        .push(&quote(KEY, Exchange::Nfo, next_day, "51.00", Some(460)))
        .expect("the old minute closes");
    assert_eq!(closed.start, at(time!(11:00)));
    assert_eq!(builder.building(&id(KEY)).map(|c| c.volume), Some(0));
}

#[test]
fn closes_minutes_when_the_clock_passes_them() {
    let mut builder = CandleBuilder::default();
    builder.push(&fo(time!(10:30:10), "100.00", 0));
    builder.push(&quote(
        "NFO:2",
        Exchange::Nfo,
        at(time!(10:31:10)),
        "20.00",
        None,
    ));
    assert!(builder.close_through(at(time!(10:30:59.999))).is_empty());
    let closed = builder.close_through(at(time!(10:31)));
    assert_eq!(
        closed
            .iter()
            .map(|c| c.instrument.to_string())
            .collect::<Vec<_>>(),
        [KEY]
    );
    let closed = builder.close_through(at(time!(10:40)));
    assert_eq!(
        closed
            .iter()
            .map(|c| c.instrument.to_string())
            .collect::<Vec<_>>(),
        ["NFO:2"]
    );
    // An ltpc quote carries no total: no volume.
    assert_eq!(closed[0].volume, 0);
    assert!(builder.building(&id(KEY)).is_none());
}

#[test]
fn a_late_quote_adds_volume_but_not_its_price() {
    let mut builder = CandleBuilder::default();
    builder.push(&fo(time!(10:31:02), "100.00", 5_000));
    builder.push(&fo(time!(10:30:58), "120.00", 5_100));
    let candle = builder.building(&id(KEY)).expect("building");
    assert_eq!(
        (candle.high, candle.close, candle.volume),
        (d("100.00"), d("100.00"), 100)
    );
}

#[test]
fn counts_only_trades_inside_the_session() {
    let open = FNO_OPEN;
    let close = fno_segment_close(DAY);
    let mut builder = CandleBuilder::default();
    let before = open - Duration::SECOND;
    builder.push(&fo(before, "10.00", 100));
    assert!(builder.building(&id(KEY)).is_none(), "before the open");
    builder.push(&fo(open, "10.05", 160));
    let candle = builder.building(&id(KEY)).expect("from the open");
    assert_eq!((candle.start, candle.volume), (at(open), 60));

    let mut builder = CandleBuilder::default();
    let last_minute = close - Duration::MINUTE;
    builder.push(&fo(last_minute, "11.00", 0));
    assert!(
        builder.building(&id(KEY)).is_some(),
        "the last minute counts"
    );
    assert_eq!(
        builder.push(&fo(close, "11.50", 10)),
        None,
        "the close does not"
    );
    assert_eq!(
        builder.building(&id(KEY)).map(|c| c.close),
        Some(d("11.00"))
    );

    // An exchange with no session venue never builds.
    let mut builder = CandleBuilder::default();
    builder.push(&quote(
        "CRYPTO:X",
        Exchange::Crypto,
        at(time!(11:00)),
        "1.00",
        None,
    ));
    assert!(builder.building(&id("CRYPTO:X")).is_none());
}

#[test]
fn the_muhurat_session_uses_its_own_hours() {
    // 8 Nov 2026: F&O's special session opens in the afternoon.
    let day = date!(2026 - 11 - 08);
    let mut builder = CandleBuilder::default();
    let morning = IstDateTime::new(day, time!(11:00));
    builder.push(&quote(KEY, Exchange::Nfo, morning, "10.00", None));
    assert!(
        builder.building(&id(KEY)).is_none(),
        "the ordinary hours do not apply"
    );
    let afternoon = IstDateTime::new(day, time!(14:30));
    builder.push(&quote(KEY, Exchange::Nfo, afternoon, "10.00", None));
    assert!(builder.building(&id(KEY)).is_some());
}

#[test]
fn a_quote_without_a_price_only_moves_volume() {
    let mut builder = CandleBuilder::default();
    builder.push(&fo(time!(10:30:10), "100.00", 1_000));
    let mut silent = fo(time!(10:30:20), "100.00", 1_040);
    silent.last_price = None;
    assert_eq!(builder.push(&silent), None);
    let candle = builder.building(&id(KEY)).expect("building");
    assert_eq!((candle.close, candle.volume), (d("100.00"), 40));
}
