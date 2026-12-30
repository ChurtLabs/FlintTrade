//! TradeSmart's order requests, as the SDK's parameters, and what its
//! refusals mean.
//!
//! - An order names its contract by exchange and trading symbol
//!   (`NIFTY29DEC26C26000`), not by the token its books use.
//! - TradeSmart does not split an order over the exchange's freeze quantity,
//!   so an exit is split here ([`pieces`]).
//! - It takes a market protection figure, but does not say what the figure
//!   counts, so market orders go without one.

use std::collections::BTreeMap;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::tradesmart::{EXCHANGES, from_tradesmart_key};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::safety::gate::Value as GateValue;
use rust_decimal::Decimal;
use tradesmart::{
    ApiError, Error, GttAlertType, ModifyOrderParams, OcoLeg, PlaceGttParams, PlaceOcoParams,
    PlaceOrderParams, Price, Validity,
};

use super::account::exchange_of;
use crate::error::WriteError;
use crate::gated::PlaceFields;
use crate::kept::KeptExit;
use crate::number::{parse_decimal, whole};
use crate::split::pieces;
use crate::transport::TransportError;

/// TradeSmart documents no longest tag, so FlintTrade keeps to Kite's.
const TAG_LENGTH: usize = 20;
/// TradeSmart gives no error codes.
const NOT_OK: &str = "Not_Ok";
/// The tag of an exit left with TradeSmart, which must have one.
const KEPT_TAG: &str = "FlintTrade";

/// What a cancel has to know of an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Variety {
    /// An order of its own.
    Regular,
    /// The exit leg of a cover order, which goes at the market when ended.
    Cover,
    /// The exit leg of a bracket order.
    Bracket,
    /// A resting trigger.
    Gtt,
    /// A resting pair of triggers, of which one cancels the other.
    Oco,
}

impl Variety {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Regular => "regular",
            Self::Cover => "co",
            Self::Bracket => "bo",
            Self::Gtt => "gtt",
            Self::Oco => "oco",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [
            Self::Regular,
            Self::Cover,
            Self::Bracket,
            Self::Gtt,
            Self::Oco,
        ]
        .into_iter()
        .find(|variety| variety.code() == code)
    }
}

/// An exit to be left with TradeSmart.
#[derive(Debug, Clone)]
pub(super) enum KeptRequest {
    /// A stop or a target.
    One(PlaceGttParams),
    /// Both, of which one fires.
    Pair(PlaceOcoParams),
}

/// The alert that leaves `exit` with TradeSmart, on the contract it names
/// `key` and `symbol`.
///
/// # Errors
///
/// [`WriteError`] for what TradeSmart could not take.
pub(super) fn kept(exit: &KeptExit, key: &str, symbol: &str) -> Result<KeptRequest, WriteError> {
    // Its SDK names no margin-funded product for one.
    if !matches!(exit.product, Product::Cnc | Product::Nrml) {
        return Err(WriteError::UnsupportedProduct);
    }
    if !matches!(
        exit.exchange,
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo
    ) {
        return Err(WriteError::UnsupportedExchange);
    }
    let named = from_tradesmart_key(key).map_err(|_| WriteError::InstrumentUnresolved)?;
    if named.0 != exit.exchange {
        return Err(WriteError::InstrumentUnresolved);
    }
    let exchange = exchange_of(exit.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    let quantity = i64::try_from(exit.quantity).map_err(|_| WriteError::BadQuantity)?;
    let (side, product) = (side_of(exit.side), product_of(exit.product));
    let price = |price: Decimal| Price::from(price.normalize());
    if let (Some(stop), Some(target)) = (exit.stop, exit.target) {
        let leg = |trigger, limit| {
            OcoLeg::new()
                .trigger_value(price(trigger))
                .price(price(limit))
        };
        let (stop, target) = (leg(stop.trigger, stop.limit), leg(target, target));
        let pair = PlaceOcoParams::new(exchange, symbol, side, quantity, product, stop, target);
        return Ok(KeptRequest::Pair(pair.tag(KEPT_TAG)));
    }
    let (trigger, limit, falls) = match (exit.stop, exit.target) {
        (Some(stop), _) => (stop.trigger, stop.limit, exit.side == Side::Sell),
        (None, Some(target)) => (target, target, exit.side == Side::Buy),
        (None, None) => return Err(WriteError::UnknownOrderType),
    };
    let when = if falls {
        GttAlertType::LtpBelow
    } else {
        GttAlertType::LtpAbove
    };
    let kind = tradesmart::OrderType::Limit;
    let one = PlaceGttParams::new(exchange, symbol, when, quantity, side, product, kind)
        .trigger_value(price(trigger))
        .price(price(limit))
        .tag(KEPT_TAG);
    Ok(KeptRequest::One(one))
}

fn order_type(code: &str) -> Result<OrderType, WriteError> {
    OrderType::from_code(&code.trim().to_uppercase()).map_err(|_| WriteError::UnknownOrderType)
}

const fn order_type_of(kind: OrderType) -> tradesmart::OrderType {
    match kind {
        OrderType::Market => tradesmart::OrderType::Market,
        OrderType::Limit => tradesmart::OrderType::Limit,
        OrderType::StopLimit => tradesmart::OrderType::Sl,
        OrderType::StopMarket => tradesmart::OrderType::SlM,
    }
}

pub(super) const fn product_of(product: Product) -> tradesmart::Product {
    match product {
        Product::Cnc => tradesmart::Product::Cnc,
        Product::Mis => tradesmart::Product::Mis,
        Product::Nrml => tradesmart::Product::Nrml,
        Product::Mtf => tradesmart::Product::Mtf,
    }
}

pub(super) const fn side_of(side: Side) -> tradesmart::TransactionType {
    match side {
        Side::Buy => tradesmart::TransactionType::Buy,
        Side::Sell => tradesmart::TransactionType::Sell,
    }
}

/// DAY when none is given, else DAY or IOC in any case and padding.
fn validity(value: Option<&str>) -> Result<Validity, WriteError> {
    match value.unwrap_or_default().trim().to_uppercase().as_str() {
        "" | "DAY" => Ok(Validity::Day),
        "IOC" => Ok(Validity::Ioc),
        _ => Err(WriteError::UnsupportedValidity),
    }
}

/// The price and trigger an order type takes. One it does not take is left
/// out, and one it needs must be above zero.
fn priced(
    kind: OrderType,
    price: &str,
    trigger: &str,
) -> Result<(Option<Price>, Option<Price>), WriteError> {
    let read = |text: &str| parse_decimal(text).ok_or(WriteError::BadPrice);
    let (price, trigger) = (read(price)?, read(trigger)?);
    let needed = |takes: bool, value: Decimal| match takes {
        false => Ok(None),
        true if value > Decimal::ZERO => Ok(Some(Price::from(value.normalize()))),
        true => Err(WriteError::BadPrice),
    };
    Ok((
        needed(
            matches!(kind, OrderType::Limit | OrderType::StopLimit),
            price,
        )?,
        needed(
            matches!(kind, OrderType::StopLimit | OrderType::StopMarket),
            trigger,
        )?,
    ))
}

fn units(quantity: u64) -> Result<i64, WriteError> {
    i64::try_from(quantity).map_err(|_| WriteError::BadQuantity)
}

fn tag(tag: &str) -> Result<Option<&str>, WriteError> {
    if tag.len() > TAG_LENGTH || !tag.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(WriteError::PayloadInvalid("tag"));
    }
    Ok(Some(tag).filter(|tag| !tag.is_empty()))
}

/// The orders that place `order` on the instrument TradeSmart's books name
/// `key` and its orders `symbol`. One order, but for an exit over `most`
/// units.
///
/// - `regular`, `amo` or blank are placed;
/// - `iceberg` (split over the freeze quantity) and `gtt` are not here yet;
///   anything else is refused.
///
/// # Errors
///
/// [`WriteError`] for what TradeSmart could not take.
pub(super) fn place(
    order: &PlaceFields,
    key: &str,
    symbol: &str,
    most: Option<u64>,
    tagged: &str,
) -> Result<Vec<PlaceOrderParams>, WriteError> {
    let amo = match order.variety.trim().to_lowercase().as_str() {
        "regular" | "" => false,
        "amo" => true,
        "iceberg" | "gtt" => return Err(WriteError::VarietyNotPorted),
        _ => return Err(WriteError::VarietyRefused),
    };
    let asked =
        Exchange::from_code(&order.exchange).map_err(|_| WriteError::UnsupportedExchange)?;
    if !EXCHANGES.iter().any(|(served, _)| *served == asked) {
        return Err(WriteError::UnsupportedExchange);
    }
    let (exchange, _) = from_tradesmart_key(key).map_err(|_| WriteError::InstrumentUnresolved)?;
    if exchange != asked {
        return Err(WriteError::InstrumentUnresolved);
    }
    let side =
        Side::from_code(&order.action.to_uppercase()).map_err(|_| WriteError::UnknownSide)?;
    let kind = order_type(&order.pricetype)?;
    let product = Product::from_code(&order.product.to_uppercase())
        .map_err(|_| WriteError::UnsupportedProduct)?;
    let quantity = whole(&order.quantity, 1).ok_or(WriteError::BadQuantity)?;
    let disclosed = whole(&order.disclosed_quantity, 0).ok_or(WriteError::BadDisclosedQuantity)?;
    if disclosed > quantity {
        return Err(WriteError::DisclosedOverQuantity);
    }
    if order.market_protection == Some(true)
        && matches!(kind, OrderType::Market | OrderType::StopMarket)
    {
        return Err(WriteError::MarketProtectionRefused);
    }
    let validity = validity(order.validity.as_deref())?;
    let (price, trigger) = priced(kind, &order.price, &order.trigger_price)?;
    let tag = tag(tagged)?;
    let sizes = match most.filter(|most| order.exit_only && *most > 0) {
        Some(most) => pieces(quantity, most)?,
        None => vec![quantity],
    };
    sizes
        .into_iter()
        .map(|size| {
            let mut params = PlaceOrderParams::new(
                exchange_of(exchange).map_err(|_| WriteError::UnsupportedExchange)?,
                symbol,
                units(size)?,
                side_of(side),
                product_of(product),
                order_type_of(kind),
            )
            .validity(validity.clone())
            .amo(amo);
            if let Some(price) = &price {
                params = params.price(price.clone());
            }
            if let Some(trigger) = &trigger {
                params = params.trigger_price(trigger.clone());
            }
            if disclosed > 0 {
                params = params.disclosed_quantity(units(disclosed.min(size))?);
            }
            if let Some(tag) = tag {
                params = params.tag(tag);
            }
            Ok(params)
        })
        .collect()
}

/// The order a change is made to, as the book shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Changed {
    pub exchange: Exchange,
    pub symbol: String,
    /// TradeSmart's own code.
    pub product: tradesmart::Product,
    pub tag: Option<String>,
}

/// What a change asks for.
#[derive(Debug, Clone)]
pub(super) struct Change {
    kind: OrderType,
    quantity: i64,
    price: Option<Price>,
    trigger: Option<Price>,
    validity: Validity,
}

impl Change {
    /// TradeSmart takes the whole order again: the quantity must be given,
    /// and so must the prices its type takes.
    pub fn read(changes: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &str| match changes.get(name) {
            Some(GateValue::Text(text)) => Some(text.clone()),
            Some(GateValue::Int(number)) => Some(number.to_string()),
            _ => None,
        };
        let kind = text("pricetype")
            .or_else(|| text("order_type"))
            .ok_or(WriteError::UnknownOrderType)?;
        let kind = order_type(&kind)?;
        let quantity = text("quantity")
            .and_then(|units| whole(&units, 1))
            .ok_or(WriteError::BadQuantity)?;
        // A change has no place for one, and what it does to the one the
        // order has is not documented.
        if text("disclosed_quantity").is_some_and(|units| whole(&units, 0) != Some(0)) {
            return Err(WriteError::PayloadInvalid("disclosed_quantity"));
        }
        let zero = || "0".to_owned();
        let (price, trigger) = priced(
            kind,
            &text("price").unwrap_or_else(zero),
            &text("trigger_price").unwrap_or_else(zero),
        )?;
        Ok(Self {
            kind,
            quantity: units(quantity)?,
            price,
            trigger,
            validity: validity(text("validity").as_deref())?,
        })
    }

    pub fn request(self, order: Changed) -> Result<ModifyOrderParams, WriteError> {
        let mut params = ModifyOrderParams::new(
            exchange_of(order.exchange).map_err(|_| WriteError::UnsupportedExchange)?,
            order.symbol,
            self.quantity,
            order_type_of(self.kind),
            order.product,
        )
        .validity(self.validity);
        if let Some(price) = self.price {
            params = params.price(price);
        }
        if let Some(trigger) = self.trigger {
            params = params.trigger_price(trigger);
        }
        if let Some(tag) = order.tag {
            params = params.tag(tag);
        }
        Ok(params)
    }
}

/// What an emergency exit asks for, read from its signed payload: the
/// instrument as TradeSmart's own position names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Exit {
    pub key: String,
    symbol: String,
    pub product: String,
    pub buys: bool,
    pub quantity: u64,
    tag: String,
}

impl Exit {
    pub fn read(fields: &BTreeMap<String, GateValue>) -> Result<Self, WriteError> {
        let text = |name: &'static str| match fields.get(name) {
            Some(GateValue::Text(text)) if !text.trim().is_empty() => Ok(text.clone()),
            _ => Err(WriteError::PayloadInvalid(name)),
        };
        Ok(Self {
            key: text("instrument_token")?,
            symbol: text("symbol")?,
            product: text("product")?,
            buys: match text("action")?.as_str() {
                "BUY" => true,
                "SELL" => false,
                _ => return Err(WriteError::UnknownSide),
            },
            quantity: whole(&text("quantity")?, 1).ok_or(WriteError::BadQuantity)?,
            tag: text("emergency_tag")?,
        })
    }

    /// One market order for `quantity` units. A cover or bracket order's
    /// position is closed by ending its exit leg, never by an order of our
    /// own.
    pub fn request(&self, quantity: u64) -> Result<PlaceOrderParams, WriteError> {
        let product =
            Product::from_code(&self.product).map_err(|_| WriteError::UnsupportedProduct)?;
        let (exchange, _) =
            from_tradesmart_key(&self.key).map_err(|_| WriteError::InstrumentUnresolved)?;
        let side = if self.buys { Side::Buy } else { Side::Sell };
        let params = PlaceOrderParams::new(
            exchange_of(exchange).map_err(|_| WriteError::UnsupportedExchange)?,
            self.symbol.as_str(),
            units(quantity)?,
            side_of(side),
            product_of(product),
            tradesmart::OrderType::Market,
        )
        .validity(Validity::Day);
        Ok(match tag(&self.tag)? {
            Some(tag) => params.tag(tag),
            None => params,
        })
    }
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// A refusal of `kind`. TradeSmart says no with HTTP 200 too: `status` is
/// what stands for it then. A server error stays one, even with a refusal in
/// it: a gateway on the way may have written it.
fn refusal(kind: BrokerErrorKind, said: &ApiError, status: u16) -> WriteError {
    let status = match said.http_status {
        Some(real @ 400..) => real,
        _ => status,
    };
    WriteError::Broker {
        kind: if status >= 500 {
            BrokerErrorKind::BrokerInternal
        } else {
            kind
        },
        status,
        broker_code: NOT_OK.to_owned(),
        message: said.emsg.clone().unwrap_or_default(),
    }
}

/// FlintTrade's error for one of the SDK's. An answer that cannot be read
/// gives `unreadable`.
pub(super) fn write_error(error: &Error, unreadable: WriteError) -> WriteError {
    match error {
        Error::Authentication(said) if said.http_status == Some(403) => {
            refusal(BrokerErrorKind::AuthFailed, said, 403)
        }
        Error::Authentication(said) => refusal(BrokerErrorKind::SessionExpired, said, 401),
        // The SDK's own limit too, which sends nothing.
        Error::RateLimit(said) => refusal(BrokerErrorKind::RateLimited, &said.api, 429),
        Error::PriceBand(said) => refusal(BrokerErrorKind::InvalidPrice, said, 400),
        Error::OrderRejected(said) => refusal(BrokerErrorKind::OrderRejected, said, 400),
        Error::Api(said) | Error::NotFound(said) | Error::Server(said) => {
            refusal(BrokerErrorKind::Unclassified, said, 400)
        }
        // The SDK answers these before it sends; on a write, these two only
        // when the connection never opened.
        Error::Configuration(_)
        | Error::RequestValidation(_)
        | Error::Network(_)
        | Error::RequestTimeout(_) => WriteError::Transport(TransportError::Refused),
        Error::ResponseParse(_) => unreadable,
        // `OrderStatusUnknown` and whatever the SDK adds.
        _ => WriteError::Transport(TransportError::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn market(protection: Option<bool>) -> PlaceFields {
        let zero = || "0".to_owned();
        PlaceFields {
            symbol: "SBIN".to_owned(),
            action: "BUY".to_owned(),
            exchange: "NSE".to_owned(),
            product: "MIS".to_owned(),
            pricetype: "MARKET".to_owned(),
            quantity: "10".to_owned(),
            // Not one it takes: left out.
            price: "801".to_owned(),
            trigger_price: zero(),
            disclosed_quantity: zero(),
            variety: String::new(),
            validity: None,
            market_protection: protection,
            stop_loss_price: zero(),
            target_price: zero(),
            trailing_jump: zero(),
            exit_only: false,
        }
    }

    fn placed(order: &PlaceFields) -> Result<usize, WriteError> {
        place(order, "NSE|3045", "SBIN-EQ", None, "").map(|orders| orders.len())
    }

    #[test]
    fn a_protection_tradesmart_does_not_explain_is_not_guessed_at() {
        assert_eq!(placed(&market(None)), Ok(1));
        assert_eq!(placed(&market(Some(false))), Ok(1));
        assert_eq!(
            placed(&market(Some(true))),
            Err(WriteError::MarketProtectionRefused)
        );
    }

    #[test]
    fn an_order_type_takes_only_its_own_prices() {
        let taken = |kind| {
            priced(kind, "801", "800").map(|(price, trigger)| (price.is_some(), trigger.is_some()))
        };
        assert_eq!(taken(OrderType::Market), Ok((false, false)));
        assert_eq!(taken(OrderType::Limit), Ok((true, false)));
        assert_eq!(taken(OrderType::StopLimit), Ok((true, true)));
        assert_eq!(taken(OrderType::StopMarket), Ok((false, true)));
        for (kind, price, trigger) in [
            (OrderType::Limit, "0", "0"),
            (OrderType::StopLimit, "801", "0"),
            (OrderType::StopMarket, "0", "-1"),
            (OrderType::Limit, "x", "0"),
        ] {
            assert_eq!(
                priced(kind, price, trigger).err(),
                Some(WriteError::BadPrice)
            );
        }
    }
}
