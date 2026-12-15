//! Property tests for `flinttrade_core::history`.

use flinttrade_core::data::time::{BarInterval, from_unix_micros};
use flinttrade_core::history::aggregate::{Num, PlainBar, aggregate, py_sum};
use flinttrade_core::history::chunks::{combine, date_chunks};
use flinttrade_core::history::expiry::{dated_expiries, monthly_expiries, weekly_expiries};
use flinttrade_core::ist::IstDateTime;
use proptest::prelude::*;
use time::{Date, Duration, Month, Time};

fn day() -> impl Strategy<Value = Date> {
    (0_i64..36_500).prop_map(|offset| {
        Date::from_calendar_date(2000, Month::January, 1).expect("date") + Duration::days(offset)
    })
}

fn interval(minutes: u32) -> BarInterval {
    BarInterval::from_seconds(minutes * 60).expect("interval")
}

fn session_open() -> Time {
    Time::from_hms(9, 16, 0).expect("time")
}

/// Minute bars on one IST day, from 09:16, some minutes missing; ints for
/// volume so sums are exact.
fn minute_bars() -> impl Strategy<Value = Vec<PlainBar>> {
    prop::collection::vec(
        (
            any::<bool>(),
            1_i64..10_000,
            0_i64..500,
            0_i64..500,
            0_i64..1_000,
            0_i64..5,
        ),
        1..400,
    )
    .prop_map(|rows| {
        let start = IstDateTime::new(
            Date::from_calendar_date(2026, Month::March, 16).expect("date"),
            session_open(),
        );
        rows.into_iter()
            .enumerate()
            .filter(|(_, row)| row.0)
            .map(|(minute, (_, base, up, down, volume, oi))| {
                let at = IstDateTime::from_offset(
                    start.as_offset() + Duration::minutes(i64::try_from(minute).expect("minute")),
                );
                #[allow(clippy::cast_precision_loss)]
                let price = |paise: i64| Num::Float(paise as f64 / 100.0);
                PlainBar {
                    at,
                    open: price(base),
                    high: price(base + up),
                    low: price(base - down),
                    close: price(base + up / 2),
                    volume: Num::Int(i128::from(volume)),
                    oi: Num::Int(i128::from(oi)),
                }
            })
            .collect()
    })
}

proptest! {
    #[test]
    fn chunks_cover_the_range_once(start in day(), length in 0_i64..2_000, days in 1_i64..400) {
        let end = start + Duration::days(length);
        let chunks = date_chunks(start, end, days).expect("chunks");
        prop_assert_eq!(chunks.first().map(|c| c.0), Some(start));
        prop_assert_eq!(chunks.last().map(|c| c.1), Some(end));
        for (from, to) in &chunks {
            prop_assert!(from <= to);
            prop_assert!((*to - *from).whole_days() < days);
        }
        for pair in chunks.windows(2) {
            prop_assert_eq!(pair[0].1 + Duration::days(1), pair[1].0);
        }
    }

    #[test]
    fn backwards_ranges_have_no_chunks(start in day(), back in 1_i64..400, days in 1_i64..400) {
        let chunks = date_chunks(start, start - Duration::days(back), days).expect("chunks");
        prop_assert!(chunks.is_empty());
    }

    #[test]
    fn combine_is_idempotent(stamps in prop::collection::vec("[a-c0-2]{0,3}", 0..40)) {
        let kept: Vec<&String> = combine(&stamps).into_iter().map(|i| &stamps[i]).collect();
        // Unique, ordered, and each the first of its text.
        for pair in kept.windows(2) {
            prop_assert!(pair[0] < pair[1]);
        }
        for index in combine(&stamps) {
            prop_assert_eq!(stamps.iter().position(|s| *s == stamps[index]), Some(index));
        }
        let again: Vec<&String> = combine(&kept).into_iter().map(|i| kept[i]).collect();
        prop_assert_eq!(again, kept);
        // Combining twice the same results changes nothing either.
        let doubled: Vec<String> = stamps.iter().chain(stamps.iter()).cloned().collect();
        let twice: Vec<&String> = combine(&doubled).into_iter().map(|i| &doubled[i]).collect();
        prop_assert_eq!(twice, combine(&stamps).into_iter().map(|i| &stamps[i]).collect::<Vec<_>>());
    }

    #[test]
    fn aggregation_splits_at_bar_boundaries(bars in minute_bars(), cut in 0_usize..400) {
        // Split where a five-minute bar starts: each part aggregates alone.
        let five = interval(5);
        let cut = bars
            .iter()
            .position(|bar| {
                let minutes = (bar.at.as_offset() - bars[0].at.as_offset()).whole_minutes();
                usize::try_from(minutes).unwrap_or(0) >= cut && bar.at.time().minute() % 5 == 1
            })
            .unwrap_or(bars.len());
        let whole = aggregate(&bars, five, session_open()).expect("aggregate");
        let mut parts = aggregate(&bars[..cut], five, session_open()).expect("aggregate");
        parts.extend(aggregate(&bars[cut..], five, session_open()).expect("aggregate"));
        prop_assert_eq!(whole, parts);
    }

    #[test]
    fn aggregation_composes(bars in minute_bars()) {
        // Minutes to five minutes to fifteen equals minutes to fifteen: the
        // grids share the session open.
        let fifteen = interval(15);
        let direct = aggregate(&bars, fifteen, session_open()).expect("aggregate");
        let fives = aggregate(&bars, interval(5), session_open()).expect("aggregate");
        let stepped = aggregate(&fives, fifteen, session_open()).expect("aggregate");
        prop_assert_eq!(direct, stepped);
    }

    #[test]
    fn int_sums_are_exact(values in prop::collection::vec(any::<i64>(), 0..30)) {
        let nums: Vec<Num> = values.iter().map(|v| Num::Int(i128::from(*v))).collect();
        let total: i128 = values.iter().map(|v| i128::from(*v)).sum();
        prop_assert_eq!(py_sum(&nums), Ok(Num::Int(total)));
    }

    #[test]
    fn monthly_and_weekly_are_dated_subsets(offsets in prop::collection::vec(0_i64..400, 0..30)) {
        let base = Date::from_calendar_date(2026, Month::January, 1).expect("date");
        let listed: Vec<String> = offsets
            .iter()
            .map(|offset| {
                let day = base + Duration::days(*offset);
                format!("{:02}{:02}{:02}", day.year() % 100, u8::from(day.month()), day.day())
            })
            .collect();
        let dated = dated_expiries(&listed);
        prop_assert_eq!(dated.len(), listed.len());
        let monthly = monthly_expiries(&listed);
        let mut months: Vec<(i32, Month)> = dated.iter().map(|(_, d)| (d.year(), d.month())).collect();
        months.dedup();
        prop_assert_eq!(monthly.len(), months.len());
        let weekly = weekly_expiries(&listed);
        prop_assert!(weekly.len() <= dated.len());
        prop_assert_eq!(weekly.first(), dated.first().map(|(i, _)| i));
    }
}

#[test]
fn a_day_of_minutes_aggregates_to_one_daily_bar() {
    let start = from_unix_micros(1_773_632_760_000_000).expect("instant");
    let bars: Vec<PlainBar> = (0..375)
        .map(|minute| PlainBar {
            at: IstDateTime::from_offset(start.as_offset() + Duration::minutes(minute)),
            open: Num::Int(minute.into()),
            high: Num::Int((minute + 1).into()),
            low: Num::Int(minute.into()),
            close: Num::Int(minute.into()),
            volume: Num::Int(1),
            oi: Num::Int(0),
        })
        .collect();
    let daily = aggregate(
        &bars,
        BarInterval::from_seconds(86_400).expect("day"),
        session_open(),
    )
    .expect("aggregate");
    assert_eq!(daily.len(), 1);
    assert_eq!(daily[0].volume, Num::Int(375));
    assert_eq!(daily[0].high, Num::Int(375));
    assert_eq!(daily[0].low, Num::Int(0));
}
