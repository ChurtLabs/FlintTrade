//! Price history: what was known, and when.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_core::Decimal;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::candles::{Candles, Downloaded, Saved, Series};
use tempfile::TempDir;
use time::macros::{date, time};
use time::{Date, Duration, Time};

const DAY: Date = date!(2026 - 12 - 24);

fn nifty(interval: BarInterval) -> Series<'static> {
    Series {
        contract: "NSE_INDEX:Nifty 50",
        interval,
        source: "upstox",
    }
}

fn minute() -> BarInterval {
    BarInterval::from_code("1m").unwrap()
}

fn at(day: Date, clock: Time) -> IstDateTime {
    IstDateTime::new(day, clock)
}

fn candle(open_at: IstDateTime, close: &str) -> Downloaded {
    let close: Decimal = close.parse().unwrap();
    Downloaded {
        open_at,
        end_at: IstDateTime::from_offset(open_at.as_offset() + Duration::minutes(1)),
        bar: Bar {
            open: "7.4275".parse().unwrap(),
            high: "7.5".parse().unwrap(),
            low: "7.4".parse().unwrap(),
            close,
            volume: Some(Decimal::from(1_004_998_611_i64)),
            oi: None,
        },
    }
}

fn whole_day() -> (IstDateTime, IstDateTime) {
    (
        at(DAY, Time::MIDNIGHT),
        at(DAY.next_day().unwrap(), Time::MIDNIGHT),
    )
}

fn rig() -> (TempDir, Candles) {
    let folder = tempfile::tempdir().unwrap();
    let candles = Candles::open(folder.path()).unwrap();
    (folder, candles)
}

#[test]
fn a_candle_reads_back_exactly_and_only_once_it_was_over() {
    let (folder, mut store) = rig();
    let evening = at(DAY, time!(18:00));
    let sent = candle(at(DAY, time!(9:15)), "7.4325");
    let saved = store
        .save(nifty(minute()), (DAY, DAY), evening, &[sent, sent])
        .unwrap();
    assert_eq!(
        saved,
        Saved {
            added: 1,
            revised: 0
        }
    );
    drop(store);
    let store = Candles::open(folder.path()).unwrap();
    let read = |as_of| store.read(nifty(minute()), whole_day(), as_of).unwrap();
    let kept = read(evening);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].bar, sent.bar);
    assert_eq!(
        (kept[0].open_at, kept[0].end_at),
        (sent.open_at, sent.end_at)
    );
    assert_eq!(
        (kept[0].known_at, kept[0].fetched_at),
        (sent.end_at, evening)
    );
    assert_eq!(read(at(DAY, time!(9:16))).len(), 1);
    assert!(read(at(DAY, time!(9:15:59))).is_empty());
    // Another length or source is another series.
    let hour = nifty(BarInterval::from_code("1h").unwrap());
    assert!(store.read(hour, whole_day(), evening).unwrap().is_empty());
}

#[test]
fn a_corrected_candle_is_seen_as_it_stood_then() {
    let (_folder, mut store) = rig();
    let (first, second) = (
        at(DAY, time!(18:00)),
        at(date!(2027 - 01 - 05), time!(9:00)),
    );
    let open = at(DAY, time!(9:15));
    let mut save = |fetched, close: &str| {
        store
            .save(nifty(minute()), (DAY, DAY), fetched, &[candle(open, close)])
            .unwrap()
    };
    save(first, "7.43");
    assert_eq!(save(second, "7.43"), Saved::default());
    assert_eq!(
        save(second, "7.44"),
        Saved {
            added: 0,
            revised: 1
        }
    );
    // An older download arriving late changes nothing.
    assert_eq!(save(first, "7.41"), Saved::default());

    let close = |as_of| {
        store.read(nifty(minute()), whole_day(), as_of).unwrap()[0]
            .bar
            .close
    };
    assert_eq!(close(first).to_string(), "7.43");
    assert_eq!(
        close(at(date!(2027 - 01 - 05), time!(8:59))).to_string(),
        "7.43"
    );
    assert_eq!(close(second).to_string(), "7.44");
    let all = store
        .versions(nifty(minute()), whole_day(), second)
        .unwrap();
    let known: Vec<_> = all.iter().map(|kept| kept.known_at).collect();
    assert_eq!(known, [at(DAY, time!(9:16)), second]);
}

#[test]
fn a_day_asked_for_before_the_source_has_it_is_asked_for_again() {
    let (_folder, mut store) = rig();
    let next = DAY.next_day().unwrap();
    let mut left = |fetched| {
        let series = nifty(BarInterval::DAY);
        store.save(series, (DAY, DAY), fetched, &[]).unwrap();
        store.missing(series, (DAY, DAY)).unwrap()
    };
    assert_eq!(left(at(next, time!(0:05))), [(DAY, DAY)]);
    assert!(left(at(next, time!(8:00))).is_empty());
}

#[test]
fn a_running_candle_and_an_unfinished_day_are_asked_for_again() {
    let (_folder, mut store) = rig();
    let before = DAY.previous_day().unwrap();
    let now = at(DAY, time!(9:16:30));
    let sent = [
        candle(at(DAY, time!(9:15)), "7.43"),
        candle(at(DAY, time!(9:16)), "7.45"),
    ];
    let saved = store
        .save(nifty(minute()), (before, DAY), now, &sent)
        .unwrap();
    assert_eq!(saved.added, 1);
    let missing = |store: &Candles, from, to| store.missing(nifty(minute()), (from, to)).unwrap();
    // The day before gave none and is not asked for again.
    assert_eq!(missing(&store, before, DAY), [(DAY, DAY)]);
    let (early, late) = (date!(2026 - 12 - 20), date!(2026 - 12 - 26));
    assert_eq!(
        missing(&store, early, late),
        [(early, date!(2026 - 12 - 22)), (DAY, late)]
    );
    assert!(missing(&store, late, early).is_empty());
}

#[test]
fn a_day_whose_own_candle_changed_is_downloaded_again() {
    let (_folder, mut store) = rig();
    let next = DAY.next_day().unwrap();
    let whole = |day: Date, close: &str| Downloaded {
        end_at: at(day.next_day().unwrap(), Time::MIDNIGHT),
        ..candle(at(day, Time::MIDNIGHT), close)
    };
    let days = (DAY, next);
    let (first, later) = (date!(2026 - 12 - 28), date!(2026 - 12 - 29));
    let morning = |day| at(day, time!(9:00));
    let daily = nifty(BarInterval::DAY);
    assert_eq!(store.first_day(daily.contract, "upstox").unwrap(), None);
    let mut save = |series, day, candles: &[Downloaded]| {
        store.save(series, days, morning(day), candles).unwrap();
        store.missing(nifty(minute()), days).unwrap()
    };
    save(daily, first, &[whole(DAY, "7.45"), whole(next, "7.45")]);
    assert_eq!(save(nifty(minute()), first, &[]), []);
    // Only the day before the split is given on another scale.
    let halved = [whole(DAY, "7.41"), whole(next, "7.45")];
    assert_eq!(save(daily, later, &halved), [(DAY, DAY)]);
    assert_eq!(save(nifty(minute()), later, &[]), []);

    assert_eq!(
        store.first_day(daily.contract, "upstox").unwrap(),
        Some(DAY)
    );
    let since = |day| store.downloaded_from(daily, day).unwrap();
    assert_eq!(since(DAY), Some(morning(later)));
    assert_eq!(since(DAY.previous_day().unwrap()), None);
}
