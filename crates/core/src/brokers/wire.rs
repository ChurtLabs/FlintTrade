//! A string boundary over the broker mappings, for the Python bindings and
//! for replaying golden vectors: an operation name and string arguments in,
//! string values out. Rust callers use the typed functions instead.
//!
//! Each operation answers a list of strings: one for a single value, two for
//! a pair, and an empty string for "none". Errors are [`BrokerMapError`]s, so
//! their stable codes cross the boundary unchanged.

use rust_decimal::Decimal;
use time::Date;
use time::macros::format_description;

use super::{
    Broker, BrokerMapError, MapErrorKind, MapResult, Validity, delta, dhan, groww, indmoney,
    kotakneo, upstox,
};
use crate::codes::{Exchange, OptionKind, OrderType, Product, Side};

/// Every operation the boundary answers for each broker, with its argument
/// count.
pub const OPERATIONS: &[(Broker, &[(&str, usize)])] = &[
    (
        Broker::Dhan,
        &[
            ("to_exchange", 1),
            ("from_exchange", 1),
            ("from_master_exchange", 2),
            ("to_side", 1),
            ("from_side", 1),
            ("to_product", 1),
            ("from_product", 1),
            ("to_order_type", 1),
            ("from_order_type", 1),
            ("to_validity", 1),
            ("from_validity", 1),
            ("from_option_kind", 1),
            ("order_status", 3),
            ("to_instrument", 2),
            ("index_security_id", 1),
            ("to_quantity", 3),
            ("rejection", 2),
        ],
    ),
    (
        Broker::KotakNeo,
        &[
            ("to_exchange", 1),
            ("to_order_exchange", 1),
            ("from_exchange", 1),
            ("to_side", 1),
            ("from_side", 1),
            ("to_product", 1),
            ("from_product", 1),
            ("to_order_type", 1),
            ("from_order_type", 1),
            ("to_validity", 2),
            ("from_validity", 1),
            ("order_status", 3),
            ("attempt_state", 1),
            ("token", 1),
            ("is_index_name", 1),
            ("index_name", 1),
            ("to_quantity", 3),
            ("position_quantities", 4),
            ("position_prices", 14),
        ],
    ),
    (
        Broker::Upstox,
        &[
            ("to_exchange", 1),
            ("from_exchange", 1),
            ("to_instrument_key", 2),
            ("from_instrument_key", 1),
            ("to_side", 1),
            ("from_side", 1),
            ("to_product", 1),
            ("from_product", 2),
            ("to_order_type", 1),
            ("from_order_type", 1),
            ("to_validity", 1),
            ("from_validity", 1),
            ("order_status", 3),
            ("to_quantity", 3),
            ("error_kind", 3),
        ],
    ),
    (
        Broker::IndMoney,
        &[
            ("to_exchange", 1),
            ("from_exchange", 2),
            ("from_exchange_segment", 1),
            ("to_scrip_code", 2),
            ("from_scrip_code", 1),
            ("order_id_segment", 1),
            ("to_side", 1),
            ("from_side", 1),
            ("to_product", 1),
            ("from_product", 1),
            ("to_order_type", 1),
            ("from_order_type", 1),
            ("to_validity", 1),
            ("order_status", 3),
            ("attempt_state", 1),
            ("to_quantity", 3),
            ("error_kind", 3),
        ],
    ),
    (
        Broker::Delta,
        &[
            ("to_exchange", 1),
            ("to_side", 1),
            ("from_side", 1),
            ("to_order_type", 1),
            ("from_order_type", 2),
            ("to_validity", 1),
            ("order_status", 3),
            ("attempt_state", 3),
            ("symbol", 1),
            ("to_quantity", 1),
            ("contracts", 3),
            ("option_expiry", 1),
            ("error_kind", 3),
        ],
    ),
    (
        Broker::Groww,
        &[
            ("to_exchange", 1),
            ("from_exchange", 2),
            ("exchange_symbol", 2),
            ("to_side", 1),
            ("from_side", 1),
            ("to_product", 1),
            ("from_product", 1),
            ("to_order_type", 1),
            ("from_order_type", 1),
            ("to_validity", 1),
            ("from_validity", 1),
            ("order_status", 3),
            ("to_quantity", 3),
            ("error_kind", 3),
        ],
    ),
];

fn bad(broker: Broker, kind: MapErrorKind, value: &str) -> BrokerMapError {
    BrokerMapError::new(broker, kind, value)
}

fn exchange(broker: Broker, value: &str) -> MapResult<Exchange> {
    Exchange::from_code(value).map_err(|_| bad(broker, MapErrorKind::UnknownExchange, value))
}

fn side(broker: Broker, value: &str) -> MapResult<Side> {
    Side::from_code(value).map_err(|_| bad(broker, MapErrorKind::UnknownSide, value))
}

fn product(broker: Broker, value: &str) -> MapResult<Product> {
    Product::from_code(value).map_err(|_| bad(broker, MapErrorKind::UnknownProduct, value))
}

fn order_type(broker: Broker, value: &str) -> MapResult<OrderType> {
    OrderType::from_code(value).map_err(|_| bad(broker, MapErrorKind::UnknownOrderType, value))
}

fn validity(broker: Broker, value: &str) -> MapResult<Validity> {
    Validity::from_code(value).ok_or_else(|| bad(broker, MapErrorKind::UnknownValidity, value))
}

fn decimal(broker: Broker, value: &str) -> MapResult<Decimal> {
    value
        .parse()
        .map_err(|_| bad(broker, MapErrorKind::BadQuantity, value))
}

fn count(broker: Broker, value: &str) -> MapResult<u64> {
    value
        .parse()
        .map_err(|_| bad(broker, MapErrorKind::BadQuantity, value))
}

fn lot(broker: Broker, value: &str) -> MapResult<Option<u64>> {
    if value.is_empty() {
        Ok(None)
    } else {
        count(broker, value).map(Some)
    }
}

fn http(broker: Broker, value: &str) -> MapResult<u16> {
    value
        .parse()
        .map_err(|_| bad(broker, MapErrorKind::BadQuantity, value))
}

fn flag(value: &str) -> bool {
    value == "true"
}

fn one(value: impl Into<String>) -> Vec<String> {
    vec![value.into()]
}

fn kind_code(kind: Option<OptionKind>) -> Vec<String> {
    one(kind.map_or("", OptionKind::code))
}

/// Runs one operation for one broker.
///
/// # Errors
///
/// The operation's own [`BrokerMapError`], or `bad_instrument` (carrying the
/// operation name) for an operation or argument count the broker does not
/// have.
pub fn call(broker: Broker, op: &str, args: &[&str]) -> MapResult<Vec<String>> {
    let arity = OPERATIONS
        .iter()
        .find(|(b, _)| *b == broker)
        .and_then(|(_, ops)| ops.iter().find(|(name, _)| *name == op))
        .map(|&(_, arity)| arity);
    if arity != Some(args.len()) {
        return Err(bad(broker, MapErrorKind::BadInstrument, op));
    }
    match broker {
        Broker::Dhan => dhan_call(op, args),
        Broker::KotakNeo => kotakneo_call(op, args),
        Broker::Upstox => upstox_call(op, args),
        Broker::IndMoney => indmoney_call(op, args),
        Broker::Delta => delta_call(op, args),
        Broker::Groww => groww_call(op, args),
        // Rust from the start: no Python calls it, so it has no operations.
        Broker::Zerodha | Broker::TradeSmart => Err(bad(broker, MapErrorKind::BadInstrument, op)),
    }
}

fn dhan_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::Dhan;
    Ok(match op {
        "to_exchange" => one(dhan::to_dhan_exchange(exchange(b, a[0])?)?),
        "from_exchange" => one(dhan::from_dhan_exchange(a[0])?.code()),
        "from_master_exchange" => one(dhan::from_dhan_master_exchange(a[0], a[1])?.code()),
        "to_side" => one(dhan::to_dhan_side(side(b, a[0])?)),
        "from_side" => one(dhan::from_dhan_side(a[0])?.code()),
        "to_product" => one(dhan::to_dhan_product(product(b, a[0])?)),
        "from_product" => one(dhan::from_dhan_product(a[0])?.code()),
        "to_order_type" => one(dhan::to_dhan_order_type(order_type(b, a[0])?)),
        "from_order_type" => one(dhan::from_dhan_order_type(a[0])?.code()),
        "to_validity" => one(dhan::to_dhan_validity(validity(b, a[0])?)),
        "from_validity" => one(dhan::from_dhan_validity(a[0])?.code()),
        "from_option_kind" => kind_code(dhan::from_dhan_option_kind(a[0])?),
        "order_status" => {
            one(dhan::from_dhan_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?.code())
        }
        "to_instrument" => {
            let (segment, id) = dhan::to_dhan_instrument(exchange(b, a[0])?, a[1])?;
            vec![segment.to_owned(), id]
        }
        "index_security_id" => one(dhan::dhan_index_security_id(a[0]).unwrap_or("")),
        "to_quantity" => {
            one(
                dhan::to_dhan_quantity(exchange(b, a[0])?, count(b, a[1])?, lot(b, a[2])?)?
                    .to_string(),
            )
        }
        "rejection" => one(dhan::dhan_rejection(a[0], a[1]).map_or("", |r| r.code())),
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}

fn kotakneo_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::KotakNeo;
    Ok(match op {
        "to_exchange" => one(kotakneo::to_kotakneo_exchange(exchange(b, a[0])?)?),
        "to_order_exchange" => one(kotakneo::to_kotakneo_order_exchange(exchange(b, a[0])?)?),
        "from_exchange" => one(kotakneo::from_kotakneo_exchange(a[0])?.code()),
        "to_side" => one(kotakneo::to_kotakneo_side(side(b, a[0])?)),
        "from_side" => one(kotakneo::from_kotakneo_side(a[0])?.code()),
        "to_product" => one(kotakneo::to_kotakneo_product(product(b, a[0])?)),
        "from_product" => one(kotakneo::from_kotakneo_product(a[0])?.code()),
        "to_order_type" => one(kotakneo::to_kotakneo_order_type(order_type(b, a[0])?)),
        "from_order_type" => one(kotakneo::from_kotakneo_order_type(a[0])?.code()),
        "to_validity" => one(kotakneo::to_kotakneo_validity(
            validity(b, a[0])?,
            exchange(b, a[1])?,
        )?),
        "from_validity" => one(kotakneo::from_kotakneo_validity(a[0])?.code()),
        "order_status" => {
            one(
                kotakneo::from_kotakneo_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?
                    .code(),
            )
        }
        "attempt_state" => one(kotakneo::kotakneo_attempt_state(a[0])?.code()),
        "token" => one(kotakneo::to_kotakneo_token(a[0])?),
        "is_index_name" => one(if kotakneo::is_kotakneo_index_name(a[0]) {
            "true"
        } else {
            "false"
        }),
        "index_name" => one(kotakneo::kotakneo_index_name(a[0])),
        "to_quantity" => {
            one(
                kotakneo::to_kotakneo_quantity(exchange(b, a[0])?, count(b, a[1])?, lot(b, a[2])?)?
                    .to_string(),
            )
        }
        "position_quantities" => {
            let q = kotakneo::from_kotakneo_position_quantities(kotak_legs(a)?)?;
            vec![q.net.to_string(), q.buy.to_string(), q.sell.to_string()]
        }
        "position_prices" => {
            let d = |i: usize| decimal(b, a[i]);
            let amounts = kotakneo::KotakNeoPositionAmounts {
                carry_buy: d(4)?,
                day_buy: d(5)?,
                carry_sell: d(6)?,
                day_sell: d(7)?,
            };
            let factors = kotakneo::KotakNeoPriceFactors {
                gen_num: d(8)?,
                gen_den: d(9)?,
                prc_num: d(10)?,
                prc_den: d(11)?,
                multiplier: d(12)?,
                precision: d(13)?,
            };
            let p = kotakneo::from_kotakneo_position_prices(kotak_legs(a)?, amounts, factors)?;
            vec![
                p.average_price.to_string(),
                p.buy_average.to_string(),
                p.sell_average.to_string(),
                p.realised_pnl.to_string(),
            ]
        }
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}

fn kotak_legs(a: &[&str]) -> MapResult<kotakneo::KotakNeoPositionLegs> {
    let b = Broker::KotakNeo;
    Ok(kotakneo::KotakNeoPositionLegs {
        carry_buy: decimal(b, a[0])?,
        day_buy: decimal(b, a[1])?,
        carry_sell: decimal(b, a[2])?,
        day_sell: decimal(b, a[3])?,
    })
}

fn upstox_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::Upstox;
    Ok(match op {
        "to_exchange" => one(upstox::to_upstox_exchange(exchange(b, a[0])?)?),
        "from_exchange" => one(upstox::from_upstox_exchange(a[0])?.code()),
        "to_instrument_key" => one(upstox::to_upstox_instrument_key(exchange(b, a[0])?, a[1])?),
        "from_instrument_key" => {
            let (exchange, token) = upstox::from_upstox_instrument_key(a[0])?;
            vec![exchange.code().to_owned(), token.to_owned()]
        }
        "to_side" => one(upstox::to_upstox_side(side(b, a[0])?)),
        "from_side" => one(upstox::from_upstox_side(a[0])?.code()),
        "to_product" => one(upstox::to_upstox_product(product(b, a[0])?)?),
        "from_product" => one(upstox::from_upstox_product(a[0], exchange(b, a[1])?)?.code()),
        "to_order_type" => one(upstox::to_upstox_order_type(order_type(b, a[0])?)),
        "from_order_type" => one(upstox::from_upstox_order_type(a[0])?.code()),
        "to_validity" => one(upstox::to_upstox_validity(validity(b, a[0])?)?),
        "from_validity" => one(upstox::from_upstox_validity(a[0])?.code()),
        "order_status" => {
            one(
                upstox::from_upstox_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?
                    .code(),
            )
        }
        "to_quantity" => {
            one(
                upstox::to_upstox_quantity(exchange(b, a[0])?, count(b, a[1])?, lot(b, a[2])?)?
                    .to_string(),
            )
        }
        "error_kind" => one(upstox::upstox_error_kind(http(b, a[0])?, a[1], a[2]).code()),
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}

fn indmoney_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::IndMoney;
    Ok(match op {
        "to_exchange" => {
            let (ex, seg) = indmoney::to_indmoney_exchange(exchange(b, a[0])?)?;
            vec![ex.to_owned(), seg.to_owned()]
        }
        "from_exchange" => one(indmoney::from_indmoney_exchange(a[0], a[1])?.code()),
        "from_exchange_segment" => one(indmoney::from_indmoney_exchange_segment(a[0])?.code()),
        "to_scrip_code" => one(indmoney::to_indmoney_scrip_code(exchange(b, a[0])?, a[1])?),
        "from_scrip_code" => {
            let (exchange, token) = indmoney::from_indmoney_scrip_code(a[0])?;
            vec![exchange.code().to_owned(), token.to_owned()]
        }
        "order_id_segment" => one(indmoney::indmoney_order_id_segment(a[0]).unwrap_or("")),
        "to_side" => one(indmoney::to_indmoney_side(side(b, a[0])?)),
        "from_side" => one(indmoney::from_indmoney_side(a[0])?.code()),
        "to_product" => one(indmoney::to_indmoney_product(product(b, a[0])?)?),
        "from_product" => one(indmoney::from_indmoney_product(a[0])?.code()),
        "to_order_type" => one(indmoney::to_indmoney_order_type(order_type(b, a[0])?)?),
        "from_order_type" => one(indmoney::from_indmoney_order_type(a[0])?.code()),
        "to_validity" => one(indmoney::to_indmoney_validity(validity(b, a[0])?)?),
        "order_status" => {
            one(
                indmoney::from_indmoney_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?
                    .code(),
            )
        }
        "attempt_state" => one(indmoney::indmoney_attempt_state(a[0])?.code()),
        "to_quantity" => {
            one(
                indmoney::to_indmoney_quantity(exchange(b, a[0])?, count(b, a[1])?, lot(b, a[2])?)?
                    .to_string(),
            )
        }
        "error_kind" => one(indmoney::indmoney_error_kind(http(b, a[0])?, a[1], a[2]).code()),
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}

fn delta_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::Delta;
    Ok(match op {
        "to_exchange" => {
            delta::to_delta_exchange(exchange(b, a[0])?)?;
            one(Exchange::Crypto.code())
        }
        "to_side" => one(delta::to_delta_side(side(b, a[0])?)),
        "from_side" => one(delta::from_delta_side(a[0])?.code()),
        "to_order_type" => {
            let (kind, stop) = delta::to_delta_order_type(order_type(b, a[0])?);
            vec![kind.to_owned(), stop.unwrap_or("").to_owned()]
        }
        "from_order_type" => one(delta::from_delta_order_type(a[0], a[1])?.code()),
        "to_validity" => one(delta::to_delta_validity(validity(b, a[0])?)?),
        "order_status" => {
            one(delta::from_delta_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?.code())
        }
        "attempt_state" => {
            one(delta::delta_attempt_state(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?.code())
        }
        "symbol" => one(delta::to_delta_symbol(a[0])?),
        "to_quantity" => one(delta::to_delta_quantity(count(b, a[0])?)?.to_string()),
        "contracts" => one(delta::from_delta_contracts(a[0], flag(a[1]), flag(a[2]))?.to_string()),
        "option_expiry" => {
            let date = Date::parse(a[0], format_description!("[year]-[month]-[day]"))
                .map_err(|_| bad(b, MapErrorKind::BadInstrument, a[0]))?;
            one(delta::to_delta_option_expiry(date))
        }
        "error_kind" => one(delta::delta_error_kind(http(b, a[0])?, a[1], a[2]).code()),
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}

fn groww_call(op: &str, a: &[&str]) -> MapResult<Vec<String>> {
    let b = Broker::Groww;
    Ok(match op {
        "to_exchange" => {
            let (ex, seg) = groww::to_groww_exchange(exchange(b, a[0])?)?;
            vec![ex.to_owned(), seg.to_owned()]
        }
        "from_exchange" => one(groww::from_groww_exchange(a[0], a[1])?.code()),
        "exchange_symbol" => one(groww::to_groww_exchange_symbol(exchange(b, a[0])?, a[1])?),
        "to_side" => one(groww::to_groww_side(side(b, a[0])?)),
        "from_side" => one(groww::from_groww_side(a[0])?.code()),
        "to_product" => one(groww::to_groww_product(product(b, a[0])?)?),
        "from_product" => one(groww::from_groww_product(a[0])?.code()),
        "to_order_type" => one(groww::to_groww_order_type(order_type(b, a[0])?)),
        "from_order_type" => one(groww::from_groww_order_type(a[0])?.code()),
        "to_validity" => one(groww::to_groww_validity(validity(b, a[0])?)?),
        "from_validity" => one(groww::from_groww_validity(a[0])?.code()),
        "order_status" => {
            one(groww::from_groww_order_status(a[0], decimal(b, a[1])?, decimal(b, a[2])?)?.code())
        }
        "to_quantity" => {
            one(
                groww::to_groww_quantity(exchange(b, a[0])?, count(b, a[1])?, lot(b, a[2])?)?
                    .to_string(),
            )
        }
        "error_kind" => one(groww::groww_error_kind(http(b, a[0])?, a[1], a[2]).code()),
        _ => return Err(bad(b, MapErrorKind::BadInstrument, op)),
    })
}
