//! Orders from the chart: what a right click at a price offers, and the
//! user's own orders and position as lines on the chart.
//!
//! A right click opens a menu at the price under it ([`menu`]); a row of the
//! menu places the order its words say, or cancels one. Below the last price
//! a buy waits as a limit and a sell as a stop; above it, the other way round
//! ([`kind`]), so no row ever fills at a worse price than the one pressed
//! without saying that it is a stop. The menu is fixed when it opens: a price
//! that moves on, or an order that fills, never changes what a row does.
//! Practice only. Nothing here draws or sends.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, Side};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_view::en_in;
use flinttrade_view::engine::PracticeOrder;
use flinttrade_view::words::{chart_orders as w, ladder as ladder_words};

use crate::engine::client::PracticeSnapshot;
use crate::instrument::Instrument;
use crate::live::book::Contract;
use crate::order_gate::{DeskOrder, Intent, Source};
use crate::ticket_view;

/// The most of the user's orders a menu offers to cancel.
const MOST_CANCELS: usize = 4;

/// How an order from the chart waits for its price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// For a price at least as good.
    Limit,
    /// For the price to move through it.
    Stop,
}

/// How an order on `side` at `price` waits while the last price is `last`.
#[must_use]
pub fn kind(side: Side, price: Decimal, last: Decimal) -> Kind {
    let limit = match side {
        Side::Buy => price <= last,
        Side::Sell => price >= last,
    };
    if limit { Kind::Limit } else { Kind::Stop }
}

/// One of the user's orders that waits at a price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    /// Its id.
    pub id: String,
    /// Buy or sell.
    pub side: Side,
    /// A limit or a stop.
    pub kind: Kind,
    /// The price it waits for: a stop's trigger, a limit's limit.
    pub price: Decimal,
    /// Units still to fill.
    pub units: i64,
}

/// The user's waiting Practice orders for `contract`.
#[must_use]
pub fn waiting(book: Option<&PracticeSnapshot>, contract: &Contract) -> Vec<Waiting> {
    let of = |order: &PracticeOrder| {
        let this = order.status == "PENDING"
            && order.symbol == contract.symbol
            && order.exchange == contract.exchange
            && !order.order_id.is_empty();
        let (kind, price) = match order.order_type.as_str() {
            "LIMIT" => (Kind::Limit, order.price),
            "SL" | "SL-M" => (Kind::Stop, order.trigger_price),
            _ => return None,
        };
        this.then_some(Waiting {
            id: order.order_id.clone(),
            side: [Side::Buy, Side::Sell]
                .into_iter()
                .find(|side| side.code() == order.action)?,
            kind,
            price,
            units: order.quantity - order.filled_qty,
        })
    };
    book.and_then(|book| book.orders.read())
        .map(|list| list.orders.iter().filter_map(of).collect())
        .unwrap_or_default()
}

/// A line across the chart at a price of the user's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// The price.
    pub price: Decimal,
    /// What it is, in words.
    pub words: String,
    /// The price as the axis writes it.
    pub tag: String,
    /// A buy or what is held, rather than a sell or what is sold.
    pub buy: bool,
    /// A position's average price, rather than an order.
    pub held: bool,
}

/// `units` of `contract` in words: `2 lots`, `40 shares`, and a part of a
/// lot in units.
#[must_use]
pub fn counted(units: i64, shown: Instrument, contract: &Contract) -> String {
    let lot = i64::from(contract.lot_size.max(1));
    let units = units.abs();
    if units % lot == 0 {
        ticket_view::count(shown, u32::try_from(units / lot).unwrap_or(u32::MAX))
    } else {
        ladder_words::units(&en_in::quantity(units))
    }
}

fn places(contract: &Contract) -> u32 {
    contract.price_step.map_or(2, en_in::price_places)
}

/// The lines of the user's `orders` and of what is `held` (units, their
/// average price and product).
#[must_use]
pub fn lines(
    orders: &[Waiting],
    held: &[(i64, Decimal, String)],
    shown: Instrument,
    contract: &Contract,
) -> Vec<Line> {
    let places = places(contract);
    let orders = orders.iter().map(|order| Line {
        price: order.price,
        words: w::waits(
            order.side == Side::Buy,
            &counted(order.units, shown, contract),
            order.kind == Kind::Stop,
        ),
        tag: en_in::number(order.price, places),
        buy: order.side == Side::Buy,
        held: false,
    });
    let held = held
        .iter()
        .filter(|(units, ..)| *units != 0)
        .map(|(units, average, _)| Line {
            price: *average,
            words: w::held(*units > 0, &counted(*units, shown, contract)),
            tag: en_in::number(*average, places.max(2)),
            buy: *units > 0,
            held: true,
        });
    orders.chain(held).collect()
}

/// What a row of the menu does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Places an order.
    Place(Side, Kind),
    /// Cancels the waiting order with this id.
    Cancel(String),
}

/// An open menu: the price it opened at, and its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    /// The price, on the contract's step; none when nothing can be placed.
    pub price: Option<Decimal>,
    /// Why nothing can be placed, in words; empty otherwise.
    pub why: &'static str,
    /// The rows that cancel, each with its words.
    cancels: Vec<(String, String)>,
    shown: Instrument,
    places: u32,
    /// How a buy and a sell wait.
    kinds: [Kind; 2],
}

/// The menu for a right click at `at` on a chart of `shown`, `last` being
/// its last price.
#[must_use]
pub fn menu(
    at: Decimal,
    last: Option<Decimal>,
    shown: Instrument,
    contract: Option<&Contract>,
    mode: Option<Mode>,
    orders: &[Waiting],
) -> Menu {
    let step = contract.and_then(|contract| contract.price_step);
    let price = step
        .and_then(|step| round_to_tick(at, step, TickRounding::Nearest).ok())
        .filter(|price| *price > Decimal::ZERO);
    let (price, why) = match (mode, contract, last, price) {
        (None, ..) => (None, ladder_words::NO_MODE),
        (Some(Mode::Live), ..) => (None, w::PRACTICE_ONLY),
        (_, None, ..) => (None, w::NO_CONTRACT),
        (_, _, None, _) => (None, ladder_words::NO_PRICE),
        (_, _, _, None) => (None, w::NO_STEP),
        (.., Some(price)) => (Some(price), ""),
    };
    let kind_of = |side| match (price, last) {
        (Some(price), Some(last)) => kind(side, price, last),
        _ => Kind::Limit,
    };
    let places = contract.map_or(2, places);
    let mut near: Vec<&Waiting> = orders.iter().collect();
    near.sort_by_key(|order| (order.price - at).abs());
    Menu {
        price,
        why,
        cancels: contract
            .map(|contract| {
                near.into_iter()
                    .take(MOST_CANCELS)
                    .map(|order| {
                        let words = w::cancel(
                            order.side == Side::Buy,
                            &counted(order.units, shown, contract),
                            &en_in::rupees(order.price, places),
                        );
                        (order.id.clone(), words)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        shown,
        places,
        kinds: [kind_of(Side::Buy), kind_of(Side::Sell)],
    }
}

impl Menu {
    /// What the chart showed when it opened.
    #[must_use]
    pub const fn shown(&self) -> Instrument {
        self.shown
    }

    /// The price it opened at, in words; empty when nothing can be placed.
    #[must_use]
    pub fn title(&self) -> String {
        self.price
            .map(|price| w::title(&en_in::rupees(price, self.places)))
            .unwrap_or_default()
    }

    /// The rows, each with its words, for orders of `lots`.
    #[must_use]
    pub fn rows(&self, lots: u32) -> Vec<(Row, String)> {
        let count = ticket_view::count(self.shown, lots);
        let place = self.price.into_iter().flat_map(|price| {
            let price = en_in::rupees(price, self.places);
            let count = count.clone();
            [Side::Buy, Side::Sell]
                .into_iter()
                .zip(self.kinds)
                .map(move |(side, kind)| {
                    let buy = side == Side::Buy;
                    let words = match kind {
                        Kind::Limit => w::limit(buy, &count, &price),
                        Kind::Stop => w::stop(buy, &count, &price),
                    };
                    (Row::Place(side, kind), words)
                })
        });
        place
            .chain(
                self.cancels
                    .iter()
                    .map(|(id, words)| (Row::Cancel(id.clone()), words.clone())),
            )
            .collect()
    }

    /// The order a press on a row that places asks the gate for: intraday,
    /// at the menu's own price.
    #[must_use]
    pub fn order(&self, side: Side, kind: Kind, lots: u32) -> Option<DeskOrder> {
        let price = self.price?;
        let intent = Intent::Trade {
            instrument: self.shown,
            side,
            lots,
        };
        let order = DeskOrder::new(intent, Source::Chart);
        Some(match kind {
            Kind::Limit => order.at_limit(Some(price)),
            Kind::Stop => order.at_stop(price),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::{prices::LivePrices, source::Stage};
    use crate::order_gate::{Refusal, decide, ticket_of};
    use crate::practice_order::Pricing;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_view::engine::PriceQuote;

    const FUTURE: Instrument = Instrument::NIFTY_FUT;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn contract() -> Contract {
        IdBook::from_engine(&engine_answer())
            .contract(FUTURE)
            .expect("the future")
    }

    fn now() -> IstDateTime {
        IstDateTime::from_unix_millis(1_797_310_230_000).expect("time")
    }

    fn live(last: &str) -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        live.apply(
            &PriceQuote {
                instrument: "NFO:49229".to_owned(),
                detail: Some("depth".to_owned()),
                snapshot: true,
                last_price: Some(d(last)),
                last_quantity: None,
                last_traded_at: Some(now()),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            },
            now(),
        );
        live
    }

    fn waits(id: &str, side: Side, kind: Kind, price: &str) -> Waiting {
        Waiting {
            id: id.to_owned(),
            side,
            kind,
            price: d(price),
            units: i64::from(contract().lot_size),
        }
    }

    fn open(at: &str, last: &str, orders: &[Waiting]) -> Menu {
        menu(
            d(at),
            Some(d(last)),
            FUTURE,
            Some(&contract()),
            Some(Mode::Practice),
            orders,
        )
    }

    #[test]
    fn a_better_price_waits_as_a_limit_and_a_worse_one_as_a_stop() {
        for (side, price, wanted) in [
            (Side::Buy, "99", Kind::Limit),
            (Side::Sell, "99", Kind::Stop),
            (Side::Buy, "101", Kind::Stop),
            (Side::Sell, "101", Kind::Limit),
            (Side::Buy, "100", Kind::Limit),
            (Side::Sell, "100", Kind::Limit),
        ] {
            assert_eq!(kind(side, d(price), d("100")), wanted, "{side:?} {price}");
        }
    }

    #[test]
    fn a_menu_names_both_orders_at_the_price_on_the_contracts_step() {
        let menu = open("25900.07", "26000", &[]);
        assert_eq!(menu.price, Some(d("25900.1")));
        let words: Vec<String> = menu.rows(2).into_iter().map(|(_, words)| words).collect();
        assert_eq!(
            words,
            [
                "Buy 2 lots at ₹25,900.10, limit",
                "Sell 2 lots if it falls to ₹25,900.10, stop"
            ]
        );
        assert_eq!(menu.title(), "Practice order at ₹25,900.10, intraday");
    }

    #[test]
    fn a_row_places_what_it_says_even_once_the_price_has_moved() {
        let menu = open("25900", "26000", &[]);
        let order = menu.order(Side::Sell, Kind::Stop, 1).expect("an order");
        // The price has fallen through it since.
        let ticket = ticket_of(&live("25800"), &order, now()).expect("priced");
        assert_eq!(ticket.pricing, Pricing::Stop);
        assert_eq!(ticket.trigger, Some(d("25900")));
        assert!(ticket.price < d("25900") && ticket.price > d("24000"));
        let body: serde_json::Value = serde_json::from_slice(&ticket.body()).expect("json");
        assert_eq!(body["order_type"], "SL");
        assert_eq!(body["trigger_price"], "25900.00");
        let order = menu.order(Side::Buy, Kind::Limit, 1).expect("an order");
        let ticket = ticket_of(&live("26000"), &order, now()).expect("priced");
        assert_eq!((ticket.pricing, ticket.price), (Pricing::Limit, d("25900")));
        let body: serde_json::Value = serde_json::from_slice(&ticket.body()).expect("json");
        assert!(body.get("trigger_price").is_none());
    }

    #[test]
    fn a_chart_order_never_goes_in_live() {
        let menu = open("25900", "26000", &[]);
        for kind in [Kind::Limit, Kind::Stop] {
            let order = menu.order(Side::Buy, kind, 1).expect("an order");
            let priced = ticket_of(&live("26000"), &order, now());
            assert_eq!(
                decide(true, &order, Some(Mode::Live), Ok(()), priced, None),
                Err(Refusal::ChartInLive)
            );
        }
    }

    #[test]
    fn nothing_is_offered_where_nothing_can_be_placed_and_why_is_said() {
        let contract = contract();
        let (last, some) = (Some(d("26000")), Some(&contract));
        let practice = Some(Mode::Practice);
        for (last, contract, mode, why) in [
            (last, some, None, ladder_words::NO_MODE),
            (last, some, Some(Mode::Live), w::PRACTICE_ONLY),
            (last, None, practice, w::NO_CONTRACT),
            (None, some, practice, ladder_words::NO_PRICE),
        ] {
            let menu = menu(d("25900"), last, FUTURE, contract, mode, &[]);
            assert_eq!((menu.price, menu.why), (None, why));
            assert!(menu.rows(1).is_empty());
            assert_eq!(menu.order(Side::Buy, Kind::Limit, 1), None);
        }
        let stepless = Contract {
            price_step: None,
            ..contract.clone()
        };
        let menu = menu(d("25900"), last, FUTURE, Some(&stepless), practice, &[]);
        assert_eq!(menu.why, w::NO_STEP);
    }

    #[test]
    fn the_nearest_orders_can_be_cancelled_by_their_own_id() {
        let orders = [
            waits("far", Side::Sell, Kind::Limit, "26500"),
            waits("near", Side::Buy, Kind::Limit, "25890"),
        ];
        let rows = open("25900", "26000", &orders).rows(1);
        assert_eq!(
            rows[2..],
            [
                (
                    Row::Cancel("near".to_owned()),
                    "Cancel buy of 1 lot at ₹25,890.00".to_owned()
                ),
                (
                    Row::Cancel("far".to_owned()),
                    "Cancel sell of 1 lot at ₹26,500.00".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn orders_and_what_is_held_are_lines_with_their_words() {
        let contract = contract();
        let lot = i64::from(contract.lot_size);
        let lines = lines(
            &[waits("1", Side::Sell, Kind::Stop, "25890")],
            &[
                (2 * lot, d("26000.125"), "MIS".to_owned()),
                (0, d("1"), "NRML".to_owned()),
                (-1, d("26010"), "NRML".to_owned()),
            ],
            FUTURE,
            &contract,
        );
        let said: Vec<(&str, bool, bool)> = lines
            .iter()
            .map(|line| (line.words.as_str(), line.buy, line.held))
            .collect();
        assert_eq!(
            said,
            [
                ("Sell 1 lot, stop", false, false),
                ("Holding 2 lots", true, true),
                ("Sold 1 units", false, true),
            ]
        );
    }
}
