//! The desk's link to the engine on this computer.
//!
//! Until Phase 10 makes FlintTrade one process, the engine is Flask behind
//! the Rust host on `127.0.0.1:5100`, and Flask holds the workspace lock and
//! its stores. The desk never opens those files. It reads the engine over
//! the host's loopback HTTP API, signed in exactly as the React terminal
//! signs in: the account password (and authenticator code, when one is set
//! up) to `POST /v1/auth/login`, which answers with a session. That session
//! is kept in memory only, never written to disk or the log, and is retired
//! (`POST /v1/auth/logout`) and wiped when the desk locks, quits or signs
//! out. An account is made the same way, by the setup window, on an engine
//! that has none. Apart from those and the writes the client's own tests
//! list, every other request is a GET, but two: the Journal saves the day's
//! note with `PUT /api/v1/journal/notes/<day>`, through the same session
//! and route the React terminal uses, and the order gate sends a Practice
//! order to the engine's one place route, `POST /api/v1/orders/place`,
//! marked `X-FlintTrade-Mode: practice` so the engine refuses it unless the
//! session is Practice ([`crate::practice_order`]). The Agent widget's Start
//! and Stop go to the engine's Practice agent with the same mark. This link
//! sends no Live order and changes nothing else in the engine but the
//! session's own mode, when the person steps to Live or back
//! ([`EngineLink::step`]).
//!
//! - [`http`]: the loopback-only HTTP/1.1 transport.
//! - [`client`]: the typed requests and what each answer means.
//! - [`mode_step`]: the step to Live and back.
//! - [`stream`]: the live price stream, read as it arrives.
//! - [`EngineLink`]: the state the System panel draws, shared by the desk.
//!   Other screens (the Journal, the Automation window, Settings > Brokers
//!   and Data) read with its session through a [`Reader`].
//!
//! When the engine is not running the desk has no mode: Practice needs it.

pub mod entry;

pub use flinttrade_desk_core::engine::*;

use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::engine::AuthStatus;
use gpui_kit::{Context, Subscription, Task};
use zeroize::Zeroizing;

use crate::logbook;
use client::{Client, LinkError, Missing, Session, SignInError, Snapshot};
use first_run::Need;
use flinttrade_desk_core::first_run;
use http::{Address, AddressRefused};
use mode_step::StepError;

/// The desk's link to the engine: one per desk, read by the System section.
pub struct EngineLink {
    address: Result<Address, AddressRefused>,
    state: LinkState,
    /// Whether the account uses an authenticator, from the last look.
    totp: bool,
    /// What setup still needs, from the last look.
    need: Option<Need>,
    session: Option<Arc<Session>>,
    snapshot: Option<Snapshot>,
    note: Option<SignInNote>,
    /// Bumped whenever the session changes, so an answer to an older
    /// request is dropped instead of shown.
    generation: u64,
    busy: Option<Task<()>>,
    looking: Option<Task<()>>,
    /// What this install does not have, asked once per sign-in.
    missing: Missing,
    asking_missing: Option<Task<()>>,
    /// A step to Live or back to Practice on its way.
    stepping: Option<Task<()>>,
    /// Why the last step was not made.
    step_error: Option<StepError>,
    _on_quit: Subscription,
}

impl EngineLink {
    /// The link for the address in the settings. Nothing is read until the
    /// desk looks at its start ([`Self::first_look`]) or the System section
    /// asks. Quitting the desk retires the session.
    pub fn new(url: &str, cx: &mut Context<'_, Self>) -> Self {
        let address = Address::parse(url);
        let on_quit = cx.on_app_quit(|this: &mut Self, cx| {
            let session = this.forget(LinkState::SignedOut);
            let address = this.address;
            cx.background_executor().spawn(async move {
                if let (Some(session), Ok(address)) = (session, address) {
                    // The app waits a moment for this; the engine ends the
                    // session at 08:00 IST if it does not arrive.
                    let _ = Client::new(address).sign_out(&session);
                }
            })
        });
        Self {
            state: if address.is_ok() {
                LinkState::Checking
            } else {
                LinkState::NotLocal
            },
            address,
            totp: false,
            need: None,
            session: None,
            snapshot: None,
            note: None,
            generation: 0,
            busy: None,
            looking: None,
            missing: Missing::default(),
            asking_missing: None,
            stepping: None,
            step_error: None,
            _on_quit: on_quit,
        }
    }

    /// Where the link stands.
    #[must_use]
    pub const fn state(&self) -> LinkState {
        self.state
    }

    /// What setup still needs before the desk can sign in, from the last
    /// look.
    #[must_use]
    pub const fn need(&self) -> Option<Need> {
        self.need
    }

    /// The client setup talks to the engine with, before there is a
    /// session.
    #[must_use]
    pub fn setup_client(&self) -> Option<Client> {
        self.address.ok().map(Client::new)
    }

    /// Takes the session a finished setup ended with, as a sign-in's.
    pub fn adopt(&mut self, session: Session, cx: &mut Context<'_, Self>) {
        self.forget(LinkState::Checking);
        self.need = None;
        self.signed_in(Ok(session), cx);
        cx.notify();
    }

    /// The address, as the desk shows it, when it is one the desk reads.
    #[must_use]
    pub fn url(&self) -> Option<String> {
        self.address.ok().map(Address::url)
    }

    /// Whether the sign-in form asks for an authenticator code.
    #[must_use]
    pub const fn wants_code(&self) -> bool {
        self.totp
    }

    /// What the last sign-in said.
    #[must_use]
    pub const fn note(&self) -> Option<SignInNote> {
        self.note
    }

    /// The account the session is for.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.session.as_ref().and_then(|s| s.username.as_deref())
    }

    /// When the session ends.
    #[must_use]
    pub fn expires(&self) -> Option<IstDateTime> {
        self.session.as_ref().and_then(|s| s.expires)
    }

    /// What was last read, while signed in.
    #[must_use]
    pub const fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// Whether a request is on its way.
    #[must_use]
    pub const fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// What another screen reads the engine with, while signed in and the
    /// session has not run out.
    #[must_use]
    pub fn reader(&self) -> Option<Reader> {
        let address = self.address.ok()?;
        let session = self.session.clone()?;
        if session.expired(now_ist()) || self.state == LinkState::SigningIn {
            return None;
        }
        Some(Reader {
            client: Client::new(address),
            session,
            generation: self.generation,
        })
    }

    /// A read made with a [`Reader`] failed. The link follows a session the
    /// engine no longer takes and an engine that stopped, as when the
    /// System section reads; anything else is the screen's to show. An
    /// answer for an older session is ignored.
    pub fn read_failed(&mut self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        if generation != self.generation {
            return;
        }
        match error {
            // The step ends the session this was read with: its own answer
            // says how things stand.
            LinkError::SessionEnded if self.stepping.is_some() => return,
            LinkError::SessionEnded => {
                logbook::note("engine: the session ended");
                self.forget(LinkState::SessionEnded);
            }
            LinkError::NotRunning => {
                logbook::note("engine: stopped answering; signed out");
                self.forget(LinkState::NotRunning);
            }
            LinkError::Unreadable(why) => {
                logbook::note(&format!("engine: {why}"));
                return;
            }
        }
        cx.notify();
    }

    /// Follows a changed address in the settings: signs out of the old one.
    pub fn set_url(&mut self, url: &str, cx: &mut Context<'_, Self>) {
        let address = Address::parse(url);
        if address == self.address {
            return;
        }
        self.sign_out(cx);
        self.address = address;
        self.state = if address.is_ok() {
            LinkState::Checking
        } else {
            LinkState::NotLocal
        };
        cx.notify();
    }

    /// Reads the engine again: everything the panel shows when signed in,
    /// else whether it runs and how to sign in. One request at a time; a
    /// read already on its way is left to finish.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.busy.is_some() || self.stepping.is_some() {
            return;
        }
        let Ok(address) = self.address else {
            self.state = LinkState::NotLocal;
            cx.notify();
            return;
        };
        let client = Client::new(address);
        let generation = self.generation;
        if let Some(session) = self.session.clone() {
            let now = now_ist();
            if session.expired(now) {
                self.forget(LinkState::SessionEnded);
                cx.notify();
                return;
            }
            let job = cx
                .background_executor()
                .spawn(async move { client.snapshot(&session, now) });
            self.busy = Some(cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.busy = None;
                    if this.generation == generation {
                        this.read_snapshot(result);
                    }
                    cx.notify();
                });
            }));
        } else {
            let job = cx
                .background_executor()
                .spawn(async move { client.status() });
            self.busy = Some(cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    this.busy = None;
                    if this.generation == generation && this.session.is_none() {
                        this.read_status(result);
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Looks whether the engine is set up, every three seconds for the first
    /// two minutes until it answers: it may still be starting beside the
    /// desk.
    pub fn first_look(&mut self, cx: &mut Context<'_, Self>) {
        self.looking = Some(cx.spawn(async move |this, cx| {
            for _ in 0..40 {
                let Ok(answered) = this.update(cx, |this, cx| {
                    let waiting = matches!(this.state, LinkState::Checking | LinkState::NotRunning);
                    if waiting {
                        this.refresh(cx);
                    }
                    !waiting
                }) else {
                    return;
                };
                if answered {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }

    /// Moves whenever the session changes.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Whether a step to Live or back to Practice is on its way.
    #[must_use]
    pub const fn stepping(&self) -> bool {
        self.stepping.is_some()
    }

    /// Why the last step was not made.
    #[must_use]
    pub const fn step_error(&self) -> Option<&StepError> {
        self.step_error.as_ref()
    }

    /// Asks the engine for a session in Live, with the account's PIN, or in
    /// Practice with none. The answer's session replaces this one, which is
    /// over. When the answer is lost the desk signs out: the person signs in
    /// again, in Practice. `signed` goes with accepting the risk notice
    /// ([`Client::go_live`]). Only [`crate::practice::PracticeDesk`] asks.
    pub fn step(
        &mut self,
        pin: Option<Zeroizing<Vec<u8>>>,
        signed: Option<bool>,
        cx: &mut Context<'_, Self>,
    ) {
        self.replace_session(cx, move |client, session| match &pin {
            Some(pin) => client.go_live(session, pin, signed),
            None => client.go_practice(session),
        });
    }

    /// Changes the account's password. Every session ends with the old one,
    /// and the answer's takes this one's place, as [`Self::step`]'s does.
    pub fn change_password(
        &mut self,
        [password, code, new]: [Zeroizing<Vec<u8>>; 3],
        cx: &mut Context<'_, Self>,
    ) {
        self.replace_session(cx, move |client, session| {
            client.change_password(session, &password, &code, &new)
        });
    }

    fn replace_session(
        &mut self,
        cx: &mut Context<'_, Self>,
        ask: impl FnOnce(&Client, &Session) -> Result<Session, StepError> + Send + 'static,
    ) {
        let Some(reader) = self.reader().filter(|_| self.stepping.is_none()) else {
            return;
        };
        self.step_error = None;
        // A read on its way was made with the session that ends.
        self.busy = None;
        let generation = self.generation;
        let job = cx
            .background_executor()
            .spawn(async move { ask(&reader.client, &reader.session) });
        self.stepping = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.stepping = None;
                this.stepped(generation, result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn stepped(
        &mut self,
        generation: u64,
        result: Result<Session, StepError>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.generation != generation {
            // Signed out or locked meanwhile: the new session is not wanted.
            if let (Ok(session), Ok(address)) = (result, self.address) {
                cx.background_executor()
                    .spawn(async move {
                        let _ = Client::new(address).sign_out(&session);
                    })
                    .detach();
            }
            return;
        }
        match result {
            Ok(session) => {
                logbook::note("engine: another session took this one's place");
                self.generation += 1;
                self.session = Some(Arc::new(session));
            }
            Err(error) => {
                logbook::note(&format!("engine: the session was not replaced: {error:?}"));
                if matches!(error, StepError::SessionEnded | StepError::Lost) {
                    self.forget(LinkState::SessionEnded);
                }
                self.step_error = Some(error);
            }
        }
    }

    fn read_status(&mut self, result: Result<AuthStatus, LinkError>) {
        if let Ok(status) = &result {
            self.totp = status.totp_enabled;
            self.need = first_run::need(status);
        }
        if let Err(LinkError::Unreadable(why)) = &result {
            logbook::note(&format!("engine: {why}"));
        }
        self.state = state_without_session(&result, self.state == LinkState::SessionEnded);
    }

    fn read_snapshot(&mut self, result: Result<Snapshot, LinkError>) {
        match result {
            Ok(snapshot) => {
                self.snapshot = Some(snapshot);
                self.state = LinkState::SignedIn;
            }
            Err(LinkError::SessionEnded) => {
                logbook::note("engine: the session ended");
                self.forget(LinkState::SessionEnded);
            }
            Err(LinkError::NotRunning) => {
                // The engine stopped: its sessions do not outlive it in
                // memory here either.
                logbook::note("engine: stopped answering; signed out");
                self.forget(LinkState::NotRunning);
            }
            Err(LinkError::Unreadable(why)) => {
                logbook::note(&format!("engine: {why}"));
                self.state = LinkState::Unreadable;
            }
        }
    }

    /// Signs in. The password and code are wiped when this returns or the
    /// background request ends, whichever is later.
    pub fn sign_in(
        &mut self,
        password: Zeroizing<Vec<u8>>,
        code: Option<Zeroizing<Vec<u8>>>,
        cx: &mut Context<'_, Self>,
    ) {
        let Ok(address) = self.address else {
            return;
        };
        if password.is_empty() || self.state == LinkState::SigningIn {
            return;
        }
        // A sign-in replaces any read on its way.
        self.busy = None;
        self.generation += 1;
        let generation = self.generation;
        self.note = None;
        self.state = LinkState::SigningIn;
        let client = Client::new(address);
        let job = cx.background_executor().spawn(async move {
            let result = client.sign_in(&password, code.as_ref().map(|c| c.as_slice()));
            drop(password);
            drop(code);
            result
        });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if this.generation == generation {
                    this.signed_in(result, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn signed_in(&mut self, result: Result<Session, SignInError>, cx: &mut Context<'_, Self>) {
        match result {
            Ok(session) => {
                logbook::note("engine: signed in");
                self.session = Some(Arc::new(session));
                self.generation += 1;
                self.state = LinkState::Checking;
                self.ask_missing(cx);
                self.refresh(cx);
            }
            Err(error) => {
                self.state = LinkState::SignedOut;
                self.note = match error {
                    SignInError::Wrong => Some(SignInNote::Wrong),
                    SignInError::TooManyTries => Some(SignInNote::TooManyTries),
                    SignInError::Locked => {
                        self.state = LinkState::AccountLocked;
                        None
                    }
                    SignInError::Paused => {
                        self.state = LinkState::Paused;
                        None
                    }
                    SignInError::NotRunning => {
                        self.state = LinkState::NotRunning;
                        None
                    }
                    SignInError::Failed(why) => {
                        logbook::note(&format!("engine: sign-in failed: {why}"));
                        Some(SignInNote::Failed)
                    }
                };
            }
        }
    }

    /// The parts of FlintTrade this install does not have, as last asked.
    #[must_use]
    pub const fn missing(&self) -> Missing {
        self.missing
    }

    fn ask_missing(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader() else {
            return;
        };
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.missing(&reader.session) });
        self.asking_missing = Some(cx.spawn(async move |this, cx| {
            let missing = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking_missing = None;
                this.missing = missing;
                cx.notify();
            });
        }));
    }

    /// Signs out: forgets the session at once and asks the engine to retire
    /// it in the background. Also how the desk lock and quitting end it.
    pub fn sign_out(&mut self, cx: &mut Context<'_, Self>) {
        let Some(session) = self.forget(LinkState::SignedOut) else {
            return;
        };
        logbook::note("engine: signed out");
        if let Ok(address) = self.address {
            cx.background_executor()
                .spawn(async move {
                    // Best effort: the engine ends the session at 08:00 IST
                    // whatever happens here.
                    let _ = Client::new(address).sign_out(&session);
                })
                .detach();
        }
        cx.notify();
    }

    /// Drops the session and what was read with it; returns the session so
    /// it can be retired.
    fn forget(&mut self, state: LinkState) -> Option<Arc<Session>> {
        self.generation += 1;
        self.busy = None;
        self.snapshot = None;
        self.note = None;
        self.state = state;
        self.session.take()
    }
}
