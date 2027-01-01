//! Closing one open position from its row: which order does it, and what the
//! row's Close button posts.
//!
//! The order is an ordinary one through the desk's one gate, marked as one
//! that only closes ([`DeskOrder::closing`]). The engine cuts it to what is
//! still open and refuses it when nothing is, so a second press never opens
//! the other side.

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Product, Side},
    instrument::expiry::{ExpiryFormat, parse_expiry},
    ist::IstDateTime,
    orders::symbol::{parse_future_symbol, parse_option_symbol},
};
use flinttrade_view::{
    engine::{AccountPosition, PracticePosition},
    words::close as w,
};

use crate::{
    instrument::Instrument,
    live::book::IdBook,
    order_gate::{Account, DeskOrder, Intent, Source},
    share::{Listed, Share},
    underlying::{Strike, Underlying},
};

/// What a row's Close button posts, before the position's own key.
pub const PRESS: &str = "close:";

/// One open position, in Practice or at the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    symbol: String,
    exchange: String,
    product: Product,
    /// Positive long, negative short.
    units: i64,
}

impl Held {
    fn new(symbol: &str, exchange: &str, product: &str, units: i64) -> Option<Self> {
        let plain = |text: &str| text.trim().to_uppercase();
        Some(Self {
            symbol: plain(symbol),
            exchange: plain(exchange),
            product: Product::from_code(&plain(product)).ok()?,
            units: Some(units).filter(|units| *units != 0)?,
        })
    }

    /// A Practice position, while it is open and its contract still trades.
    #[must_use]
    pub fn practice(p: &PracticePosition) -> Option<Self> {
        if p.expired == Some(true) {
            return None;
        }
        Self::new(&p.symbol, &p.exchange, &p.product, p.net_qty)
    }

    /// A position at the broker, while it is open in whole units and the
    /// engine knows FlintTrade's symbol for it.
    #[must_use]
    pub fn broker(p: &AccountPosition) -> Option<Self> {
        let units = Some(p.quantity).filter(Decimal::is_integer)?;
        Self::new(
            p.contract.as_ref()?,
            &p.exchange,
            &p.product,
            units.normalize().to_string().parse().ok()?,
        )
    }

    /// What tells it from every other position: the exchange, the symbol and
    /// the product, as one account holds each once.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.exchange, self.symbol, self.product.code())
    }

    /// How much is held, in units: positive long, negative short.
    #[must_use]
    pub const fn units(&self) -> i64 {
        self.units
    }

    /// The instrument its symbol names: a future whatever its expiry.
    pub(crate) fn named(&self) -> Option<Instrument> {
        if let Some(on) = Listed::from_code(&self.exchange) {
            return Share::new(on, &self.symbol).map(Instrument::Share);
        }
        if !matches!(self.exchange.as_str(), "NFO" | "BFO" | "MCX" | "CDS") {
            return None;
        }
        if let Some(option) = parse_option_symbol(&self.symbol) {
            let kind = OptionKind::from_code(&option.option_type).ok()?;
            let strike = Strike::new(option.strike.parse().ok()?)?;
            let on = Underlying::new(&option.underlying)?;
            let expiry = parse_expiry(&option.expiry, &[ExpiryFormat::DayMonthYear]).ok()?;
            return Some(Instrument::option_on(on, kind, strike, Some(expiry)));
        }
        let future = parse_future_symbol(&self.symbol)?;
        let expiry = parse_expiry(&future.expiry, &[ExpiryFormat::DayMonthYear]).ok()?;
        Underlying::new(&future.underlying).map(|on| Instrument::future_on(on, Some(expiry)))
    }

    /// The instrument the live prices must stream to close it. `None` when
    /// the engine has named the underlying's contracts and this one is not
    /// among them, nor of a later expiry still to be read.
    #[must_use]
    pub fn watched(&self, book: Option<&IdBook>) -> Option<Instrument> {
        let named = self.named()?;
        let Some(book) = book else {
            return Some(named);
        };
        let Some(chain) = named.written_on().and_then(|on| book.chain(on)) else {
            return Some(named);
        };
        let to_read = named.expiry().is_some_and(|day| {
            named.as_option().is_some()
                && chain.expiries().contains(&day)
                && chain.strikes_on(Some(day)).is_empty()
        });
        (to_read || self.order(book).is_some()).then(|| book.named(named))
    }

    /// Its contract as the engine named it: what it is and the units in one
    /// lot. `None` when the desk does not know this very contract.
    fn known(&self, book: &IdBook) -> Option<(Instrument, u32)> {
        let instrument = book.named(self.named()?);
        let contract = book.contract(instrument)?;
        let same = contract.symbol == self.symbol && contract.exchange == self.exchange;
        (same && contract.lot_size > 0).then_some((instrument, contract.lot_size))
    }

    /// The units in one lot of it, when the desk knows its contract.
    #[must_use]
    pub fn lot(&self, book: &IdBook) -> Option<u32> {
        self.known(book).map(|(_, lot)| lot)
    }

    /// The order that closes all of it, at the market in its own product.
    /// `None` when the desk does not know this very contract, or it is not
    /// whole lots.
    #[must_use]
    pub fn order(&self, book: &IdBook) -> Option<DeskOrder> {
        self.part(book, self.units.unsigned_abs())
    }

    /// The order that closes `units` of it, as [`Self::order`] closes all.
    /// `None` for more than there are, too.
    #[must_use]
    pub fn part(&self, book: &IdBook, units: u64) -> Option<DeskOrder> {
        let (instrument, lot) = self.known(book)?;
        let lot = u64::from(lot);
        if units == 0 || units > self.units.unsigned_abs() || !units.is_multiple_of(lot) {
            return None;
        }
        let intent = Intent::Trade {
            instrument,
            side: if self.units > 0 {
                Side::Sell
            } else {
                Side::Buy
            },
            lots: u32::try_from(units / lot).ok()?,
        };
        Some(DeskOrder::new(intent, Source::Button).closing(self.product))
    }
}

/// What the desk knows that decides a position's Close button.
#[derive(Clone, Copy)]
pub struct Closer<'a> {
    /// The contracts the engine has named.
    pub book: Option<&'a IdBook>,
    /// The desk's own orders.
    pub account: &'a Account,
    /// When the positions were read.
    pub read_at: Option<IstDateTime>,
}

impl Closer<'_> {
    /// The order that closes `held`, and whether one sent since the
    /// positions were read may be closing it already.
    fn look(&self, held: &Held) -> Option<(DeskOrder, bool)> {
        let order = held.order(self.book?)?;
        let sent = self.account.unread_lots(&order, self.read_at?) > 0;
        Some((order, sent))
    }

    /// The order that closes `held`, unless one is on its way already.
    #[must_use]
    pub fn order(&self, held: &Held) -> Option<DeskOrder> {
        let (order, sent) = self.look(held)?;
        (!sent).then_some(order)
    }

    /// The order that closes `units` of `held`, unless one is on its way
    /// already.
    #[must_use]
    pub fn part(&self, held: &Held, units: u64) -> Option<DeskOrder> {
        self.order(held)?;
        held.part(self.book?, units)
    }

    /// Whether an order sent since the positions were read may be closing
    /// `held` already.
    #[must_use]
    pub fn on_its_way(&self, held: &Held) -> bool {
        self.look(held).is_some_and(|(_, sent)| sent)
    }

    /// The last cell of a position's row: its words, and what it posts when
    /// it is a button. Empty with nothing to close or no contract the desk
    /// knows, and words alone while an order to close it is on its way.
    #[must_use]
    pub fn cell(&self, held: Option<&Held>) -> (&'static str, Option<String>) {
        match held.and_then(|held| Some((held, self.look(held)?.1))) {
            None => ("", None),
            Some((_, true)) => (w::CLOSING, None),
            Some((held, false)) => (w::CLOSE, Some(format!("{PRESS}{}", held.key()))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        live::book::testing::{
            answer_for, crude_answer, engine_answer, later_book, later_futures_book,
        },
        order_gate::{Decision, Outcome, order_gate},
        practice_order::Ticket,
    };
    use flinttrade_core::codes::Mode;

    fn book() -> IdBook {
        IdBook::from_engine(&engine_answer())
    }

    fn held(symbol: &str, exchange: &str, product: &str, units: i64) -> Held {
        Held::new(symbol, exchange, product, units).expect("a position")
    }

    const CALL: &str = "NIFTY22DEC2626000CE";

    #[test]
    fn a_position_is_closed_by_the_other_side_in_its_own_product() {
        let order = |symbol, product, units| {
            let order = held(symbol, "NFO", product, units)
                .order(&book())
                .expect("an order");
            assert!(order.closes && order.at_market);
            let Intent::Trade {
                instrument,
                side,
                lots,
            } = order.intent;
            (instrument, side, lots, order.product)
        };
        let call = Instrument::nifty_call(26_000);
        assert_eq!(
            order(CALL, "NRML", 130),
            (call, Side::Sell, 2, Product::Nrml)
        );
        assert_eq!(order(CALL, "MIS", -65), (call, Side::Buy, 1, Product::Mis));
        assert_eq!(
            order("NIFTY29DEC26FUT", "NRML", -65),
            (Instrument::NIFTY_FUT, Side::Buy, 1, Product::Nrml)
        );
    }

    #[test]
    fn some_of_the_lots_can_be_closed_and_never_more_than_there_are() {
        let held = held(CALL, "NFO", "NRML", -195);
        assert_eq!(held.lot(&book()), Some(65));
        let order = held.part(&book(), 130).expect("an order");
        assert!(order.closes && order.at_market);
        assert!(matches!(
            order.intent,
            Intent::Trade {
                side: Side::Buy,
                lots: 2,
                ..
            }
        ));
        assert_eq!(held.part(&book(), 195), held.order(&book()));
        for units in [0, 64, 260] {
            assert_eq!(held.part(&book(), units), None, "{units}");
        }
    }

    #[test]
    fn a_brokers_position_goes_by_flinttrades_symbol_for_it() {
        let row = |contract, quantity: &str| AccountPosition {
            symbol: "NIFTY 26000 CE 22 DEC 26".to_owned(),
            contract,
            exchange: "NFO".to_owned(),
            product: "NRML".to_owned(),
            quantity: quantity.parse().expect("units"),
            average_price: None,
            last_price: None,
            realised: None,
            unrealised: None,
            pnl: None,
            currency: None,
        };
        let known = Some(CALL.to_owned());
        assert_eq!(
            Held::broker(&row(known.clone(), "-65.0")),
            Some(held(CALL, "NFO", "NRML", -65))
        );
        assert_eq!(Held::broker(&row(None, "65")), None);
        assert_eq!(Held::broker(&row(known.clone(), "0")), None);
        assert_eq!(Held::broker(&row(known, "0.5")), None);
    }

    #[test]
    fn a_share_is_closed_in_its_shares() {
        let mut book = book();
        book.take_contracts(&answer_for(
            "ITC",
            "NSE:INE154A01025",
            70_000,
            &["265"],
            1_600,
        ));
        let order = held("itc", "nse", "CNC", 7).order(&book).expect("an order");
        let Intent::Trade { side, lots, .. } = order.intent;
        assert_eq!((side, lots, order.product), (Side::Sell, 7, Product::Cnc));
    }

    #[test]
    fn a_commodity_is_closed_in_its_lots() {
        let mut book = book();
        book.take_contracts(&crude_answer());
        let position = held("CRUDEOIL18DEC26FUT", "MCX", "NRML", -200);
        let order = position.order(&book).expect("an order");
        let Intent::Trade { side, lots, .. } = order.intent;
        assert_eq!((side, lots, order.product), (Side::Buy, 2, Product::Nrml));
    }

    #[test]
    fn a_future_of_a_later_month_is_closed_as_itself() {
        let position = held("NIFTY26JAN27FUT", "NFO", "NRML", 130);
        // Not the nearest future, which is another contract.
        assert_eq!(position.order(&book()), None);
        assert_eq!(position.watched(Some(&book())), None);
        let book = later_futures_book();
        let order = position.order(&book).expect("an order");
        let Intent::Trade {
            instrument,
            side,
            lots,
        } = order.intent;
        assert_eq!((side, lots), (Side::Sell, 2));
        assert_eq!(instrument.symbol(), "NIFTY 26 Jan FUT");
        assert_eq!(position.watched(Some(&book)), Some(instrument));
        let near = held("NIFTY29DEC26FUT", "NFO", "NRML", 65);
        assert_eq!(near.watched(Some(&book)), Some(Instrument::NIFTY_FUT));
    }

    #[test]
    fn a_contract_the_desk_does_not_know_has_no_order() {
        for (symbol, exchange, units) in [
            // Another expiry of a strike the desk lists.
            ("NIFTY26JAN2726000CE", "NFO", 65),
            // Another exchange, part of a lot, and what is not a contract.
            (CALL, "BFO", 65),
            (CALL, "NFO", 70),
            ("NIFTY SOMETHING", "NFO", 65),
            ("GOLD05FEB27FUT", "MCX", 1),
        ] {
            assert_eq!(
                held(symbol, exchange, "NRML", units).order(&book()),
                None,
                "{symbol}"
            );
        }
        assert_eq!(Held::new(CALL, "NFO", "BO", 65), None);
        assert_eq!(Held::new(CALL, "NFO", "MIS", 0), None);
    }

    #[test]
    fn what_is_held_is_streamed_until_it_is_known_to_be_another_expiry() {
        let watched = |symbol, book: Option<&IdBook>| held(symbol, "NFO", "MIS", 65).watched(book);
        let call = Instrument::nifty_call(26_000);
        assert_eq!(watched(CALL, Some(&book())), Some(call));
        assert_eq!(watched("NIFTY26JAN2726000CE", Some(&book())), None);
        // One of a later expiry the engine lists is asked for, then known.
        let mut later = later_book(false);
        let symbol = "NIFTY29DEC2626000CE";
        let whole = held(symbol, "NFO", "MIS", 75);
        let shown = watched(symbol, Some(&later)).expect("asked for");
        assert_eq!(shown.symbol(), "NIFTY 29 Dec 26,000 CE");
        assert_eq!(held(symbol, "NFO", "MIS", 65).order(&later), None);
        later = later_book(true);
        assert_eq!(whole.watched(Some(&later)), Some(shown));
        let order = whole.order(&later).expect("order");
        assert!(matches!(order.intent, Intent::Trade { instrument, .. } if instrument == shown));
        assert_eq!(later.contract(shown).expect("contract").symbol, symbol);
        // Asked for first: showing it is what has its contracts read.
        let bank = watched("BANKNIFTY29DEC26FUT", Some(&book()));
        assert_eq!(bank.expect("asked for").symbol(), "BANKNIFTY 29 Dec FUT");
        // With nothing read yet, the day in its symbol is all there is.
        let unread = watched(CALL, None).expect("asked for");
        assert_eq!(unread.symbol(), "NIFTY 22 Dec 26,000 CE");
        assert_eq!(book().named(unread), call);
    }

    #[test]
    fn a_position_being_closed_has_no_button_until_it_is_read_again() {
        let held = held(CALL, "NFO", "MIS", 65);
        let book = book();
        let at = |second| {
            let time = time::Time::from_hms(10, 20, second).expect("time");
            IstDateTime::new(time::macros::date!(2026 - 12 - 15), time)
        };
        fn closer<'a>(book: &'a IdBook, account: &'a Account, read_at: IstDateTime) -> Closer<'a> {
            Closer {
                book: Some(book),
                account,
                read_at: Some(read_at),
            }
        }
        let mut account = Account::default();
        let button = (w::CLOSE, Some(format!("close:NFO:{CALL}:MIS")));
        assert_eq!(closer(&book, &account, at(0)).cell(Some(&held)), button);
        let order = closer(&book, &account, at(0))
            .order(&held)
            .expect("an order");
        let contract = book.contract(Instrument::nifty_call(26_000));
        let ticket = Ticket::new(&contract.expect("contract"), Side::Sell, 1, Decimal::TEN);
        let sent = order_gate(
            &order,
            Some(Mode::Practice),
            Ok(()),
            Ok(ticket),
            at(1),
            &mut account,
        );
        let Decision::Send { id, ticket } = sent else {
            panic!("sent");
        };
        assert!(ticket.exit_only);
        assert_eq!(
            closer(&book, &account, at(0)).cell(Some(&held)),
            (w::CLOSING, None)
        );
        assert_eq!(closer(&book, &account, at(0)).order(&held), None);
        // Refused: it can be pressed again at once.
        account.answer(id, Outcome::EngineRefused(String::new()), at(2));
        assert_eq!(closer(&book, &account, at(0)).cell(Some(&held)), button);
        // Nothing held, or no contracts named yet.
        assert_eq!(closer(&book, &account, at(0)).cell(None), ("", None));
        let blind = Closer {
            book: None,
            ..closer(&book, &account, at(0))
        };
        assert_eq!(blind.cell(Some(&held)), ("", None));
    }
}
