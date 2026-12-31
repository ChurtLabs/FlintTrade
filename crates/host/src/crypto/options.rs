//! The options on a coin: the days they expire, the prices of one day's, and
//! what an expired one paid.
//!
//! `GET /api/v1/prices/crypto-options?coin=BTC&expiry=2026-12-31`. Without
//! `coin` it answers for the first the exchange lists, and without `expiry`,
//! or for a day that has none, for the nearest day. The exchange's list of
//! options is long and new strikes are added through the day, so it is read
//! again every few minutes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::RUPEES_PER_DOLLAR;
use flinttrade_core::practice::crypto_options::{CoinOption, OptionName, settles_on, worth_at};
use flinttrade_engine::Response as Answer;
use http::StatusCode;
use serde_json::{Value, json};
use time::{Date, format_description::BorrowedFormatItem, macros::format_description};

use super::{FRESH, Perpetuals, above_zero, number, rows, text, trades};
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::prices::query;

/// How long the list of options serves.
const LIST_FRESH: Duration = Duration::from_mins(5);
/// How long a day's prices are kept once nobody asks.
const DROPPED: Duration = Duration::from_mins(2);
/// How long until an expired option is asked about again.
const PAID_AGAIN: Duration = Duration::from_secs(30);
/// The coins shown first; the rest follow by name.
const FIRST: [&str; 2] = ["BTC", "ETH"];
/// A day as the route writes it, and as the exchange's price list asks for it.
const DAY: &[BorrowedFormatItem<'_>] = format_description!("[year]-[month]-[day]");
const ASKED_DAY: &[BorrowedFormatItem<'_>] = format_description!("[day]-[month]-[year]");

/// The terms of one option.
#[derive(Debug, Clone)]
struct Terms {
    name: OptionName,
    coins: Decimal,
    price_step: Option<Decimal>,
    initial_pct: Decimal,
    maintenance_pct: Decimal,
}

/// One option as it stands.
#[derive(Debug, Clone)]
struct Now {
    mark: Decimal,
    index: Decimal,
    bid: Option<Decimal>,
    ask: Option<Decimal>,
    delta: Option<Decimal>,
    turnover: Option<Decimal>,
    open_interest: Option<Decimal>,
}

type Listed = Arc<HashMap<String, Terms>>;

/// The prices of the options on one coin that expire on one day.
struct Day {
    read: Instant,
    at: IstDateTime,
    now: HashMap<String, Now>,
}

/// What was read.
#[derive(Default)]
pub(super) struct Read {
    listed: tokio::sync::Mutex<Option<(Instant, Listed)>>,
    days: tokio::sync::Mutex<HashMap<(String, Date), Arc<Day>>>,
    /// When each expired option was last asked about.
    paid: tokio::sync::Mutex<HashMap<String, Instant>>,
}

fn terms_of(product: &Value) -> Option<(String, Terms)> {
    let symbol = text(product.get("symbol"))?;
    let name = OptionName::read(symbol)?;
    if !trades(product) {
        return None;
    }
    Some((
        symbol.to_owned(),
        Terms {
            name,
            coins: above_zero(product.get("contract_value"))?,
            price_step: above_zero(product.get("tick_size")),
            initial_pct: above_zero(product.get("initial_margin"))?,
            maintenance_pct: above_zero(product.get("maintenance_margin"))?,
        },
    ))
}

fn now_of(ticker: &Value) -> Option<(String, Now)> {
    Some((
        text(ticker.get("symbol"))?.to_owned(),
        Now {
            mark: above_zero(ticker.get("mark_price"))?,
            index: above_zero(ticker.get("spot_price"))?,
            bid: above_zero(ticker.pointer("/quotes/best_bid")),
            ask: above_zero(ticker.pointer("/quotes/best_ask")),
            delta: number(ticker.pointer("/greeks/delta")),
            turnover: number(ticker.get("turnover_usd")),
            open_interest: number(ticker.get("oi_value_usd")),
        },
    ))
}

/// The coin and the day asked for; `None` for a query that is not one.
fn asked(query_text: Option<&str>) -> Option<(Option<String>, Option<Date>)> {
    let mut values = query(query_text)?;
    let coin = match values.remove("coin") {
        Some(raw) => Some(decode(&raw, true)?),
        None => None,
    };
    let expiry = match values.remove("expiry") {
        Some(raw) => Some(Date::parse(&decode(&raw, true)?, DAY).ok()?),
        None => None,
    };
    values.is_empty().then_some((coin, expiry))
}

fn written(day: Date) -> String {
    day.format(DAY).unwrap_or_default()
}

impl Perpetuals {
    /// Every option's terms; the ones read before while they cannot be.
    async fn options(&self) -> Option<Listed> {
        let mut held = self.0.options.listed.lock().await;
        if let Some((read, listed)) = held.as_ref()
            && read.elapsed() < LIST_FRESH
        {
            return Some(Arc::clone(listed));
        }
        if let Some(found) = self.listed("call_options,put_options", terms_of).await {
            *held = Some((Instant::now(), Arc::new(found.into_iter().collect())));
        }
        held.as_ref().map(|(_, listed)| Arc::clone(listed))
    }

    /// The prices of the options on `coin` that expire on `expiry`, no older
    /// than `fresh`.
    async fn day(&self, coin: &str, expiry: Date, fresh: Duration) -> Option<Arc<Day>> {
        let key = (coin.to_owned(), expiry);
        let mut held = self.0.options.days.lock().await;
        if let Some(day) = held.get(&key)
            && day.read.elapsed() < fresh
        {
            return Some(Arc::clone(day));
        }
        let on = expiry.format(ASKED_DAY).ok()?;
        let path = format!(
            "/v2/tickers?contract_types=call_options,put_options\
             &underlying_asset_symbols={coin}&expiry_date={on}"
        );
        let answer = self.ask(&path).await?;
        let day = Arc::new(Day {
            read: Instant::now(),
            at: self.0.clock.now(),
            now: rows(&answer)?.iter().filter_map(now_of).collect(),
        });
        held.retain(|_, day| day.read.elapsed() < DROPPED);
        held.insert(key, Arc::clone(&day));
        Some(day)
    }

    /// The option `symbol`, which says it is `name`, as it stands.
    pub(super) async fn option_now(
        &self,
        symbol: &str,
        name: &OptionName,
        fresh: Duration,
    ) -> Option<CoinOption> {
        let listed = self.options().await?;
        let terms = listed.get(symbol)?;
        let day = self.day(&name.coin, name.expiry, fresh).await?;
        let now = day.now.get(symbol)?;
        Some(CoinOption {
            symbol: symbol.to_owned(),
            coins: terms.coins,
            mark: now.mark,
            index: now.index,
            bid: now.bid,
            ask: now.ask,
            price_step: terms.price_step,
            initial_pct: terms.initial_pct,
            maintenance_pct: terms.maintenance_pct,
        })
    }

    /// What the expired option `symbol` paid, in rupees a contract; `None`
    /// until the exchange says it.
    pub async fn option_paid(&self, symbol: &str, name: &OptionName) -> Option<Decimal> {
        {
            let mut asked = self.0.options.paid.lock().await;
            asked.retain(|_, at| at.elapsed() < PAID_AGAIN);
            if asked.contains_key(symbol) {
                return None;
            }
            asked.insert(symbol.to_owned(), Instant::now());
        }
        let answer = self.ask(&format!("/v2/products/{symbol}")).await?;
        if answer.get("success") != Some(&Value::Bool(true)) {
            return None;
        }
        let product = answer.get("result")?;
        let ended = text(product.get("symbol")) == Some(symbol)
            && text(product.get("state")).is_some_and(|state| state != "live");
        if !ended {
            return None;
        }
        let settlement = number(product.get("settlement_price"))?;
        let index = self.mark(&format!("{}USD", name.coin)).await?;
        worth_at(
            name.paid(settlement, index)?,
            above_zero(product.get("contract_value"))?,
        )
    }

    /// The route's answer.
    pub(super) async fn options_answer(&self, query_text: Option<&str>) -> Answer {
        let Some((coin, expiry)) = asked(query_text) else {
            return refuse(StatusCode::BAD_REQUEST, "crypto_invalid");
        };
        let unread = || refuse(StatusCode::BAD_GATEWAY, "crypto_unavailable");
        let Some(listed) = self.options().await else {
            return unread();
        };
        let at = self.0.clock.now();
        let mut days: BTreeMap<&str, BTreeSet<Date>> = BTreeMap::new();
        for terms in listed.values() {
            if terms.name.settles_at() > at {
                let days = days.entry(terms.name.coin.as_str()).or_default();
                days.insert(terms.name.expiry);
            }
        }
        let mut coins: Vec<&str> = days.keys().copied().collect();
        coins.sort_by_key(|coin| {
            let first = FIRST.iter().position(|first| first == coin);
            (first.unwrap_or(FIRST.len()), *coin)
        });
        let coin = match &coin {
            Some(coin) => coins.iter().find(|one| *one == coin),
            None => coins.first(),
        };
        let nearest = coin.and_then(|coin| {
            let days = days.get(coin)?;
            let asked = expiry.filter(|day| days.contains(day));
            Some((*coin, days, asked.or_else(|| days.first().copied())?))
        });
        let Some((coin, days, expiry)) = nearest else {
            // None on that coin just now.
            return success(&json!({
                "as_of": at, "coins": coins, "coin": null, "expiries": [], "expiry": null,
                "settles_at": null, "index": null, "contracts": [],
            }));
        };
        let Some(day) = self.day(coin, expiry, FRESH).await else {
            return unread();
        };
        let mut found: Vec<(&String, &Terms, &Now)> = listed
            .iter()
            .filter(|(_, terms)| terms.name.coin == coin && terms.name.expiry == expiry)
            .filter_map(|(symbol, terms)| Some((symbol, terms, day.now.get(symbol)?)))
            .collect();
        found.sort_by_key(|(_, terms, _)| (terms.name.strike, !terms.name.call));
        let contracts = found.iter().map(|(symbol, terms, now)| {
            json!({
                "symbol": symbol,
                "call": terms.name.call,
                "strike": terms.name.strike,
                "coins": terms.coins,
                "mark": now.mark,
                "bid": now.bid,
                "ask": now.ask,
                "price_step": terms.price_step,
                "initial_pct": terms.initial_pct,
                "maintenance_pct": terms.maintenance_pct,
                "delta": now.delta,
                "turnover": now.turnover,
                "open_interest": now.open_interest,
            })
        });
        success(&json!({
            "as_of": day.at,
            "rupees_per_dollar": RUPEES_PER_DOLLAR,
            "coins": coins,
            "coin": coin,
            "expiries": days.iter().copied().map(written).collect::<Vec<_>>(),
            "expiry": written(expiry),
            "settles_at": settles_on(expiry),
            "index": found.first().map(|(_, _, now)| now.index),
            "contracts": contracts.collect::<Vec<_>>(),
        }))
    }
}
