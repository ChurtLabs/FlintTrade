//! Exits a broker keeps for days: a stop, a target, or the two as a pair, of
//! which the broker sends the one whose price comes first.
//!
//! A day's stop rests at the exchange and ends with the day. One kept by the
//! broker waits there, up to a year, whether or not FlintTrade runs. Brokers
//! call it a GTT order, a forever order or a smart order.
//!
//! None of them checks, when it fires, that the position is still open: a
//! kept exit that outlives its position opens one the other way. So one is
//! only ever placed for units that are held and that nothing else already
//! waits to close, and it has to go when its position does.
//!
//! It travels as an ordinary signed order of variety `gtt` that is marked
//! exit-only: a stop is an `SL` with its trigger and limit price, a target a
//! `LIMIT` at its price, and a pair an `SL` that also names a target price.

use flinttrade_core::accounts::book::Book;
use flinttrade_core::brokers::Broker as BrokerId;
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::account::{Call, ReadError};
use crate::error::WriteError;
use crate::gated::PlaceFields;
use crate::number::{parse_decimal, whole};
use crate::signin::BrokerSession;

/// The variety a kept exit is signed with.
pub const VARIETY: &str = "gtt";

/// The variety a cancel names one by. Each broker has its own books for
/// them, so its adapter says which that is.
pub const CANCEL_VARIETY: &str = "kept";

/// The variety of an entry that goes with its stop and target in one order.
pub const WHOLE_VARIETY: &str = "super";

/// What the id of a stop and target that came with an entry starts with. The
/// broker knows them by their entry's id, in a book of their own.
const WITH_ENTRY: &str = "super-";

/// The id [`KeptReads::kept`] lists the stop and target of the entry `id` by.
#[must_use]
pub fn with_entry_id(id: &str) -> String {
    format!("{WITH_ENTRY}{id}")
}

/// The entry whose stop and target `id` names, if it names such a pair.
pub(crate) fn entry_of(id: &str) -> Option<&str> {
    id.strip_prefix(WITH_ENTRY)
}

/// A stop: the price that wakes it, and the worst price it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Stop {
    /// The price that wakes it.
    pub trigger: Decimal,
    /// The limit price of the order it then sends.
    pub limit: Decimal,
}

/// An exit to be kept at the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptExit {
    /// The exchange.
    pub exchange: Exchange,
    /// The side that closes the position.
    pub side: Side,
    /// The position's product.
    pub product: Product,
    /// Units.
    pub quantity: u64,
    /// The stop.
    pub stop: Option<Stop>,
    /// The price profit is taken at.
    pub target: Option<Decimal>,
}

impl KeptExit {
    /// Reads a kept exit from a signed order's fields.
    ///
    /// # Errors
    ///
    /// [`WriteError`] for an order that is not one: not marked exit-only, an
    /// intraday product, a type other than `SL` or `LIMIT`, a price missing,
    /// or a stop, its limit and a target in the wrong order.
    pub fn read(order: &PlaceFields) -> Result<Self, WriteError> {
        if !order.variety.trim().eq_ignore_ascii_case(VARIETY) || !order.exit_only {
            return Err(WriteError::VarietyRefused);
        }
        let exchange =
            Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
        let side =
            Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
        let product = Product::from_code(&order.product.to_uppercase())
            .map_err(|_| WriteError::UnsupportedProduct)?;
        if product == Product::Mis {
            return Err(WriteError::UnsupportedProduct);
        }
        if whole(&order.disclosed_quantity, 0) != Some(0) {
            return Err(WriteError::BadDisclosedQuantity);
        }
        if order.market_protection.is_some() {
            return Err(WriteError::MarketProtectionRefused);
        }
        if order.validity.is_some() {
            return Err(WriteError::UnsupportedValidity);
        }
        let price = |text: &str| {
            let price = parse_decimal(text).filter(|price| *price >= Decimal::ZERO);
            price.ok_or(WriteError::BadPrice)
        };
        let (limit, trigger) = (price(&order.price)?, price(&order.trigger_price)?);
        let target = Some(price(&order.target_price)?).filter(|price| !price.is_zero());
        if !price(&order.stop_loss_price)?.is_zero() || limit.is_zero() {
            return Err(WriteError::BadPrice);
        }
        let kind = OrderType::from_code(&order.pricetype.trim().to_uppercase());
        let (stop, target) = match kind {
            Ok(OrderType::StopLimit) => (Some(Stop { trigger, limit }), target),
            Ok(OrderType::Limit) if trigger.is_zero() && target.is_none() => (None, Some(limit)),
            _ => return Err(WriteError::UnknownOrderType),
        };
        let kept = Self {
            exchange,
            side,
            product,
            quantity: whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?,
            stop,
            target,
        };
        let in_order = kept.stop.is_none_or(|stop| {
            !stop.trigger.is_zero()
                && !kept.better(stop.limit, stop.trigger)
                && kept
                    .target
                    .is_none_or(|target| kept.better(target, stop.trigger))
        });
        in_order.then_some(kept).ok_or(WriteError::BadPrice)
    }

    /// Whether `price` closes the position for more than `than` does.
    fn better(&self, price: Decimal, than: Decimal) -> bool {
        match self.side {
            Side::Sell => price > than,
            Side::Buy => price < than,
        }
    }

    /// Whether the exit still waits at the price `last`: neither its stop nor
    /// its target is there already, so that it would not fire at once.
    #[must_use]
    pub fn waits_at(&self, last: Decimal) -> bool {
        self.stop.is_none_or(|stop| self.better(last, stop.trigger))
            && self.target.is_none_or(|target| self.better(target, last))
    }

    /// Whether it may be left with a broker now, at the price `last`: it
    /// fires as one order, which nobody splits, so it is for no more than the
    /// exchange's `most`, and it must not fire at once.
    pub(crate) fn may_go(&self, last: Decimal, most: Option<u64>) -> Result<(), WriteError> {
        if most.is_some_and(|most| self.quantity > most) {
            return Err(WriteError::BadQuantity);
        }
        if last <= Decimal::ZERO || !self.waits_at(last) {
            return Err(WriteError::BadPrice);
        }
        Ok(())
    }
}

/// What a broker's kept exits can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Keeps {
    /// A stop or a target, by itself.
    pub one: bool,
    /// A stop and a target of which only one fires.
    pub pair: bool,
    /// Whether a stop's limit price can be other than its trigger. Where it
    /// cannot, a price that falls through the stop leaves the order waiting.
    pub own_limit: bool,
    /// An entry with its stop and target in one order, and a stop that then
    /// follows the price ([`WHOLE_VARIETY`]).
    pub with_entry: bool,
}

/// What `broker` keeps through its API, as far as FlintTrade has it.
#[must_use]
pub const fn keeps(broker: BrokerId) -> Keeps {
    match broker {
        BrokerId::Dhan => Keeps {
            one: true,
            pair: true,
            own_limit: true,
            with_entry: true,
        },
        BrokerId::Zerodha | BrokerId::TradeSmart => Keeps {
            one: true,
            pair: true,
            own_limit: true,
            with_entry: false,
        },
        // Upstox takes a pair only together with the entry it closes.
        BrokerId::Upstox => Keeps {
            one: true,
            pair: false,
            own_limit: false,
            with_entry: false,
        },
        _ => Keeps {
            one: false,
            pair: false,
            own_limit: false,
            with_entry: false,
        },
    }
}

/// An order waiting at the broker for its price, for days if need be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kept {
    /// The broker's id for it.
    pub id: String,
    /// The broker's trading symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: Exchange,
    /// The broker's own key for the instrument.
    pub instrument: String,
    /// The side.
    pub side: Side,
    /// The product.
    pub product: Product,
    /// Units.
    pub quantity: Decimal,
    /// The prices that wake it, the lower first.
    pub triggers: Vec<Decimal>,
    /// When it ends, in Indian time: `2027-12-30 00:00:00`.
    pub expires_at: Option<String>,
    /// For the stop and target an entry brought along: the units that entry
    /// may still fill. `quantity` is what filled of it and is not closed yet.
    pub entry_left: Option<Decimal>,
}

/// Reading what a broker keeps for an account.
pub trait KeptReads: Send + Sync {
    /// The orders that still wait. A broker FlintTrade cannot ask answers
    /// [`ReadError::Unsupported`], never an empty list.
    fn kept<'a>(&'a self, _session: &'a BrokerSession) -> Call<'a, Book<Kept>, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

/// The orders of a book whose rows each hold any number of them.
pub(crate) fn flat<I: IntoIterator<Item = Kept>>(book: Book<I>) -> Book<Kept> {
    Book {
        rows: book.rows.into_iter().flatten().collect(),
        unread: book.unread,
    }
}

/// A book whose rows of one id are the legs of one pair, put together.
pub(crate) fn one_each(book: Book<Kept>) -> Book<Kept> {
    let mut rows: Vec<Kept> = Vec::with_capacity(book.rows.len());
    for leg in book.rows {
        if let Some(pair) = rows.iter_mut().find(|kept| kept.id == leg.id) {
            // Only one leg ever fires.
            pair.quantity = pair.quantity.max(leg.quantity);
            pair.triggers.extend(leg.triggers);
            pair.triggers.sort_unstable();
        } else {
            rows.push(leg);
        }
    }
    Book {
        rows,
        unread: book.unread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn fields() -> PlaceFields {
        PlaceFields {
            symbol: "SBIN".to_owned(),
            action: "SELL".to_owned(),
            exchange: "NSE".to_owned(),
            product: "CNC".to_owned(),
            pricetype: "SL".to_owned(),
            quantity: "10".to_owned(),
            price: "694.50".to_owned(),
            trigger_price: "695".to_owned(),
            disclosed_quantity: "0".to_owned(),
            variety: "gtt".to_owned(),
            validity: None,
            market_protection: None,
            stop_loss_price: "0".to_owned(),
            target_price: "0".to_owned(),
            trailing_jump: "0".to_owned(),
            exit_only: true,
        }
    }

    #[test]
    fn a_stop_a_target_and_a_pair_are_read() {
        let stop = Some(Stop {
            trigger: d("695"),
            limit: d("694.5"),
        });
        let read = KeptExit::read(&fields()).expect("a stop");
        assert_eq!((read.stop, read.target), (stop, None));
        let mut pair = fields();
        pair.target_price = "760".to_owned();
        let read = KeptExit::read(&pair).expect("a pair");
        assert_eq!((read.stop, read.target), (stop, Some(d("760"))));
        let mut target = fields();
        target.pricetype = "LIMIT".to_owned();
        target.price = "760".to_owned();
        target.trigger_price = "0".to_owned();
        let read = KeptExit::read(&target).expect("a target");
        assert_eq!((read.stop, read.target), (None, Some(d("760"))));
    }

    #[test]
    fn it_waits_only_between_its_prices() {
        let mut pair = fields();
        pair.target_price = "760".to_owned();
        let pair = KeptExit::read(&pair).expect("a pair");
        for (last, waits) in [
            ("694", false),
            ("695", false),
            ("695.05", true),
            ("760", false),
        ] {
            assert_eq!(pair.waits_at(d(last)), waits, "{last}");
        }
        let mut short = fields();
        short.action = "BUY".to_owned();
        short.product = "NRML".to_owned();
        short.exchange = "NFO".to_owned();
        short.price = "121".to_owned();
        short.trigger_price = "120".to_owned();
        let short = KeptExit::read(&short).expect("a stop above");
        assert!(short.waits_at(d("119")) && !short.waits_at(d("120")));
    }

    #[test]
    fn what_is_not_a_kept_exit_is_refused() {
        type Change = fn(&mut PlaceFields);
        let cases: [(WriteError, Change); 12] = [
            (WriteError::VarietyRefused, |o| o.exit_only = false),
            (WriteError::VarietyRefused, |o| o.variety = "regular".into()),
            (WriteError::UnsupportedProduct, |o| o.product = "MIS".into()),
            (WriteError::UnknownOrderType, |o| {
                o.pricetype = "MARKET".into();
            }),
            (WriteError::UnknownOrderType, |o| {
                o.pricetype = "SL-M".into();
            }),
            // A target that also names a trigger says two things.
            (WriteError::UnknownOrderType, |o| {
                o.pricetype = "LIMIT".into();
            }),
            (WriteError::BadPrice, |o| o.price = "0".into()),
            (WriteError::BadPrice, |o| o.trigger_price = "0".into()),
            // A sale's limit above its trigger could rest unfilled at once.
            (WriteError::BadPrice, |o| o.price = "696".into()),
            (WriteError::BadPrice, |o| o.target_price = "690".into()),
            (WriteError::BadQuantity, |o| o.quantity = "0".into()),
            (WriteError::UnsupportedValidity, |o| {
                o.validity = Some("IOC".into());
            }),
        ];
        for (index, (refusal, change)) in cases.into_iter().enumerate() {
            let mut order = fields();
            change(&mut order);
            assert_eq!(KeptExit::read(&order), Err(refusal), "case {index}");
        }
    }
}
