//! Price alerts: a price the user waits for, at any hour.
//!
//! An alert names an instrument, a price, and whether the price is to rise or
//! fall to it. It is kept in [`FILE`] in the workspace, looked at for as long
//! as the host runs, and reached once: it then says when and at what price,
//! until the user removes it. Every screen reads the same list, and says a new
//! one itself. Nothing here places an order.
//!
//! The prices are the ones Practice fills from: a crypto future's mark price
//! from its exchange ([`crate::crypto`]), in dollars a coin, and any other
//! instrument's last trade from the broker's feed ([`crate::engine::ticks`]),
//! in rupees. An alert whose price can't be had now says so
//! (`"watched": false`, and `null` before the first look) instead of keeping
//! quiet.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::EXCHANGE as CRYPTO;
use flinttrade_engine::{Response as Answer, TickFeed as _};
use flinttrade_feed::model::InstrumentId;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::crypto::Perpetuals;
use crate::engine;
use crate::engine::ticks::HubTicks;
use crate::local::{SignedIn, refuse};
use crate::prices::hub::Clock;
use crate::proxy::Body;

/// The list, and where a new alert is posted.
pub const PATH: &str = "/api/v1/price-alerts";
/// Where one is taken off it.
pub const REMOVE_PATH: &str = "/api/v1/price-alerts/remove";
/// The file with the alerts, in the workspace.
pub const FILE: &str = "price-alerts.json";
/// The most that may wait at once. Each keeps a price coming.
pub const MOST: usize = 50;
/// The most reached ones kept; the oldest go first.
const KEEP_REACHED: usize = 50;
/// How often the prices are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The longest symbol or id taken.
const LONGEST: usize = 64;

/// When an alert's price came, and what it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    /// When.
    pub at: IstDateTime,
    /// The price then: at the alert's or past it.
    pub price: Decimal,
}

/// One alert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    /// Its number, never used again.
    pub id: u64,
    /// The exchange segment.
    pub exchange: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// FlintTrade's id for its live prices; none for a crypto future.
    #[serde(default)]
    pub instrument: Option<String>,
    /// The price waited for: rupees, or dollars a coin for a crypto future.
    pub price: Decimal,
    /// The price is to rise to it; else to fall to it.
    pub rises: bool,
    /// When it was made.
    pub created_at: IstDateTime,
    /// When it was reached; `None` while it waits.
    #[serde(default)]
    pub reached: Option<Reached>,
}

impl Alert {
    /// Whether `price` is what it waits for.
    fn met(&self, price: Decimal) -> bool {
        self.reached.is_none()
            && if self.rises {
                price >= self.price
            } else {
                price <= self.price
            }
    }

    fn of(&self, exchange: &str, symbol: &str) -> bool {
        self.exchange == exchange && self.symbol == symbol
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    /// The number of the newest alert.
    last: u64,
    alerts: Vec<Alert>,
}

#[derive(Default)]
struct State {
    kept: Kept,
    /// Whether each one's price could be had at the last look.
    watched: BTreeMap<u64, bool>,
    /// The file could not be read: nothing is written over it.
    unreadable: bool,
}

struct Shared {
    file: PathBuf,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

/// The alerts of one workspace.
#[derive(Clone)]
pub struct PriceAlerts(Arc<Shared>);

impl std::fmt::Debug for PriceAlerts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PriceAlerts").finish_non_exhaustive()
    }
}

/// Why a new alert was not kept.
type Refused = (StatusCode, &'static str);

const UNREADABLE: Refused = (
    StatusCode::INTERNAL_SERVER_ERROR,
    "The price alerts can't be read or saved. Check the disk, then try again.",
);

impl PriceAlerts {
    /// Those kept in the workspace at `root`.
    #[must_use]
    pub fn open(root: &Path, clock: Arc<dyn Clock>) -> Self {
        let file = root.join(FILE);
        let read = match fs::read(&file) {
            Ok(text) => serde_json::from_slice(&text).ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(Kept::default()),
            Err(_) => None,
        };
        let state = State {
            unreadable: read.is_none(),
            kept: read.unwrap_or_default(),
            watched: BTreeMap::new(),
        };
        Self(Arc::new(Shared {
            file,
            clock,
            state: Mutex::new(state),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the list and saves it, or leaves it as it was.
    fn change<T>(&self, state: &mut State, act: impl FnOnce(&mut Kept) -> T) -> Result<T, Refused> {
        if state.unreadable {
            return Err(UNREADABLE);
        }
        let mut kept = state.kept.clone();
        let done = act(&mut kept);
        write(&self.0.file, &kept).map_err(|_| UNREADABLE)?;
        state.kept = kept;
        Ok(done)
    }

    /// Every alert, the newest first.
    #[must_use]
    pub fn all(&self) -> Vec<Alert> {
        self.state().kept.alerts.iter().rev().cloned().collect()
    }

    /// Those that still wait.
    fn waiting(&self) -> Vec<Alert> {
        let state = self.state();
        let waits = |alert: &&Alert| alert.reached.is_none();
        state.kept.alerts.iter().filter(waits).cloned().collect()
    }

    /// Takes the price of `symbol` on `exchange` at `at`.
    pub fn saw(&self, exchange: &str, symbol: &str, price: Decimal, at: IstDateTime) {
        let mut state = self.state();
        let met = |alert: &Alert| alert.of(exchange, symbol) && alert.met(price);
        if !state.kept.alerts.iter().any(met) {
            return;
        }
        // One that can't be saved is tried again at the next price.
        let _ = self.change(&mut state, |kept| {
            for alert in kept.alerts.iter_mut().filter(|alert| met(alert)) {
                alert.reached = Some(Reached { at, price });
            }
            let reached = |alert: &Alert| alert.reached.is_some();
            let mut spare = kept.alerts.iter().filter(|one| reached(one)).count();
            spare = spare.saturating_sub(KEEP_REACHED);
            kept.alerts.retain(|alert| {
                let goes = spare > 0 && reached(alert);
                spare -= usize::from(goes);
                !goes
            });
        });
    }

    fn add(&self, body: &Map<String, Value>) -> Result<(), Refused> {
        const WRONG: Refused = (
            StatusCode::BAD_REQUEST,
            "Not set. An alert needs an instrument and a price above 0.",
        );
        let text = |key: &str| {
            let text = body.get(key)?.as_str()?.trim();
            (!text.is_empty() && text.len() <= LONGEST).then(|| text.to_uppercase())
        };
        let (Some(exchange), Some(symbol)) = (text("exchange"), text("symbol")) else {
            return Err(WRONG);
        };
        let price = match body.get("price") {
            Some(Value::String(price)) => price.trim().parse::<Decimal>().ok(),
            Some(Value::Number(price)) => price.to_string().parse().ok(),
            _ => None,
        };
        let price = price.filter(|price| *price > Decimal::ZERO).ok_or(WRONG)?;
        let rises = body.get("rises").and_then(Value::as_bool).ok_or(WRONG)?;
        let instrument = if exchange == CRYPTO {
            None
        } else {
            let id = body.get("instrument").and_then(Value::as_str);
            let id = id.and_then(|id| id.parse::<InstrumentId>().ok());
            let id = id.filter(|id| id.exchange().code() == exchange);
            Some(id.ok_or(WRONG)?.to_string())
        };
        let mut state = self.state();
        let waits = |alert: &&Alert| alert.reached.is_none();
        let twin = state.kept.alerts.iter().filter(waits).any(|alert| {
            alert.of(&exchange, &symbol) && alert.price == price && alert.rises == rises
        });
        if twin {
            return Err((StatusCode::CONFLICT, "You have this alert already."));
        }
        if state.kept.alerts.iter().filter(waits).count() >= MOST {
            return Err((
                StatusCode::CONFLICT,
                "50 alerts are waiting, the most there can be. Remove one first.",
            ));
        }
        let created_at = self.0.clock.now();
        self.change(&mut state, |kept| {
            kept.last += 1;
            kept.alerts.push(Alert {
                id: kept.last,
                exchange,
                symbol,
                instrument,
                price: price.normalize(),
                rises,
                created_at,
                reached: None,
            });
        })
    }

    fn remove(&self, body: &Map<String, Value>) -> Result<(), Refused> {
        let id = body.get("id").and_then(Value::as_u64);
        let id = id.ok_or((StatusCode::BAD_REQUEST, "Which alert? None was named."))?;
        let mut state = self.state();
        // One that is gone already is what was asked for.
        self.change(&mut state, |kept| {
            kept.alerts.retain(|alert| alert.id != id);
        })
    }

    fn answer(&self) -> Answer {
        let state = self.state();
        if state.unreadable {
            return refuse(UNREADABLE.0, UNREADABLE.1);
        }
        let rows: Vec<Value> = state
            .kept
            .alerts
            .iter()
            .rev()
            .map(|alert| {
                let mut row = json!(alert);
                row["watched"] = json!(state.watched.get(&alert.id));
                row
            })
            .collect();
        Answer::new(
            StatusCode::OK,
            json!({"status": "ok", "data": {"alerts": rows}}),
        )
    }

    /// Looks once at the prices waited for: has the broker's feed keep those
    /// it serves coming, which [`crate::engine::ticks::deliver`] hands to
    /// [`Self::saw`], and reads the crypto exchange's.
    pub async fn look(&self, ticks: &Arc<HubTicks>, crypto: &Perpetuals) {
        let mut watched = BTreeMap::new();
        for alert in self.waiting() {
            let comes = if alert.exchange == CRYPTO {
                match crypto.mark(&alert.symbol).await {
                    Some(mark) => {
                        let now = self.0.clock.now();
                        self.saw(CRYPTO, &alert.symbol, mark, now);
                        true
                    }
                    None => false,
                }
            } else {
                let instrument = alert.instrument.as_deref();
                ticks.subscribe(&alert.exchange, &alert.symbol, instrument)
            };
            watched.insert(alert.id, comes);
        }
        self.state().watched = watched;
    }

    /// [`Self::look`]s for as long as the host runs.
    pub(crate) async fn keep(self, ticks: Arc<HubTicks>, crypto: Perpetuals) {
        let mut every = tokio::time::interval(LOOK_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.look(&ticks, &crypto).await;
        }
    }
}

/// Replaces the file in one step.
fn write(file: &Path, kept: &Kept) -> io::Result<()> {
    let new = file.with_extension("json.partial");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut written = options.open(&new)?;
    written.write_all(&serde_json::to_vec_pretty(kept)?)?;
    written.sync_all()?;
    drop(written);
    fs::rename(&new, file)
}

/// The routes.
pub struct AlertRoutes {
    alerts: PriceAlerts,
    signed_in: SignedIn,
}

impl std::fmt::Debug for AlertRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertRoutes").finish_non_exhaustive()
    }
}

impl AlertRoutes {
    /// `alerts` for the operator of the workspace at `root`.
    #[must_use]
    pub fn new(alerts: PriceAlerts, root: &Path) -> Self {
        Self {
            alerts,
            signed_in: SignedIn::new(root),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == PATH || path == REMOVE_PATH
    }

    /// Answers one, with the list as it then is.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match self.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let done = match (&request.method, request.path.as_str()) {
            (&Method::GET, PATH) => Ok(()),
            (&Method::POST, PATH) => self.alerts.add(&request.json_object()),
            (&Method::POST, REMOVE_PATH) => self.alerts.remove(&request.json_object()),
            _ => Err((StatusCode::NOT_FOUND, "Not found")),
        };
        engine::answer(match done {
            Ok(()) => self.alerts.answer(),
            Err((status, message)) => refuse(status, message),
        })
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    struct Fixed;
    impl Clock for Fixed {
        fn now(&self) -> IstDateTime {
            at()
        }
    }

    fn at() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 27), time!(3:10))
    }

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn alerts() -> (tempfile::TempDir, PriceAlerts) {
        let dir = tempfile::tempdir().expect("dir");
        let alerts = PriceAlerts::open(dir.path(), Arc::new(Fixed));
        (dir, alerts)
    }

    fn body(symbol: &str, price: &str, rises: bool) -> Map<String, Value> {
        let body = json!({"exchange": "crypto", "symbol": symbol, "price": price, "rises": rises});
        body.as_object().expect("object").clone()
    }

    #[test]
    fn an_alert_is_reached_once_and_keeps_when_and_at_what_price() {
        let (dir, alerts) = alerts();
        alerts.add(&body("BTCUSD", "100000", true)).expect("rises");
        alerts.add(&body("BTCUSD", "90000", false)).expect("falls");
        for price in ["99999.5", "90000.5"] {
            alerts.saw("CRYPTO", "BTCUSD", d(price), at());
        }
        alerts.saw("CRYPTO", "ETHUSD", d("100001"), at());
        assert_eq!(alerts.waiting().len(), 2);
        alerts.saw("CRYPTO", "BTCUSD", d("100002"), at());
        alerts.saw("CRYPTO", "BTCUSD", d("100500"), at());
        let [falls, rises] = &alerts.all()[..] else {
            panic!("two alerts");
        };
        assert_eq!(falls.reached, None);
        let reached = rises.reached.as_ref().expect("reached");
        assert_eq!((reached.at, reached.price), (at(), d("100002")));

        // It is all there after a restart, and goes on from there.
        let again = PriceAlerts::open(dir.path(), Arc::new(Fixed));
        assert_eq!(again.all(), alerts.all());
        again.saw("CRYPTO", "BTCUSD", d("89000"), at());
        assert!(again.waiting().is_empty());
        again
            .remove(json!({"id": 1}).as_object().expect("id"))
            .expect("gone");
        again.add(&body("BTCUSD", "1", false)).expect("new");
        let ids: Vec<_> = again.all().iter().map(|alert| alert.id).collect();
        assert_eq!(ids, [3, 2], "a number is not used again");
    }

    #[test]
    fn what_cannot_be_waited_for_is_refused() {
        let (dir, alerts) = alerts();
        let status = |body: Value| {
            let done = alerts.add(body.as_object().expect("object"));
            done.map_or_else(|(status, _)| status.as_u16(), |()| 200)
        };
        let share = |instrument: Value, price: Value| {
            json!({"exchange": "NSE", "symbol": "ITC", "instrument": instrument,
                "price": price, "rises": true})
        };
        assert_eq!(status(share(json!("NSE:1660"), json!("410.5"))), 200);
        assert_eq!(
            status(share(json!("NSE:1660"), json!(410.5))),
            409,
            "the same"
        );
        for (instrument, price) in [
            (json!("NSE:1660"), json!("0")),
            (json!("NSE:1660"), json!("ten")),
            (json!("NSE:1660"), Value::Null),
            (json!("NFO:1660"), json!("400")),
            (Value::Null, json!("400")),
        ] {
            assert_eq!(
                status(share(instrument.clone(), price)),
                400,
                "{instrument}"
            );
        }
        for at in 1..MOST {
            assert_eq!(
                status(Value::Object(body("BTCUSD", &at.to_string(), false))),
                200
            );
        }
        assert_eq!(
            status(Value::Object(body("BTCUSD", "777", false))),
            409,
            "too many"
        );

        // A file that does not read is never written over.
        fs::write(dir.path().join(FILE), "not json").expect("write");
        let broken = PriceAlerts::open(dir.path(), Arc::new(Fixed));
        assert_eq!(broken.answer().status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(broken.add(&body("BTCUSD", "5", true)).is_err());
        let text = fs::read_to_string(dir.path().join(FILE)).expect("read");
        assert_eq!(text, "not json");
    }
}
