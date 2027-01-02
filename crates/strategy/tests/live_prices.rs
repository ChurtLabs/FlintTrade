//! The plain filler on live prices, with its orders sent to a desk that may
//! refuse them.

use std::str::FromStr as _;
use std::sync::{Arc, Mutex};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::{FillTime, PricePath, Side};
use flinttrade_strategy::orders::{
    Ask, Candle, ExitLevel, ExitLevels, FillReason, Filler as _, OrderRequest, OrderState,
    OrderUpdate, Quantity,
};
use flinttrade_strategy::plain::{Desk, NotDone, PlainFiller, PlainRules, ToTrade};
use time::macros::{date, time};

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).expect("number")
}

fn at(second: u8) -> IstDateTime {
    IstDateTime::new(
        date!(2026 - 12 - 18),
        time!(10:00).replace_second(second).expect("second"),
    )
}

#[derive(Debug, Default)]
struct Book {
    sent: Vec<ToTrade>,
    /// What the next orders get instead of a fill.
    not_done: Vec<NotDone>,
    /// Added to every fill's price.
    slip: Decimal,
}

#[derive(Debug, Clone, Default)]
struct FakeDesk(Arc<Mutex<Book>>);

impl Desk for FakeDesk {
    fn trade(&mut self, trade: &ToTrade) -> Result<Decimal, NotDone> {
        let mut book = self.0.lock().expect("book");
        book.sent.push(trade.clone());
        if book.not_done.is_empty() {
            Ok(trade.price + book.slip)
        } else {
            Err(book.not_done.remove(0))
        }
    }
}

struct Rig {
    book: Arc<Mutex<Book>>,
    filler: PlainFiller<FakeDesk>,
    asked: u64,
}

impl Rig {
    fn new() -> Self {
        let desk = FakeDesk::default();
        let rules = PlainRules {
            fill: FillTime::NextOpen,
            path: PricePath::NearestFirst,
            tick: None,
            lot_size: Decimal::ONE,
            equity: Some(d("1000")),
            slippage: None,
            reversal: flinttrade_strategy::file::Reversal::WhenFilled,
        };
        Self {
            book: Arc::clone(&desk.0),
            filler: PlainFiller::through(rules, desk),
            asked: 0,
        }
    }

    fn ask(&mut self, ask: Ask) -> Vec<OrderUpdate> {
        self.asked += 1;
        let candle = Candle {
            open_time: at(0),
            close_time: at(1),
            open: d("100"),
            high: d("100"),
            low: d("100"),
            close: d("100"),
            volume: Decimal::ONE,
        };
        let request = OrderRequest {
            number: self.asked,
            instrument: InstrumentId::new(Exchange::Nse, "X").expect("id"),
            option: None,
            asked_at: at(1),
            ask,
        };
        self.filler.submit(&candle, &[request])
    }

    fn enter(&mut self, side: Side, units: &str, more: impl FnOnce(&mut Entry)) {
        let mut entry = Entry::default();
        more(&mut entry);
        let updates = self.ask(Ask::Enter {
            id: "a".to_owned(),
            side,
            quantity: Quantity::Units(d(units)),
            limit: entry.limit.map(d),
            trigger: entry.trigger.map(d),
            group: None,
            exits: ExitLevels {
                stop: entry.stop.map(|p| ExitLevel::Price(d(p))),
                target: entry.target.map(|p| ExitLevel::Price(d(p))),
                trail: None,
            },
            open_entries: 2,
        });
        assert!(
            !updates
                .iter()
                .any(|u| matches!(u.state, OrderState::Filled(_))),
            "nothing is sent before a price"
        );
    }

    fn tick(&mut self, price: &str) -> Vec<OrderUpdate> {
        self.filler.tick(d(price), at(2))
    }

    fn sent(&self) -> Vec<ToTrade> {
        std::mem::take(&mut self.book.lock().expect("book").sent)
    }

    fn next(&self, not_done: NotDone) {
        self.book.lock().expect("book").not_done.push(not_done);
    }

    fn units(&self) -> Decimal {
        self.filler
            .account()
            .position
            .map_or(Decimal::ZERO, |position| position.units)
    }
}

#[derive(Default)]
struct Entry {
    limit: Option<&'static str>,
    trigger: Option<&'static str>,
    stop: Option<&'static str>,
    target: Option<&'static str>,
}

fn later() -> NotDone {
    NotDone::Later("no_price".to_owned())
}

#[test]
fn a_market_entry_is_sent_at_the_next_price_and_kept_at_its_fill() {
    let mut rig = Rig::new();
    rig.book.lock().expect("book").slip = d("0.5");
    rig.enter(Side::Buy, "2", |_| {});
    let updates = rig.tick("101");
    let sent = rig.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].side, sent[0].units, sent[0].limit, sent[0].reason),
        (Side::Buy, d("2"), None, FillReason::Entry)
    );
    let OrderState::Filled(fill) = &updates[0].state else {
        panic!("{updates:?}");
    };
    assert_eq!(fill.price, d("101.5"), "the desk's own fill");
    let position = rig.filler.account().position.expect("open");
    assert_eq!(position.average_price, d("101.5"));
}

#[test]
fn a_stop_closes_at_market_when_its_price_comes() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "2", |e| {
        e.stop = Some("95");
        e.target = Some("110");
    });
    rig.tick("100");
    rig.sent();
    assert!(rig.tick("95.05").is_empty());
    assert!(rig.sent().is_empty());
    rig.tick("94");
    let sent = rig.sent();
    assert_eq!(
        (sent[0].side, sent[0].units, sent[0].limit, sent[0].reason),
        (Side::Sell, d("2"), None, FillReason::Stop)
    );
    assert_eq!(rig.units(), Decimal::ZERO);
}

#[test]
fn an_exit_that_is_not_done_stays_and_is_tried_again() {
    for not_done in [later(), NotDone::Refused("busy".to_owned())] {
        let mut rig = Rig::new();
        rig.enter(Side::Buy, "2", |e| e.stop = Some("95"));
        rig.tick("100");
        rig.sent();
        rig.next(not_done);
        assert!(rig.tick("94").is_empty());
        assert_eq!(rig.sent().len(), 1, "once for each price");
        assert_eq!(rig.units(), d("2"));
        assert_eq!(rig.tick("94").len(), 1);
        assert_eq!(rig.units(), Decimal::ZERO);
    }
}

#[test]
fn a_close_that_is_not_done_is_tried_again() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "2", |_| {});
    rig.tick("100");
    rig.ask(Ask::Close {
        id: None,
        part: None,
    });
    rig.next(later());
    assert!(rig.tick("101").is_empty());
    assert_eq!(rig.units(), d("2"));
    let updates = rig.tick("102");
    assert_eq!(updates[0].number, 2);
    assert_eq!(rig.units(), Decimal::ZERO);
}

#[test]
fn a_refused_entry_is_over() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "2", |_| {});
    rig.next(NotDone::Refused("kill_switch".to_owned()));
    let updates = rig.tick("100");
    assert_eq!(
        updates[0].state,
        OrderState::Refused {
            code: "kill_switch".to_owned()
        }
    );
    rig.sent();
    assert!(rig.tick("100").is_empty());
    assert!(rig.sent().is_empty());
}

#[test]
fn a_limit_is_sent_with_its_price_and_waits_on_when_missed() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "1", |e| e.limit = Some("99"));
    assert!(rig.tick("100").is_empty());
    assert!(rig.sent().is_empty());
    rig.next(later());
    rig.tick("98.5");
    let sent = rig.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].limit, Some(d("99")));
    assert_eq!(rig.units(), Decimal::ZERO);
    assert_eq!(rig.filler.account().waiting.len(), 1);
    rig.tick("98");
    assert_eq!(rig.units(), d("1"));
}

#[test]
fn a_stop_entry_goes_at_market() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "1", |e| e.trigger = Some("105"));
    rig.tick("104");
    assert!(rig.sent().is_empty());
    rig.tick("105.5");
    assert_eq!(rig.sent()[0].limit, None);
    assert_eq!(rig.units(), d("1"));
}

#[test]
fn turning_around_closes_first_and_does_not_open_when_that_fails() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "2", |_| {});
    rig.tick("100");
    rig.sent();
    rig.enter(Side::Sell, "1", |_| {});
    rig.next(later());
    rig.tick("101");
    assert_eq!(rig.sent().len(), 1, "only the close was tried");
    assert_eq!(rig.units(), d("2"));
    rig.tick("102");
    let sent = rig.sent();
    assert_eq!(
        sent.iter().map(|s| (s.reason, s.units)).collect::<Vec<_>>(),
        [(FillReason::Reverse, d("2")), (FillReason::Entry, d("1"))]
    );
}

#[test]
fn what_was_closed_elsewhere_is_forgotten() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "3", |e| e.stop = Some("95"));
    rig.tick("100");
    assert!(!rig.filler.hold_at_most(d("3")));
    assert!(rig.filler.hold_at_most(d("1")));
    assert_eq!(rig.units(), d("1"));
    rig.sent();
    rig.tick("94");
    assert_eq!(rig.sent()[0].units, d("1"));
    rig.enter(Side::Buy, "3", |_| {});
    rig.tick("100");
    assert!(rig.filler.hold_at_most(Decimal::ZERO));
    assert_eq!(rig.filler.account().position, None);
}

#[test]
fn entries_no_price_came_for_can_be_given_up() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "1", |_| {});
    let updates = rig.filler.give_up_market_entries("no_price");
    assert_eq!(updates.len(), 1);
    rig.tick("100");
    assert!(rig.sent().is_empty());
    // One waiting for its own price stays.
    rig.enter(Side::Buy, "1", |e| e.limit = Some("99"));
    assert!(rig.filler.give_up_market_entries("no_price").is_empty());
}

#[test]
fn everything_can_be_closed_at_once() {
    let mut rig = Rig::new();
    rig.enter(Side::Buy, "2", |_| {});
    rig.tick("100");
    rig.sent();
    rig.next(later());
    rig.filler.close_all(d("100"), at(3));
    assert_eq!(rig.units(), d("2"));
    rig.filler.close_all(d("100"), at(3));
    assert_eq!(rig.units(), Decimal::ZERO);
    assert_eq!(rig.sent().len(), 2);
}
