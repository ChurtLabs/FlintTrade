//! Delta's account answers in FlintTrade's shape.

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::delta::{
    from_delta_order_status, from_delta_order_type, from_delta_side,
};
use flinttrade_core::brokers::{OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use rust_decimal::Decimal;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::row::{self, Row, Stopped};

/// The currencies trading money is kept in, the one funds are told in first.
const MONEY: [&str; 3] = ["USD", "USDT", "INR"];

/// Delta has no product codes. Its contracts are carried until they are
/// closed, and its spot pairs (`BTC_INR`) are bought outright.
pub(super) fn product(symbol: &str) -> Product {
    if symbol.contains('_') {
        Product::Cnc
    } else {
        Product::Nrml
    }
}

fn side(row: Row<'_>) -> Result<Side, Stopped> {
    from_delta_side(&row.text("side")?).map_err(|_| "side")
}

/// When something happened, in RFC 3339. Delta writes some times so and
/// others in microseconds.
fn at(row: Row<'_>) -> Option<String> {
    let text = row.id("created_at").ok()?;
    let Ok(micros) = text.parse::<i128>() else {
        return Some(text);
    };
    OffsetDateTime::from_unix_timestamp_nanos(micros.checked_mul(1_000)?)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

/// The place of the wallet money is kept in.
fn money(wallets: &[Value]) -> Option<usize> {
    MONEY.iter().find_map(|currency| {
        wallets
            .iter()
            .position(|wallet| wallet["asset_symbol"] == *currency)
    })
}

/// The money free to trade with, from the first wallet of [`MONEY`]. Wallets
/// are never added up: they are in different currencies. An account with
/// none of them has no money.
pub(super) fn funds(wallets: &[Value]) -> Result<Funds, Stopped> {
    let wallet = money(wallets)
        .map(|index| wallets[index].as_object().map(Row::new).ok_or("row"))
        .transpose()?;
    Ok(Funds {
        available: match wallet {
            Some(wallet) => wallet.needed("available_balance")?,
            None => Decimal::ZERO,
        },
        cash: None,
        pledged: None,
        used: match wallet {
            Some(wallet) => wallet.number("blocked_margin")?,
            None => None,
        },
        used_for_mtf: None,
        opening: None,
        added: None,
        withdrawn: None,
        margin_from_pledge: None,
        unsettled: None,
        currency: wallet.and_then(|wallet| wallet.maybe("asset_symbol")),
    })
}

/// The asset the money told in [`funds`] is, by Delta's number for it, and
/// all of it, in use or not.
pub(super) fn purse(wallets: &[Value]) -> Option<(String, Decimal)> {
    let wallet = Row::new(wallets.get(money(wallets)?)?.as_object()?);
    Some((wallet.id("asset_id").ok()?, wallet.needed("balance").ok()?))
}

/// One entry of the wallet's history.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    at: OffsetDateTime,
    id: u64,
    amount: Decimal,
    /// What the wallet held once it was in.
    balance: Decimal,
}

fn entries(rows: &[Value]) -> Option<Vec<Entry>> {
    let entry = |row: &Value| {
        let row = Row::new(row.as_object()?);
        Some(Entry {
            at: OffsetDateTime::parse(&at(row)?, &Rfc3339).ok()?,
            id: row.id("id").ok()?.parse().ok()?,
            amount: row.needed("amount").ok()?,
            balance: row.needed("balance").ok()?,
        })
    };
    let mut all = rows.iter().map(entry).collect::<Option<Vec<_>>>()?;
    all.sort_by_key(|entry| (entry.at, entry.id));
    Some(all)
}

/// The money the day that began at `midnight` began with: what the wallet
/// held after the last entry `before` it.
///
/// Delta does not say in which order it lists entries, nor whether a fee's
/// amount has a sign, so nothing is taken on trust: the day's first entry has
/// to follow from that balance, and the wallet has to hold what the last one
/// left. `None` otherwise.
pub(super) fn opening(
    (today, before): (&[Value], &[Value]),
    midnight: OffsetDateTime,
    holds: Decimal,
) -> Option<Decimal> {
    let (today, before) = (entries(today)?, entries(before)?);
    let carried = before.last().filter(|entry| entry.at < midnight)?.balance;
    let left = today.last().map_or(carried, |entry| entry.balance);
    let follows = today.first().is_none_or(|entry| {
        let change = entry.balance.checked_sub(carried);
        entry.at >= midnight && change.is_some_and(|change| change.abs() == entry.amount.abs())
    });
    (follows && left == holds).then_some(carried)
}

/// The mark price a one-minute candle beginning at `midnight` opened with.
pub(super) fn mark(candles: &[Value], midnight: OffsetDateTime) -> Option<Decimal> {
    candles
        .iter()
        .filter_map(|candle| candle.as_object().map(Row::new))
        .find(|candle| {
            candle.id("time").ok().and_then(|time| time.parse().ok())
                == Some(midnight.unix_timestamp())
        })?
        .needed("open")
        .ok()
        .filter(|price| *price > Decimal::ZERO)
}

/// The wallets [`funds`] leaves out, coins and other money alike, each as
/// what is held of it.
pub(super) fn coins(wallets: &[Value]) -> Book<Holding> {
    let told = money(wallets);
    let mut book = row::book(wallets, |row| {
        let symbol = row.text("asset_symbol")?;
        Ok(Holding {
            exchange: Exchange::Crypto,
            instrument: symbol.clone(),
            symbol,
            isin: None,
            quantity: row.needed("balance")?,
            awaiting_delivery: Decimal::ZERO,
            used: Decimal::ZERO,
            pledged: Decimal::ZERO,
            haircut: None,
            average_price: None,
            last_price: None,
            close_price: None,
            pnl: None,
        })
    });
    let money = told.and_then(|index| wallets[index]["asset_symbol"].as_str());
    book.rows
        .retain(|coin| !coin.quantity.is_zero() && Some(coin.symbol.as_str()) != money);
    book
}

/// A position, in contracts. Its price is Delta's mark price, which is what
/// it works the profit and the margin out from.
pub(super) fn position(row: Row<'_>) -> Result<Position, Stopped> {
    let symbol = row.text("product_symbol")?;
    let contract = row.part("product")?.ok_or("product")?;
    // An inverse contract pays in the coin, so its profit is not the price's
    // move times a fixed amount.
    if contract.text("notional_type")? != "vanilla" {
        return Err("notional_type");
    }
    let worth = contract.needed("contract_value")?;
    let currency = contract
        .part("quoting_asset")?
        .ok_or("quoting_asset")?
        .text("symbol")?;
    let unrealised = row.number("unrealized_pnl")?;
    Ok(Position {
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        product: product(&symbol),
        symbol,
        quantity: row.needed("size")?,
        overnight: None,
        average_price: row.number("entry_price")?,
        last_price: row.number("mark_price")?,
        multiplier: Some(worth),
        realised: row.number("realized_pnl")?,
        unrealised,
        pnl: unrealised,
        currency: Some(currency),
    })
}

/// An order. A take-profit is not one of FlintTrade's order types, so such a
/// row says that it could not be read.
pub(super) fn order(row: Row<'_>) -> Result<OrderRow, Stopped> {
    let symbol = row.text("product_symbol")?;
    let quantity = row.needed("size")?;
    let pending = row.needed("unfilled_size")?;
    let order_type = from_delta_order_type(
        &row.text("order_type")?,
        &row.maybe("stop_order_type").unwrap_or_default(),
    )
    .map_err(|_| "stop_order_type")?;
    let broker_status = row.text("state")?;
    let waits = matches!(order_type, OrderType::StopLimit | OrderType::StopMarket)
        && broker_status == "pending";
    let status = if waits {
        Some(OrderStatus::TriggerPending)
    } else {
        from_delta_order_status(&broker_status, quantity, pending).ok()
    };
    Ok(OrderRow {
        order_id: row.id("id")?,
        exchange_order_id: None,
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        side: side(row)?,
        product: product(&symbol),
        symbol,
        order_type,
        validity: (row.maybe("time_in_force").as_deref() == Some("ioc")).then_some(Validity::Ioc),
        quantity,
        filled: quantity.checked_sub(pending).ok_or("unfilled_size")?,
        pending,
        price: row.number("limit_price")?,
        trigger_price: row.number("stop_price")?,
        average_price: row.number("average_fill_price")?,
        status,
        broker_status,
        message: row.maybe("cancellation_reason"),
        tag: row.maybe("client_order_id"),
        placed_at: at(row),
    })
}

pub(super) fn trade(row: Row<'_>) -> Result<Trade, Stopped> {
    let symbol = row.text("product_symbol")?;
    Ok(Trade {
        trade_id: row.id("id")?,
        order_id: row.id("order_id")?,
        exchange: Exchange::Crypto,
        instrument: symbol.clone(),
        side: side(row)?,
        product: product(&symbol),
        symbol,
        quantity: row.needed("size")?,
        price: row.needed("price")?,
        traded_at: at(row),
        multiplier: None,
    })
}

/// What a contract is, as far as an order's checks need it. It does not
/// change while the contract is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Contract {
    /// Delta's number for it.
    pub id: u64,
    /// Whether it is an option.
    pub option: bool,
    /// What a move of one in the price is worth on one contract.
    pub worth: Decimal,
    /// The money it is priced and settled in.
    pub currency: String,
    /// The least part of an order's worth to put up, in percent.
    least_margin: Decimal,
    /// How much that grows with each unit of money the order is worth.
    margin_growth: Decimal,
}

/// A contract FlintTrade can count: a future or a plain option, whose profit
/// is the price's move times a fixed amount, in one currency.
pub(super) fn contract(product: &Value) -> Result<Contract, Stopped> {
    let row = Row::new(product.as_object().ok_or("row")?);
    let option = match row.text("contract_type")?.as_str() {
        "perpetual_futures" | "futures" => false,
        "call_options" | "put_options" => true,
        _ => return Err("contract_type"),
    };
    if row.text("notional_type")? != "vanilla" {
        return Err("notional_type");
    }
    let asset = |name| row.part(name)?.ok_or(name)?.text("symbol");
    let currency = asset("quoting_asset")?;
    if asset("settling_asset")? != currency {
        return Err("settling_asset");
    }
    let worth = row.needed("contract_value")?;
    if worth <= Decimal::ZERO {
        return Err("contract_value");
    }
    Ok(Contract {
        id: row.id("id")?.parse().map_err(|_| "id")?,
        option,
        worth,
        currency,
        least_margin: row.needed("initial_margin")?,
        margin_growth: row.or_zero("initial_margin_scaling_factor")?,
    })
}

/// How many times its own money an account trades a contract with.
pub(super) fn leverage(answer: &Value) -> Option<Decimal> {
    let row = Row::new(answer.as_object()?);
    row.needed("leverage")
        .ok()
        .filter(|times| *times > Decimal::ZERO)
}

impl Contract {
    /// The margin `units` of it block: an estimate, as Delta has no
    /// calculator to ask, and never knowingly below Delta's own figure. A
    /// bought option costs its price. Everything else puts up its part of
    /// what it is worth, the coin's price for an option, and a sold option
    /// what it could be bought back at besides.
    pub(super) fn margin(
        &self,
        ticker: &Value,
        (side, units, limit): (Side, Decimal, Option<Decimal>),
        leverage: Decimal,
    ) -> Option<Decimal> {
        let row = Row::new(ticker.as_object()?);
        let above_zero = |name| row.needed(name).ok().filter(|price| *price > Decimal::ZERO);
        let price = above_zero("mark_price")?.max(limit.unwrap_or_default());
        let count = units.checked_mul(self.worth)?;
        let premium = count.checked_mul(price)?;
        if self.option && side == Side::Buy {
            return Some(premium);
        }
        let whole = if self.option {
            count.checked_mul(above_zero("spot_price")?)?
        } else {
            premium
        };
        let least = self
            .least_margin
            .checked_add(self.margin_growth.checked_mul(whole)?)?
            .checked_div(Decimal::ONE_HUNDRED)?;
        let part = whole.checked_mul(least.max(Decimal::ONE.checked_div(leverage)?))?;
        if self.option {
            part.checked_add(premium)
        } else {
            Some(part)
        }
    }

    /// One contract's Greeks. Delta gives a whole coin's; a contract that is
    /// a part of a coin is counted as if it were all of one, so the limits
    /// hold sooner and never later.
    pub(super) fn greek(&self, ticker: &Value) -> Option<Greek> {
        let greeks = Row::new(ticker.as_object()?).part("greeks").ok()??;
        let count = f64::try_from(self.worth.max(Decimal::ONE)).ok()?;
        let each = |name| Some(f64::try_from(greeks.needed(name).ok()?).ok()? * count);
        Some(Greek {
            delta: each("delta")?,
            vega: each("vega")?,
        })
    }
}

/// A ticker's last trade, beside the mark price as the day began: Delta never
/// closes, so there is no day's close.
pub(super) fn price(ticker: &Value, began: Option<Decimal>) -> Result<Price, Stopped> {
    let row = Row::new(ticker.as_object().ok_or("row")?);
    Ok(Price {
        last: row.needed("close")?,
        previous_close: began,
    })
}
