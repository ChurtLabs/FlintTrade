//! Order flow from decoded quotes.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::flow::{BOOKS, Flow, FlowBook, Hurried, MOST, TRADES, Traded};
use flinttrade_feed::model::{DepthLevel, Detail, InstrumentId, Quote};
use time::macros::{date, time};
use time::{Date, Duration, Time};

const DAY: Date = date!(2026 - 12 - 18);
const KEY: &str = "NFO:35000";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn id(text: &str) -> InstrumentId {
    text.parse().expect("instrument")
}

fn at(time: Time) -> IstDateTime {
    IstDateTime::new(DAY, time)
}

fn quote(when: Time, price: &str, volume: u64, best: (&str, &str)) -> Quote {
    Quote {
        instrument: id(KEY),
        detail: Some(Detail::Depth),
        last_price: Some(d(price)),
        last_quantity: Some(1),
        last_traded_at: Some(at(when)),
        previous_close: None,
        volume: Some(volume),
        open_interest: None,
        greeks: None,
        depth: vec![DepthLevel {
            bid_price: Some(d(best.0)),
            bid_quantity: 100,
            ask_price: Some(d(best.1)),
            ask_quantity: 200,
        }],
    }
}

/// A book that streams from 10:30 with 1,000 traded, then takes `updates`.
fn book(updates: &[(Time, &str, u64)]) -> FlowBook {
    let mut book = FlowBook::default();
    let first = quote(time!(10:29:58), "100", 1_000, ("99.9", "100.1"));
    book.push(&first, true, at(time!(10:30)));
    for (when, price, volume) in updates {
        book.push(
            &quote(*when, price, *volume, ("99.9", "100.1")),
            false,
            at(*when),
        );
    }
    book
}

fn flow(book: &FlowBook) -> &Flow {
    book.of(&id(KEY), DAY).expect("flow")
}

const fn traded(bought: u64, sold: u64, unsure: u64) -> Traded {
    Traded {
        bought,
        sold,
        unsure,
    }
}

#[test]
fn the_side_is_told_by_the_offers_that_stood_then_by_the_price_before() {
    let book = book(&[
        // The first price between the two offers, unchanged: nobody knows.
        (time!(10:30:01), "100", 1_010),
        // At the offer, and at the bid.
        (time!(10:30:02), "100.1", 1_030),
        (time!(10:30:03), "99.9", 1_060),
        // Between them: up, then unchanged, then down.
        (time!(10:30:04), "100", 1_100),
        (time!(10:30:05), "100", 1_150),
        (time!(10:30:06), "99.95", 1_210),
        // Only the offers moved: nothing traded.
        (time!(10:30:07), "99.95", 1_210),
    ]);
    let told: Vec<_> = flow(&book).trades().map(|t| (t.units, t.hurried)).collect();
    let (buyer, seller) = (Some(Hurried::Buyer), Some(Hurried::Seller));
    assert_eq!(
        told,
        [
            (60, seller),
            (50, buyer),
            (40, buyer),
            (30, seller),
            (20, buyer),
            (10, None)
        ],
        "newest first"
    );
    let all = flow(&book).footprint(1, 9, 9).stretches[0].traded;
    assert_eq!(all, traded(110, 90, 10));
    assert_eq!((all.total(), all.difference()), (210, 20));
}

#[test]
fn what_traded_while_nothing_streamed_belongs_to_no_price() {
    let mut book = book(&[(time!(10:30:01), "100.1", 1_010)]);
    let back = quote(time!(10:39:59), "103", 5_010, ("99.9", "100.1"));
    book.push(&back, true, at(time!(10:40)));
    book.push(
        &quote(time!(10:40:01), "100.1", 5_015, ("99.9", "100.1")),
        false,
        at(time!(10:40:01)),
    );
    let flow = flow(&book);
    assert_eq!(flow.missed(), 4_000);
    assert_eq!(flow.since(), at(time!(10:30)));
    assert_eq!(flow.seen(), at(time!(10:40:01)));
    let units: Vec<_> = flow.trades().map(|t| t.units).collect();
    assert_eq!(units, [5, 10]);
}

#[test]
fn a_smaller_total_is_a_correction_and_trades_nothing() {
    let book = book(&[
        (time!(10:30:01), "100.1", 900),
        (time!(10:30:02), "100.1", 905),
    ]);
    let units: Vec<_> = flow(&book).trades().map(|t| t.units).collect();
    assert_eq!(units, [5]);
}

#[test]
fn a_new_day_starts_over_and_other_quotes_are_passed_over() {
    let mut book = book(&[(time!(10:30:01), "100.1", 1_010)]);
    let next = DAY.next_day().expect("day");
    let mut early = quote(time!(15:29:59), "100.1", 1_010, ("99.9", "100.1"));
    book.push(&early, true, IstDateTime::new(next, time!(9:00)));
    assert!(book.of(&id(KEY), DAY).is_none());
    let fresh = book.of(&id(KEY), next).expect("flow");
    assert_eq!(fresh.trades().count(), 0);
    assert_eq!(fresh.missed(), 0);

    early.instrument = id("NFO:1");
    early.depth.clear();
    book.push(&early, false, at(time!(10:31)));
    assert!(book.of(&id("NFO:1"), DAY).is_none(), "no five levels");
}

#[test]
fn stretches_add_up_and_the_newest_are_told_by_price() {
    let book = book(&[
        (time!(10:31), "100.1", 1_010),
        (time!(10:34:59), "99.9", 1_040),
        (time!(10:35), "100.1", 1_045),
        (time!(10:41), "100.3", 1_145),
        (time!(10:42), "99.9", 1_146),
    ]);
    let shown = flow(&book).footprint(5, 2, 24);
    assert_eq!(shown.step, d("0.2"));
    assert_eq!(shown.prices, [d("100.2"), d("100"), d("99.8")]);
    let told: Vec<_> = shown
        .stretches
        .iter()
        .map(|s| (s.from, s.traded.difference(), s.running, s.at_prices.len()))
        .collect();
    assert_eq!(
        told,
        [
            (time!(10:30), -20, -20, 0),
            (time!(10:35), 5, -15, 3),
            (time!(10:40), 99, 84, 3)
        ]
    );
    assert_eq!(
        shown.stretches[2].at_prices,
        [traded(100, 0, 0), traded(0, 0, 0), traded(0, 1, 0)]
    );
}

#[test]
fn far_apart_prices_are_put_on_as_many_rows_as_asked() {
    let updates: Vec<_> = (0..200_u64)
        .map(|n| {
            let price = d("100") + Decimal::from(n) * d("0.05");
            (
                time!(10:30) + Duration::seconds(3) * n as i32,
                price.to_string(),
                1_000 + n + 1,
            )
        })
        .collect();
    let updates: Vec<_> = updates
        .iter()
        .map(|(when, price, volume)| (*when, price.as_str(), *volume))
        .collect();
    let book = book(&updates);
    let shown = flow(&book).footprint(15, 4, 24);
    assert_eq!(shown.step, d("0.5"));
    assert_eq!(shown.prices.len(), 20);
    let units: u64 = shown.stretches[0].at_prices.iter().map(|t| t.total()).sum();
    assert_eq!(units, 200, "none is lost");
}

#[test]
fn nothing_traded_yet_is_no_prices() {
    let shown = flow(&book(&[])).footprint(5, 4, 24);
    assert!(shown.prices.is_empty() && shown.stretches.is_empty());
}

#[test]
fn the_five_levels_are_kept_every_five_seconds() {
    let book = book(&[
        (time!(10:30:04), "100", 1_000),
        (time!(10:30:05), "100", 1_000),
        (time!(10:30:21), "100", 1_000),
    ]);
    let kept: Vec<_> = flow(&book).pictures().map(|p| p.at.time()).collect();
    assert_eq!(kept, [time!(10:30), time!(10:30:05), time!(10:30:20)]);
}

#[test]
fn the_five_levels_are_told_by_price_and_time() {
    let mut book = book(&[(time!(10:30:12), "100", 1_000)]);
    let mut moved = quote(time!(10:30:18), "100", 1_000, ("100.2", "100.3"));
    moved.depth.push(DepthLevel {
        bid_price: Some(d("100.1")),
        bid_quantity: 700,
        ask_price: None,
        ask_quantity: 0,
    });
    book.push(&moved, false, at(time!(10:30:18)));
    let shown = flow(&book).standing(10, 9, 24);
    assert_eq!(shown.step, d("0.1"));
    assert_eq!(
        shown.prices,
        [d("100.3"), d("100.2"), d("100.1"), d("100"), d("99.9")]
    );
    let from: Vec<_> = shown.moments.iter().map(|m| m.from).collect();
    assert_eq!(from, [time!(10:30), time!(10:30:10)]);
    assert_eq!(shown.moments[0].bids, [0, 0, 0, 0, 100]);
    assert_eq!(shown.moments[0].offers, [0, 0, 200, 0, 0]);
    assert_eq!(
        shown.moments[1].bids,
        [0, 100, 700, 0, 0],
        "as it last stood"
    );
    assert_eq!(flow(&book).standing(10, 1, 24).moments.len(), 1);
}

#[test]
fn what_is_kept_has_a_limit() {
    let mut book = book(&[]);
    for n in 0..2_000_u32 {
        let when = time!(10:31) + Duration::seconds(5 * i64::from(n));
        let update = quote(when, "100", 1_001 + u64::from(n), ("99.9", "100.1"));
        book.push(&update, false, at(when));
    }
    assert_eq!(flow(&book).trades().count(), TRADES);
    assert_eq!(flow(&book).pictures().count(), BOOKS);

    for n in 0..MOST {
        let mut other = quote(time!(14:00), "100", 1, ("99.9", "100.1"));
        other.instrument = id(&format!("NSE_INDEX:{n}"));
        book.push(&other, true, at(time!(14:00)));
    }
    assert!(book.of(&id(KEY), DAY).is_none(), "the quiet one made room");
    assert!(book.of(&id("NSE_INDEX:0"), DAY).is_some());
}

#[test]
fn an_options_chain_does_not_push_out_what_is_counted() {
    let mut book = FlowBook::default();
    let day = at(time!(10:00)).date();
    book.push(
        &quote(time!(10:00), "100", 500, ("99", "101")),
        false,
        at(time!(10:00)),
    );
    for token in 1_000..1_100 {
        let mut option = quote(time!(10:00:01), "5", 10, ("4", "6"));
        option.instrument = id(&format!("NFO:{token}"));
        option.detail = Some(Detail::Greeks);
        book.push(&option, false, at(time!(10:00:01)));
        assert!(book.of(&option.instrument, day).is_none());
    }
    assert!(book.of(&id(KEY), day).is_some());
}
