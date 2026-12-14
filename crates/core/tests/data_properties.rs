//! Property tests for `flinttrade_core::data`.

use flinttrade_core::Decimal;
use flinttrade_core::data::bar::{Bar, BarFault, check_bar};
use flinttrade_core::data::fresh::{AgeFault, MAX_CLOCK_SKEW, check_age, check_bar_ready};
use flinttrade_core::data::time::{
    BarInterval, EARLIEST_UNIX_SECONDS, LATEST_UNIX_SECONDS, bar_end, bar_open, from_unix_micros,
    instant_from_epoch, parse_instant, unix_micros,
};
use flinttrade_core::instrument::PriceSign;
use flinttrade_core::ist::IstDateTime;
use proptest::prelude::*;
use time::{Duration, Time};

/// Trades as (price in paise, quantity).
fn trades() -> impl Strategy<Value = Vec<(i64, i64)>> {
    prop::collection::vec((1_i64..=100_000_000_000, 0_i64..=10_000_000), 1..200)
}

fn moment() -> impl Strategy<Value = IstDateTime> {
    (EARLIEST_UNIX_SECONDS * 1_000_000..LATEST_UNIX_SECONDS * 1_000_000)
        .prop_map(|micros| from_unix_micros(micros).expect("in range"))
}

fn interval() -> impl Strategy<Value = BarInterval> {
    prop_oneof![
        Just(60_u32),
        Just(180),
        Just(300),
        Just(420),
        Just(900),
        Just(1_800),
        Just(3_600),
        Just(14_400),
        Just(86_400),
        1_u32..=86_400,
    ]
    .prop_map(|seconds| BarInterval::from_seconds(seconds).expect("valid"))
}

fn session_open() -> impl Strategy<Value = Time> {
    (0_u8..24, 0_u8..60).prop_map(|(hour, minute)| Time::from_hms(hour, minute, 0).expect("valid"))
}

fn plus(moment: IstDateTime, micros: i64) -> IstDateTime {
    IstDateTime::from_offset(moment.as_offset() + Duration::microseconds(micros))
}

fn age_rank(result: Result<(), AgeFault>) -> u8 {
    match result {
        Err(AgeFault::Future) => 0,
        Err(AgeFault::Incomplete) => 1,
        Ok(()) => 2,
        Err(AgeFault::Stale) => 3,
        Err(AgeFault::NoExchangeTime) => u8::MAX,
    }
}

proptest! {
    #[test]
    fn a_bar_built_from_trades_passes(trades in trades(), oi in prop::option::of(0_i64..=1_000_000_000)) {
        let price = |paise: i64| Decimal::new(paise, 2);
        let (first, _) = trades[0];
        let (last, _) = trades[trades.len() - 1];
        let bar = Bar {
            open: price(first),
            high: price(trades.iter().map(|&(p, _)| p).max().unwrap()),
            low: price(trades.iter().map(|&(p, _)| p).min().unwrap()),
            close: price(last),
            volume: Some(trades.iter().map(|&(_, q)| Decimal::from(q)).sum()),
            oi: oi.map(Decimal::from),
        };
        prop_assert_eq!(check_bar(&bar, PriceSign::Positive), Ok(()));
        prop_assert_eq!(check_bar(&bar, PriceSign::Any), Ok(()));
    }

    #[test]
    fn a_commodity_future_bar_may_cross_zero(
        trades in prop::collection::vec((-10_000_000_i64..=10_000_000, 0_i64..=10_000), 1..100),
    ) {
        let price = |paise: i64| Decimal::new(paise, 2);
        let (first, _) = trades[0];
        let (last, _) = trades[trades.len() - 1];
        let low = trades.iter().map(|&(p, _)| p).min().unwrap();
        let bar = Bar {
            open: price(first),
            high: price(trades.iter().map(|&(p, _)| p).max().unwrap()),
            low: price(low),
            close: price(last),
            volume: Some(trades.iter().map(|&(_, q)| Decimal::from(q)).sum()),
            oi: None,
        };
        prop_assert_eq!(check_bar(&bar, PriceSign::Any), Ok(()));
        let positive = if low > 0 { Ok(()) } else { Err(BarFault::PriceNotPositive) };
        prop_assert_eq!(check_bar(&bar, PriceSign::Positive), positive);
    }

    #[test]
    fn a_moment_falls_inside_its_bar(at in moment(), interval in interval(), session_open in session_open()) {
        let open = bar_open(at, interval, session_open);
        let end = bar_end(open, interval, session_open, None);
        prop_assert!(open <= at && at < end, "{:?} not in [{:?}, {:?})", at, open, end);
        // No bar crosses IST midnight.
        prop_assert_eq!(open.date(), at.date());
        prop_assert!(end.date() == at.date() || end.time() == Time::MIDNIGHT);
        // The open is its own bar's open, and the next bar opens at the end:
        // bars tile the day with no gap and no overlap.
        prop_assert_eq!(bar_open(open, interval, session_open), open);
        prop_assert_eq!(bar_open(end, interval, session_open), end);
    }

    #[test]
    fn a_bar_cut_short_by_the_close_ends_there(at in moment(), interval in interval(), cut in 1_i64..86_400_000_000) {
        let open = bar_open(at, interval, Time::MIDNIGHT);
        let close = plus(open, cut);
        let end = bar_end(open, interval, Time::MIDNIGHT, Some(close));
        prop_assert_eq!(end, close.min(bar_end(open, interval, Time::MIDNIGHT, None)));
    }

    #[test]
    fn staleness_is_monotone_in_age(
        event in moment(),
        max_age_ms in 0_i64..86_400_000,
        first in -86_400_000_000_i64..86_400_000_000,
        step in 0_i64..86_400_000_000,
    ) {
        let max_age = Duration::milliseconds(max_age_ms);
        let younger = check_age(event, plus(event, first), max_age);
        let older = check_age(event, plus(event, first + step), max_age);
        prop_assert!(age_rank(younger) <= age_rank(older), "{:?} then {:?}", younger, older);
        // The rule's two edges.
        prop_assert_eq!(check_age(event, plus(event, max_age_ms * 1_000), max_age), Ok(()));
        prop_assert_eq!(check_age(event, plus(event, max_age_ms * 1_000 + 1), max_age), Err(AgeFault::Stale));
        let skew = MAX_CLOCK_SKEW.whole_microseconds() as i64;
        prop_assert_eq!(check_age(event, plus(event, -skew), max_age), Ok(()));
        prop_assert_eq!(check_age(event, plus(event, -skew - 1), max_age), Err(AgeFault::Future));
    }

    #[test]
    fn bar_readiness_only_moves_forward(
        at in moment(),
        interval in interval(),
        first in -86_400_000_000_i64..400_000_000_000,
        step in 0_i64..400_000_000_000,
    ) {
        let open = bar_open(at, interval, Time::MIDNIGHT);
        let end = bar_end(open, interval, Time::MIDNIGHT, None);
        let earlier = check_bar_ready(open, end, interval, plus(open, first));
        let later = check_bar_ready(open, end, interval, plus(open, first + step));
        prop_assert!(age_rank(earlier) <= age_rank(later), "{:?} then {:?}", earlier, later);
        prop_assert_eq!(check_bar_ready(open, end, interval, end), Ok(()));
    }

    #[test]
    fn written_instants_read_back(at in moment()) {
        let micros = unix_micros(at);
        let wall = at.as_offset();
        let naive = format!(
            "{} {:02}:{:02}:{:02}.{:06}",
            wall.date(), wall.hour(), wall.minute(), wall.second(), wall.microsecond()
        );
        prop_assert_eq!(parse_instant(&naive).map(unix_micros), Ok(micros));
        let utc = wall.to_offset(time::UtcOffset::UTC);
        let zoned = format!(
            "{}T{:02}:{:02}:{:02}.{:06}Z",
            utc.date(), utc.hour(), utc.minute(), utc.second(), utc.microsecond()
        );
        prop_assert_eq!(parse_instant(&zoned).map(unix_micros), Ok(micros));
        // Whole seconds read the same in every epoch unit.
        let seconds = micros.div_euclid(1_000_000);
        let expected = Ok(seconds * 1_000_000);
        for scale in [1_i64, 1_000, 1_000_000, 1_000_000_000] {
            let epoch = Decimal::from(seconds) * Decimal::from(scale);
            prop_assert_eq!(instant_from_epoch(epoch).map(unix_micros), expected);
        }
    }
}
