//! Order flow: what was bought and sold at each price, and the five levels
//! over time.
//!
//! `GET /api/v1/prices/flow?instrument=NFO:35000&part=prices&every=5`
//! answers from what the price feed counted
//! ([`flinttrade_feed::flow`]) since the instrument's five levels began to
//! stream today. Nothing is asked of the broker, and nothing starts the
//! count but a stream that wants the five levels
//! (`prices/stream` with `depth`).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use flinttrade_engine::Response as Answer;
use flinttrade_feed::flow::{Flow, Hurried, Traded};
use flinttrade_feed::model::InstrumentId;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::Time;

use crate::engine;
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::local::SignedIn;
use crate::prices::{PriceService, query};
use crate::reply::Body;

/// The route's path.
pub const FLOW_PATH: &str = "/api/v1/prices/flow";
/// The minutes one stretch may last.
const EVERY: [u8; 6] = [1, 3, 5, 15, 30, 60];
/// The stretches told by price, and the prices.
const COLUMNS: usize = 4;
const ROWS: usize = 24;
/// The stretches of the five levels, and the seconds of each.
const MOMENTS: usize = 24;
const MOMENT: u8 = 10;
/// The trades told.
const TRADES: usize = 60;

/// Which part is asked for.
#[derive(Clone, Copy)]
enum Part {
    Prices(u8),
    Trades,
    Levels,
}

struct Ask {
    instrument: InstrumentId,
    part: Part,
}

impl Ask {
    fn read(text: Option<&str>) -> Option<Self> {
        let mut values = query(text)?;
        let instrument = decode(&values.remove("instrument")?, true)?.parse().ok()?;
        let every = match values.remove("every") {
            Some(text) => text.parse().ok().filter(|every| EVERY.contains(every))?,
            None => 5,
        };
        let part = match values.remove("part").as_deref() {
            None | Some("prices") => Part::Prices(every),
            Some("trades") => Part::Trades,
            Some("levels") => Part::Levels,
            Some(_) => return None,
        };
        values.is_empty().then_some(Self { instrument, part })
    }
}

/// The route.
#[derive(Clone)]
pub struct FlowRoutes {
    prices: Arc<PriceService>,
    signed_in: Arc<SignedIn>,
}

impl std::fmt::Debug for FlowRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlowRoutes").finish_non_exhaustive()
    }
}

impl FlowRoutes {
    /// What `prices` counted, for the operator of the workspace at `root`.
    #[must_use]
    pub fn new(prices: Arc<PriceService>, root: &Path) -> Self {
        Self {
            prices,
            signed_in: Arc::new(SignedIn::new(root)),
        }
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == FLOW_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        if let Err(refused) = self.signed_in.read(request, peer).await {
            return *refused;
        }
        engine::answer(match Ask::read(query.as_deref()) {
            Some(ask) => self.answer(&ask),
            None => refuse(StatusCode::BAD_REQUEST, "flow_invalid"),
        })
    }

    fn answer(&self, ask: &Ask) -> Answer {
        // Every account streams the same prices: the one counting longest.
        let flow = self
            .prices
            .hubs()
            .into_iter()
            .filter_map(|(_, hub)| hub.flow(&ask.instrument))
            .min_by_key(Flow::since);
        let Some(flow) = flow else {
            return refuse(StatusCode::NOT_FOUND, "no_flow_yet");
        };
        let mut data = json!({
            "instrument": ask.instrument.to_string(),
            "since": flow.since(),
            "seen": flow.seen(),
            "missed": flow.missed(),
        });
        match ask.part {
            Part::Prices(every) => {
                let shown = flow.footprint(every, COLUMNS, ROWS);
                data["every"] = json!(every);
                data["step"] = json!(shown.step);
                data["prices"] = json!(shown.prices);
                data["stretches"] = shown
                    .stretches
                    .iter()
                    .map(|one| {
                        let cells: Vec<Value> = one.at_prices.iter().map(split).collect();
                        json!({
                            "from": clock(one.from),
                            "traded": split(&one.traded),
                            "running": one.running,
                            "at_prices": cells,
                        })
                    })
                    .collect();
            }
            Part::Trades => {
                data["trades"] = flow
                    .trades()
                    .take(TRADES)
                    .map(|one| {
                        json!({
                            "at": one.at,
                            "price": one.price,
                            "units": one.units,
                            "hurried": one.hurried.map(|who| match who {
                                Hurried::Buyer => "buyer",
                                Hurried::Seller => "seller",
                            }),
                        })
                    })
                    .collect();
            }
            Part::Levels => {
                let shown = flow.standing(MOMENT, MOMENTS, ROWS);
                data["step"] = json!(shown.step);
                data["prices"] = json!(shown.prices);
                data["moments"] = shown
                    .moments
                    .iter()
                    .map(|one| {
                        json!({
                            "from": clock(one.from),
                            "bids": one.bids,
                            "offers": one.offers,
                        })
                    })
                    .collect();
            }
        }
        success(&data)
    }
}

fn split(traded: &Traded) -> Value {
    json!({"bought": traded.bought, "sold": traded.sold, "unsure": traded.unsure})
}

fn clock(time: Time) -> String {
    let (hour, minute, second) = time.as_hms();
    format!("{hour:02}:{minute:02}:{second:02}")
}
