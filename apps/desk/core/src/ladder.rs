//! The order ladder: one instrument's prices a row each, with the units bid
//! and offered at each from the five-level book, and the user's own resting
//! orders beside them. A press on a row asks for a limit at that price.
//!
//! The rows hold still while the price moves inside them ([`centre_on`]), so
//! a row is not another price by the time it is pressed. A row may span
//! several price steps ([`SPANS`]); what is bid between two rows counts on
//! the lower one and what is offered on the higher one, so neither ever
//! looks better than it is. Nothing here draws or sends.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_view::engine::{PracticeOrder, PracticePositions};
use flinttrade_view::{en_in, words::desk};

use crate::engine::client::{LiveBook, PracticeSnapshot};
use crate::instrument::Instrument;
use crate::live::book::Contract;
use crate::live::prices::LivePrices;

/// The rows over and under the middle one.
pub const EACH_WAY: u32 = 12;
/// How close to the first or last row the price comes before the rows move.
const EDGE: u32 = 3;
/// How many price steps a row may span.
pub const SPANS: [u32; 5] = [1, 2, 5, 10, 20];

/// The user's own resting orders on one side of one row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mine {
    /// Units still to fill.
    pub units: i64,
    /// Their ids, to cancel them by.
    pub ids: Vec<String>,
}

/// One order of the user's that may still fill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resting {
    /// Its id.
    pub id: String,
    /// Buy or sell.
    pub side: Side,
    /// Its limit.
    pub price: Decimal,
    /// Units still to fill.
    pub units: i64,
}

/// One row of the ladder.
#[derive(Clone, Debug, PartialEq)]
pub struct Rung {
    /// Its price.
    pub price: Decimal,
    /// The units bid there, zero for none.
    pub bid: u64,
    /// The units offered there.
    pub ask: u64,
    /// The user's own buys there.
    pub buys: Mine,
    /// The user's own sells there.
    pub sells: Mine,
}

/// The rows, highest price first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ladder {
    /// The rows.
    pub rungs: Vec<Rung>,
    /// The row the last price is on, by its place.
    pub last: Option<usize>,
    /// The user's orders above and below the rows.
    pub outside: usize,
}

/// `price` on the rows `span` apart: down for a buy, up for a sell.
fn row_of(price: Decimal, span: Decimal, side: Side) -> Option<Decimal> {
    let way = match side {
        Side::Buy => TickRounding::Down,
        Side::Sell => TickRounding::Up,
    };
    round_to_tick(price, span, way).ok()
}

/// The middle row for `last` with rows `span` apart: `centre` while the
/// price is well inside the rows around it, else the row nearest the price.
/// `None` when `span` is no step.
#[must_use]
pub fn centre_on(centre: Option<Decimal>, last: Decimal, span: Decimal) -> Option<Decimal> {
    let nearest = round_to_tick(last, span, TickRounding::Nearest).ok()?;
    let room = span * Decimal::from(EACH_WAY - EDGE);
    let stays = |centre: &Decimal| {
        // A middle row kept from other spans is not on these.
        (last - centre).abs() <= room
            && round_to_tick(*centre, span, TickRounding::Nearest) == Ok(*centre)
    };
    Some(centre.filter(stays).unwrap_or(nearest))
}

impl Ladder {
    /// The rows `span` apart around `centre`, with the levels the prices last
    /// carried for `instrument` and the user's `own` orders.
    #[must_use]
    pub fn build(
        live: &LivePrices,
        instrument: Instrument,
        own: &[Resting],
        (centre, span): (Decimal, Decimal),
    ) -> Self {
        let top = centre + span * Decimal::from(EACH_WAY);
        let mut rungs: Vec<Rung> = (0..=EACH_WAY * 2)
            .map(|i| Rung {
                price: top - span * Decimal::from(i),
                bid: 0,
                ask: 0,
                buys: Mine::default(),
                sells: Mine::default(),
            })
            .filter(|rung| rung.price > Decimal::ZERO)
            .collect();
        let place = |rungs: &[Rung], price: Decimal, side: Side| {
            let on = row_of(price, span, side)?;
            rungs.iter().position(|rung| rung.price == on)
        };
        for level in live.detail(instrument).map_or(&[][..], |d| &d.depth) {
            if let Some(i) = level
                .bid_price
                .and_then(|price| place(&rungs, price, Side::Buy))
            {
                rungs[i].bid = rungs[i].bid.saturating_add(level.bid_quantity);
            }
            if let Some(i) = level
                .ask_price
                .and_then(|price| place(&rungs, price, Side::Sell))
            {
                rungs[i].ask = rungs[i].ask.saturating_add(level.ask_quantity);
            }
        }
        let mut outside = 0;
        for order in own {
            let Some(i) = place(&rungs, order.price, order.side) else {
                outside += 1;
                continue;
            };
            let mine = match order.side {
                Side::Buy => &mut rungs[i].buys,
                Side::Sell => &mut rungs[i].sells,
            };
            mine.units += order.units;
            mine.ids.push(order.id.clone());
        }
        let last = live
            .quote(instrument)
            .and_then(|quote| round_to_tick(quote.last, span, TickRounding::Nearest).ok())
            .and_then(|last| rungs.iter().position(|rung| rung.price == last));
        Self {
            rungs,
            last,
            outside,
        }
    }

    /// The most units on any row, for the bars.
    #[must_use]
    pub fn most(&self) -> u64 {
        self.rungs
            .iter()
            .flat_map(|rung| [rung.bid, rung.ask])
            .max()
            .unwrap_or(0)
    }
}

fn side_of(code: &str) -> Option<Side> {
    [Side::Buy, Side::Sell]
        .into_iter()
        .find(|side| side.code() == code)
}

/// The user's resting limit orders for `contract` in the Practice account.
#[must_use]
pub fn practice_orders(book: Option<&PracticeSnapshot>, contract: &Contract) -> Vec<Resting> {
    let orders = book.and_then(|book| book.orders.read());
    let resting = |order: &PracticeOrder| {
        let this = order.status == "PENDING"
            && order.order_type == "LIMIT"
            && order.symbol == contract.symbol
            && order.exchange == contract.exchange
            && !order.order_id.is_empty();
        this.then_some(Resting {
            id: order.order_id.clone(),
            side: side_of(&order.action)?,
            price: order.price,
            units: order.quantity - order.filled_qty,
        })
    };
    orders
        .map(|list| list.orders.iter().filter_map(resting).collect())
        .unwrap_or_default()
}

/// The user's resting limit orders for `contract` at the broker. A broker
/// that lists orders by a name of its own shows none here; the Orders widget
/// has them all.
#[must_use]
pub fn live_orders(book: Option<&LiveBook>, contract: &Contract) -> Vec<Resting> {
    let Some(orders) = book.and_then(|book| book.orders.read()) else {
        return Vec::new();
    };
    orders
        .rows
        .iter()
        .filter(|order| crate::live_sheet::is_open(order))
        .filter(|order| {
            order.order_type == "LIMIT"
                && order.symbol == contract.symbol
                && order.exchange == contract.exchange
        })
        .filter_map(|order| {
            Some(Resting {
                id: order.order_id.clone(),
                side: side_of(&order.side)?,
                price: order.price?,
                units: i64::try_from(order.quantity - order.filled).ok()?,
            })
        })
        .collect()
}

/// The units of `contract` held in the Practice account, each product's with
/// its average price.
#[must_use]
pub fn practice_held(
    held: Option<&PracticePositions>,
    contract: &Contract,
) -> Vec<(i64, Decimal, String)> {
    held.map_or(&[][..], |held| &held.positions)
        .iter()
        .filter(|p| p.symbol == contract.symbol && p.exchange == contract.exchange)
        .filter(|p| p.net_qty != 0)
        .map(|p| (p.net_qty, p.avg_price, p.product.clone()))
        .collect()
}

/// The units of `contract` held at the broker, as [`practice_held`]. One
/// with no average price is left out: the Positions widget has it.
#[must_use]
pub fn live_held(book: Option<&LiveBook>, contract: &Contract) -> Vec<(i64, Decimal, String)> {
    book.and_then(|book| book.positions.read())
        .map_or(&[][..], |list| &list.rows)
        .iter()
        .filter(|p| p.contract.as_ref() == Some(&contract.symbol))
        .filter(|p| p.exchange == contract.exchange)
        .filter_map(|p| {
            let units = i64::try_from(p.quantity).ok().filter(|units| *units != 0)?;
            Some((units, p.average_price?, p.product.clone()))
        })
        .collect()
}

/// The best bid and offer's gap at `now`, in words; `None` with no book.
#[must_use]
pub fn spread(live: &LivePrices, instrument: Instrument, now: IstDateTime) -> Option<String> {
    let ask = live.best_against(instrument, Side::Buy, now)?;
    let bid = live.best_against(instrument, Side::Sell, now)?;
    Some(en_in::price(ask - bid))
}

/// `units` of `contract` as an order counts them: lots of a contract, shares
/// of a share.
#[must_use]
pub fn counted(units: i64, contract: &Contract) -> String {
    let lot = i64::from(contract.lot_size.max(1));
    if units % lot == 0 {
        en_in::quantity(units / lot)
    } else {
        // A part of a lot is left: no whole number says it.
        desk::PART_LOT.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::source::Stage;
    use flinttrade_view::engine::{PriceLevel, PriceQuote};

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn now() -> IstDateTime {
        IstDateTime::from_unix_millis(1_797_310_230_000).expect("time")
    }

    const FUTURE: Instrument = Instrument::NIFTY_FUT;

    fn live(last: &str, levels: &[(&str, u64, &str, u64)]) -> LivePrices {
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
                depth: levels
                    .iter()
                    .map(|(bid, bids, ask, asks)| PriceLevel {
                        bid_price: Some(d(bid)),
                        bid_quantity: *bids,
                        ask_price: Some(d(ask)),
                        ask_quantity: *asks,
                    })
                    .collect(),
            },
            now(),
        );
        live
    }

    fn resting(side: Side, price: &str, units: i64) -> Resting {
        Resting {
            id: format!("{}-{price}", side.code()),
            side,
            price: d(price),
            units,
        }
    }

    #[test]
    fn the_rows_hold_still_until_the_price_nears_their_end() {
        let span = d("0.10");
        let centre = centre_on(None, d("100.03"), span);
        assert_eq!(centre, Some(d("100.00")));
        // Nine rows away it stays, ten moves it.
        assert_eq!(centre_on(centre, d("100.90"), span), centre);
        assert_eq!(centre_on(centre, d("101.00"), span), Some(d("101.00")));
        // Wider rows start again unless the middle is on them too.
        assert_eq!(
            centre_on(Some(d("100.10")), d("100.10"), d("0.50")),
            Some(d("100.00"))
        );
        assert_eq!(centre_on(None, d("100"), Decimal::ZERO), None);
    }

    #[test]
    fn each_level_stands_on_its_row_and_never_looks_better_than_it_is() {
        let live = live(
            "24000.12",
            &[
                ("24000.10", 65, "24000.20", 130),
                ("24000.05", 130, "24000.25", 195),
            ],
        );
        let at = |ladder: &Ladder, price: &str| {
            let rung = ladder.rungs.iter().find(|rung| rung.price == d(price));
            rung.map(|rung| (rung.bid, rung.ask))
        };
        let fine = Ladder::build(&live, FUTURE, &[], (d("24000.10"), d("0.05")));
        assert_eq!(fine.rungs.len(), 25);
        assert_eq!(fine.rungs[0].price, d("24000.70"));
        assert_eq!(at(&fine, "24000.10"), Some((65, 0)));
        assert_eq!(at(&fine, "24000.25"), Some((0, 195)));
        assert_eq!((fine.most(), fine.last), (195, Some(12)));
        // Half a rupee a row: bids count lower, offers higher.
        let wide = Ladder::build(&live, FUTURE, &[], (d("24000"), d("0.50")));
        assert_eq!(at(&wide, "24000.00"), Some((195, 0)));
        assert_eq!(at(&wide, "24000.50"), Some((0, 325)));
        // No row is at zero or under it.
        let cheap = Ladder::build(&live, FUTURE, &[], (d("0.10"), d("0.05")));
        assert_eq!(cheap.rungs.last().map(|rung| rung.price), Some(d("0.05")));
    }

    #[test]
    fn the_users_orders_stand_beside_their_price() {
        let own = [
            resting(Side::Buy, "23999.95", 65),
            resting(Side::Buy, "23999.95", 130),
            resting(Side::Sell, "24000.40", 65),
            resting(Side::Sell, "24100", 65),
        ];
        let live = live("24000.10", &[]);
        let ladder = Ladder::build(&live, FUTURE, &own, (d("24000.10"), d("0.05")));
        let rung = |price: &str| ladder.rungs.iter().find(|r| r.price == d(price));
        let buys = &rung("23999.95").expect("a row").buys;
        assert_eq!((buys.units, buys.ids.len()), (195, 2));
        assert_eq!(rung("24000.40").expect("a row").sells.units, 65);
        assert_eq!(ladder.outside, 1);
    }

    #[test]
    fn units_are_counted_as_they_are_ordered() {
        let book = IdBook::from_engine(&engine_answer());
        let contract = book.contract(FUTURE).expect("contract");
        assert_eq!(counted(i64::from(contract.lot_size) * 3, &contract), "3");
        assert_eq!(counted(7, &contract), desk::PART_LOT);
    }
}
