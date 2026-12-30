//! The desk's connection to Unsloth Studio.
//!
//! The user installs and runs Studio with Studio's own installer, makes an
//! API key in Studio's own screens, and types Studio's address and that key
//! into the Studio window's Connection tab. [`StudioRunner`] is one entity
//! the desk keeps for its whole run: it checks the address, asks Studio
//! once whether it takes the key, and holds the key for the Assistant and
//! training. Nothing is sent until the user presses Connect.
//!
//! The key is checked on `GET /api/system`, which needs a key with full
//! access: Studio refuses a wrong key there with 401 and an inference-only
//! key with 403. `GET /api/health` is never the check, because it takes a
//! wrong key without a word and only answers less. The same answer is the
//! reading of the computer Studio runs on (processor, memory, disk and
//! graphics cards), and `/api/health` with the key then gives Studio's
//! release and whether it is ready. The Connection tab shows both, and
//! Read again reads them anew.
//!
//! The address follows the Studio crate's rules
//! ([`flinttrade_studio::address`]): plain `http` only to this computer or a
//! private network (Tailscale's included), `https` to any host. Studio on
//! another computer is started there with its own `--host` on such a
//! network.
//!
//! The key is held in memory only. It is wiped when dropped, it is never
//! written to disk or to the log, and `Debug` never shows it. Disconnect
//! drops it, and so does quitting. The key moves to FlintTrade's vault
//! once the desk opens the vault; until then the user types it again after
//! each start. The address is saved with the desk's other settings.
//!
//! What the runner never does:
//!
//! - install, start, stop or watch Studio;
//! - place, change or cancel an order, or talk to the engine at all;
//! - send the key before the address has passed its rules, or to a server
//!   that does not answer as Studio.

pub mod chat;
pub mod decision;
pub mod documents;
pub mod media;
pub mod models;
pub mod train;

pub use flinttrade_desk_core::studio::stream;

use flinttrade_studio::address::{AddressRefused, StudioAddress};
use flinttrade_studio::api::{Health, Liveness};
use flinttrade_studio::client::{self, Client};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::keys::{KeyCheck, check_full_key};
use flinttrade_studio::pin::{UNSLOTH_COMMIT, UNSLOTH_VERSION};
use flinttrade_studio::settings::{AutoSwitch, MultiModel, MultiModelMode, Switch, VramBudget};
use flinttrade_studio::system::{PinMatch, SystemInfo};
use flinttrade_view::assistant::Reach;
use flinttrade_view::studio::{
    AddressFault, Connection, GpuLine, HealthReading, KeyFault, Release, SettingsReading,
    StudioReading, StudioStatus, Unreachable,
};
use gpui_kit::*;

use crate::engine::http::{self, Failure, Limits};
use crate::logbook;

/// The user's one key, held under both of FlintTrade's roles: the
/// Assistant's (chat only) and the engine's (loading models and training).
struct Keys {
    assistant: ApiKey,
    engine: ApiKey,
}

impl Keys {
    fn new(key: ApiKey) -> Self {
        Self {
            assistant: key.for_access(Access::Inference),
            engine: key,
        }
    }
}

/// The desk's connection to Studio.
pub struct StudioRunner {
    /// The address connected to, last tried, or saved in the settings.
    address: Option<StudioAddress>,
    connection: Connection,
    keys: Option<Keys>,
    /// Studio's release, health and computer, as last read while
    /// connected.
    reading: Option<StudioReading>,
    /// Whether a Read again is under way.
    reading_again: bool,
    /// Bumped on every Connect and Disconnect, so a check that finishes
    /// after the user moved on is thrown away.
    round: u64,
    _on_quit: Subscription,
}

impl StudioRunner {
    /// The runner, with the address saved in the settings, if any. Nothing
    /// is sent.
    pub fn new(saved: Option<StudioAddress>, cx: &mut Context<'_, Self>) -> Self {
        let on_quit = cx.on_app_quit(|this: &mut Self, _cx| {
            this.keys = None;
            async {}
        });
        Self {
            address: saved,
            connection: Connection::NotConnected,
            keys: None,
            reading: None,
            reading_again: false,
            round: 0,
            _on_quit: on_quit,
        }
    }

    /// What the address field starts with: the address connected to, last
    /// tried or saved, or Studio's usual address on this computer.
    pub fn address_text(&self) -> String {
        self.address.as_ref().map_or_else(
            || StudioAddress::default().base_url(),
            StudioAddress::base_url,
        )
    }

    /// Studio's address, for building requests. Requests are sent only
    /// while [`StudioRunner::reach`] is ready.
    pub fn address(&self) -> StudioAddress {
        self.address.clone().unwrap_or_default()
    }

    /// The key for `access`, while connected.
    pub fn key(&self, access: Access) -> Option<&ApiKey> {
        let keys = self.keys.as_ref()?;
        match access {
            Access::Inference => Some(&keys.assistant),
            Access::Full => Some(&keys.engine),
        }
    }

    /// Where the connection stands.
    pub const fn connection(&self) -> Connection {
        self.connection
    }

    /// Counts the Connects and Disconnects, so what was done for one is not
    /// taken for another.
    pub const fn round(&self) -> u64 {
        self.round
    }

    /// Whether the Assistant and training can reach Studio.
    pub const fn reach(&self) -> Reach {
        match self.connection {
            Connection::Connected => Reach::Ready,
            Connection::Connecting => Reach::Connecting,
            _ => Reach::NotConnected,
        }
    }

    /// Everything the Connection tab shows.
    pub fn status(&self) -> StudioStatus {
        StudioStatus {
            connection: self.connection,
            address: self.address.as_ref().map(StudioAddress::base_url),
            encrypted: self.address.as_ref().is_some_and(StudioAddress::is_https),
            version: UNSLOTH_VERSION.to_owned(),
            commit: UNSLOTH_COMMIT.to_owned(),
            reading: self.reading.clone(),
        }
    }

    /// Whether Read again may be pressed now.
    pub const fn can_read_again(&self) -> bool {
        matches!(self.connection, Connection::Connected) && !self.reading_again
    }

    /// Reads Studio's health and the computer again, with the engine's
    /// key, in the background. A key Studio now refuses is dropped.
    pub fn read_again(&mut self, cx: &mut Context<'_, Self>) {
        if !self.can_read_again() {
            return;
        }
        let Some(key) = self.key(Access::Full).map(|k| k.for_access(Access::Full)) else {
            return;
        };
        self.reading_again = true;
        let round = self.round;
        let target = self.address();
        let job = cx
            .background_executor()
            .spawn(async move { read(&target, &key, Limits::DESK) });
        cx.spawn(async move |this, cx| {
            let read = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.round != round {
                    return;
                }
                this.reading_again = false;
                match read {
                    Checked::Connected(reading) => this.reading = Some(*reading),
                    Checked::KeyRefused(_) => this.key_refused(cx),
                    Checked::Unreachable(why) => {
                        logbook::note(&format!("studio: read again failed ({why:?})"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Where Studio's own screens open in the browser, while connected.
    pub fn browser_url(&self) -> Option<String> {
        if self.connection != Connection::Connected {
            return None;
        }
        self.address.as_ref().map(|a| format!("{}/", a.base_url()))
    }

    /// The user pressed Connect with `address_text` and `key_text`. Checks
    /// the address and the key's form here, then asks Studio in the
    /// background. Returns the address when it passed its rules, for the
    /// settings. `key_text` is wiped whatever happens.
    pub fn connect(
        &mut self,
        address_text: &str,
        key_text: String,
        cx: &mut Context<'_, Self>,
    ) -> Option<StudioAddress> {
        self.round += 1;
        self.keys = None;
        self.reading = None;
        self.reading_again = false;
        let address = match StudioAddress::parse(address_text) {
            Ok(address) => address,
            Err(refused) => {
                wipe(key_text);
                self.connection = Connection::AddressRefused(address_fault(refused));
                cx.notify();
                return None;
            }
        };
        self.address = Some(address.clone());
        let trimmed = key_text.trim().to_owned();
        wipe(key_text);
        if trimmed.is_empty() {
            self.connection = Connection::KeyRefused(KeyFault::Missing);
            cx.notify();
            return Some(address);
        }
        // A refused text is wiped by `ApiKey::new`.
        let Ok(key) = ApiKey::new(trimmed, Access::Full) else {
            self.connection = Connection::KeyRefused(KeyFault::NotAKey);
            cx.notify();
            return Some(address);
        };
        self.connection = Connection::Connecting;
        let round = self.round;
        let target = address.clone();
        let job = cx
            .background_executor()
            .spawn(async move { (check(&target, &key, Limits::DESK), key) });
        cx.spawn(async move |this, cx| {
            let (checked, key) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.round != round {
                    // Disconnected, or connected again, meanwhile.
                    return;
                }
                this.connection = match checked {
                    Checked::Connected(reading) => {
                        logbook::note("studio: connected");
                        this.keys = Some(Keys::new(key));
                        this.reading = Some(*reading);
                        Connection::Connected
                    }
                    Checked::KeyRefused(fault) => {
                        logbook::note(&format!("studio: the key was refused ({fault:?})"));
                        Connection::KeyRefused(fault)
                    }
                    Checked::Unreachable(why) => {
                        logbook::note(&format!("studio: not reachable ({why:?})"));
                        Connection::Unreachable(why)
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Some(address)
    }

    /// The user pressed Disconnect: the key is dropped from memory.
    pub fn disconnect(&mut self, cx: &mut Context<'_, Self>) {
        self.round += 1;
        self.keys = None;
        self.reading = None;
        self.reading_again = false;
        self.connection = Connection::NotConnected;
        cx.notify();
    }

    /// Studio answered 401 to the key during later work: the key is
    /// dropped, and the user connects again with a key made in Studio.
    pub fn key_refused(&mut self, cx: &mut Context<'_, Self>) {
        if self.keys.is_none() {
            return;
        }
        logbook::note("studio: the key was refused; dropped");
        self.round += 1;
        self.keys = None;
        self.reading = None;
        self.reading_again = false;
        self.connection = Connection::KeyRefused(KeyFault::Refused);
        cx.notify();
    }
}

/// Wipes a string's bytes before it is freed.
fn wipe(text: String) {
    let mut bytes = text.into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

const fn address_fault(refused: AddressRefused) -> AddressFault {
    match refused {
        AddressRefused::Empty => AddressFault::Empty,
        AddressRefused::NotAnAddress => AddressFault::NotAnAddress,
        AddressRefused::Scheme => AddressFault::Scheme,
        AddressRefused::UserInfo => AddressFault::UserInfo,
        AddressRefused::Path => AddressFault::Path,
        AddressRefused::Query => AddressFault::Query,
        AddressRefused::Fragment => AddressFault::Fragment,
        AddressRefused::Host => AddressFault::Host,
        AddressRefused::Port => AddressFault::Port,
        AddressRefused::Unusable => AddressFault::Unusable,
        AddressRefused::HttpName => AddressFault::HttpName,
        AddressRefused::HttpPublic => AddressFault::HttpPublic,
    }
}

/// What the Connect check found.
#[derive(Debug, Clone, PartialEq)]
enum Checked {
    Connected(Box<StudioReading>),
    KeyRefused(KeyFault),
    Unreachable(Unreachable),
}

/// Asks Studio at `address` whether it is Studio (`GET /api/liveness`, no
/// key), then reads it with `key` ([`read`]). The key is sent only after
/// the first answer was Studio's.
fn check(address: &StudioAddress, key: &ApiKey, limits: Limits) -> Checked {
    let client = Client::new(address.clone());
    let live = match http::send_studio(address, client.liveness(), limits) {
        Ok(answer) => answer,
        Err(Failure::NotRunning) => return Checked::Unreachable(Unreachable::NoAnswer),
        Err(Failure::Secure) => return Checked::Unreachable(Unreachable::Secure),
        // Something answered, but not as Studio does.
        Err(_) => return Checked::Unreachable(Unreachable::NotStudio),
    };
    match client::read::<Liveness>(live.status, &live.body) {
        Ok(liveness) if liveness.is_live_studio() => {}
        _ => return Checked::Unreachable(Unreachable::NotStudio),
    }
    read(address, key, limits)
}

/// Checks `key` on `GET /api/system`, which is also the reading of the
/// computer, then reads `GET /api/health` with it for Studio's release and
/// readiness. Each request is sent once. A health answer that does not
/// come shows Studio as not ready; it never fails the key.
fn read(address: &StudioAddress, key: &ApiKey, limits: Limits) -> Checked {
    let client = Client::new(address.clone());
    let Ok(request) = client.system(key, false) else {
        return Checked::KeyRefused(KeyFault::Refused);
    };
    let answer = match http::send_studio(address, request, limits) {
        Ok(answer) => answer,
        Err(Failure::NotRunning) => return Checked::Unreachable(Unreachable::NoAnswer),
        Err(Failure::Secure) => return Checked::Unreachable(Unreachable::Secure),
        Err(Failure::TimedOut | Failure::Broken(_) | Failure::TooLarge) => {
            return Checked::Unreachable(Unreachable::Failed);
        }
    };
    match check_full_key(answer.status, &answer.body) {
        KeyCheck::Works => {}
        KeyCheck::Refused => return Checked::KeyRefused(KeyFault::Refused),
        KeyCheck::InferenceOnly => return Checked::KeyRefused(KeyFault::InferenceOnly),
        KeyCheck::Placeholder => return Checked::KeyRefused(KeyFault::Placeholder),
        KeyCheck::Unsure => return Checked::Unreachable(Unreachable::Failed),
    }
    let Ok(system) = client::read::<SystemInfo>(answer.status, &answer.body) else {
        return Checked::Unreachable(Unreachable::Failed);
    };
    let health = client
        .health(key)
        .ok()
        .and_then(|request| http::send_studio(address, request, limits).ok())
        .and_then(|answer| client::read::<Health>(answer.status, &answer.body).ok());
    let mut reading = reading_of(&system, health.as_ref());
    reading.settings = settings_of(&client, address, key, limits);
    Checked::Connected(Box::new(reading))
}

/// Reads, with the full key, the few Studio settings that bear on the
/// decision model and back-tests: how models are kept, idle unloading and
/// loading by request, and the date in chat prompts. Each is read once and
/// may be missing (a managed account is refused the owner's settings); the
/// desk changes none of them.
fn settings_of(
    client: &Client,
    address: &StudioAddress,
    key: &ApiKey,
    limits: Limits,
) -> Option<SettingsReading> {
    fn get<T: serde::de::DeserializeOwned>(
        address: &StudioAddress,
        request: Result<client::Request, client::BuildRefused>,
        limits: Limits,
    ) -> Option<T> {
        let answer = http::send_studio(address, request.ok()?, limits).ok()?;
        client::read::<T>(answer.status, &answer.body).ok()
    }
    let multi: Option<MultiModel> = get(address, client.multi_model(key), limits);
    let vram: Option<VramBudget> = get(address, client.vram_budget(key), limits);
    let switch: Option<AutoSwitch> = get(address, client.auto_switch(key), limits);
    let date: Option<Switch> = get(address, client.current_date_prompt(key), limits);
    let reading = SettingsReading {
        multi_model: multi.map(|m| {
            match m.mode {
                MultiModelMode::Off => "off",
                MultiModelMode::Fit => "fit",
                MultiModelMode::Always => "always",
            }
            .to_owned()
        }),
        vram_share: vram.map(|v| v.fraction),
        idle_unload_seconds: switch.map(|s| s.auto_unload_idle_seconds),
        loads_by_request: switch.map(|s| s.enabled),
        date_in_chats: date.map(|d| d.enabled),
    };
    (reading != SettingsReading::default()).then_some(reading)
}

/// The Connection tab's reading, from Studio's answers.
fn reading_of(system: &SystemInfo, health: Option<&Health>) -> StudioReading {
    let compared = match health.map_or(PinMatch::Unknown, PinMatch::of_health) {
        PinMatch::Same => Release::Same,
        PinMatch::Other { release } => Release::Other(release),
        PinMatch::Source { release } => Release::Source(release),
        PinMatch::Unknown => Release::Unknown,
    };
    let release = health.and_then(|h| match (&h.studio_version, &h.version) {
        (Some(studio), Some(package)) => Some(format!("{studio} ({package})")),
        (Some(one), None) | (None, Some(one)) => Some(one.clone()),
        (None, None) => None,
    });
    let health = health.map_or_else(HealthReading::default, |h| HealthReading {
        healthy: h.status == "healthy",
        detecting: h.hardware_detecting,
        chat_only: (h.chat_only && !h.hardware_detecting).then(|| {
            h.chat_only_reason
                .clone()
                .unwrap_or_else(|| "unknown".to_owned())
        }),
        tools_paused: h.tool_calls_paused == Some(true),
    });
    let disk = system.disk.is_known().then(|| {
        (
            system.disk.free_gb.unwrap_or(0.0),
            system.disk.total_gb.unwrap_or(0.0),
        )
    });
    StudioReading {
        release,
        compared,
        health,
        platform: Some(system.platform.clone()),
        backend: system.device_backend.clone(),
        cores: system.cpu.logical_count,
        cpu_pct: system.cpu.usage_percent,
        memory_gb: Some((system.memory.available_gb, system.memory.total_gb)),
        disk_gb: disk,
        gpus: system
            .gpu
            .devices
            .iter()
            .map(|card| GpuLine {
                name: card.name.clone().unwrap_or_else(|| "unknown".to_owned()),
                total_gb: card.memory_total_gb,
                used_gb: card.vram_used_gb,
                busy_pct: card.gpu_utilization_pct,
                temperature_c: card.temperature_c,
            })
            .collect(),
        settings: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    const LIVE: &str =
        r#"{"status":"alive","service":"Unsloth UI Backend","desktop_protocol_version":1}"#;

    fn answer(status: u16, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// A server on this computer that answers each request in turn with the
    /// next of `answers`, and sends back the request heads it read.
    fn serve(answers: Vec<Vec<u8>>) -> (StudioAddress, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        let (seen_tx, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for reply in answers {
                let Ok((mut socket, _)) = listener.accept() else {
                    return;
                };
                let mut head = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&buffer[..n]),
                    }
                }
                let _ = seen_tx.send(String::from_utf8_lossy(&head).into_owned());
                let _ = socket.write_all(&reply);
            }
        });
        let address =
            StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("an address");
        (address, seen)
    }

    fn fixture(name: &str) -> String {
        let path = format!(
            "{}/../../../crates/studio/tests/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
    }

    fn key() -> ApiKey {
        ApiKey::new("sk-unsloth-made_in_studio".to_owned(), Access::Full).expect("a key")
    }

    fn quick() -> Limits {
        Limits {
            connect: Duration::from_millis(500),
            total: Duration::from_secs(3),
            body: 1 << 16,
        }
    }

    #[::core::prelude::v1::test]
    fn studio_that_takes_the_key_is_connected_and_read() {
        let (address, seen) = serve(vec![
            answer(200, LIVE),
            answer(200, &fixture("system.json")),
            answer(200, &fixture("health_keyed.json")),
        ]);
        let Checked::Connected(reading) = check(&address, &key(), quick()) else {
            panic!("not connected");
        };
        let first = seen.recv().expect("liveness");
        assert!(
            first.starts_with("GET /api/liveness HTTP/1.1\r\n"),
            "{first}"
        );
        assert!(!first.contains("Authorization"), "the key went to liveness");
        let second = seen.recv().expect("system");
        assert!(
            second.starts_with("GET /api/system HTTP/1.1\r\n"),
            "{second}"
        );
        assert!(second.contains("Authorization: Bearer sk-unsloth-made_in_studio\r\n"));
        let third = seen.recv().expect("health");
        assert!(third.starts_with("GET /api/health HTTP/1.1\r\n"), "{third}");
        assert_eq!(reading.compared, Release::Same);
        assert_eq!(
            reading.release.as_deref(),
            Some("v0.1.940-beta (2026.12.14)")
        );
        assert!(reading.health.healthy && reading.health.chat_only.is_none());
        assert_eq!(reading.cores, Some(16));
        assert_eq!(reading.gpus.len(), 1);
        assert_eq!(reading.gpus[0].name, "NVIDIA GeForce RTX 3070");
        assert_eq!(reading.gpus[0].total_gb, Some(8.0));
    }

    #[::core::prelude::v1::test]
    fn studios_settings_that_bear_on_the_decision_model_are_read_and_never_changed() {
        let (address, seen) = serve(vec![
            answer(200, LIVE),
            answer(200, &fixture("system.json")),
            answer(200, &fixture("health_keyed.json")),
            answer(200, &fixture("settings_multi_model.json")),
            answer(200, &fixture("settings_vram_budget.json")),
            answer(200, &fixture("settings_auto_switch.json")),
            answer(200, &fixture("settings_current_date_prompt.json")),
        ]);
        let Checked::Connected(reading) = check(&address, &key(), quick()) else {
            panic!("not connected");
        };
        let heads: Vec<String> = (0..7).map(|_| seen.recv().expect("a request")).collect();
        for (head, path) in heads[3..].iter().zip([
            "/api/settings/multi-model",
            "/api/settings/vram-budget",
            "/api/settings/openai-auto-switch",
            "/api/settings/current-date-prompt",
        ]) {
            assert!(
                head.starts_with(&format!("GET {path} HTTP/1.1\r\n")),
                "{head}"
            );
        }
        assert_eq!(
            reading.settings,
            Some(SettingsReading {
                multi_model: Some("off".to_owned()),
                vram_share: Some(0.97),
                idle_unload_seconds: Some(0),
                loads_by_request: Some(false),
                date_in_chats: Some(true),
            })
        );
    }

    #[::core::prelude::v1::test]
    fn a_missing_health_answer_does_not_fail_the_key() {
        let (address, _) = serve(vec![
            answer(200, LIVE),
            answer(200, &fixture("system_cpu.json")),
            answer(500, "{}"),
        ]);
        let Checked::Connected(reading) = check(&address, &key(), quick()) else {
            panic!("not connected");
        };
        assert!(!reading.health.healthy);
        assert_eq!(reading.compared, Release::Unknown);
        assert_eq!(reading.disk_gb, None, "zeros are unknown");
        assert!(reading.gpus.is_empty());
        assert_eq!(reading.settings, None, "no settings answered");
    }

    #[::core::prelude::v1::test]
    fn a_refused_key_says_why() {
        for (status, body, fault) in [
            (401, fixture("error_bad_key.json"), KeyFault::Refused),
            (
                401,
                fixture("error_placeholder_key.json"),
                KeyFault::Placeholder,
            ),
            (
                403,
                fixture("error_inference_only.json"),
                KeyFault::InferenceOnly,
            ),
        ] {
            let (address, _) = serve(vec![answer(200, LIVE), answer(status, &body)]);
            assert_eq!(check(&address, &key(), quick()), Checked::KeyRefused(fault));
        }
    }

    #[::core::prelude::v1::test]
    fn another_program_gets_no_key() {
        let (address, seen) = serve(vec![answer(200, r#"{"status":"ok"}"#)]);
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::NotStudio)
        );
        let first = seen.recv().expect("liveness");
        assert!(!first.contains("Authorization"));
        // Only the liveness request was sent.
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[::core::prelude::v1::test]
    fn nothing_listening_is_no_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("port").port();
        drop(listener);
        let address = StudioAddress::parse(&format!("http://127.0.0.1:{port}")).expect("address");
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::NoAnswer)
        );
    }

    #[::core::prelude::v1::test]
    fn a_server_error_on_the_key_check_is_not_reachable() {
        let (address, _) = serve(vec![answer(200, LIVE), answer(500, "{}")]);
        assert_eq!(
            check(&address, &key(), quick()),
            Checked::Unreachable(Unreachable::Failed)
        );
    }

    #[::core::prelude::v1::test]
    fn every_address_refusal_has_a_fault() {
        for (text, fault) in [
            ("", AddressFault::Empty),
            ("ftp://127.0.0.1:8888", AddressFault::Scheme),
            ("http://me@127.0.0.1:8888", AddressFault::UserInfo),
            ("http://127.0.0.1:8888/api", AddressFault::Path),
            ("http://127.0.0.1:8888/?a=1", AddressFault::Query),
            ("http://127.0.0.1:8888/#a", AddressFault::Fragment),
            ("http://studio.example.com:8888", AddressFault::HttpName),
            ("http://8.8.8.8:8888", AddressFault::HttpPublic),
        ] {
            let refused = StudioAddress::parse(text).expect_err(text);
            assert_eq!(address_fault(refused), fault, "{text}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_runner_starts_no_program_and_writes_no_file() {
        let source = include_str!("mod.rs");
        for banned in [
            concat!("std::process", "::Command"),
            concat!("engine::", "client"),
            concat!("write_", "json"),
            concat!("std::fs", "::write"),
        ] {
            assert!(!source.contains(banned), "{banned}");
        }
    }
}
