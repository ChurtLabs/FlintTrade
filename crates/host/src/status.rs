//! What the desk asks to know how the engine stands, where no Flask runs:
//! the signed-in user's mode, the kill switch and the decision model, and how this computer and
//! its broker sessions are doing. The answers have the shape of Flask's.
//!
//! What can't be read is said to be unknown, never fine.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use flinttrade_core::safety::clock;
use flinttrade_engine::ClockCheck as _;
use flinttrade_engine::session::{ModeClaim, Session, mode_claim};
use flinttrade_store::Workspace;
use flinttrade_store::emergency_journal::{EVERY_ACCOUNT, EmergencyJournal, EmergencySource};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use sysinfo::{MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::brokers::accounts::Accounts;
use crate::clock_check::HostClockCheck;
use crate::engine;
use crate::engine::studio::StudioModel;
use crate::local::{SignedIn, refuse};
use crate::proxy::Body;

const OPERATOR_STATUS: &str = "/api/v1/operator/status";
const HEALTH: &str = "/api/v1/health";

const MIB: f64 = 1024.0 * 1024.0;
const GIB: f64 = 1024.0 * MIB;

/// The operator status and health routes.
pub struct StatusRoutes {
    root: PathBuf,
    accounts: Option<Arc<Accounts>>,
    signed_in: SignedIn,
    decision_model: Option<Arc<StudioModel>>,
    clock_check: Option<Arc<HostClockCheck>>,
}

impl std::fmt::Debug for StatusRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusRoutes").finish_non_exhaustive()
    }
}

impl StatusRoutes {
    /// The standing of `workspace` and the broker sessions in `accounts`.
    #[must_use]
    pub fn new(workspace: &Workspace, accounts: Option<Arc<Accounts>>) -> Self {
        Self {
            root: workspace.root().to_path_buf(),
            accounts,
            signed_in: SignedIn::new(workspace.root()),
            decision_model: None,
            clock_check: None,
        }
    }

    /// Also says how `model` stands.
    #[must_use]
    pub fn with_decision_model(mut self, model: Arc<StudioModel>) -> Self {
        self.decision_model = Some(model);
        self
    }

    /// Also says how this computer's clock stands.
    #[must_use]
    pub fn with_clock_check(mut self, check: Arc<HostClockCheck>) -> Self {
        self.clock_check = Some(check);
        self
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        matches!(path, OPERATOR_STATUS | HEALTH)
    }

    /// Answers a status route.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let (request, session) = match self.signed_in.read_as(request, peer).await {
            Ok(read) => read,
            Err(refused) => return *refused,
        };
        if request.method != Method::GET {
            return engine::answer(refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"));
        }
        let (status, body) = if request.path == HEALTH {
            self.health().await
        } else {
            (StatusCode::OK, self.operator(&session).await)
        };
        engine::answer(flinttrade_engine::Response::new(status, body))
    }

    async fn operator(&self, session: &Session) -> Value {
        let journal = EmergencyJournal::new(&self.root);
        let stopped = tokio::task::spawn_blocking(move || {
            journal.blocks(EmergencySource::L5, EVERY_ACCOUNT).ok()
        })
        .await
        .ok()
        .flatten();
        let mut data = operator(session, stopped);
        if let Some(model) = &self.decision_model {
            data["decision_model"] = model.told();
        }
        let accepted = flinttrade_engine::risk_notice::accepted(&self.root);
        data["risk_notice"] = json!({"status": "ok", "value": accepted});
        if let Some(check) = &self.clock_check {
            data["clock"] = clock_standing(check.ahead());
        }
        json!({"status": "success", "data": data})
    }

    async fn health(&self) -> (StatusCode, Value) {
        let brokers = match &self.accounts {
            None => unavailable("No broker accounts here"),
            Some(accounts) => match accounts.read_held().await {
                Err(_) => unavailable("The broker accounts can't be read"),
                Ok(held) => {
                    let rows = held.iter().map(|held| {
                        let there = accounts.session(&held.place).is_some();
                        (held.place.account.as_str(), there)
                    });
                    brokers(&rows.collect::<Vec<_>>())
                }
            },
        };
        let root = self.root.clone();
        let read = tokio::task::spawn_blocking(move || (disk(&root), Computer::read()));
        let (disk, computer) = read.await.unwrap_or_else(|_| {
            let none = || unavailable("Not measured");
            (none(), Computer::with(none))
        });
        let overall = worst(&[&brokers, &disk, &computer.memory]);
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let body = json!({
            "status": overall,
            "observed_at": now.map(|now| now.as_secs_f64()).ok(),
            "vantage": "core",
            "broker": brokers,
            "disk": disk,
            "memory": computer.memory,
            "cpu": computer.cpu,
            "gpu": unavailable("Host gpu unavailable"),
            "network": computer.network,
        });
        let status = if overall == "ok" {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        (status, body)
    }
}

/// The operator status document. `stopped` is whether the kill switch is on,
/// `None` when its record can't be read.
fn operator(session: &Session, stopped: Option<bool>) -> Value {
    let unknown = || json!({"status": "unknown", "reason": "unavailable"});
    let mode = match mode_claim(session) {
        ModeClaim::Mode(_) => json!({"status": "ok", "value": session.mode_text()}),
        _ => unknown(),
    };
    let kill_switch = stopped.map_or_else(
        unknown,
        |active| json!({"status": "ok", "active": active, "reason": null}),
    );
    json!({
        "mode": mode,
        "live_unlocked": {"status": "ok", "value": session.live_unlocked()},
        "connected_read": unknown(),
        "decision_model": {"status": "unknown", "reason_code": null, "live_qualified": null},
        "kill_switch": kill_switch,
        "session": unknown(),
        "broker": unknown(),
        "dispatch": unknown(),
        "strategy": unknown(),
        "migration_blocked": unknown(),
    })
}

/// How the clock stands: how far off it is, once that is worth telling, and
/// whether new Live orders wait for it.
fn clock_standing(ahead: Option<f64>) -> Value {
    ahead.map_or_else(
        || json!({"status": "unknown", "reason": "unavailable"}),
        |ahead| {
            let gap = clock::warns(ahead).then(|| clock::gap(ahead));
            json!({"status": "ok", "gap": gap, "holds": clock::holds(ahead)})
        },
    )
}

fn unavailable(note: &str) -> Value {
    json!({"status": "unavailable", "scope": "unavailable", "note": note})
}

/// The broker accounts, each with whether it is signed in. Sessions end every
/// day, so one that has to sign in again is not a fault of the engine.
fn brokers(accounts: &[(&str, bool)]) -> Value {
    let connected = accounts.iter().filter(|(_, there)| *there).count();
    let rows = accounts
        .iter()
        .map(|(account, there)| json!({"account_id": account, "connected": there}));
    json!({
        "status": if connected == accounts.len() { "ok" } else { "degraded" },
        "connected": connected,
        "disconnected": accounts.len() - connected,
        "total": accounts.len(),
        "accounts": rows.collect::<Vec<_>>(),
    })
}

/// What a share in percent says about a part.
fn fullness(percent: f64, degraded_above: f64, error_above: f64) -> &'static str {
    if percent > error_above {
        "error"
    } else if percent > degraded_above {
        "degraded"
    } else {
        "ok"
    }
}

fn worst(parts: &[&Value]) -> &'static str {
    let any = |status: &str| parts.iter().any(|part| part["status"] == status);
    if any("error") {
        "error"
    } else if any("degraded") || any("unavailable") {
        "degraded"
    } else {
        "ok"
    }
}

/// To so many decimal places, for showing.
fn rounded(value: f64, places: i32) -> f64 {
    let scale = 10_f64.powi(places);
    (value * scale).round() / scale
}

/// Sizes are for showing, so what a float leaves out does not matter.
#[allow(clippy::cast_precision_loss)]
fn size(bytes: u64, unit: f64) -> f64 {
    bytes as f64 / unit
}

/// The share `used` is of `total`, in percent, when there is a total.
fn share(used: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| size(used, 1.0) / size(total, 1.0) * 100.0)
}

fn disk(root: &Path) -> Value {
    let (Ok(total), Ok(free)) = (fs4::total_space(root), fs4::available_space(root)) else {
        return unavailable("Host disk unavailable");
    };
    let used = total.saturating_sub(free);
    let Some(percent) = share(used, total) else {
        return unavailable("Host disk unavailable");
    };
    json!({
        "status": fullness(percent, 80.0, 95.0),
        "scope": "host",
        "total_gb": rounded(size(total, GIB), 2),
        "used_gb": rounded(size(used, GIB), 2),
        "free_gb": rounded(size(free, GIB), 2),
        "percent_used": rounded(percent, 1),
        "used_pct": rounded(percent, 1),
    })
}

/// This computer's own figures.
struct Computer {
    memory: Value,
    cpu: Value,
    network: Value,
}

impl Computer {
    fn with(figure: impl Fn() -> Value) -> Self {
        Self {
            memory: figure(),
            cpu: figure(),
            network: figure(),
        }
    }

    /// Reads them. Blocks for as long as the processor has to be watched.
    fn read() -> Self {
        let Ok(mut system) = System::new() else {
            return Self {
                network: network(),
                ..Self::with(|| unavailable("Not measured"))
            };
        };
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        system.refresh_cpu_usage();
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        system.refresh_cpu_usage();
        Self {
            memory: memory(&mut system),
            cpu: cpu(&system),
            network: network(),
        }
    }
}

fn memory(system: &mut System) -> Value {
    let total = system.total_memory();
    let used = total.saturating_sub(system.available_memory());
    let Some(percent) = share(used, total) else {
        return unavailable("Host memory unavailable");
    };
    let mut memory = json!({
        "status": fullness(percent, 80.0, 95.0),
        "scope": "host",
        "used_mb": rounded(size(used, MIB), 1),
        "total_mb": rounded(size(total, MIB), 1),
        "used_pct": rounded(percent, 1),
    });
    if let Ok(own) = sysinfo::get_current_pid() {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[own]),
            false,
            ProcessRefreshKind::nothing().with_memory(),
        );
        if let Some(process) = system.process(own) {
            memory["process"] = json!({
                "scope": "process",
                "rss_mb": rounded(size(process.memory(), MIB), 1),
                "vms_mb": rounded(size(process.virtual_memory(), MIB), 1),
                "percent": share(process.memory(), total).map(|part| rounded(part, 2)),
            });
        }
    }
    memory
}

fn cpu(system: &System) -> Value {
    let cores = system.cpus().len();
    let percent = f64::from(system.global_cpu_usage());
    if cores == 0 || !(0.0..=100.0).contains(&percent) {
        return unavailable("Host cpu unavailable");
    }
    json!({
        "status": fullness(percent, 90.0, 98.0),
        "scope": "host",
        "used_pct": rounded(percent, 1),
        "cores": cores,
    })
}

fn network() -> Value {
    let networks = Networks::new_with_refreshed_list().ok();
    let Some(networks) = networks.filter(|networks| !networks.is_empty()) else {
        return unavailable("Host network unavailable");
    };
    let sum = |count: fn(&sysinfo::NetworkData) -> u64| {
        networks
            .values()
            .map(count)
            .fold(0_u64, u64::saturating_add)
    };
    json!({
        "status": "ok",
        "scope": "host",
        "bytes_sent": sum(sysinfo::NetworkData::total_transmitted),
        "bytes_recv": sum(sysinfo::NetworkData::total_received),
    })
}

#[cfg(test)]
mod tests {
    use flinttrade_view::engine::{Condition, Health, OperatorStatus};

    use super::*;

    fn session(claims: Value) -> Session {
        let Value::Object(claims) = claims else {
            panic!("claims are an object")
        };
        Session { claims }
    }

    fn read(session: &Session, stopped: Option<bool>) -> OperatorStatus {
        serde_json::from_value(operator(session, stopped)).expect("the desk reads it")
    }

    #[test]
    fn it_says_the_signed_mode_and_never_guesses_one() {
        let practice = session(json!({"mode": "practice"}));
        let told = read(&practice, Some(false));
        assert_eq!(told.mode.known().map(String::as_str), Some("practice"));
        assert_eq!(told.live_unlocked.known(), Some(&false));

        for claims in [json!({}), json!({"mode": "explore"}), json!({"mode": 1})] {
            assert_eq!(read(&session(claims), Some(false)).mode.known(), None);
        }
        let live = session(json!({"mode": "live", "live_mode_unlocked": true}));
        assert_eq!(read(&live, None).live_unlocked.known(), Some(&true));
    }

    #[test]
    fn a_kill_switch_that_cannot_be_read_is_unknown() {
        let session = session(json!({"mode": "practice"}));
        assert_eq!(read(&session, Some(true)).kill_switch.active, Some(true));
        let unread = read(&session, None).kill_switch;
        assert_eq!((unread.status.as_str(), unread.active), ("unknown", None));
    }

    #[test]
    fn a_wrong_clock_is_told_before_it_holds_an_order() {
        let told = |ahead: Option<f64>| {
            let mut data = operator(&session(json!({"mode": "practice"})), Some(false));
            data["clock"] = clock_standing(ahead);
            let read: OperatorStatus = serde_json::from_value(data).expect("the desk reads it");
            read.clock.expect("clock")
        };
        let right = told(Some(0.4));
        assert_eq!((right.gap.as_deref(), right.holds), (None, false));
        let small = told(Some(3.0));
        assert_eq!(small.gap.as_deref(), Some("3 seconds ahead"));
        assert!(!small.holds);
        let large = told(Some(-120.0));
        assert_eq!(large.gap.as_deref(), Some("2 minutes behind"));
        assert!(large.holds);
        let unknown = told(None);
        assert_eq!((unknown.status.as_str(), unknown.holds), ("unknown", false));
    }

    #[test]
    fn a_broker_to_sign_in_to_again_is_no_fault() {
        assert_eq!(brokers(&[])["status"], "ok");
        assert_eq!(brokers(&[("a", true)])["status"], "ok");
        assert_eq!(brokers(&[("a", false)])["status"], "degraded");
        assert_eq!(brokers(&[("a", false), ("b", true)])["connected"], 1);
    }

    #[test]
    fn the_worst_part_is_the_whole() {
        let part = |status: &str| json!({"status": status});
        assert_eq!(worst(&[&part("ok"), &part("ok")]), "ok");
        assert_eq!(worst(&[&part("ok"), &part("unavailable")]), "degraded");
        assert_eq!(worst(&[&part("degraded"), &part("error")]), "error");
        assert_eq!(fullness(80.0, 80.0, 95.0), "ok");
        assert_eq!(fullness(80.1, 80.0, 95.0), "degraded");
        assert_eq!(fullness(95.1, 80.0, 95.0), "error");
    }

    #[test]
    fn it_reads_this_computer() {
        let folder = tempfile::tempdir().expect("tempdir");
        let computer = Computer::read();
        let told: Health = serde_json::from_value(json!({
            "status": "ok",
            "disk": disk(folder.path()),
            "memory": computer.memory,
            "cpu": computer.cpu,
            "network": computer.network,
        }))
        .expect("the desk reads it");
        let disk = told.disk.expect("disk");
        assert!(disk.total_gb > Some(0.0), "{disk:?}");
        let memory = told.memory.expect("memory");
        assert!(memory.used_mb < memory.total_mb, "{memory:?}");
        assert!(memory.process.expect("the engine's own").rss_mb > Some(0.0));
        let cpu = told.cpu.expect("cpu");
        assert!(cpu.status != Condition::Unknown, "{cpu:?}");
    }
}
