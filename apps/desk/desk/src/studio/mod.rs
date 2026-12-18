//! The desk's Unsloth Studio: installing the pinned version into the
//! workspace, running it on this computer's own address, watching it, and
//! signing in to it for the desk's two keys.
//!
//! [`StudioRunner`] is one entity the desk keeps for its whole run. The
//! Studio window shows it and its buttons drive it; nothing starts until
//! the user presses Install or Start. What it never does:
//!
//! - place, change or cancel an order, or talk to the engine at all;
//! - bind anything but `127.0.0.1`, or open a public tunnel (Studio is
//!   started with `--no-cloudflare`);
//! - stop a program it did not start;
//! - write a key, the session or the desktop secret anywhere, or put them
//!   in a log.

pub mod chat;
pub mod driver;
pub mod install;
pub mod keys;
pub mod process;
pub mod stream;
pub mod train;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_studio::install::{InstallFailed, InstallPlan, Profile};
use flinttrade_studio::key::{Access, ApiKey};
use flinttrade_studio::launch::{StudioAddress, launch_command};
use flinttrade_studio::pin::{UNSLOTH_COMMIT, UNSLOTH_VERSION};
use flinttrade_studio::watchdog::{Action, Policy, Probe};
use flinttrade_view::assistant::Reach;
use flinttrade_view::studio::{self as view, Installed, KeyFault, Keys, StudioStatus};
use gpui_kit::*;

use crate::logbook;
use driver::Driver;
use keys::{Loopback, Minted, NoKeys, ProvisionProcess};
use process::StudioChild;

/// Studio's port on this computer.
pub const PORT: u16 = 5120;

/// How often the watchdog is ticked.
const TICK: Duration = Duration::from_millis(500);

/// The Studio folders under the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The FlintTrade workspace.
    pub workspace: PathBuf,
    /// Studio's home: `studio/home`.
    pub home: PathBuf,
    /// The install log: `studio/install.log`.
    pub install_log: PathBuf,
    /// Studio's own output: `studio/studio.log`.
    pub studio_log: PathBuf,
}

impl Places {
    /// The places under `workspace`.
    pub fn new(workspace: PathBuf) -> Self {
        let root = workspace.join("studio");
        let plan = InstallPlan::in_workspace(&workspace, Profile::ChatOnly);
        Self {
            home: plan.home,
            install_log: root.join("install.log"),
            studio_log: root.join("studio.log"),
            workspace,
        }
    }
}

/// The last install's result, until the next.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LastInstall {
    None,
    Failed(InstallFailed),
}

/// Where the keys stand.
#[derive(Debug)]
enum KeyState {
    None,
    Minting,
    Ready(Minted),
    AccountsInUse,
    Failed(KeyFault),
}

/// The desk's Studio.
pub struct StudioRunner {
    places: Option<Places>,
    address: StudioAddress,
    profile: Profile,
    clock: Instant,
    driver: Driver,
    child: Option<StudioChild>,
    installing: Option<install::Current>,
    last_install: LastInstall,
    keys: KeyState,
    /// Bumped each time the keys are dropped, so a mint that finishes after
    /// Studio went down is thrown away.
    key_round: u64,
    _ticker: Task<()>,
    _on_quit: Subscription,
}

impl StudioRunner {
    /// The runner for the Studio under `workspace`. Nothing starts.
    pub fn new(workspace: Option<PathBuf>, cx: &mut Context<'_, Self>) -> Self {
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                    break;
                }
            }
        });
        // Quitting stops the Studio the desk started, and only that.
        let on_quit = cx.on_app_quit(|this: &mut Self, _cx| {
            let now = this.now_ms();
            let _ = this.driver.stop(now);
            this.keys = KeyState::None;
            if let Some(child) = this.child.take() {
                logbook::note("studio: stopping with the desk");
                child.stop(process::STOP_GRACE);
            }
            async {}
        });
        Self {
            places: workspace.map(Places::new),
            address: StudioAddress::local(PORT).unwrap_or_default(),
            profile: Profile::ChatOnly,
            clock: Instant::now(),
            driver: Driver::new(Policy::default()),
            child: None,
            installing: None,
            last_install: LastInstall::None,
            keys: KeyState::None,
            key_round: 0,
            _ticker: ticker,
            _on_quit: on_quit,
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// What the next install includes.
    pub const fn profile(&self) -> Profile {
        self.profile
    }

    /// Chooses what the next install includes.
    pub fn set_profile(&mut self, profile: Profile, cx: &mut Context<'_, Self>) {
        self.profile = profile;
        cx.notify();
    }

    /// The desk's key for `access`, while Studio runs and the keys are
    /// ready. Later tabs send it; a 401 calls [`StudioRunner::new_keys`].
    pub fn key(&self, access: Access) -> Option<&ApiKey> {
        match &self.keys {
            KeyState::Ready(minted) => Some(minted.key(access)),
            _ => None,
        }
    }

    /// Studio's address on this computer.
    pub const fn address(&self) -> StudioAddress {
        self.address
    }

    /// Whether the Assistant can reach Studio: running, and signed in.
    pub const fn reach(&self) -> Reach {
        if !self.driver.running() {
            return Reach::NotRunning;
        }
        match self.keys {
            KeyState::None | KeyState::Minting => Reach::SigningIn,
            KeyState::AccountsInUse | KeyState::Failed(_) => Reach::NotSignedIn,
            KeyState::Ready(_) => Reach::Ready,
        }
    }

    fn installed(&self) -> bool {
        self.places
            .as_ref()
            .is_some_and(|p| install::installed(&p.home))
    }

    /// Everything the Engine tab shows.
    pub fn status(&mut self) -> StudioStatus {
        let now = self.now_ms();
        let installed = match (&self.places, &self.installing, &self.last_install) {
            (None, _, _) => Installed::NoWorkspace,
            (Some(_), Some(current), _) => {
                let step = current
                    .lock()
                    .ok()
                    .and_then(|c| *c)
                    .unwrap_or(flinttrade_studio::install::Purpose::Fetch);
                Installed::Installing(install::view_step(step))
            }
            (Some(_), None, LastInstall::Failed(failed)) => {
                Installed::Failed(install::view_fault(failed))
            }
            (Some(_), None, LastInstall::None) if self.installed() => Installed::Yes,
            (Some(_), None, LastInstall::None) => Installed::No,
        };
        let keys = match &self.keys {
            KeyState::None => Keys::None,
            KeyState::Minting => Keys::Minting,
            KeyState::Ready(_) => {
                if self.key(Access::Inference).is_some() && self.key(Access::Full).is_some() {
                    Keys::Ready
                } else {
                    Keys::None
                }
            }
            KeyState::AccountsInUse => Keys::AccountsInUse,
            KeyState::Failed(fault) => Keys::Failed(*fault),
        };
        let path = |p: &PathBuf| p.to_string_lossy().into_owned();
        StudioStatus {
            installed,
            profile: match self.profile {
                Profile::ChatOnly => view::Profile::Chat,
                Profile::Training => view::Profile::Training,
            },
            packages: install::view_packages(flinttrade_studio::install::hash_check(
                self.profile,
                install::this_system(),
                install::this_arch(),
            )),
            version: UNSLOTH_VERSION.to_owned(),
            commit: UNSLOTH_COMMIT.to_owned(),
            engine: self.driver.engine(),
            restarts: self.driver.restarts(now),
            address: self.address.base_url(),
            keys,
            home: self.places.as_ref().map(|p| path(&p.home)),
            install_log: self.places.as_ref().map(|p| path(&p.install_log)),
            studio_log: self.places.as_ref().map(|p| path(&p.studio_log)),
        }
    }

    /// Installs the pinned Studio, on the background executor. Only the
    /// Install button calls this.
    pub fn install(&mut self, cx: &mut Context<'_, Self>) {
        let Some(places) = self.places.clone() else {
            return;
        };
        let status = self.status();
        if !view::buttons(&status).install {
            return;
        }
        let plan = InstallPlan::in_workspace(&places.workspace, self.profile);
        let current: install::Current = Arc::new(Mutex::new(None));
        self.installing = Some(current.clone());
        self.last_install = LastInstall::None;
        logbook::note("studio: installing the pinned version");
        let job = cx.background_executor().spawn(async move {
            let exec = install::ProcessExec::new(places.install_log.clone());
            install::install(
                &plan,
                install::this_system(),
                install::this_arch(),
                exec,
                current,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.installing = None;
                match result {
                    Ok(()) => logbook::note("studio: installed"),
                    Err(failed) => {
                        logbook::note("studio: the install stopped; see studio/install.log");
                        this.last_install = LastInstall::Failed(failed);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The user pressed Start.
    pub fn start(&mut self, cx: &mut Context<'_, Self>) {
        if !view::buttons(&self.status()).start {
            return;
        }
        let now = self.now_ms();
        let action = self.driver.want(now);
        self.act(action, cx);
        cx.notify();
    }

    /// The user pressed Stop.
    pub fn stop(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.now_ms();
        let _ = self.driver.stop(now);
        // Whatever the watchdog says, the desk's own process goes.
        self.stop_child(cx);
        self.drop_keys();
        cx.notify();
    }

    /// Where Studio's own screens open in the browser, while it runs.
    pub fn browser_url(&self) -> Option<String> {
        self.driver.running().then(|| self.address.base_url())
    }

    /// Signs in again for fresh keys: the Get new keys button, and later
    /// tabs when Studio answers 401 to a key.
    pub fn new_keys(&mut self, cx: &mut Context<'_, Self>) {
        if self.driver.running() && !matches!(self.keys, KeyState::Minting) {
            self.drop_keys();
            self.mint(cx);
            cx.notify();
        }
    }

    fn drop_keys(&mut self) {
        self.key_round += 1;
        self.keys = KeyState::None;
    }

    fn tick(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.now_ms();
        let exited = self.child.as_mut().is_some_and(StudioChild::exited);
        if exited {
            logbook::note("studio: the process exited");
            self.child = None;
        }
        let action = self.driver.tick(now, exited);
        self.act(action, cx);
        if !self.driver.running() && !matches!(self.keys, KeyState::None) {
            self.drop_keys();
        }
        if self.driver.take_keys_due() {
            self.drop_keys();
            self.mint(cx);
        }
        if self.installing.is_some() || action != Action::Wait || exited {
            cx.notify();
        }
    }

    fn act(&mut self, action: Action, cx: &mut Context<'_, Self>) {
        match action {
            Action::Wait => {}
            Action::Start => self.launch(cx),
            Action::Probe => self.probe(cx),
            Action::Stop => self.stop_child(cx),
        }
    }

    fn launch(&mut self, cx: &mut Context<'_, Self>) {
        let Some(places) = self.places.clone() else {
            let now = self.now_ms();
            let action = self.driver.started(now, false);
            self.act(action, cx);
            return;
        };
        // A process of the desk's own that is still there is stopped first;
        // a restart never leaves two.
        self.stop_child(cx);
        let address = self.address;
        let command = launch_command(&places.home, address, install::this_system());
        let job = cx.background_executor().spawn(async move {
            if process::port_answers(address) {
                return Launched::Taken;
            }
            match StudioChild::spawn(&command, &places.studio_log) {
                Ok(child) => Launched::Started(child),
                Err(_) => Launched::Failed,
            }
        });
        cx.spawn(async move |this, cx| {
            let launched = job.await;
            let _ = this.update(cx, |this, cx| this.launched(launched, cx));
        })
        .detach();
    }

    fn launched(&mut self, launched: Launched, cx: &mut Context<'_, Self>) {
        let now = self.now_ms();
        if !self.driver.launching() {
            // Stopped while it was starting: stop what was started.
            if let Launched::Started(child) = launched {
                cx.background_executor()
                    .spawn(async move { child.stop(process::STOP_GRACE) })
                    .detach();
            }
            return;
        }
        let action = match launched {
            Launched::Taken => {
                logbook::note("studio: another program has Studio's address; not starting");
                self.driver.port_taken(now);
                Action::Wait
            }
            Launched::Started(child) => {
                logbook::note("studio: started");
                self.child = Some(child);
                self.driver.started(now, true)
            }
            Launched::Failed => {
                logbook::note("studio: could not start the process");
                self.driver.started(now, false)
            }
        };
        self.act(action, cx);
        cx.notify();
    }

    fn probe(&mut self, cx: &mut Context<'_, Self>) {
        let address = self.address;
        let job = cx
            .background_executor()
            .spawn(async move { process::probe(address) });
        cx.spawn(async move |this, cx| {
            let probe = job.await;
            let _ = this.update(cx, |this, cx| this.probed(probe, cx));
        })
        .detach();
    }

    fn probed(&mut self, probe: Probe, cx: &mut Context<'_, Self>) {
        let now = self.now_ms();
        let action = self.driver.probed(now, probe);
        self.act(action, cx);
        cx.notify();
    }

    fn stop_child(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(child) = self.child.take() {
            logbook::note("studio: stopping");
            cx.background_executor()
                .spawn(async move { child.stop(process::STOP_GRACE) })
                .detach();
        }
    }

    fn mint(&mut self, cx: &mut Context<'_, Self>) {
        let Some(places) = self.places.clone() else {
            return;
        };
        self.keys = KeyState::Minting;
        let round = self.key_round;
        let address = self.address;
        let job = cx.background_executor().spawn(async move {
            let mut provision = ProvisionProcess {
                log: places.studio_log.clone(),
            };
            keys::mint(
                &places.home,
                address,
                &mut Loopback(address),
                &mut provision,
            )
        });
        cx.spawn(async move |this, cx| {
            let minted = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.key_round != round || !this.driver.running() {
                    // Studio went down, or new keys were asked for, meanwhile.
                    return;
                }
                this.keys = match minted {
                    Ok(minted) => {
                        logbook::note("studio: signed in; keys ready");
                        KeyState::Ready(minted)
                    }
                    Err(NoKeys::AccountsInUse) => {
                        logbook::note("studio: several accounts; no keys minted");
                        KeyState::AccountsInUse
                    }
                    Err(NoKeys::Failed(fault)) => {
                        logbook::note(&format!("studio: not signed in ({fault:?})"));
                        KeyState::Failed(fault)
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }
}

/// How a start ended.
enum Launched {
    /// Another program answers on the address: nothing was started.
    Taken,
    /// The desk's process.
    Started(StudioChild),
    /// The process could not be started.
    Failed,
}
