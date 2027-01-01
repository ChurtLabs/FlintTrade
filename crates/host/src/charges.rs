//! What an order costs before it is sent, and the user's own brokerage.
//!
//! The desk asks on every change of a price, so the answer comes from the
//! tables alone and asks no broker. It holds no order back. What is not
//! known is said, never counted as zero.
//!
//! A broker can give a client another price than the one it publishes. The
//! user types it here for one account and one kind of trade, and every
//! estimate for that account then uses it.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use flinttrade_core::Decimal;
use flinttrade_core::brokers::Broker;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::OrderError;
use flinttrade_core::orders::brokerage::{BrokerRate, BrokerSegment, Channel, Fee, broker_rate};
use flinttrade_core::orders::charges::{Segment, classify_fill};
use flinttrade_core::orders::cost::{Charger, Cost, LeftOut, Leg, cost};
use flinttrade_core::orders::delta::{DeltaCost, DeltaOrder, delta_cost};
use flinttrade_core::practice::crypto::EXCHANGE as CRYPTO;
use flinttrade_core::practice::crypto_options::OptionName;
use flinttrade_store::Workspace;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use time::{Date, OffsetDateTime};

use crate::brokers;
use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;

/// The file with the user's own prices, in the workspace.
const FILE: &str = "own-brokerage.json";
/// The account that stands for Practice.
pub(crate) const PRACTICE: &str = "practice";
/// The most orders one question holds.
const MOST_LEGS: usize = 50;
/// The most rupees an order or a lot that is taken for a brokerage.
const MOST_RUPEES: Decimal = Decimal::ONE_THOUSAND;
const ACCOUNT: &str = "/v1/charges/account/";

/// The user's price for one kind of trade.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Own {
    flat: Option<Decimal>,
    pct: Option<Decimal>,
    minimum: Option<Decimal>,
    per_lot: Option<Decimal>,
}

impl From<Own> for Fee {
    fn from(own: Own) -> Self {
        Self {
            flat: own.flat,
            pct: own.pct,
            minimum: own.minimum,
            per_lot: own.per_lot,
        }
    }
}

/// By account, `upstox:main`, then by kind of trade.
type Rates = BTreeMap<String, BTreeMap<BrokerSegment, Own>>;
type Refusal = (StatusCode, String);

/// The charge routes.
pub struct ChargeRoutes {
    file: PathBuf,
    signed_in: SignedIn,
    changing: Mutex<()>,
}

impl std::fmt::Debug for ChargeRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChargeRoutes").finish_non_exhaustive()
    }
}

impl ChargeRoutes {
    /// The routes on `workspace`.
    #[must_use]
    pub fn new(workspace: &Workspace) -> Self {
        Self {
            file: workspace.root().join(FILE),
            signed_in: SignedIn::new(workspace.root()),
            changing: Mutex::new(()),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.starts_with("/v1/charges/")
    }

    /// Answers a charge route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        match self.signed_in.read(request, peer).await {
            Ok(request) => engine::answer(match self.act(&request) {
                Ok(data) => flinttrade_engine::Response::new(
                    StatusCode::OK,
                    json!({"status": "success", "data": data}),
                ),
                Err((status, message)) => refuse(status, &message),
            }),
            Err(refused) => *refused,
        }
    }

    fn act(&self, request: &flinttrade_engine::Request) -> Result<Value, Refusal> {
        let body = request.json_object();
        match (&request.method, request.path.as_str()) {
            (&Method::POST, "/v1/charges/estimate") => self.estimate(&body),
            (&Method::POST, "/v1/charges/rate") => {
                let (account, segment) = (account(&body)?, segment(&body)?);
                self.change(account, segment, Some(own(&body)?))
            }
            (&Method::POST, "/v1/charges/rate/back") => {
                self.change(account(&body)?, segment(&body)?, None)
            }
            (&Method::GET, path) if path.starts_with(ACCOUNT) => {
                let asked = path[ACCOUNT.len()..].replace("%3A", ":");
                standing(known(&asked)?, &self.read()?)
            }
            _ => Err((StatusCode::NOT_FOUND, "Not found".to_owned())),
        }
    }

    fn estimate(&self, body: &Map<String, Value>) -> Result<Value, Refusal> {
        let practice = text(body, "account") == PRACTICE;
        let (broker, rates) = if practice {
            ("", None)
        } else {
            let account = account(body)?;
            (broker_of(account), self.read()?.remove(account))
        };
        let legs = body
            .get("legs")
            .and_then(Value::as_array)
            .filter(|legs| (1..=MOST_LEGS).contains(&legs.len()))
            .ok_or_else(|| wrong("Send 1 to 50 orders to estimate."))?;
        let on = IstDateTime::from_offset(OffsetDateTime::now_utc()).date();
        let mut total = Some(Decimal::ZERO);
        let mut rows = Vec::new();
        for leg in legs {
            let asked = Asked::read(leg)?;
            if asked.leg.exchange == CRYPTO && (practice || broker == Broker::Delta.code()) {
                rows.push(match asked.at_delta() {
                    Ok(cost) => {
                        total = total.and_then(|sum| sum.checked_add(cost.total));
                        json!({"estimate": told_delta(&cost), "reason": null})
                    }
                    Err(reason) => {
                        total = None;
                        json!({"estimate": null, "reason": reason})
                    }
                });
                continue;
            }
            let found = if practice {
                asked.practice(on)
            } else {
                asked.live(broker, rates.as_ref(), on)
            };
            rows.push(match found {
                Ok((from, cost)) => {
                    total = total.and_then(|sum| sum.checked_add(cost.total));
                    json!({"estimate": told(&cost, from, broker), "reason": null})
                }
                Err(reason) => {
                    total = None;
                    json!({"estimate": null, "reason": reason})
                }
            });
        }
        Ok(json!({"legs": rows, "total": total}))
    }

    /// What orders cost at `account`, one of the user's or [`PRACTICE`], on
    /// `on`.
    pub(crate) fn costs(&self, account: &str, on: Date) -> Result<Costs, Refusal> {
        let (broker, rates) = if account == PRACTICE {
            (None, None)
        } else {
            let account = known(account)?;
            let rates = self.read()?.remove(account);
            (Some(broker_of(account).to_owned()), rates)
        };
        Ok(Costs { broker, rates, on })
    }

    fn change(
        &self,
        account: &str,
        segment: BrokerSegment,
        own: Option<Own>,
    ) -> Result<Value, Refusal> {
        // One change at a time, so none is lost.
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut rates = self.read()?;
        let kept = rates.entry(account.to_owned()).or_default();
        match own {
            Some(own) => kept.insert(segment, own),
            None => kept.remove(&segment),
        };
        if kept.is_empty() {
            rates.remove(account);
        }
        self.write(&rates).map_err(|error| unreadable(&error))?;
        standing(account, &rates)
    }

    fn read(&self) -> Result<Rates, Refusal> {
        match fs::read(&self.file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| unreadable(&error.into())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Rates::new()),
            Err(error) => Err(unreadable(&error)),
        }
    }

    /// Replaces the file in one step.
    fn write(&self, rates: &Rates) -> io::Result<()> {
        let new = self.file.with_extension("json.partial");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&new)?;
        file.write_all(&serde_json::to_vec_pretty(rates)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, &self.file)
    }
}

/// What orders cost at one account.
pub(crate) struct Costs {
    /// `None` for Practice.
    broker: Option<String>,
    rates: Option<BTreeMap<BrokerSegment, Own>>,
    on: Date,
}

impl Costs {
    /// What `leg`, whose lot size is known, costs; `None` when the charges
    /// for it are not known.
    pub(crate) fn of(&self, leg: &Leg<'_>) -> Option<Cost> {
        let asked = Asked {
            leg: *leg,
            lot_known: true,
            coins_worth: None,
        };
        let found = match &self.broker {
            None => asked.practice(self.on),
            Some(broker) => asked.live(broker, self.rates.as_ref(), self.on),
        };
        Some(found.ok()?.1)
    }
}

/// One order to estimate, as asked.
struct Asked<'a> {
    leg: Leg<'a>,
    lot_known: bool,
    /// What the coins in one crypto option are worth, in rupees.
    coins_worth: Option<Decimal>,
}

impl<'a> Asked<'a> {
    fn read(leg: &'a Value) -> Result<Self, Refusal> {
        let bad = || wrong("An order needs a contract, a side, a quantity and a price.");
        let leg = leg.as_object().ok_or_else(bad)?;
        let word = |key| Some(text(leg, key)).filter(|word| !word.is_empty());
        let most = Decimal::from(1_000_000_000_u64);
        let whole = |key: &str| {
            let units = leg.get(key)?.as_u64()?;
            (1..=1_000_000_000).contains(&units).then_some(units)
        };
        let lot_size = match leg.get("lot_size") {
            None | Some(Value::Null) => None,
            Some(_) => Some(whole("lot_size").ok_or_else(bad)?),
        };
        Ok(Self {
            leg: Leg {
                symbol: word("symbol").ok_or_else(bad)?,
                exchange: word("exchange").ok_or_else(bad)?,
                product: word("product").ok_or_else(bad)?,
                side: match text(leg, "side") {
                    "BUY" => Side::Buy,
                    "SELL" => Side::Sell,
                    _ => return Err(bad()),
                },
                quantity: whole("quantity").ok_or_else(bad)?,
                price: number(leg.get("price"))
                    .filter(|price| *price > Decimal::ZERO && *price <= most)
                    .ok_or_else(bad)?,
                lot_size: lot_size.unwrap_or(1),
            },
            lot_known: lot_size.is_some(),
            coins_worth: match leg.get("coins_worth") {
                None | Some(Value::Null) => None,
                some => Some(
                    number(some)
                        .filter(|worth| *worth > Decimal::ZERO && *worth <= most)
                        .ok_or_else(bad)?,
                ),
            },
        })
    }

    /// What Delta Exchange takes for it: the same in Practice and Live.
    fn at_delta(&self) -> Result<DeltaCost, String> {
        let leg = &self.leg;
        let option = OptionName::read(leg.symbol).is_some();
        let coins_worth = self.coins_worth.filter(|_| option);
        if option && coins_worth.is_none() {
            return Err(
                "An option's fee depends on what its coins are worth. Send that as coins_worth."
                    .to_owned(),
            );
        }
        delta_cost(&DeltaOrder {
            side: leg.side,
            contracts: leg.quantity,
            price: leg.price,
            coins_worth,
        })
        .map_err(|why| self.reason(&why))
    }

    fn practice(&self, on: Date) -> Result<(Option<&'static str>, Cost), String> {
        let found = cost(&self.leg, Charger::Practice, on).map_err(|why| self.reason(&why))?;
        Ok((Some("practice"), found))
    }

    fn live(
        &self,
        broker: &str,
        rates: Option<&BTreeMap<BrokerSegment, Own>>,
        on: Date,
    ) -> Result<(Option<&'static str>, Cost), String> {
        let leg = &self.leg;
        let reason = |why: OrderError| self.reason(&why);
        let (_, levied) = classify_fill(leg.symbol, leg.exchange, leg.product).map_err(reason)?;
        let segment = BrokerSegment::of(levied, leg.product);
        let own = segment
            .and_then(|segment| rates?.get(&segment))
            .map(|own| Fee::from(*own));
        let published = segment
            .map(|segment| broker_rate(broker, None, segment, Channel::Api))
            .transpose()
            .map_err(reason)?
            .flatten();
        let by_lot = own
            .or(published.map(|rate| rate.fee))
            .is_some_and(|fee| fee.per_lot.is_some());
        if by_lot && !self.lot_known && !is_share(levied) {
            return Err(
                "The brokerage is by the lot, and this contract's lot size is not known."
                    .to_owned(),
            );
        }
        let from = match (own, published) {
            (Some(_), _) => Some("own"),
            (None, Some(_)) => Some("broker"),
            (None, None) => None,
        };
        let found = cost(leg, Charger::Broker(broker, own), on).map_err(reason)?;
        Ok((from, found))
    }

    /// Why there is no estimate, in words.
    fn reason(&self, why: &OrderError) -> String {
        match why {
            OrderError::UnknownExchange(_) => {
                format!("FlintTrade has no charges for {} yet.", self.leg.exchange)
            }
            _ => "FlintTrade does not know the charges for this contract.".to_owned(),
        }
    }
}

const fn is_share(segment: Segment) -> bool {
    matches!(
        segment,
        Segment::EquityDelivery
            | Segment::EquityFundDelivery
            | Segment::OtherFundDelivery
            | Segment::EquityIntraday
            | Segment::OtherFundIntraday
    )
}

/// One estimate for the desk: each charge that is taken, by name.
fn told(cost: &Cost, from: Option<&str>, broker: &str) -> Value {
    let taken = &cost.charges;
    let exchange = format!("{} transaction charge", taken.exchange.code());
    let tax = if taken.exchange.code() == "MCX" {
        "Commodities transaction tax (CTT)"
    } else {
        "Securities transaction tax (STT)"
    };
    let rows: Vec<Value> = [
        ("brokerage", "Brokerage", taken.brokerage),
        ("stt", tax, taken.stt),
        ("exchange", exchange.as_str(), taken.exchange_charges),
        ("sebi", "SEBI fee", taken.sebi_fee),
        ("stamp_duty", "Stamp duty", taken.stamp_duty),
        ("gst", "GST", taken.gst),
        (
            "demat_sale",
            "Selling from the demat account",
            cost.demat_sale.unwrap_or(Decimal::ZERO),
        ),
    ]
    .into_iter()
    // A brokerage of nothing is said where the broker takes none.
    .filter(|(code, _, amount)| {
        !amount.is_zero() || (*code == "brokerage" && matches!(from, Some("own" | "broker")))
    })
    .map(|(code, name, amount)| json!({"code": code, "name": name, "amount": amount}))
    .collect();
    let left = |left: &[LeftOut]| -> Vec<Value> {
        left.iter()
            .map(|one| json!({"code": one.code(), "message": left_words(*one, broker)}))
            .collect()
    };
    json!({
        "charges": rows,
        "total": cost.total,
        "brokerage_from": from,
        "left_out": left(&cost.left_out),
        "break_even": cost.break_even,
        "break_even_left_out": left(&cost.break_even_left_out),
    })
}

/// As [`told`], for an order at Delta Exchange: its fee and the GST on it.
fn told_delta(cost: &DeltaCost) -> Value {
    json!({
        "charges": [
            {"code": "exchange", "name": "Delta Exchange trading fee", "amount": cost.fee},
            {"code": "gst", "name": "GST", "amount": cost.gst},
        ],
        "total": cost.total,
        "brokerage_from": null,
        "left_out": [],
        "break_even": cost.break_even,
        "break_even_left_out": [],
    })
}

fn left_words(left: LeftOut, broker: &str) -> String {
    let name = broker_name(broker);
    match left {
        LeftOut::Brokerage => format!(
            "{name} does not publish its brokerage for this, so it is left out. Add your own rate in Settings, under Brokers."
        ),
        LeftOut::DematSale => format!(
            "{name} does not publish what it takes for selling shares from the demat account, so it is left out."
        ),
        LeftOut::MtfInterest => {
            "Interest on the borrowed money is charged by the day, so it is left out.".to_owned()
        }
    }
}

/// Each kind of trade at `account`: the broker's price, the user's own and
/// which is in use.
fn standing(account: &str, rates: &Rates) -> Result<Value, Refusal> {
    let broker = broker_of(account);
    let mine = rates.get(account);
    let mut rows = Vec::new();
    for segment in BrokerSegment::ALL.iter().copied() {
        let published = broker_rate(broker, None, segment, Channel::Api).map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "The table of brokers' prices could not be read.".to_owned(),
            )
        })?;
        let own = mine.and_then(|mine| mine.get(&segment));
        let in_use = match (own, published) {
            (Some(_), _) => "own",
            (None, Some(_)) => "broker",
            (None, None) => "unknown",
        };
        rows.push(json!({
            "segment": segment.code(),
            "name": segment_name(segment),
            "in_use": in_use,
            "own": own,
            "broker": published.map(price),
        }));
    }
    Ok(json!({"account": account, "broker": broker_name(broker), "segments": rows}))
}

fn price(rate: &BrokerRate) -> Value {
    json!({
        "flat": rate.fee.flat,
        "pct": rate.fee.pct,
        "minimum": rate.fee.minimum,
        "per_lot": rate.fee.per_lot,
        "source": rate.source,
        "read_on": rate.read_on.to_string(),
        "note": rate.note,
    })
}

const fn segment_name(segment: BrokerSegment) -> &'static str {
    match segment {
        BrokerSegment::Delivery => "Shares, delivery",
        BrokerSegment::Intraday => "Shares, intraday",
        BrokerSegment::Mtf => "Shares, MTF",
        BrokerSegment::EquityFutures => "Index and stock futures",
        BrokerSegment::EquityOptions => "Index and stock options",
        BrokerSegment::CurrencyFutures => "Currency futures",
        BrokerSegment::CurrencyOptions => "Currency options",
        BrokerSegment::CommodityFutures => "Commodity futures",
        BrokerSegment::CommodityOptions => "Commodity options",
    }
}

fn wrong(message: &str) -> Refusal {
    (StatusCode::BAD_REQUEST, message.to_owned())
}

fn unreadable(error: &io::Error) -> Refusal {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("Your brokerage rates could not be read or saved: {error}"),
    )
}

fn text<'a>(body: &'a Map<String, Value>, key: &str) -> &'a str {
    body.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
}

/// A number, sent as text or as a number.
fn number(value: Option<&Value>) -> Option<Decimal> {
    match value? {
        Value::String(text) => text.trim().parse().ok(),
        Value::Number(number) => number.to_string().parse().ok(),
        _ => None,
    }
}

fn broker_of(account: &str) -> &str {
    account.split(':').next().unwrap_or(account)
}

fn broker_name(broker: &str) -> &str {
    brokers::names()
        .find(|(code, _)| *code == broker)
        .map_or(broker, |(_, name)| name)
}

fn account(body: &Map<String, Value>) -> Result<&str, Refusal> {
    known(text(body, "account"))
}

/// `account`, when it names one at a broker FlintTrade knows.
fn known(account: &str) -> Result<&str, Refusal> {
    account
        .split_once(':')
        .filter(|(broker, _)| brokers::names().any(|(code, _)| code == *broker))
        .filter(|(_, label)| (1..=64).contains(&label.len()))
        .filter(|(_, label)| !label.chars().any(char::is_control))
        .map(|_| account)
        .ok_or_else(|| wrong("Choose one of your broker accounts."))
}

fn segment(body: &Map<String, Value>) -> Result<BrokerSegment, Refusal> {
    let asked = text(body, "segment");
    BrokerSegment::ALL
        .iter()
        .copied()
        .find(|segment| segment.code() == asked)
        .ok_or_else(|| wrong("Choose what the rate is for."))
}

/// The rate the user typed, when it can be one.
fn own(body: &Map<String, Value>) -> Result<Own, Refusal> {
    let part = |key: &str| match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        some => number(some)
            .filter(|part| !part.is_sign_negative())
            .map(Some)
            .ok_or_else(|| wrong("Type the brokerage as a number, such as 20 or 0.05.")),
    };
    let own = Own {
        flat: part("flat")?,
        pct: part("pct")?,
        minimum: part("minimum")?,
        per_lot: part("per_lot")?,
    };
    if own.flat.is_none() && own.pct.is_none() && own.per_lot.is_none() {
        return Err(wrong(
            "Type a price for each order, a percentage or a price for each lot. Type 0 if it is free.",
        ));
    }
    let rupees = [own.flat, own.minimum, own.per_lot];
    if rupees.into_iter().flatten().any(|part| part > MOST_RUPEES) {
        return Err(wrong(
            "A brokerage over 1,000 rupees looks like a typing mistake. Type a smaller one.",
        ));
    }
    // The most the exchanges let a broker take is 2.5%.
    if own.pct.is_some_and(|pct| pct > Decimal::new(25, 1)) {
        return Err(wrong(
            "A brokerage can't be more than 2.5% of the order's value.",
        ));
    }
    if let (Some(minimum), Some(flat)) = (own.minimum, own.flat)
        && minimum > flat
    {
        return Err(wrong(
            "The least can't be more than the price for each order.",
        ));
    }
    Ok(own)
}
