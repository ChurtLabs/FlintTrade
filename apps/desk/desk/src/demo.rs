//! Demo trading: fills simulated in memory at the made-up market's price.
//!
//! This module has no broker, no network and no link to FlintTrade's order
//! path. An order here only changes the [`Book`] in this window.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, OrderType, Product, Side};
use flinttrade_view::model::{OrderConfirmation, OrderTicket};
use flinttrade_view::theme::DayResult;
use flinttrade_view::words;

use crate::feed::LOT;

/// The mode every order in this desk is placed in. There is no other.
pub const MODE: Mode = Mode::Demo;

/// One simulated fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fill {
    /// Buy or sell.
    pub side: Side,
    /// Units filled.
    pub units: i64,
    /// The fill price.
    pub price: Decimal,
}

/// A net position built from simulated fills.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    /// Units held: above zero long, below zero short.
    pub net: i64,
    /// The average price of the open units.
    pub avg: Decimal,
    /// Profit and loss booked by closing units.
    pub realised: Decimal,
    /// Every fill, oldest first.
    pub fills: Vec<Fill>,
}

impl Book {
    /// Applies a fill of `units` (at least one) on `side` at `price`.
    pub fn fill(&mut self, side: Side, units: i64, price: Decimal) {
        let units = units.max(1);
        self.fills.push(Fill { side, units, price });
        let qty = side.sign() * units;
        if self.net == 0 || self.net.signum() == qty.signum() {
            let total = self.net + qty;
            self.avg = (self.avg * Decimal::from(self.net.abs())
                + price * Decimal::from(qty.abs()))
                / Decimal::from(total.abs());
            self.net = total;
            return;
        }
        let closing = qty.abs().min(self.net.abs());
        self.realised +=
            Decimal::from(closing) * (price - self.avg) * Decimal::from(self.net.signum());
        let left = self.net + qty;
        if left == 0 {
            self.avg = Decimal::ZERO;
        } else if left.signum() != self.net.signum() {
            self.avg = price;
        }
        self.net = left;
    }

    /// The fill that closes the position, if one is open.
    #[must_use]
    pub fn closing(&self) -> Option<(Side, i64)> {
        match self.net.signum() {
            1 => Some((Side::Sell, self.net)),
            -1 => Some((Side::Buy, -self.net)),
            _ => None,
        }
    }

    /// Profit and loss on the open units at `ltp`.
    #[must_use]
    pub fn unrealised(&self, ltp: Decimal) -> Decimal {
        Decimal::from(self.net) * (ltp - self.avg)
    }

    /// Booked and open profit and loss at `ltp`.
    #[must_use]
    pub fn pnl(&self, ltp: Decimal) -> Decimal {
        self.realised + self.unrealised(ltp)
    }

    /// Whether the day is up, down or flat at `ltp`, to the paisa.
    #[must_use]
    pub fn day_result(&self, ltp: Decimal) -> DayResult {
        let pnl = self.pnl(ltp).round_dp(2);
        if self.fills.is_empty() || pnl.is_zero() {
            DayResult::None
        } else if pnl.is_sign_positive() {
            DayResult::Profit
        } else {
            DayResult::Loss
        }
    }
}

/// The ticket for a market order of `lots` on `side`, in Demo.
#[must_use]
pub fn ticket(side: Side, lots: u32) -> OrderTicket {
    OrderTicket {
        mode: MODE,
        side,
        symbol: words::desk::DEMO_INSTRUMENT.to_owned(),
        lots: lots.max(1),
        lot_size: LOT,
        order_type: OrderType::Market,
        price: None,
        trigger_price: None,
        product: Product::Nrml,
    }
}

/// The Demo account: the book and the last order, shared by every panel.
#[derive(Default)]
pub struct Account {
    /// The position.
    pub book: Book,
    /// The last order, as its confirmation reads.
    pub last_order: Option<OrderConfirmation>,
}

impl Account {
    /// Simulates a market order of `lots` on `side`, filled at `price`.
    pub fn place(&mut self, side: Side, lots: u32, price: Decimal) {
        let ticket = ticket(side, lots);
        let units = i64::from(ticket.lots) * i64::from(ticket.lot_size);
        self.book.fill(side, units, price);
        self.last_order = Some(OrderConfirmation::new(&ticket));
    }

    /// Simulates the market order that closes the position, if one is open.
    pub fn close(&mut self, price: Decimal) {
        let Some((side, units)) = self.book.closing() else {
            return;
        };
        self.book.fill(side, units, price);
        let lots = u32::try_from(units / i64::from(LOT)).unwrap_or(u32::MAX);
        self.last_order = Some(OrderConfirmation::new(&ticket(side, lots)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[::core::prelude::v1::test]
    fn a_round_trip_books_its_profit() {
        let mut book = Book::default();
        book.fill(Side::Buy, 75, d("100"));
        book.fill(Side::Buy, 75, d("110"));
        assert_eq!((book.net, book.avg), (150, d("105")));
        assert_eq!(book.unrealised(d("106.5")), d("225"));
        book.fill(Side::Sell, 150, d("120"));
        assert_eq!(book.net, 0);
        assert_eq!(book.avg, Decimal::ZERO);
        assert_eq!(book.realised, d("2250"));
        assert_eq!(book.day_result(d("1")), DayResult::Profit);
    }

    #[::core::prelude::v1::test]
    fn reversing_through_zero_opens_at_the_fill_price() {
        let mut book = Book::default();
        book.fill(Side::Buy, 75, d("100"));
        book.fill(Side::Sell, 150, d("90"));
        assert_eq!((book.net, book.avg), (-75, d("90")));
        assert_eq!(book.realised, d("-750"));
        assert_eq!(book.unrealised(d("80")), d("750"));
        assert_eq!(book.pnl(d("80")), Decimal::ZERO);
        assert_eq!(book.day_result(d("80")), DayResult::None);
        assert_eq!(book.day_result(d("95")), DayResult::Loss);
        assert_eq!(book.closing(), Some((Side::Buy, 75)));
    }

    #[::core::prelude::v1::test]
    fn paise_add_up_exactly() {
        let mut book = Book::default();
        for _ in 0..3 {
            book.fill(Side::Buy, 75, d("24010.05"));
            book.fill(Side::Sell, 75, d("24010.15"));
        }
        assert_eq!(book.net, 0);
        assert_eq!(book.realised, d("22.50"));
        assert_eq!(book.fills.len(), 6);
    }

    #[::core::prelude::v1::test]
    fn an_empty_book_is_flat() {
        let book = Book::default();
        assert_eq!(book.closing(), None);
        assert_eq!(book.pnl(d("24000")), Decimal::ZERO);
        assert_eq!(book.day_result(d("24000")), DayResult::None);
    }

    #[::core::prelude::v1::test]
    fn orders_are_demo_market_orders() {
        let mut account = Account::default();
        account.place(Side::Buy, 2, d("24000.05"));
        assert_eq!(account.book.net, 150);
        let confirmation = account.last_order.clone().expect("order");
        assert_eq!(confirmation.headline, "BUY 2 lots NIFTY FUT (made-up)");
        assert_eq!(confirmation.quantity, "150 qty (2 × 75)");
        assert_eq!(confirmation.price, "MARKET");
        assert!(confirmation.mode_notice.starts_with("Demo:"));
        account.close(d("24001.05"));
        assert_eq!(account.book.net, 0);
        assert_eq!(account.book.realised, d("150"));
        let closing = account.last_order.expect("order");
        assert_eq!(closing.headline, "SELL 2 lots NIFTY FUT (made-up)");
        assert!(!MODE.sends_to_broker());
        assert_eq!(ticket(Side::Sell, 0).lots, 1);
    }
}
