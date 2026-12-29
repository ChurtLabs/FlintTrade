//! The live scanner's ranked lists.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::scan::list::{Filter, LeftOut, Ranking, Snapshot, ranked};
use proptest::prelude::*;
use time::Duration;
use time::macros::{date, time};

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 29), time!(10:00))
}

fn ago(seconds: i64) -> IstDateTime {
    IstDateTime::from_offset(now().as_offset() - Duration::seconds(seconds))
}

/// A share last at `last` on a base price of 100.
fn share(token: &str, last: &str) -> Snapshot {
    Snapshot {
        id: InstrumentId::new(Exchange::Nse, token).expect("id"),
        at: ago(1),
        last: d(last),
        base: Some(d("100")),
        open: Some(d("100")),
        high: Some(d("110")),
        low: Some(d("90")),
        volume: Some(1_000),
        usual_volume: Some(d("500")),
        year_high: Some(d("120")),
        year_low: Some(d("80")),
    }
}

fn tokens(snapshots: &[Snapshot], ranking: Ranking, filter: &Filter) -> Vec<(String, Decimal)> {
    ranked(snapshots, ranking, filter, now(), 10)
        .rows
        .iter()
        .map(|row| (row.id.token().to_owned(), row.figure))
        .collect()
}

fn list(pairs: &[(&str, &str)]) -> Vec<(String, Decimal)> {
    pairs.iter().map(|(t, f)| ((*t).to_owned(), d(f))).collect()
}

#[test]
fn gainers_and_losers_measure_from_the_base_price() {
    let all = [
        share("1", "102"),
        share("2", "97"),
        share("3", "105"),
        share("4", "100"),
    ];
    let filter = Filter::default();
    assert_eq!(
        tokens(&all, Ranking::Gainers, &filter),
        list(&[("3", "5"), ("1", "2")])
    );
    assert_eq!(tokens(&all, Ranking::Losers, &filter), list(&[("2", "-3")]));
}

#[test]
fn gaps_use_the_open_and_not_the_last_price() {
    let mut up = share("1", "95");
    up.open = Some(d("104"));
    let mut down = share("2", "105");
    down.open = Some(d("98"));
    let all = [up, down];
    let filter = Filter::default();
    assert_eq!(tokens(&all, Ranking::GapUp, &filter), list(&[("1", "4")]));
    assert_eq!(
        tokens(&all, Ranking::GapDown, &filter),
        list(&[("2", "-2")])
    );
}

#[test]
fn unusual_volume_compares_with_the_same_time_of_day() {
    let mut busy = share("1", "100");
    busy.usual_volume = Some(d("250"));
    let mut large = share("2", "100");
    large.volume = Some(9_000);
    large.usual_volume = Some(d("9000"));
    let all = [large, busy];
    let filter = Filter::default();
    assert_eq!(
        tokens(&all, Ranking::UnusualVolume, &filter),
        list(&[("1", "4"), ("2", "1")])
    );
    assert_eq!(
        tokens(&all, Ranking::Turnover, &filter),
        list(&[("2", "900000"), ("1", "100000")])
    );
}

#[test]
fn nearness_to_a_high_or_low_lists_the_closest_first() {
    let mut fresh = share("3", "121");
    fresh.high = Some(d("121"));
    let all = [share("1", "108"), share("2", "91"), fresh];
    let filter = Filter::default();
    let order = |ranking| -> Vec<String> {
        tokens(&all, ranking, &filter)
            .into_iter()
            .map(|(token, _)| token)
            .collect()
    };
    assert_eq!(order(Ranking::NearDayHigh), ["3", "1", "2"]);
    assert_eq!(order(Ranking::NearDayLow), ["2", "1", "3"]);
    // At or past the year's high is the nearest there is.
    assert_eq!(order(Ranking::NearYearHigh), ["3", "1", "2"]);
    assert_eq!(
        tokens(&all, Ranking::NearYearHigh, &filter)[0].1,
        Decimal::ZERO
    );
    assert_eq!(order(Ranking::NearYearLow), ["2", "1", "3"]);
}

#[test]
fn a_stale_price_is_left_out_and_counted() {
    let mut old = share("1", "150");
    old.at = ago(61);
    let mut ahead = share("2", "150");
    ahead.at = ago(-61);
    let mut unknown = share("3", "150");
    unknown.base = None;
    let mut zero = share("5", "150");
    zero.base = Some(Decimal::ZERO);
    let found = ranked(
        &[old, ahead, unknown, zero, share("4", "101")],
        Ranking::Gainers,
        &Filter::default(),
        now(),
        10,
    );
    assert_eq!(found.rows.len(), 1);
    assert_eq!(
        found.left_out,
        LeftOut {
            stale: 2,
            unknown: 2,
            filtered: 0
        }
    );
}

#[test]
fn a_filter_keeps_out_cheap_and_thin_shares() {
    let filter = Filter {
        lowest_price: Some(d("50")),
        highest_price: Some(d("500")),
        least_turnover: Some(d("50000")),
        ..Filter::default()
    };
    let mut thin = share("1", "110");
    thin.volume = Some(10);
    let mut silent = share("2", "110");
    silent.volume = None;
    let all = [
        thin,
        silent,
        share("3", "40"),
        share("4", "600"),
        share("5", "101"),
    ];
    let found = ranked(&all, Ranking::Gainers, &filter, now(), 10);
    assert_eq!(found.rows.len(), 1);
    // A share whose turnover is unknown cannot be said to pass.
    assert_eq!(
        found.left_out,
        LeftOut {
            stale: 0,
            unknown: 1,
            filtered: 3
        }
    );
}

#[test]
fn the_codes_read_back() {
    for &ranking in Ranking::ALL {
        assert_eq!(Ranking::from_code(ranking.code()), Some(ranking));
    }
    assert_eq!(Ranking::from_code("Gainers"), None);
}

proptest! {
    /// The order never depends on the order prices arrived in, and a short
    /// list is the start of a long one.
    #[test]
    fn the_list_is_stable(
        lasts in prop::collection::vec(90i64..110, 1..40),
        turn in 0usize..40,
        limit in 0usize..45,
        which in 0..Ranking::ALL.len(),
    ) {
        let ranking = Ranking::ALL[which];
        let mut all: Vec<Snapshot> = lasts
            .iter()
            .enumerate()
            .map(|(at, last)| share(&format!("{at}"), &last.to_string()))
            .collect();
        let filter = Filter::default();
        let long = ranked(&all, ranking, &filter, now(), usize::MAX);
        all.rotate_left(turn % lasts.len());
        let short = ranked(&all, ranking, &filter, now(), limit);
        prop_assert_eq!(&short.rows[..], &long.rows[..limit.min(long.rows.len())]);
        prop_assert_eq!(short.left_out, long.left_out);
    }
}
