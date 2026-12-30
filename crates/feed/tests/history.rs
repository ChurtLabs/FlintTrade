//! Upstox's past candles: the asks, and the answers read.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::history::{FIRST_DAILY, Length, asks, path, read, today_path};
use flinttrade_feed::model::InstrumentId;
use time::macros::{date, time};

const DAYS: (time::Date, time::Date) = (date!(2026 - 12 - 24), date!(2026 - 12 - 24));

fn share() -> InstrumentId {
    "NSE:INE848E01016".parse().unwrap()
}

#[test]
fn asks_for_no_more_than_a_month_of_minutes_at_once() {
    let (from, to) = (date!(2026 - 11 - 01), date!(2026 - 12 - 24));
    assert_eq!(
        asks(Length::Minute, from, to),
        [(from, date!(2026 - 11 - 28)), (date!(2026 - 11 - 29), to)]
    );
    let old = date!(1990 - 01 - 01);
    let decades = asks(Length::Day, old, to);
    assert_eq!((decades[0].0, decades.len()), (FIRST_DAILY, 3));
    assert!(asks(Length::Minute, old, date!(2021 - 12 - 31)).is_empty());
    assert!(asks(Length::Day, to, from).is_empty());
}

#[test]
fn names_the_instrument_as_upstox_does() {
    let of = |id: &str, length| path(&id.parse().unwrap(), length, DAYS).unwrap();
    assert_eq!(
        of("NSE_INDEX:Nifty 50", Length::Minute),
        "/v3/historical-candle/NSE_INDEX%7CNifty%2050/minutes/1/2026-12-24/2026-12-24"
    );
    assert_eq!(
        of("NSE:INE848E01016", Length::Day),
        "/v3/historical-candle/NSE_EQ%7CINE848E01016/days/1/2026-12-24/2026-12-24"
    );
    assert_eq!(
        today_path(&"NFO:35000".parse().unwrap(), Length::Minute).unwrap(),
        "/v3/historical-candle/intraday/NSE_FO%7C35000/minutes/1"
    );
}

#[test]
fn reads_candles_exactly_and_oldest_first() {
    let answer = br#"{"status":"success","data":{"candles":[
        ["2026-12-24T09:16:00+05:30",53.1,53.95,51.6,52.0525,235519861,0],
        ["2026-12-24T09:15:00+05:30",7.43,7.5,7.4,7.45,10,5],
        ["2026-12-24T09:15:00+05:30",7.43,7.5,7.4,7.45,10,5],
        ["2026-12-23T09:15:00+05:30",7.43,7.5,7.4,7.45,10,5],
        ["2026-12-24T09:17:00+05:30",7.43,7.0,7.4,7.45,10,5],
        ["2026-12-24T09:18:00+05:30",7.43]]}}"#;
    let page = read(answer, &share(), Length::Minute, DAYS).unwrap();
    assert_eq!(page.candles.len(), 2);
    let first = page.candles[0];
    assert_eq!(first.open_at, IstDateTime::new(DAYS.0, time!(9:15)));
    assert_eq!(first.end_at, IstDateTime::new(DAYS.0, time!(9:16)));
    assert_eq!(page.candles[1].bar.close.to_string(), "52.0525");
    assert_eq!(page.unread, 3);
}

#[test]
fn a_day_is_known_the_next_morning() {
    let answer = br#"{"status":"success","data":{"candles":[
        ["2026-12-24T00:00:00+05:30",53.1,53.95,51.6,52.05,235519861,0]]}}"#;
    let page = read(answer, &share(), Length::Day, DAYS).unwrap();
    assert_eq!(
        page.candles[0].end_at,
        IstDateTime::new(date!(2026 - 12 - 25), time!(0:00))
    );
}

#[test]
fn an_answer_that_is_not_one_is_refused() {
    for bad in [
        &b"<html>"[..],
        br#"{"status":"error","errors":[]}"#,
        br#"{"status":"error","data":{"candles":[]}}"#,
        br#"{"status":"success","data":{}}"#,
    ] {
        assert!(read(bad, &share(), Length::Day, DAYS).is_none());
    }
    let none = read(
        br#"{"status":"success","data":{"candles":[]}}"#,
        &share(),
        Length::Day,
        DAYS,
    );
    assert!(none.unwrap().candles.is_empty());
}

#[test]
fn an_index_has_no_volume_and_a_quiet_minute_a_volume_of_zero() {
    let answer = br#"{"status":"success","data":{"candles":[
        ["2026-12-24T09:15:00+05:30",25350.1,25353.95,25349.6,25352,0,0]]}}"#;
    let volume = |id: &str| {
        let page = read(answer, &id.parse().unwrap(), Length::Minute, DAYS).unwrap();
        page.candles[0].bar.volume.map(|volume| volume.to_string())
    };
    assert_eq!(volume("NSE_INDEX:Nifty 50"), None);
    assert_eq!(volume("NSE:INE848E01016").as_deref(), Some("0"));
}
