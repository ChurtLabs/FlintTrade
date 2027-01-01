//! The instrument model.
//!
//! An instrument is identified by its exchange segment and the exchange's
//! token for it ([`InstrumentId`]). Its expiry is a date, its strike and tick
//! are decimals, and its kind is one of a fixed list of codes
//! ([`InstrumentKind`]). Quantities follow MCX's three-part model, which also
//! covers NSE and BSE ([`LotTerms`]): the lot size, the price units in a lot,
//! and each broker's quantity convention, with dated revisions
//! ([`LotSchedule`]). Each instrument says how it settles
//! ([`SettlementKind`]).
//!
//! - [`index`]: the one table of index codes and their aliases.
//! - [`symbol`]: reading and writing contract symbols, canonical and
//!   exchange spellings.
//! - [`commodity`]: what each MCX contract is made of and how it ends.
//! - [`expiry`]: reading expiry dates.
//! - [`contracts`]: lookups over an in-memory table that the caller loads,
//!   and lot sizes reconciled from instrument-master rows.
//!
//! Nothing here downloads or stores a master: callers pass rows in.

pub mod commodity;
pub mod contracts;
pub mod expiry;
pub mod index;
pub mod symbol;

use rust_decimal::Decimal;
use time::Date;

use crate::codes::{Exchange, OptionKind, UnknownCode};

crate::codes::codes! {
    /// What an instrument is.
    InstrumentKind, "instrument kind" {
        /// A share, ETF or other cash-segment security.
        Equity => "EQ",
        /// An index: quoted, never traded.
        Index => "INDEX",
        /// A future.
        Future => "FUT",
        /// A call option.
        Call => "CE",
        /// A put option.
        Put => "PE",
    }
}

impl InstrumentKind {
    /// Call or put, for an option.
    #[must_use]
    pub const fn option_kind(self) -> Option<OptionKind> {
        match self {
            Self::Call => Some(OptionKind::Call),
            Self::Put => Some(OptionKind::Put),
            _ => None,
        }
    }

    /// Whether it is a future or an option.
    #[must_use]
    pub const fn is_derivative(self) -> bool {
        matches!(self, Self::Future | Self::Call | Self::Put)
    }
}

impl From<OptionKind> for InstrumentKind {
    fn from(kind: OptionKind) -> Self {
        match kind {
            OptionKind::Call => Self::Call,
            OptionKind::Put => Self::Put,
        }
    }
}

crate::codes::codes! {
    /// How a position settles at expiry, or how a cash trade settles.
    SettlementKind, "settlement kind" {
        /// Settled in money only.
        Cash => "CASH",
        /// Settled by delivering the underlying.
        Delivery => "DELIVERY",
    }
}

crate::codes::codes! {
    /// The market segment an exchange code belongs to.
    Segment, "segment" {
        /// Cash equity.
        Equity => "EQ",
        /// Equity futures and options.
        Derivatives => "FO",
        /// Currency derivatives.
        Currency => "CD",
        /// Commodities.
        Commodity => "COM",
        /// Indices (quote only).
        Index => "IDX",
    }
}

impl Segment {
    /// The segment `exchange` belongs to; `None` for crypto, which is none
    /// of these.
    #[must_use]
    pub const fn of(exchange: Exchange) -> Option<Self> {
        match exchange {
            Exchange::Nse | Exchange::Bse => Some(Self::Equity),
            Exchange::Nfo | Exchange::Bfo => Some(Self::Derivatives),
            Exchange::Cds | Exchange::Bcd => Some(Self::Currency),
            Exchange::Mcx | Exchange::Ncdex | Exchange::Nco => Some(Self::Commodity),
            Exchange::NseIndex
            | Exchange::BseIndex
            | Exchange::McxIndex
            | Exchange::GlobalIndex => Some(Self::Index),
            Exchange::Crypto => None,
        }
    }
}

crate::codes::codes! {
    /// Which side of zero a contract's price may lie.
    PriceSign, "price sign" {
        /// Above zero only: equity, indices, options, and futures outside
        /// the commodity segment.
        Positive => "POSITIVE",
        /// Any price, zero and below included: commodity futures. A
        /// commodity future can settle below zero, as MCX crude oil did on
        /// 20 April 2020.
        Any => "ANY",
    }
}

impl PriceSign {
    /// The price sign for a contract of `kind` on `exchange`: [`Self::Any`]
    /// for a future in the commodity segment (MCX, NCDEX, NCO), else
    /// [`Self::Positive`]. Options on commodity futures stay positive: a
    /// premium cannot go below zero.
    #[must_use]
    pub const fn of(exchange: Exchange, kind: InstrumentKind) -> Self {
        match (Segment::of(exchange), kind) {
            (Some(Segment::Commodity), InstrumentKind::Future) => Self::Any,
            _ => Self::Positive,
        }
    }

    /// Whether `price` is one this contract can trade at.
    #[must_use]
    pub fn allows(self, price: Decimal) -> bool {
        match self {
            Self::Positive => price > Decimal::ZERO,
            Self::Any => true,
        }
    }
}

crate::codes::codes! {
    /// Which spelling a contract symbol is written in; see [`symbol`].
    SymbolStyle, "symbol style" {
        /// FlintTrade's own: `NIFTY28MAR2420800CE`.
        Canonical => "CANONICAL",
        /// The exchange trading symbol: `NIFTY25APR24500CE`.
        Exchange => "EXCHANGE",
    }
}

crate::codes::codes! {
    /// How a broker counts an order's quantity.
    QuantityConvention, "quantity convention" {
        /// In lots: one means one lot.
        Lots => "LOTS",
        /// In units of the underlying: one lot is the lot size.
        Units => "UNITS",
    }
}

/// Why an instrument value was refused. A diagnostic for logs, not UI text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstrumentError {
    /// A code was not recognised.
    UnknownCode(UnknownCode),
    /// The symbol is not a contract in that spelling.
    BadSymbol {
        /// The spelling tried.
        style: SymbolStyle,
        /// The symbol as given.
        symbol: String,
    },
    /// No allowed format reads the expiry.
    BadExpiry {
        /// The text as given.
        value: String,
    },
    /// A field breaks a rule of the model.
    Invalid {
        /// The field.
        field: &'static str,
        /// The rule it breaks.
        reason: &'static str,
    },
    /// The masters give one contract two lot sizes.
    LotConflict {
        /// The underlying.
        underlying: String,
        /// The contract's expiry, if it has one.
        expiry: Option<Date>,
    },
    /// A broker quantity in units is not a whole number of lots.
    NotWholeLots {
        /// The broker's quantity.
        quantity: u64,
        /// The lot size.
        lot_size: u64,
    },
}

impl std::error::Error for InstrumentError {}

impl std::fmt::Display for InstrumentError {
    // A diagnostic for logs and errors, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCode(error) => write!(f, "{error}"),
            Self::BadSymbol { style, symbol } => {
                write!(f, "{symbol:?} is not a {} contract symbol", style.code())
            }
            Self::BadExpiry { value } => write!(f, "invalid expiry date {value:?}"),
            Self::Invalid { field, reason } => write!(f, "invalid {field}: {reason}"),
            Self::LotConflict { underlying, expiry } => match expiry {
                Some(expiry) => write!(
                    f,
                    "masters disagree on the lot size for {underlying} {expiry}"
                ),
                None => write!(
                    f,
                    "masters disagree on the lot size for {underlying} undated"
                ),
            },
            Self::NotWholeLots { quantity, lot_size } => {
                write!(
                    f,
                    "quantity {quantity} is not a multiple of the lot size {lot_size}"
                )
            }
        }
    }
}

impl From<UnknownCode> for InstrumentError {
    fn from(error: UnknownCode) -> Self {
        Self::UnknownCode(error)
    }
}

/// An instrument's identity: the exchange segment and the exchange's token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstrumentId {
    exchange: Exchange,
    token: String,
}

impl InstrumentId {
    /// The id for `token` on `exchange`.
    ///
    /// # Errors
    ///
    /// [`InstrumentError::Invalid`] for an empty token or one with
    /// surrounding or inner whitespace.
    pub fn new(exchange: Exchange, token: &str) -> Result<Self, InstrumentError> {
        if token.is_empty() || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(InstrumentError::Invalid {
                field: "token",
                reason: "a token is a non-empty word",
            });
        }
        Ok(Self {
            exchange,
            token: token.to_owned(),
        })
    }

    /// The exchange segment.
    #[must_use]
    pub const fn exchange(&self) -> Exchange {
        self.exchange
    }

    /// The exchange's token.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }
}

/// How quantities and prices of a contract relate, from one date on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotTerms {
    /// Units of the underlying in one lot: 75 shares, 100 barrels, 1 kg.
    pub lot_size: u64,
    /// Price units in one lot, so a lot is worth price × this. Equal to the
    /// lot size where the price is per unit (NSE and BSE); on MCX the price
    /// may be quoted per 10 g or per 100 kg, so it differs (gold: lot 1 kg,
    /// price per 10 g, 100 price units).
    pub price_units_per_lot: Decimal,
}

impl LotTerms {
    /// Terms where the price is per unit of the lot.
    #[must_use]
    pub fn per_unit(lot_size: u64) -> Self {
        Self {
            lot_size,
            price_units_per_lot: Decimal::from(lot_size),
        }
    }

    fn check(&self) -> Result<(), InstrumentError> {
        if self.lot_size == 0 {
            return Err(InstrumentError::Invalid {
                field: "lot_size",
                reason: "a lot holds at least one unit",
            });
        }
        if self.price_units_per_lot <= Decimal::ZERO {
            return Err(InstrumentError::Invalid {
                field: "price_units_per_lot",
                reason: "a lot holds a positive number of price units",
            });
        }
        Ok(())
    }

    /// The quantity a broker with `convention` expects for `lots` lots;
    /// `None` if it overflows.
    #[must_use]
    pub const fn broker_quantity(&self, lots: u64, convention: QuantityConvention) -> Option<u64> {
        match convention {
            QuantityConvention::Lots => Some(lots),
            QuantityConvention::Units => lots.checked_mul(self.lot_size),
        }
    }

    /// The lots in a broker's `quantity` under `convention`.
    ///
    /// # Errors
    ///
    /// [`InstrumentError::NotWholeLots`] when a quantity in units is not a
    /// multiple of the lot size.
    pub const fn lots_from_broker(
        &self,
        quantity: u64,
        convention: QuantityConvention,
    ) -> Result<u64, InstrumentError> {
        match convention {
            QuantityConvention::Lots => Ok(quantity),
            QuantityConvention::Units => {
                if self.lot_size == 0 || !quantity.is_multiple_of(self.lot_size) {
                    Err(InstrumentError::NotWholeLots {
                        quantity,
                        lot_size: self.lot_size,
                    })
                } else {
                    Ok(quantity / self.lot_size)
                }
            }
        }
    }

    /// What `lots` lots are worth at `price`; `None` if it overflows.
    #[must_use]
    pub fn value(&self, price: Decimal, lots: u64) -> Option<Decimal> {
        price
            .checked_mul(Decimal::from(lots))?
            .checked_mul(self.price_units_per_lot)
    }
}

/// [`LotTerms`] that apply from `effective_from` until the next revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotRevision {
    /// The first day these terms apply.
    pub effective_from: Date,
    /// The terms.
    pub terms: LotTerms,
}

/// An instrument's lot terms over time, oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LotSchedule(Vec<LotRevision>);

impl LotSchedule {
    /// A schedule from its revisions.
    ///
    /// # Errors
    ///
    /// [`InstrumentError::Invalid`] when the dates are not strictly
    /// increasing or a revision's terms are not positive.
    pub fn new(revisions: Vec<LotRevision>) -> Result<Self, InstrumentError> {
        for revision in &revisions {
            revision.terms.check()?;
        }
        if revisions
            .windows(2)
            .any(|pair| pair[0].effective_from >= pair[1].effective_from)
        {
            return Err(InstrumentError::Invalid {
                field: "lots",
                reason: "revisions run oldest first, one per date",
            });
        }
        Ok(Self(revisions))
    }

    /// One set of terms with no end.
    #[must_use]
    pub fn fixed(effective_from: Date, terms: LotTerms) -> Self {
        Self(vec![LotRevision {
            effective_from,
            terms,
        }])
    }

    /// The revisions, oldest first.
    #[must_use]
    pub fn revisions(&self) -> &[LotRevision] {
        &self.0
    }

    /// The terms in force on `day`; `None` before the first revision.
    #[must_use]
    pub fn on(&self, day: Date) -> Option<&LotTerms> {
        self.0
            .iter()
            .rev()
            .find(|revision| revision.effective_from <= day)
            .map(|revision| &revision.terms)
    }
}

/// One broker's quantity convention for an instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerQuantity {
    /// The broker's code, as FlintTrade names brokers.
    pub broker: String,
    /// How that broker counts quantity.
    pub convention: QuantityConvention,
}

/// A listed instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instrument {
    /// Exchange segment and token.
    pub id: InstrumentId,
    /// The trading symbol as listed.
    pub symbol: String,
    /// The underlying code; an equity or index is its own underlying.
    pub underlying: String,
    /// What it is.
    pub kind: InstrumentKind,
    /// The last trading day, for a future or option.
    pub expiry: Option<Date>,
    /// The strike, for an option.
    pub strike: Option<Decimal>,
    /// The smallest price step.
    pub tick_size: Decimal,
    /// How it settles; `None` for an index, which is never traded.
    pub settlement: Option<SettlementKind>,
    /// Lot terms over time; empty for an index.
    pub lots: LotSchedule,
    /// How each broker counts its quantity.
    pub broker_quantities: Vec<BrokerQuantity>,
}

impl Instrument {
    /// Checks the instrument against the model's rules.
    ///
    /// # Errors
    ///
    /// [`InstrumentError::Invalid`] naming the first field that breaks one:
    /// NSE and BSE cash hold only equity, index segments only indices, and
    /// derivative segments only futures and options; options need an expiry
    /// and a positive strike, futures no strike and, but for a crypto
    /// perpetual, an expiry; the tick is positive; a traded instrument has lot terms and a settlement kind.
    pub fn validate(&self) -> Result<(), InstrumentError> {
        let invalid = |field, reason| Err(InstrumentError::Invalid { field, reason });
        let exchange = self.id.exchange;
        if self.symbol.trim().is_empty() || self.symbol.trim() != self.symbol {
            return invalid("symbol", "a symbol is non-empty and trimmed");
        }
        if self.underlying.trim().is_empty() {
            return invalid("underlying", "an underlying is non-empty");
        }
        let allowed = match exchange {
            Exchange::Nse | Exchange::Bse => self.kind == InstrumentKind::Equity,
            _ if exchange.is_quote_only() => self.kind == InstrumentKind::Index,
            _ => self.kind.is_derivative(),
        };
        if !allowed {
            return invalid("kind", "this exchange segment does not list this kind");
        }
        match self.kind {
            InstrumentKind::Call | InstrumentKind::Put => {
                if self.expiry.is_none() {
                    return invalid("expiry", "an option has an expiry");
                }
                if self.strike.is_none_or(|strike| strike <= Decimal::ZERO) {
                    return invalid("strike", "an option has a positive strike");
                }
            }
            InstrumentKind::Future => {
                // A crypto perpetual is a future that never ends.
                if self.expiry.is_none() && exchange != Exchange::Crypto {
                    return invalid("expiry", "a future has an expiry");
                }
                if self.strike.is_some() {
                    return invalid("strike", "a future has no strike");
                }
            }
            InstrumentKind::Equity | InstrumentKind::Index => {
                if self.expiry.is_some() || self.strike.is_some() {
                    return invalid("expiry", "only futures and options expire");
                }
            }
        }
        if self.tick_size <= Decimal::ZERO {
            return invalid("tick_size", "the tick is positive");
        }
        if self.kind == InstrumentKind::Index {
            if self.settlement.is_some() || !self.lots.revisions().is_empty() {
                return invalid("settlement", "an index is not traded");
            }
        } else {
            if self.settlement.is_none() {
                return invalid("settlement", "a traded instrument says how it settles");
            }
            if self.lots.revisions().is_empty() {
                return invalid("lots", "a traded instrument has lot terms");
            }
        }
        let mut brokers: Vec<&str> = self
            .broker_quantities
            .iter()
            .map(|entry| entry.broker.as_str())
            .collect();
        brokers.sort_unstable();
        if brokers.windows(2).any(|pair| pair[0] == pair[1]) {
            return invalid("broker_quantities", "one convention per broker");
        }
        Ok(())
    }

    /// The lot terms in force on `day`.
    #[must_use]
    pub fn lot_terms(&self, day: Date) -> Option<&LotTerms> {
        self.lots.on(day)
    }

    /// Which side of zero this instrument's price may lie
    /// ([`PriceSign::of`]).
    #[must_use]
    pub const fn price_sign(&self) -> PriceSign {
        PriceSign::of(self.id.exchange, self.kind)
    }

    /// How `broker` counts this instrument's quantity, if known.
    #[must_use]
    pub fn quantity_convention(&self, broker: &str) -> Option<QuantityConvention> {
        self.broker_quantities
            .iter()
            .find(|entry| entry.broker == broker)
            .map(|entry| entry.convention)
    }

    /// Whether `price` is a whole number of ticks.
    #[must_use]
    pub fn is_on_tick(&self, price: Decimal) -> bool {
        self.tick_size > Decimal::ZERO
            && price
                .checked_rem(self.tick_size)
                .is_some_and(|rest| rest.is_zero())
    }
}

/// The usual settlement on NSE and BSE, where it follows from the segment:
/// cash equity is delivered, index derivatives settle in cash, stock
/// derivatives are delivered, currency derivatives settle in cash.
///
/// `None` where each contract's own specification decides (commodities) or
/// nothing settles (indices).
#[must_use]
pub fn usual_settlement(exchange: Exchange, underlying: &str) -> Option<SettlementKind> {
    match exchange {
        Exchange::Nse | Exchange::Bse => Some(SettlementKind::Delivery),
        Exchange::Nfo | Exchange::Bfo => Some(if index::resolve_index(underlying).is_some() {
            SettlementKind::Cash
        } else {
            SettlementKind::Delivery
        }),
        Exchange::Cds | Exchange::Bcd => Some(SettlementKind::Cash),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn dec(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    fn gold() -> Instrument {
        Instrument {
            id: InstrumentId::new(Exchange::Mcx, "454818").unwrap(),
            symbol: "GOLD26FEBFUT".into(),
            underlying: "GOLD".into(),
            kind: InstrumentKind::Future,
            expiry: Some(date!(2026 - 02 - 05)),
            strike: None,
            tick_size: dec("1"),
            settlement: Some(SettlementKind::Delivery),
            lots: LotSchedule::fixed(
                date!(2025 - 12 - 01),
                LotTerms {
                    lot_size: 1,
                    price_units_per_lot: dec("100"),
                },
            ),
            broker_quantities: vec![
                BrokerQuantity {
                    broker: "a".into(),
                    convention: QuantityConvention::Lots,
                },
                BrokerQuantity {
                    broker: "b".into(),
                    convention: QuantityConvention::Units,
                },
            ],
        }
    }

    #[test]
    fn only_commodity_futures_may_price_below_zero() {
        assert_eq!(gold().price_sign(), PriceSign::Any);
        for exchange in [Exchange::Mcx, Exchange::Ncdex, Exchange::Nco] {
            assert_eq!(
                PriceSign::of(exchange, InstrumentKind::Future),
                PriceSign::Any
            );
            for kind in [InstrumentKind::Call, InstrumentKind::Put] {
                assert_eq!(PriceSign::of(exchange, kind), PriceSign::Positive);
            }
        }
        for exchange in [
            Exchange::Nfo,
            Exchange::Bfo,
            Exchange::Cds,
            Exchange::Bcd,
            Exchange::Crypto,
        ] {
            assert_eq!(
                PriceSign::of(exchange, InstrumentKind::Future),
                PriceSign::Positive
            );
        }
        assert_eq!(
            PriceSign::of(Exchange::Nse, InstrumentKind::Equity),
            PriceSign::Positive
        );
        assert_eq!(
            PriceSign::of(Exchange::McxIndex, InstrumentKind::Index),
            PriceSign::Positive
        );
        assert!(PriceSign::Any.allows(dec("-37.63")));
        assert!(PriceSign::Any.allows(Decimal::ZERO));
        assert!(!PriceSign::Positive.allows(Decimal::ZERO));
        assert!(!PriceSign::Positive.allows(dec("-0.05")));
        assert!(PriceSign::Positive.allows(dec("0.05")));
    }

    #[test]
    fn mcx_gold_values_a_lot_at_one_hundred_price_units() {
        let gold = gold();
        gold.validate().unwrap();
        let terms = gold.lot_terms(date!(2026 - 01 - 10)).unwrap();
        assert_eq!(terms.value(dec("72000"), 2), Some(dec("14400000")));
        assert_eq!(terms.broker_quantity(3, QuantityConvention::Lots), Some(3));
        assert_eq!(
            gold.quantity_convention("b"),
            Some(QuantityConvention::Units)
        );
        assert!(gold.lot_terms(date!(2025 - 11 - 30)).is_none());
    }

    #[test]
    fn units_must_be_whole_lots() {
        let terms = LotTerms::per_unit(75);
        assert_eq!(
            terms.lots_from_broker(150, QuantityConvention::Units),
            Ok(2)
        );
        assert_eq!(
            terms.lots_from_broker(100, QuantityConvention::Units),
            Err(InstrumentError::NotWholeLots {
                quantity: 100,
                lot_size: 75
            })
        );
        assert_eq!(terms.lots_from_broker(4, QuantityConvention::Lots), Ok(4));
    }

    #[test]
    fn schedule_picks_the_revision_in_force() {
        let schedule = LotSchedule::new(vec![
            LotRevision {
                effective_from: date!(2025 - 01 - 01),
                terms: LotTerms::per_unit(75),
            },
            LotRevision {
                effective_from: date!(2025 - 12 - 31),
                terms: LotTerms::per_unit(65),
            },
        ])
        .unwrap();
        assert_eq!(schedule.on(date!(2025 - 12 - 30)).unwrap().lot_size, 75);
        assert_eq!(schedule.on(date!(2025 - 12 - 31)).unwrap().lot_size, 65);
        assert!(LotSchedule::new(vec![schedule.revisions()[1], schedule.revisions()[0]]).is_err());
        assert!(
            LotSchedule::new(vec![LotRevision {
                effective_from: date!(2025 - 01 - 01),
                terms: LotTerms::per_unit(0),
            }])
            .is_err()
        );
    }

    #[test]
    fn validation_follows_the_segment() {
        let mut equity = gold();
        equity.id = InstrumentId::new(Exchange::Nse, "11536").unwrap();
        equity.symbol = "ACE".into();
        equity.underlying = "ACE".into();
        equity.expiry = None;
        assert!(equity.validate().is_err(), "a future on NSE cash");
        equity.kind = InstrumentKind::Equity;
        equity.validate().unwrap();
        equity.kind = InstrumentKind::Call;
        assert!(equity.validate().is_err(), "an option on NSE cash");

        let mut option = gold();
        option.kind = InstrumentKind::Put;
        assert!(option.validate().is_err(), "no strike");
        option.strike = Some(dec("70000"));
        option.validate().unwrap();
        option.tick_size = Decimal::ZERO;
        assert!(option.validate().is_err());

        let mut duplicated = gold();
        duplicated.broker_quantities[1].broker = "a".into();
        assert!(duplicated.validate().is_err());
    }

    #[test]
    fn ticks_and_settlement() {
        let mut instrument = gold();
        instrument.tick_size = dec("0.05");
        assert!(instrument.is_on_tick(dec("101.35")));
        assert!(!instrument.is_on_tick(dec("101.32")));
        assert_eq!(
            usual_settlement(Exchange::Nfo, "NIFTY"),
            Some(SettlementKind::Cash)
        );
        assert_eq!(
            usual_settlement(Exchange::Nfo, "RELIANCE"),
            Some(SettlementKind::Delivery)
        );
        assert_eq!(
            usual_settlement(Exchange::Nse, "ACE"),
            Some(SettlementKind::Delivery)
        );
        assert_eq!(usual_settlement(Exchange::Mcx, "GOLD"), None);
    }

    #[test]
    fn segments() {
        assert_eq!(Segment::of(Exchange::Nco), Some(Segment::Commodity));
        assert_eq!(Segment::of(Exchange::McxIndex), Some(Segment::Index));
        assert_eq!(Segment::of(Exchange::Crypto), None);
    }

    #[test]
    fn tokens_are_words() {
        assert!(InstrumentId::new(Exchange::Nfo, "").is_err());
        assert!(InstrumentId::new(Exchange::Nfo, " 1").is_err());
        assert_eq!(
            InstrumentId::new(Exchange::Nfo, "35003").unwrap().token(),
            "35003"
        );
    }
}
