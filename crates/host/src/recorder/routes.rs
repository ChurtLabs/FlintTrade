//! The recorder's routes, for the screen the user signed in on.
//!
//! - `GET /api/v1/data/ticks/status`: how the recording is doing, in the
//!   shape Flask's recorder answered, which the desk's Data page reads.
//! - `GET /api/v1/data/recorder`: the settings, the state, the space used
//!   and the days kept.
//! - `PUT /api/v1/data/recorder`: changes `enabled`, `limit_bytes` or
//!   `instruments`; a setting left out stays.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::mode_switch::automation_caller;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::model::Detail;
use flinttrade_view::engine::{TickInstrument, TickStatus};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};

use super::{Fault, Recorder};
use crate::engine;
use crate::prices::PriceService;
use crate::proxy::{self, Body};

/// The recorder's state as Flask's recorder answered it.
pub const TICK_STATUS_PATH: &str = "/api/v1/data/ticks/status";
/// The recorder's settings and state.
pub const RECORDER_PATH: &str = "/api/v1/data/recorder";

/// The recorder's routes.
#[derive(Clone)]
pub struct RecorderRoutes {
    recorder: Arc<Recorder>,
    prices: Arc<PriceService>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for RecorderRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecorderRoutes").finish_non_exhaustive()
    }
}

impl RecorderRoutes {
    /// The routes of `recorder`, which records what `prices` receives, for
    /// the operator of the workspace at `root`.
    #[must_use]
    pub fn new(recorder: Arc<Recorder>, prices: Arc<PriceService>, root: &Path) -> Self {
        Self {
            recorder,
            prices,
            verifier: Arc::new(engine::verifier(root)),
        }
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        match path {
            TICK_STATUS_PATH => method == Method::GET,
            RECORDER_PATH => method == Method::GET || method == Method::PUT,
            _ => false,
        }
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let routes = self.clone();
        // It reads folders and writes a file, so off the runtime.
        match tokio::task::spawn_blocking(move || routes.answer(&request)).await {
            Ok((response, changed)) => {
                if changed {
                    self.prices.reconcile();
                }
                engine::answer(response)
            }
            Err(_) => proxy::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"),
        }
    }

    /// The answer, and whether the settings changed.
    fn answer(&self, request: &flinttrade_engine::Request) -> (flinttrade_engine::Response, bool) {
        use flinttrade_engine::Response;
        if !session(self.verifier.as_ref(), request)
            .is_some_and(|session| Session::is_full_session(&session))
        {
            let refused = Response::error(
                StatusCode::UNAUTHORIZED,
                "Authentication required. Provide a valid JWT",
            );
            return (refused, false);
        }
        if automation_caller(request).is_some() {
            let refused = Response::coded(
                StatusCode::FORBIDDEN,
                "recorder_screen_only",
                "The price recorder can be read and changed only from the FlintTrade screen you signed in on. Nothing was changed.",
            );
            return (refused, false);
        }
        if request.path == TICK_STATUS_PATH {
            return (success(json!(self.tick_status())), false);
        }
        let mut changed = false;
        if request.method == Method::PUT {
            let change = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
            let next = match self.recorder.settings().changed(&change) {
                Ok(next) => next,
                Err(why) => {
                    let refused = Response::error(StatusCode::BAD_REQUEST, &why.to_string());
                    return (refused, false);
                }
            };
            if let Err(error) = self.recorder.set(next) {
                eprintln!("flinttrade-host: price recorder: settings not saved: {error}");
                let refused = Response::error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The recorder's settings could not be saved. Nothing was changed.",
                );
                return (refused, false);
            }
            changed = true;
        }
        (success(self.state()), changed)
    }

    fn state(&self) -> Value {
        let report = self.recorder.report();
        let settings = self.recorder.settings();
        let mut state = settings.json();
        let stopped = [Fault::DiskLow, Fault::LimitReached, Fault::WriteFailed]
            .iter()
            .any(|fault| report.faults.contains(&fault.code()));
        state["state"] = json!(if !settings.enabled || !report.running {
            "off"
        } else if stopped {
            "paused"
        } else if report.connected {
            "recording"
        } else {
            "waiting"
        });
        state["faults"] = json!(report.faults);
        state["received"] = json!(report.received);
        state["written"] = json!(report.written);
        state["waiting"] = json!(report.waiting);
        state["dropped"] = json!(report.dropped);
        state["used_bytes"] = json!(self.recorder.used_bytes().ok());
        let days = self.recorder.store().days().unwrap_or_default();
        state["days"] = days.iter().map(|day| json!(day.to_string())).collect();
        state
    }

    fn tick_status(&self) -> TickStatus {
        let report = self.recorder.report();
        let settings = self.recorder.settings();
        let mut watchlist: BTreeMap<String, Vec<TickInstrument>> = BTreeMap::new();
        for (instrument, detail) in &settings.instruments {
            let kind = match detail {
                Detail::Last => "ltp",
                Detail::Greeks => "quote",
                Detail::Depth => "depth",
            };
            watchlist
                .entry(kind.to_owned())
                .or_default()
                .push(TickInstrument {
                    exchange: instrument.exchange().code().to_owned(),
                    symbol: instrument.token().to_owned(),
                });
        }
        let unreadable = Fault::SettingsUnreadable.code();
        let (setup, writing): (Vec<&str>, Vec<&str>) = report
            .faults
            .iter()
            .partition(|fault| **fault == unreadable);
        let words = |faults: &[&str]| (!faults.is_empty()).then(|| faults.join(", "));
        TickStatus {
            enabled: settings.enabled,
            running: report.running,
            connected: report.connected,
            tick_count: report.received,
            persisted_tick_count: Some(report.written),
            pending_tick_count: Some(report.waiting),
            dropped_tick_count: Some(report.dropped),
            stale_source_timestamp_rejections: None,
            future_source_timestamp_rejections: None,
            invalid_source_timestamp_rejections: None,
            watchlist,
            hint: None,
            last_error: words(&report.faults),
            transport_error: None,
            persistence_error: words(&writing),
            source_timestamp_error: None,
            integration_error: words(&setup),
        }
    }
}

fn success(data: Value) -> flinttrade_engine::Response {
    flinttrade_engine::Response::new(StatusCode::OK, json!({"status": "success", "data": data}))
}
