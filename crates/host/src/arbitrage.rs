//! What each share's future stands above the share, and what is left of it.
//!
//! `GET /api/v1/prices/arbitrage` reads every share that has futures, and its
//! future of one expiry, from Upstox. For one lot of each it gives the gap,
//! what the four trades cost at the asked account, what the money would have
//! earned elsewhere and what is left
//! ([`flinttrade_core::scan::carry`]). Prices are read when someone asks and
//! kept for [`FRESH`], however many screens look.
//!
//! Each side is priced at what it could be traded at now: the share at the
//! best offer to sell, the future at the best offer to buy. Without both the
//! last prices are used, and the row says so. A share or future that did not
//! trade that day is counted, never shown.

use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::cost::Leg;
use flinttrade_core::scan::carry::{Carry, MONEY_RATE, MONEY_RATE_FROM, Pair};
use flinttrade_engine::Response as Answer;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::{Future, Listed, Share};
use flinttrade_feed::subscribe::key_for;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::Date;
use time::format_description::well_known::Iso8601;

use crate::charges::{ChargeRoutes, Costs, PRACTICE};
use crate::engine;
use crate::link::decode;
use crate::listed::{ListedBook, refuse, success};
use crate::local::SignedIn;
use crate::prices::hub::Clock;
use crate::prices::{PriceService, query};
use crate::proxy::Body;
use crate::scan::unread;
use crate::upstox::{Fault, Upstox, price, traded};

/// The table's path.
pub const ARBITRAGE_PATH: &str = "/api/v1/prices/arbitrage";
/// How long prices serve before they are read again.
const FRESH: time::Duration = time::Duration::seconds(15);

/// One contract's prices.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Quote {
    /// When it last traded.
    traded: Date,
    last: Decimal,
    /// The best offers to buy and to sell.
    bid: Option<Decimal>,
    ask: Option<Decimal>,
}

impl Quote {
    /// `None` when it never traded or its last trade does not read.
    fn read(quote: &Value) -> Option<Self> {
        let best = |side| price(quote.get("depth")?.get(side)?.get(0)?.get("price"));
        Some(Self {
            traded: traded(quote)?,
            last: price(quote.get("last_price"))?,
            bid: best("buy"),
            ask: best("sell"),
        })
    }
}

/// One expiry's prices, by Upstox's key.
struct Taken {
    at: IstDateTime,
    quotes: HashMap<String, Quote>,
    /// The day they are of: the last one any of them traded on.
    day: Option<Date>,
}

struct Shared {
    upstox: Upstox,
    book: Arc<ListedBook>,
    clock: Arc<dyn Clock>,
    signed_in: SignedIn,
    charges: ChargeRoutes,
    taken: tokio::sync::Mutex<HashMap<Date, Arc<Taken>>>,
}

/// The table's route.
#[derive(Clone)]
pub struct ArbitrageRoutes(Arc<Shared>);

impl std::fmt::Debug for ArbitrageRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArbitrageRoutes").finish_non_exhaustive()
    }
}

/// What was asked for.
struct Ask {
    account: String,
    expiry: Option<Date>,
}

impl Ask {
    fn read(text: Option<&str>) -> Option<Self> {
        let mut values = query(text)?;
        let mut take = |name: &str| match values.remove(name) {
            Some(raw) => decode(&raw, true).map(Some),
            None => Some(None),
        };
        let account = take("account")?.unwrap_or_else(|| PRACTICE.to_owned());
        let expiry = match take("expiry")? {
            Some(day) => Some(Date::parse(&day, &Iso8601::DATE).ok()?),
            None => None,
        };
        values.is_empty().then_some(Self { account, expiry })
    }
}

/// A share and its future of the asked expiry.
struct Row<'a> {
    share: &'a Share,
    future: &'a Future,
    keys: [String; 2],
}

impl ArbitrageRoutes {
    /// The table of the shares in `book`, over Upstox at this address. The
    /// price service holds the token and `charges` what each account pays.
    /// For the operator of the workspace at `root`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(
        upstox: &str,
        (book, prices): (Arc<ListedBook>, Arc<PriceService>),
        charges: ChargeRoutes,
        clock: Arc<dyn Clock>,
        root: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            upstox: Upstox::new(upstox, prices)?,
            book,
            clock,
            signed_in: SignedIn::new(root),
            charges,
            taken: tokio::sync::Mutex::default(),
        })))
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == ARBITRAGE_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        if let Err(refused) = self.0.signed_in.read(request, peer).await {
            return *refused;
        }
        engine::answer(match Ask::read(query.as_deref()) {
            Some(ask) => self.0.answer(&ask).await,
            None => refuse(StatusCode::BAD_REQUEST, "arbitrage_invalid"),
        })
    }
}

impl Shared {
    async fn answer(&self, ask: &Ask) -> Answer {
        let Some(listed) = self.book.list(Exchange::Nse) else {
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "price_shares_unavailable");
        };
        let today = self.clock.now().date();
        let costs = match self.charges.costs(&ask.account, today) {
            Ok(costs) => costs,
            Err((status, message)) => return refuse(status, &message),
        };
        // On its last day a future has nothing left to earn.
        let mut expiries: Vec<Date> = listed
            .shares()
            .filter_map(|share| listed.underlying(&share.symbol))
            .flat_map(|of| of.futures.iter().map(|future| future.expiry))
            .filter(|expiry| *expiry > today)
            .collect();
        expiries.sort_unstable();
        expiries.dedup();
        let expiry = ask.expiry.or_else(|| expiries.first().copied());
        let Some(expiry) = expiry.filter(|expiry| expiries.contains(expiry)) else {
            return refuse(StatusCode::NOT_FOUND, "arbitrage_expiry_unknown");
        };
        let rows = rows(&listed, expiry);
        let taken = match self.take(expiry, &rows).await {
            Ok(taken) => taken,
            Err(fault) => return unread(fault),
        };
        let Some(day) = taken.day else {
            return unread(Fault::Unavailable);
        };
        let days = u32::try_from((expiry - today).whole_days()).unwrap_or(0);
        let mut untraded = 0;
        let mut uncosted = 0;
        let mut found = Vec::new();
        let mut left_out = BTreeSet::new();
        for row in &rows {
            let [share, future] = [0, 1].map(|side| {
                let quote = taken.quotes.get(&row.keys[side]);
                quote.filter(|quote| quote.traded == day)
            });
            let (Some(share), Some(future)) = (share, future) else {
                untraded += 1;
                continue;
            };
            match shown(row, (share, future), days, &costs, &mut left_out) {
                Some(row) => found.push(row),
                None => uncosted += 1,
            }
        }
        found.sort_by(|(one, a), (other, b)| {
            let name = |row: &Value| row["symbol"].as_str().map(str::to_owned);
            other.cmp(one).then_with(|| name(a).cmp(&name(b)))
        });
        success(&json!({
            "day": day.to_string(),
            "as_of": taken.at,
            "account": ask.account,
            "expiry": expiry.to_string(),
            "days": days,
            "expiries": expiries.iter().map(Date::to_string).collect::<Vec<_>>(),
            "money_rate": {
                "percent": text(MONEY_RATE * Decimal::ONE_HUNDRED),
                "from": MONEY_RATE_FROM.to_string(),
            },
            "charges_left_out": left_out,
            "rows": found.into_iter().map(|(_, row)| row).collect::<Vec<_>>(),
            "left_out": {"untraded": untraded, "uncosted": uncosted},
        }))
    }

    /// The prices of `rows`, at most [`FRESH`] old.
    async fn take(&self, expiry: Date, rows: &[Row<'_>]) -> Result<Arc<Taken>, Fault> {
        // Held while they are read, so two screens never ask twice.
        let mut held = self.taken.lock().await;
        let now = self.clock.now();
        held.retain(|_, taken| {
            (time::Duration::ZERO..FRESH).contains(&(now.as_offset() - taken.at.as_offset()))
        });
        if let Some(taken) = held.get(&expiry) {
            return Ok(Arc::clone(taken));
        }
        let token = self.upstox.token()?;
        let keys: Vec<String> = rows.iter().flat_map(|row| row.keys.clone()).collect();
        let mut read = self.upstox.quotes(&keys, &token, Quote::read).await?;
        // A trade dated tomorrow is a fault, not the newest day.
        read.retain(|_, quote| quote.traded <= now.date());
        let day = read.values().map(|quote| quote.traded).max();
        let taken = Arc::new(Taken {
            at: now,
            quotes: read,
            day,
        });
        held.insert(expiry, Arc::clone(&taken));
        Ok(taken)
    }
}

/// Every share with a future that expires on `expiry` and whose lot is known.
fn rows(listed: &Listed, expiry: Date) -> Vec<Row<'_>> {
    let row = |share: &'_ Share| {
        let future = listed
            .underlying(&share.symbol)?
            .futures
            .iter()
            .find(|future| future.expiry == expiry && future.lot_size > 0)?;
        let keys = [
            key_for(&share.instrument).ok()?,
            key_for(&future.instrument).ok()?,
        ];
        Some((future, keys))
    };
    listed
        .shares()
        .filter_map(|share| {
            row(share).map(|(future, keys)| Row {
                share,
                future,
                keys,
            })
        })
        .collect()
}

fn text(value: Decimal) -> String {
    value.normalize().to_string()
}

/// One row and what it is ordered by. `None` when its charges are not known.
fn shown(
    row: &Row<'_>,
    (share, future): (&Quote, &Quote),
    days: u32,
    costs: &Costs,
    left_out: &mut BTreeSet<&'static str>,
) -> Option<(Decimal, Value)> {
    let offered = share.ask.zip(future.bid);
    let (buy, sell) = offered.unwrap_or((share.last, future.last));
    let units = u64::from(row.future.lot_size);
    let name = format!("{}FUT", row.share.symbol);
    let mut trade = |bought: bool, side, price| {
        let (symbol, exchange, product) = if bought {
            (row.share.symbol.as_str(), "NSE", Product::Cnc)
        } else {
            (name.as_str(), "NFO", Product::Nrml)
        };
        let cost = costs.of(&Leg {
            symbol,
            exchange,
            product: product.code(),
            side,
            quantity: units,
            price,
            lot_size: if bought { 1 } else { units },
        })?;
        left_out.extend(cost.left_out.iter().map(|left| left.code()));
        Some(cost.total)
    };
    // Both end at one price, whatever it is; the future's stands for it.
    let charges = [
        trade(true, Side::Buy, buy)?,
        trade(false, Side::Sell, sell)?,
        trade(true, Side::Sell, sell)?,
        trade(false, Side::Buy, sell)?,
    ]
    .into_iter()
    .try_fold(Decimal::ZERO, Decimal::checked_add)?;
    let pair = Pair {
        share: buy,
        future: sell,
        units,
        days,
    };
    let Carry {
        money,
        gap,
        interest,
        left,
        yearly_percent,
    } = pair.carry(charges, MONEY_RATE)?;
    let row = json!({
        "symbol": row.share.symbol,
        "company": row.share.company,
        "share": row.share.instrument,
        "future": row.future.instrument,
        "lot_size": row.future.lot_size,
        "share_price": text(buy),
        "future_price": text(sell),
        "at_offers": offered.is_some(),
        "money": text(money),
        "gap": text(gap),
        "charges": text(charges),
        "interest": text(interest),
        "left": text(left),
        "yearly_percent": text(yearly_percent),
    });
    Some((yearly_percent, row))
}
