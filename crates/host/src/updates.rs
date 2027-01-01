//! The update routes, for the desk on this computer only: remote devices are
//! refused by the gateway.
//!
//! Nothing here installs unless the user asks. While a market is open the
//! answer is a refusal that says why, and the user can ask again with
//! `anyway`.

use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, builtin_special_sessions};
use flinttrade_store::workspace::DATA_FORMAT;
use flinttrade_store::{Workspace, WorkspaceLease};
use flinttrade_update::helper::{self, Waits};
use flinttrade_update::machine::{Place, ThisComputer};
use flinttrade_update::notices::SafetyNotices;
use flinttrade_update::rules::RuleUpdates;
use flinttrade_update::{HELPER_ARGUMENT, Settings, Stage, UpdateError, Updates};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::engine;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;

const VERSION: &str = include_str!("../../../VERSION");
/// How long a new version answers before it says that it runs.
const SETTLED: Duration = Duration::from_secs(15);
/// How often it is asked whether it is time to look for a new version.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// How long after the start the safety notices are first asked for.
const SOON: Duration = Duration::from_secs(60);

/// This version, without the `v`.
#[must_use]
pub fn version() -> &'static str {
    VERSION.trim().trim_start_matches('v')
}

/// The update routes on the host's workspace.
pub struct UpdateRoutes {
    updates: Updates,
    rules: RuleUpdates,
    notices: SafetyNotices,
    signed_in: SignedIn,
    now: fn() -> OffsetDateTime,
}

impl std::fmt::Debug for UpdateRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateRoutes").finish_non_exhaustive()
    }
}

/// If this program was started as the update's helper, do that and nothing
/// else.
#[must_use]
pub fn helper_mode() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != HELPER_ARGUMENT {
        return None;
    }
    let done = args
        .next()
        .ok_or_else(|| "which folder?".to_owned())
        .and_then(|dir| help(Path::new(&dir)));
    Some(match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("flinttrade-host: the update: {error}");
            ExitCode::FAILURE
        }
    })
}

fn help(dir: &Path) -> Result<(), String> {
    let job = helper::job(dir).ok_or("there is no update to do")?;
    let place = Place {
        package: job.package,
        desk: job.desk,
    };
    let mut computer = ThisComputer::new(place, &job.workspace);
    helper::finish(dir, &mut computer, Waits::default())
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Put right what an update left when the computer stopped part way. Call it
/// before anything opens the workspace's files.
///
/// # Errors
///
/// When they cannot be put right.
pub fn recover(workspace: &Workspace, lease: &WorkspaceLease) -> std::io::Result<()> {
    helper::recover(&workspace.updates_dir(), lease, version())
}

/// Say that this version runs, once it has for a little while.
pub async fn say_started(workspace: Workspace) {
    tokio::time::sleep(SETTLED).await;
    if let Err(error) = helper::say_started(&workspace.updates_dir(), version(), DATA_FORMAT) {
        eprintln!("flinttrade-host: the update was not told that this version runs: {error}");
    }
}

/// The newest rules and charges there are, from here on. Call it before
/// anything reads one.
#[must_use]
pub fn start_rules(workspace: &Workspace) -> RuleUpdates {
    let (rules, passed_over) = RuleUpdates::start(workspace);
    if let Some(error) = passed_over {
        eprintln!("flinttrade-host: the built-in rules and charges are used: {error}");
    }
    rules
}

/// The safety notices for this version that `workspace` keeps.
#[must_use]
pub fn safety_notices(workspace: &Workspace) -> SafetyNotices {
    SafetyNotices::open(workspace, version())
}

/// The makers' holds on new Live orders, from `notices`.
#[derive(Debug, Clone)]
pub struct NoticeHolds(pub SafetyNotices);

impl flinttrade_engine::MakersHold for NoticeHolds {
    fn why(&self, broker: &str) -> Option<String> {
        self.0.holds_live(broker)
    }
}

/// Look for a new version, and for newer rules and charges, once a day, and
/// for safety notices every half hour, if the user lets it.
pub async fn keep_looking(workspace: Workspace, rules: RuleUpdates, notices: SafetyNotices) {
    let updates = Updates::new(&workspace, version(), DATA_FORMAT);
    let mut wait = SOON;
    loop {
        tokio::time::sleep(wait).await;
        wait = EVERY;
        if updates.can_update() && updates.settings().look {
            look_for_notices(&notices).await;
        }
        if updates.is_due(OffsetDateTime::now_utc())
            && let Err(error) = updates.look().await
        {
            eprintln!("flinttrade-host: looking for a new version: {error}");
        }
        if updates.can_update()
            && updates.settings().look
            && rules.is_due(OffsetDateTime::now_utc())
        {
            look_for_rules(&rules).await;
        }
    }
}

async fn look_for_rules(rules: &RuleUpdates) {
    if let Err(error) = rules.look().await {
        eprintln!("flinttrade-host: looking for newer rules and charges: {error}");
    }
}

async fn look_for_notices(notices: &SafetyNotices) {
    if let Err(error) = notices.look().await {
        eprintln!("flinttrade-host: looking for safety notices: {error}");
    }
}

impl UpdateRoutes {
    /// The routes on `workspace`, whose rules and charges are `rules` and
    /// whose safety notices are `notices`.
    #[must_use]
    pub fn new(workspace: &Workspace, rules: RuleUpdates, notices: SafetyNotices) -> Self {
        Self::with(
            workspace.root(),
            Updates::new(workspace, version(), DATA_FORMAT),
            rules,
            notices,
            OffsetDateTime::now_utc,
        )
    }

    /// These updates, with the time from `now`. For tests.
    #[doc(hidden)]
    #[must_use]
    pub fn with(
        root: &Path,
        updates: Updates,
        rules: RuleUpdates,
        notices: SafetyNotices,
        now: fn() -> OffsetDateTime,
    ) -> Self {
        Self {
            updates,
            rules,
            notices,
            signed_in: SignedIn::new(root),
            now,
        }
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path == "/v1/updates" || path.starts_with("/v1/updates/")
    }

    /// Answers an update route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match self.signed_in.read(request, peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        engine::answer(self.act(&request).await)
    }

    async fn act(&self, request: &flinttrade_engine::Request) -> flinttrade_engine::Response {
        if request.method == Method::GET {
            return match request.path.as_str() {
                "/v1/updates" => self.standing(),
                _ => refuse(StatusCode::NOT_FOUND, "Not found"),
            };
        }
        let body = request.json_object();
        let done = match request.path.as_str() {
            "/v1/updates/look" => {
                let looked = self.updates.look().await.map(|_| ());
                if self.updates.can_update() {
                    look_for_rules(&self.rules).await;
                    look_for_notices(&self.notices).await;
                }
                looked
            }
            "/v1/updates/prepare" => self.updates.prepare().await.map(|_| ()),
            "/v1/updates/settings" => match body.get("look").and_then(Value::as_bool) {
                Some(look) => self.updates.choose(Settings { look }),
                None => return refuse(StatusCode::BAD_REQUEST, "look must be true or false"),
            },
            path @ ("/v1/updates/install" | "/v1/updates/go-back") => {
                let warnings = self.warnings();
                if body.get("anyway") != Some(&Value::Bool(true)) && !warnings.is_empty() {
                    return flinttrade_engine::Response::coded(
                        StatusCode::CONFLICT,
                        "update_needs_a_yes",
                        &warnings.join(" "),
                    );
                }
                if path == "/v1/updates/install" {
                    self.updates.begin()
                } else {
                    self.updates.go_back()
                }
            }
            _ => return refuse(StatusCode::NOT_FOUND, "Not found"),
        };
        match done {
            Ok(()) => self.standing(),
            Err(error) => refuse(status_of(&error), &error.to_string()),
        }
    }

    fn standing(&self) -> flinttrade_engine::Response {
        let updates = &self.updates;
        let body = json!({
            "status": "success",
            "data": {
                "version": version(),
                "can_update": updates.can_update(),
                "looks_by_itself": updates.settings().look,
                "found": updates.found(),
                "ready": updates.ready(),
                "before": updates.before(),
                "going_back_needs_older_files": updates.going_back_needs_older_files(),
                "warnings": self.warnings(),
                "last": updates.last(),
                // The numbers of the rule and charge tables.
                "rules": self.rules.standing(),
                // Warnings about this version, from its makers.
                "safety_notices": self.notices.here(),
                // The desk closes when this turns true.
                "waiting_for_close": helper::job(updates.dir())
                    .is_some_and(|job| job.stage == Stage::Waiting),
            },
        });
        flinttrade_engine::Response::new(StatusCode::OK, body)
    }

    /// Why now is not a good time.
    fn warnings(&self) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if market_is_open((self.now)()) {
            warnings.push("A market is open now.");
        }
        // The engine without Python has no broker's positions to look at yet.
        warnings.push(
            "FlintTrade cannot see your open positions here. It places no exits while it updates.",
        );
        warnings
    }
}

/// Whether any Indian market has its session now. Holidays are not known
/// here, so a holiday counts as open.
fn market_is_open(now: OffsetDateTime) -> bool {
    let calendar = Calendar::with_specials(builtin_special_sessions());
    let now = IstDateTime::from_offset(now);
    [Venue::Nse, Venue::Nfo, Venue::Cds, Venue::Mcx]
        .into_iter()
        .any(|venue| calendar.session_active(venue, now, &Instrument::SEGMENT))
}

fn status_of(error: &UpdateError) -> StatusCode {
    match error {
        UpdateError::Network(_) | UpdateError::Answer(_) | UpdateError::Proof(_) => {
            StatusCode::BAD_GATEWAY
        }
        UpdateError::Files(_) => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::CONFLICT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn commodity_evenings_count_as_market_hours() {
        assert!(market_is_open(datetime!(2026-12-29 11:00 +5:30)));
        assert!(market_is_open(datetime!(2026-12-29 22:00 +5:30)));
        assert!(!market_is_open(datetime!(2026-12-29 07:00 +5:30)));
        assert!(!market_is_open(datetime!(2027-01-03 11:00 +5:30)));
    }
}
