//! Whether this computer's internet address is one each broker expects.
//!
//! A broker takes orders through its API only from the address its client
//! registered, and refuses them from any other. Most home connections change
//! address now and then, and a VPN changes it at once, so the user can check
//! before going Live instead of finding out from a refused order.
//!
//! It is a check for the user to read, and holds no order back: the address
//! may have been typed wrong here, and an exit must always be tried. The user
//! types in what they registered, since only Dhan's API can say it. The
//! address itself is asked of [`SERVICE`], and only when the user asks.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_store::Workspace;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Map, Value, json};

use crate::brokers;
use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;

/// Says the address a request came from, as plain text. IPv4 only, as the
/// addresses registered with brokers are.
pub const SERVICE: &str = "https://api.ipify.org";
/// The file with what the user typed, in the workspace.
const FILE: &str = "registered-addresses.json";
/// SEBI's rules: one address and one spare for each client.
const MOST: usize = 2;
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// How long an answer is shown: a connection can change address.
const KEEP: Duration = Duration::from_secs(10 * 60);

type Registered = BTreeMap<String, Vec<Ipv4Addr>>;

/// The address routes.
pub struct AddressRoutes {
    file: PathBuf,
    service: String,
    signed_in: SignedIn,
    current: Mutex<Option<(Instant, Ipv4Addr)>>,
}

impl std::fmt::Debug for AddressRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddressRoutes").finish_non_exhaustive()
    }
}

impl AddressRoutes {
    /// The routes on `workspace`, asking `service` for the address.
    #[must_use]
    pub fn new(workspace: &Workspace, service: &str) -> Self {
        Self {
            file: workspace.root().join(FILE),
            service: service.to_owned(),
            signed_in: SignedIn::new(workspace.root()),
            current: Mutex::new(None),
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == "/v1/address" || path.starts_with("/v1/address/")
    }

    /// Answers an address route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        match self.signed_in.read(request, peer).await {
            Ok(request) => engine::answer(self.act(&request).await),
            Err(refused) => *refused,
        }
    }

    async fn act(&self, request: &flinttrade_engine::Request) -> flinttrade_engine::Response {
        match (&request.method, request.path.as_str()) {
            (&Method::GET, "/v1/address") => {}
            (&Method::POST, "/v1/address/look") => {
                let Some(address) = self.look().await else {
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "This computer's internet address could not be found out. Try again.",
                    );
                };
                *self.current() = Some((Instant::now(), address));
            }
            (&Method::POST, "/v1/address/registered") => {
                if let Err((status, message)) = self.register(&request.json_object()) {
                    return refuse(status, &message);
                }
            }
            _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
        }
        self.standing()
    }

    fn standing(&self) -> flinttrade_engine::Response {
        let registered = match self.read() {
            Ok(registered) => registered,
            Err(error) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, &unreadable(&error)),
        };
        let current = self
            .current()
            .filter(|(asked, _)| asked.elapsed() < KEEP)
            .map(|(_, address)| address);
        let rows: Vec<Value> = brokers::names()
            .map(|(code, name)| {
                let addresses = registered.get(code).map(Vec::as_slice).unwrap_or_default();
                let state = match current {
                    _ if addresses.is_empty() => "not_told",
                    None => "not_checked",
                    Some(current) if addresses.contains(&current) => "same",
                    Some(_) => "different",
                };
                json!({"broker": code, "name": name, "registered": addresses, "state": state})
            })
            .collect();
        let body = json!({"status": "success", "data": {"current": current, "brokers": rows}});
        flinttrade_engine::Response::new(StatusCode::OK, body)
    }

    /// The address this computer's requests come from.
    async fn look(&self) -> Option<Ipv4Addr> {
        let mut answer = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(ANSWER_WITHIN)
            .build()
            .ok()?
            .get(&self.service)
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let mut text = Vec::new();
        while let Some(part) = answer.chunk().await.ok()? {
            text.extend_from_slice(&part);
            // The longest address is 15 characters.
            if text.len() > 64 {
                return None;
            }
        }
        public(std::str::from_utf8(&text).ok()?)
    }

    fn register(&self, body: &Map<String, Value>) -> Result<(), (StatusCode, String)> {
        let wrong = |message: &str| (StatusCode::BAD_REQUEST, message.to_owned());
        let broker = body
            .get("broker")
            .and_then(Value::as_str)
            .filter(|broker| brokers::names().any(|(code, _)| code == *broker))
            .ok_or_else(|| wrong("Choose a broker FlintTrade knows."))?;
        let addresses = body
            .get("addresses")
            .and_then(Value::as_array)
            .filter(|addresses| addresses.len() <= MOST)
            .ok_or_else(|| wrong("A broker takes one address and one spare."))?
            .iter()
            .map(|address| address.as_str().and_then(public))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                wrong(
                    "That is not a public address. Type the four numbers your broker's API page shows.",
                )
            })?;
        // One change at a time, so none is lost.
        let _changing = self.current();
        let failed = |error: io::Error| (StatusCode::INTERNAL_SERVER_ERROR, unreadable(&error));
        let mut registered = self.read().map_err(failed)?;
        if addresses.is_empty() {
            registered.remove(broker);
        } else {
            registered.insert(broker.to_owned(), addresses);
        }
        self.write(&registered).map_err(failed)
    }

    fn read(&self) -> io::Result<Registered> {
        match fs::read(&self.file) {
            Ok(text) => Ok(serde_json::from_slice(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Registered::new()),
            Err(error) => Err(error),
        }
    }

    /// Replaces the file in one step.
    fn write(&self, registered: &Registered) -> io::Result<()> {
        let new = self.file.with_extension("json.partial");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&new)?;
        file.write_all(&serde_json::to_vec_pretty(registered)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, &self.file)
    }

    fn current(&self) -> MutexGuard<'_, Option<(Instant, Ipv4Addr)>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn unreadable(error: &io::Error) -> String {
    format!("The registered addresses could not be read or saved: {error}")
}

/// An address the internet can see. One of a home or provider network can't
/// be registered.
fn public(text: &str) -> Option<Ipv4Addr> {
    let address: Ipv4Addr = text.trim().parse().ok()?;
    let [first, second, ..] = address.octets();
    let shared = first == 100 && (64..128).contains(&second);
    let inside = address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        || shared
        || first == 0
        || first >= 224;
    (!inside).then_some(address)
}
