//! What an instrument closed at on the session before today, by the
//! exchanges' own daily files, for a broker whose prices do not say.
//!
//! A future or option is taken at its settlement price, which is what the
//! exchange settles the day from, and an NSE share at its closing price. One
//! whose company splits, gives a bonus or otherwise changes its shares today
//! has none, as yesterday's price is of another share. Shares on BSE alone
//! have none either: nothing read here says what their companies do.
//!
//! The files of a session are downloaded once and what could not be had is
//! looked for again after [`RETRY`]. A download goes on when whoever asked
//! stops waiting.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::nse_delivery::ShareCloses;
use flinttrade_core::instrument::symbol::{ContractExpiry, ContractSymbol, parse_contract};
use flinttrade_core::instrument::{InstrumentKind, SymbolStyle};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Contract, Instrument, Venue};
use flinttrade_engine::market::LoadedMarket;
use time::{Date, Weekday};
use tokio::sync::Mutex;

use crate::nse_days::DailyRoutes;
use crate::prices::hub::Clock;

/// How long after a try the files that were not there are looked for again.
const RETRY: time::Duration = time::Duration::MINUTE;
/// The most days back the last session is looked for.
const LOOK_BACK: i64 = 10;

/// An instrument by its exchange and FlintTrade's symbol.
pub type Named = (Exchange, String);

/// What was found for one day.
#[derive(Clone)]
struct Before {
    today: Date,
    looked: IstDateTime,
    session: Option<Date>,
    shares: Option<Arc<ShareCloses>>,
    /// The companies whose shares change today.
    changed: Option<Arc<HashSet<String>>>,
}

impl Before {
    const fn whole(&self) -> bool {
        self.shares.is_some() && self.changed.is_some()
    }
}

/// The closes of the session before today.
pub struct PreviousCloses {
    daily: DailyRoutes,
    market: Arc<LoadedMarket>,
    clock: Arc<dyn Clock>,
    held: Mutex<Option<Before>>,
}

impl std::fmt::Debug for PreviousCloses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviousCloses").finish_non_exhaustive()
    }
}

/// A contract as the exchanges' files have it, `NFO:NIFTY:2026-12-29:FUT`.
fn lasting(exchange: Exchange, contract: &ContractSymbol) -> Option<String> {
    let ContractExpiry::Date(expiry) = contract.expiry else {
        return None;
    };
    let terms = match (contract.kind, contract.strike) {
        (InstrumentKind::Future, _) => "FUT".to_owned(),
        (InstrumentKind::Call, Some(strike)) => format!("{}:CE", strike.normalize()),
        (InstrumentKind::Put, Some(strike)) => format!("{}:PE", strike.normalize()),
        _ => return None,
    };
    let (exchange, underlying) = (exchange.code(), &contract.underlying);
    Some(format!("{exchange}:{underlying}:{expiry}:{terms}"))
}

impl PreviousCloses {
    /// The closes in `daily`'s files, naming the days by `market`.
    #[must_use]
    pub fn new(daily: DailyRoutes, market: Arc<LoadedMarket>, clock: Arc<dyn Clock>) -> Self {
        Self {
            daily,
            market,
            clock,
            held: Mutex::default(),
        }
    }

    /// The previous close of each of `asked` that has one.
    pub async fn of(self: Arc<Self>, asked: Vec<Named>) -> BTreeMap<Named, Decimal> {
        let work = tokio::spawn(async move { self.find(asked).await });
        work.await.ok().flatten().unwrap_or_default()
    }

    async fn find(&self, asked: Vec<Named>) -> Option<BTreeMap<Named, Decimal>> {
        let before = self.before().await;
        let (session, changed) = (before.session?, before.changed?);
        let mut closes = BTreeMap::new();
        let mut contracts = BTreeMap::new();
        for named in asked {
            let (exchange, symbol) = &named;
            match exchange {
                Exchange::Nse => {
                    let plain = symbol
                        .rsplit_once('-')
                        .map_or(symbol.as_str(), |(at, _)| at);
                    let same = !changed.contains(symbol) && !changed.contains(plain);
                    let close = before.shares.as_ref().and_then(|shares| shares.of(symbol));
                    if let Some(close) = close.filter(|_| same) {
                        closes.insert(named, close);
                    }
                }
                Exchange::Nfo | Exchange::Bfo => {
                    let contract = parse_contract(SymbolStyle::Canonical, symbol)
                        .filter(|contract| !changed.contains(&contract.underlying));
                    if let Some(name) = contract.and_then(|contract| lasting(*exchange, &contract))
                    {
                        contracts.insert(name, named);
                    }
                }
                _ => {}
            }
        }
        let names = contracts.keys().cloned().collect();
        for (name, price) in self.daily.settled(names, session).await {
            if let Some(named) = contracts.remove(&name) {
                closes.insert(named, price);
            }
        }
        Some(closes)
    }

    /// What is known of the session before today, looked for when needed.
    async fn before(&self) -> Before {
        let mut held = self.held.lock().await;
        let now = self.clock.now();
        let today = now.date();
        let last = held.take().filter(|before| before.today == today);
        let waits = |before: &Before| {
            let since = now.as_offset() - before.looked.as_offset();
            (time::Duration::ZERO..RETRY).contains(&since)
        };
        if let Some(before) = last.as_ref().filter(|last| last.whole() || waits(last)) {
            return held.insert(before.clone()).clone();
        }
        let mut before = last.unwrap_or(Before {
            today,
            looked: now,
            session: None,
            shares: None,
            changed: None,
        });
        before.looked = now;
        if before.session.is_none() {
            before.session = self.session_before(today).await;
        }
        if let Some(session) = before.session {
            if before.shares.is_none() {
                before.shares = self.daily.share_closes(session).await.map(Arc::new);
            }
            if before.changed.is_none() {
                before.changed = self.daily.changed(today, session).await.map(Arc::new);
            }
        }
        held.insert(before).clone()
    }

    /// The last day before `today` that NSE traded on. `None` when a day that
    /// may have been one has no file.
    async fn session_before(&self, today: Date) -> Option<Date> {
        for back in 1..=LOOK_BACK {
            let day = today - time::Duration::days(back);
            let weekend = matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
            let open = self.open(day);
            // A weekend's file is asked for anyway, for a special session
            // the calendar does not have.
            if open == Some(false) && !weekend {
                continue;
            }
            match self.daily.traded(day).await {
                Some(true) => return Some(day),
                _ if !open.unwrap_or(!weekend) => {}
                Some(false) if open.is_none() => {}
                _ => return None,
            }
        }
        None
    }

    /// Whether NSE trades on `day`, by its calendar when that is loaded.
    fn open(&self, day: Date) -> Option<bool> {
        let any = Instrument {
            symbol: None,
            contract: Contract::from_canonical_symbol(None),
            expiry_calendar: None,
            risk_increasing: false,
            pre_open: false,
        };
        let calendar = self.market.calendar(Exchange::Nse.code(), day)?;
        Some(calendar.is_trading_day(Venue::Nse, day, &any))
    }
}
