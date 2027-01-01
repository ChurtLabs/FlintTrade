//! Practice on the desk: the desk's mode, and the engine's Practice account.
//!
//! The desk has two modes, Practice and Live, and both need a connected
//! broker. It opens with no mode in effect. The mode changes only from the
//! screen: [`PracticeDesk::choose`] takes a [`ScreenPick`], which only a
//! click on the Mode chip's menu makes, so no widget, hotkey, the Assistant
//! or anything automated can change it. The Mode chip can switch it to
//! Practice only while the desk is signed in to the engine and the engine
//! reports, from the session's own signed claim, that the session is
//! Practice with Live locked, and at least one broker session is connected
//! ([`flinttrade_view::practice::check`]). The claim is read with
//! `GET /api/v1/operator/status` and the broker sessions with
//! `GET /api/v1/accounts/status`, every [`POLL`] while signed in; a reading
//! counts for 30 seconds. When the session ends, the engine stops, a read
//! fails, the reading goes stale, the claim is anything but Practice or no
//! broker is connected, the desk leaves Practice by itself, so no mode is
//! in effect, and says why in a notice that stays.
//!
//! Live takes a step of its own ([`PracticeDesk::go_live`]): the PIN, typed
//! in the Go Live window ([`crate::go_live_window`]), and the account its
//! orders go to. The engine then ends the session and gives a Live one, and
//! the desk is in Live once a fresh reading says so
//! ([`flinttrade_view::practice::check_live`]). It leaves Live as it leaves
//! Practice. All of it stays shut while [`LIVE_OPEN`] is false.
//!
//! In Practice the Positions, Orders and Safety widgets read the engine's
//! Practice account (`GET /v1/sandbox/funds`, `/v1/sandbox/positions` and
//! `/v1/sandbox/orders`), the same reads the React terminal makes. Every
//! read is a GET; nothing here places, changes or cancels an order. Orders
//! go through the order gate, which sends them to the engine's Practice
//! account only while this module says the desk is in Practice
//! ([`crate::order_gate`]). The engine's own mode is the session's signed
//! claim, which only a person's step changes.

use std::time::Duration;

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::en_in;
use flinttrade_view::engine::{KillSwitchPage, OrderLimitsPage, PracticeOrders, PracticePositions};
use flinttrade_view::group_stops::GroupState;
use flinttrade_view::position_exits::ExitState;
use flinttrade_view::practice::{self, Blocked, ModeReading};
use flinttrade_view::words::settings;
use flinttrade_view::words::top_bar::NO_MODE;
use flinttrade_view::words::{crypto as crypto_words, desk, go_live, practice as w};
use gpui_kit::{App, ClickEvent, Context, Entity, Subscription, Task};

use flinttrade_desk_core::{
    LIVE_OPEN,
    cancel_order::Cancel,
    crypto, group_stops,
    live_account::{self, LiveAccount},
    live_sheet,
    pnl_view::DayLine,
    position_exits,
};
use zeroize::Zeroizing;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{AccountId, KillAnswer, LinkError, LiveBook, Part, PracticeSnapshot},
        now_ist,
    },
    logbook,
    notices::{self, Event, Tone},
    order_gate, risk_limits as limit,
    widgets::WidgetKind,
};

/// How often the session's mode, and in Practice the account, is read.
pub const POLL: Duration = Duration::from_secs(5);

/// A person's pick of a mode on the screen. Only [`ScreenPick::clicked`]
/// makes one, from the click on the Mode chip's menu item, and only the top
/// bar calls it. Besides it, only [`FirstDesk`] starts a mode: Practice, once
/// setup is done. Nothing else in the desk can change the mode.
#[derive(Debug)]
pub struct ScreenPick(());

impl ScreenPick {
    /// The pick the person made with `click` on the Mode chip's menu.
    #[must_use]
    pub const fn clicked(click: &ClickEvent) -> Self {
        let _ = click;
        Self(())
    }
}

/// The press of the last button of setup, which says the desk opens in
/// Practice. Only the setup window makes one.
#[derive(Debug)]
pub struct FirstDesk(());

impl FirstDesk {
    /// The press that opens the desk for the first time.
    #[must_use]
    pub const fn opened() -> Self {
        Self(())
    }
}

/// Says `event` in the main window.
fn say(event: Event, cx: &mut App) {
    crate::app::say_in_main(event, cx);
}

/// Keeps `event` in the history, with its sound, once this desk is no longer
/// being changed: a notice records the mode, which it reads from here, and
/// reading it any sooner stops the desk.
fn keep(event: Event, cx: &mut App) {
    cx.defer(move |cx| {
        notices::announce(&event, None, cx);
    });
}

/// The desk's mode and what the engine said about Practice.
pub struct PracticeDesk {
    mode: Option<Mode>,
    reading: Option<ModeReading>,
    book: Option<PracticeSnapshot>,
    /// How the account's P&L moved today, while the desk read it.
    line: DayLine,
    /// The engine's order limits, when it keeps any.
    limits: Option<OrderLimitsPage>,
    /// The engine keeps limits and can't read them now.
    limits_lost: bool,
    /// The engine's kill switch, when it shares it with the desk.
    kill: Option<KillSwitchPage>,
    /// The mode the person asked for, until the engine confirms it.
    wanted: Option<Mode>,
    /// The signed-in broker accounts, as last read.
    accounts: Vec<LiveAccount>,
    /// The one the person picked for Live orders.
    picked: Option<AccountId>,
    /// That account's positions and orders, read only in Live.
    live: Option<LiveBook>,
    /// Its read on its way: apart from [`Self::busy`], so that a slow broker
    /// never holds up the session's mode.
    reading_live: Option<Task<()>>,
    /// The orders whose cancel the engine has not answered yet, by id.
    cancelling: Vec<String>,
    /// The session the readings above came from.
    generation: u64,
    engine: Entity<EngineLink>,
    busy: Option<Task<()>>,
    /// A press of the kill switch on its way to the engine.
    pressing: Option<Task<()>>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl PracticeDesk {
    /// With no mode in effect, following `engine`'s session.
    pub fn new(engine: Entity<EngineLink>, cx: &mut Context<'_, Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        // A session that ends drops what was read with it at once.
        let on_engine = cx.observe(&engine, |this, engine, cx| {
            if engine.read(cx).reader().is_none() {
                this.reading = None;
                this.book = None;
                this.line = DayLine::default();
                this.set_limits(None);
                this.limits_lost = false;
                this.kill = None;
                this.busy = None;
                this.wanted = None;
                this.accounts.clear();
                this.drop_live();
                this.lose_close(cx);
                this.follow(cx);
                cx.notify();
            } else if engine.read(cx).generation() != this.generation {
                this.generation = engine.read(cx).generation();
                this.new_session(cx);
            } else if this.wanted.is_some()
                && !engine.read(cx).stepping()
                && engine.read(cx).step_error().is_some()
            {
                // The Go Live window says why a step to Live failed.
                if this.wanted.take() == Some(Mode::Practice) {
                    let event = Event::new(
                        Category::Safety,
                        Tone::Error,
                        go_live::STILL_LIVE,
                        go_live::STILL_LIVE_DETAIL,
                    );
                    say(event, cx);
                }
                cx.notify();
            }
        });
        Self {
            mode: None,
            reading: None,
            book: None,
            line: DayLine::default(),
            limits: None,
            limits_lost: false,
            kill: None,
            wanted: None,
            accounts: Vec::new(),
            picked: None,
            live: None,
            cancelling: Vec::new(),
            reading_live: None,
            generation: 0,
            engine,
            busy: None,
            pressing: None,
            _poll: poll,
            _subs: vec![on_engine],
        }
    }

    /// The desk's Practice state, when the desk is running.
    #[must_use]
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        Desk::try_global(cx).map(|desk| desk.read(cx).practice.clone())
    }

    /// The desk's engine link.
    #[must_use]
    pub const fn engine(&self) -> &Entity<EngineLink> {
        &self.engine
    }

    /// A step gave the desk another session: what was read with the old one
    /// goes, and no mode is in effect until the new one is read.
    fn new_session(&mut self, cx: &mut Context<'_, Self>) {
        self.reading = None;
        self.book = None;
        self.busy = None;
        self.drop_live();
        if self.wanted.is_some() {
            // The person asked for this: they are told of the mode they get.
            self.mode = None;
        }
        self.refresh(cx);
        cx.notify();
    }

    /// The desk's mode, or `None` while no mode is in effect.
    #[must_use]
    pub const fn mode(&self) -> Option<Mode> {
        self.mode
    }

    /// Whether the desk is in Practice.
    #[must_use]
    pub fn in_practice(&self) -> bool {
        self.mode == Some(Mode::Practice)
    }

    /// Whether the desk is in Live.
    #[must_use]
    pub fn in_live(&self) -> bool {
        self.mode == Some(Mode::Live)
    }

    /// The broker accounts signed in now, for Live orders.
    #[must_use]
    pub fn accounts(&self) -> &[LiveAccount] {
        &self.accounts
    }

    /// The account Live orders go to, when there is one.
    #[must_use]
    pub fn live_account(&self) -> Option<&LiveAccount> {
        live_account::in_use(&self.accounts, self.picked.as_ref())
    }

    /// Takes the account the person picked for Live orders.
    pub fn pick_account(&mut self, id: AccountId, cx: &mut Context<'_, Self>) {
        self.picked = Some(id);
        self.drop_live();
        self.refresh_live(cx);
        cx.notify();
    }

    /// The positions and orders of [`Self::live_account`], in Live. Never
    /// another account's.
    #[must_use]
    pub fn live_book(&self) -> Option<&LiveBook> {
        let account = self.live_account()?;
        self.live
            .as_ref()
            .filter(|book| self.in_live() && book.id == account.id)
    }

    /// The orders whose cancel is on its way, by id.
    #[must_use]
    pub fn cancelling(&self) -> &[String] {
        &self.cancelling
    }

    /// The open order `id` of the mode in effect, as the cancel to ask for.
    /// `None` for one that is done, was never read, or is asked for already.
    #[must_use]
    pub fn cancel_of(&self, id: &str) -> Option<Cancel> {
        if self.cancelling.iter().any(|one| one == id) {
            return None;
        }
        match self.mode? {
            Mode::Practice => crate::practice_sheet::cancel_of(self.book()?, id),
            Mode::Live => live_sheet::cancel_of(self.live_book()?, id),
        }
    }

    /// Marks the order `id` as being cancelled, or no longer.
    pub fn mark_cancelling(&mut self, id: &str, on: bool, cx: &mut Context<'_, Self>) {
        self.cancelling.retain(|one| one != id);
        if on {
            self.cancelling.push(id.to_owned());
        }
        cx.notify();
    }

    /// An order went out: reads the account again, whatever is on its way,
    /// as that may have been read before it.
    pub fn read_again(&mut self, cx: &mut Context<'_, Self>) {
        self.reading_live = None;
        self.busy = None;
        self.refresh(cx);
    }

    /// In Live, reads the account again, unless a read is on its way.
    pub fn read_live(&mut self, cx: &mut Context<'_, Self>) {
        self.refresh_live(cx);
    }

    fn drop_live(&mut self) {
        self.live = None;
        self.reading_live = None;
    }

    /// In Live, reads the account orders go to. One read at a time.
    fn refresh_live(&mut self, cx: &mut Context<'_, Self>) {
        if !self.in_live() || self.reading_live.is_some() {
            return;
        }
        let (Some(id), Some(reader)) = (
            self.live_account().map(|account| account.id.clone()),
            self.engine.read(cx).reader(),
        ) else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.live_book(&reader.session, &id, now_ist()) });
        self.reading_live = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading_live = None;
                match result {
                    Ok(book) if this.in_live() => this.live = Some(book),
                    Ok(_) => {}
                    Err(LinkError::SessionEnded) if this.engine.read(cx).stepping() => {}
                    Err(error) => {
                        this.live = None;
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Whether a step to another mode is on its way.
    #[must_use]
    pub const fn stepping(&self) -> bool {
        self.wanted.is_some()
    }

    /// Asks the engine for Live with the account's `pin`, typed by the
    /// person in the Go Live window, and with `signed` their acceptance of
    /// the risk notice. Nothing happens while Live is locked, or with no
    /// account for its orders.
    pub fn go_live(
        &mut self,
        pin: Zeroizing<Vec<u8>>,
        signed: Option<bool>,
        cx: &mut Context<'_, Self>,
    ) {
        if !LIVE_OPEN || self.wanted.is_some() || self.live_account().is_none() {
            return;
        }
        self.wanted = Some(Mode::Live);
        logbook::note("mode: asked for Live");
        self.engine
            .update(cx, |link, cx| link.step(Some(pin), signed, cx));
        cx.notify();
    }

    /// What the engine last said about the session.
    #[must_use]
    pub const fn reading(&self) -> Option<&ModeReading> {
        self.reading.as_ref()
    }

    /// The Practice account, as last read while in Practice.
    #[must_use]
    pub const fn book(&self) -> Option<&PracticeSnapshot> {
        self.book.as_ref()
    }

    /// How the Practice account's P&L moved today, while the desk read it.
    #[must_use]
    pub const fn day_line(&self) -> &DayLine {
        &self.line
    }

    /// The engine's order limits and the Practice account's day against
    /// them, when the engine keeps them.
    #[must_use]
    pub const fn limits(&self) -> Option<&OrderLimitsPage> {
        self.limits.as_ref()
    }

    /// The engine's kill switch, one for Practice, Live and this desk.
    /// `None` while signed out, before it is read, and on an engine that
    /// does not share it: the desk's switch is then its own.
    #[must_use]
    pub const fn kill_switch(&self) -> Option<&KillSwitchPage> {
        self.kill.as_ref()
    }

    /// The open Practice positions, as last read.
    #[must_use]
    pub fn positions(&self) -> Option<&PracticePositions> {
        self.book.as_ref()?.positions.read()
    }

    /// The Practice account's orders, as last read.
    #[must_use]
    pub fn orders(&self) -> Option<&PracticeOrders> {
        self.book.as_ref()?.orders.read()
    }

    /// Takes the engine's kill switch and the desk's follows it.
    fn take_kill_switch(
        &mut self,
        answer: Option<Part<KillSwitchPage>>,
        cx: &mut Context<'_, Self>,
    ) {
        match answer {
            Some(Part::Read(page)) => self.kill = Some(page),
            // It can't say now: what was read before stands.
            Some(Part::NotAllowed | Part::NotOpen) => {}
            None => self.kill = None,
        }
        // A record the engine can't read does not say the switch is off.
        let shared = self
            .kill
            .as_ref()
            .filter(|page| page.readable || page.is_active)
            .map(|page| page.is_active);
        let watches = self.limits.is_some();
        cx.defer(move |cx| order_gate::follow_kill_switch(shared, watches, cx));
    }

    /// A press that closes everything can't be given to the engine now, or
    /// its answer was lost: it is not sent later, when the person may no
    /// longer want it, and they are told.
    fn lose_close(&self, cx: &mut Context<'_, Self>) {
        let Some(app) = Desk::try_global(cx) else {
            return;
        };
        if self.pressing.is_some() {
            return;
        }
        let account = app.read(cx).account.clone();
        let lapsed = account.update(cx, |a, cx| {
            let lapsed = order_gate::close_lapsed(a);
            if lapsed {
                cx.notify();
            }
            lapsed
        });
        if lapsed {
            logbook::note("safety: closing everything was not confirmed; not sent again");
            order_gate::say_closed(desk::KILL_CLOSE_LOST.to_owned(), cx);
        }
    }

    /// Tells the engine of a press of the kill switch it has not taken. One
    /// that stops new orders goes with the next read when it can't be told
    /// now; one that closes everything goes now or not at all.
    pub fn send_kill_press(&mut self, cx: &mut Context<'_, Self>) {
        if self.pressing.is_some() {
            return;
        }
        let account = Desk::global(cx).read(cx).account.clone();
        let Some(close) = account.read(cx).waiting() else {
            return;
        };
        let Some(reader) = self
            .engine
            .read(cx)
            .reader()
            .filter(|_| self.kill.is_some())
        else {
            self.lose_close(cx);
            return;
        };
        let Reader {
            client,
            session,
            generation,
        } = reader;
        let job = cx
            .background_executor()
            .spawn(async move { client.press_kill_switch(&session, close) });
        self.pressing = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.pressing = None;
                match result {
                    Ok(KillAnswer::Done(words)) => {
                        account.update(cx, |a, cx| {
                            order_gate::kill_switch_answered(a, close);
                            cx.notify();
                        });
                        if let Some(page) = &mut this.kill {
                            page.is_active = true;
                            page.closing |= close;
                        }
                        logbook::note("safety: the engine took the kill switch");
                        if let Some(words) = words.filter(|_| close) {
                            order_gate::say_closed(words, cx);
                        }
                        // A larger press made meanwhile goes now.
                        this.send_kill_press(cx);
                    }
                    Ok(KillAnswer::Refused(why)) => {
                        logbook::note(&format!(
                            "safety: the engine refused the kill switch: {}",
                            why.unwrap_or_default()
                        ));
                        this.lose_close(cx);
                    }
                    Err(error) => {
                        logbook::note("safety: the engine did not answer the kill switch");
                        this.lose_close(cx);
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        cx.notify();
                        return;
                    }
                }
                this.reread(cx);
            });
        }));
    }

    /// The engine turned its kill switch off for this desk.
    pub fn kill_switch_is_off(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(page) = &mut self.kill {
            *page = KillSwitchPage {
                readable: page.readable,
                ..KillSwitchPage::default()
            };
        }
        self.reread(cx);
    }

    /// Reads again, dropping a read that began before a change.
    fn reread(&mut self, cx: &mut Context<'_, Self>) {
        self.busy = None;
        self.refresh(cx);
        cx.notify();
    }

    /// Whether the engine can't read the limits it keeps: it then places no
    /// new order and closes nothing on a losing day.
    #[must_use]
    pub const fn limits_lost(&self) -> bool {
        self.limits_lost
    }

    /// Takes what the engine answered about its limits, and warns once when
    /// it can't read them.
    fn take_limits(&mut self, answer: Option<Part<OrderLimitsPage>>, cx: &mut Context<'_, Self>) {
        let lost = matches!(answer, Some(Part::NotOpen));
        if lost && !self.limits_lost {
            logbook::note("safety: the order limits can't be read");
            say(
                Event::new(
                    Category::Safety,
                    Tone::Warning,
                    settings::LIMITS_LOST,
                    settings::LIMITS_LOST_DETAIL,
                ),
                cx,
            );
        }
        self.limits_lost = lost;
        self.set_limits(answer.and_then(|part| match part {
            Part::Read(page) => Some(page),
            Part::NotAllowed | Part::NotOpen => None,
        }));
    }

    /// Takes the limits the engine answered, and holds the desk's order
    /// gate to its lots.
    pub fn set_limits(&mut self, limits: Option<OrderLimitsPage>) {
        order_gate::set_max_lots(limits.as_ref().and_then(|page| {
            let lots = page.limits.get(limit::LOTS)?;
            u32::try_from(lots.0).ok()
        }));
        self.limits = limits;
    }

    /// Whether the desk may be in Practice at `now`.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn check(&self, now: IstDateTime, cx: &App) -> Result<(), Blocked> {
        let signed_in = self.engine.read(cx).reader().is_some();
        practice::check(signed_in, self.reading.as_ref(), now)
    }

    /// Switches the desk to `mode`, picked on the screen. Practice only
    /// when [`Self::check`] allows it; Live never.
    ///
    /// # Errors
    ///
    /// Why Practice could not be chosen; Live reads as not allowed.
    pub fn choose(
        &mut self,
        mode: Mode,
        pick: ScreenPick,
        cx: &mut Context<'_, Self>,
    ) -> Result<(), Blocked> {
        let ScreenPick(()) = pick;
        match mode {
            Mode::Live => Err(Blocked::NotPractice(Mode::Live)),
            Mode::Practice if self.in_live() => {
                if self.wanted.is_none() {
                    self.wanted = Some(Mode::Practice);
                    logbook::note("mode: asked for Practice");
                    self.engine.update(cx, |link, cx| link.step(None, None, cx));
                    cx.notify();
                }
                Ok(())
            }
            Mode::Practice => {
                self.check(now_ist(), cx)?;
                if !self.in_practice() {
                    self.enter(Mode::Practice, cx);
                }
                Ok(())
            }
        }
    }

    /// Starts the first Practice session, when the person presses the last
    /// button of setup on their own: at once when the engine has confirmed
    /// it, or once it does. Only Practice, and only with no mode in effect.
    pub fn begin(&mut self, _finished: FirstDesk, cx: &mut Context<'_, Self>) {
        if self.mode.is_some() || self.wanted.is_some() {
            return;
        }
        match self.check(now_ist(), cx) {
            Ok(()) => self.enter(Mode::Practice, cx),
            Err(Blocked::NotRead | Blocked::Stale) => {
                self.wanted = Some(Mode::Practice);
                self.refresh(cx);
                cx.notify();
            }
            // The Mode chip says why.
            Err(_) => {}
        }
    }

    /// Whether the desk may be in Live at `now`.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn check_live(&self, now: IstDateTime, cx: &App) -> Result<(), Blocked> {
        let signed_in = self.engine.read(cx).reader().is_some();
        practice::check_live(signed_in, self.reading.as_ref(), now)
    }

    /// Whether the engine confirms the session is in the desk's mode now:
    /// Live's own check in Live, Practice's otherwise.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn check_mode(&self, now: IstDateTime, cx: &App) -> Result<(), Blocked> {
        if self.in_live() {
            self.check_live(now, cx)
        } else {
            self.check(now, cx)
        }
    }

    /// Puts the desk in `mode`, which was just checked, and says so.
    fn enter(&mut self, mode: Mode, cx: &mut Context<'_, Self>) {
        self.mode = Some(mode);
        self.wanted = None;
        self.drop_live();
        let event = match mode {
            Mode::Practice => {
                logbook::note("mode: Practice");
                Event::new(
                    Category::System,
                    Tone::Info,
                    w::ENTERED_PRACTICE,
                    w::ENTERED_PRACTICE_DETAIL,
                )
            }
            Mode::Live => {
                logbook::note("mode: Live");
                let account = self.live_account().map_or("", |a| a.name.as_str());
                Event::new(
                    Category::Safety,
                    Tone::Warning,
                    go_live::ENTERED,
                    go_live::entered(account),
                )
            }
        };
        keep(event, cx);
        self.busy = None;
        self.refresh(cx);
        cx.notify();
    }

    /// Takes the mode the person asked for once the engine confirms it.
    fn arrive(&mut self, cx: &mut Context<'_, Self>) {
        // The old session still reads as its own mode until the step's
        // answer is in.
        if self.engine.read(cx).stepping() {
            return;
        }
        let now = now_ist();
        match self.wanted {
            Some(Mode::Live) if LIVE_OPEN => match self.check_live(now, cx) {
                Ok(()) => self.enter(Mode::Live, cx),
                Err(Blocked::NotRead | Blocked::Stale) => {}
                Err(why) => self.not_entered(why, cx),
            },
            Some(Mode::Practice) => match self.check(now, cx) {
                Ok(()) => self.enter(Mode::Practice, cx),
                Err(Blocked::NotRead | Blocked::Stale) => {}
                Err(why) => self.not_entered(why, cx),
            },
            _ => self.wanted = None,
        }
    }

    /// The step was made, but the engine does not confirm the mode: none is
    /// in effect, and the person is told.
    fn not_entered(&mut self, why: Blocked, cx: &mut Context<'_, Self>) {
        self.wanted = None;
        logbook::note(&format!("mode: not confirmed ({why:?}); {NO_MODE}"));
        let event = Event::new(
            Category::Safety,
            Tone::Warning,
            go_live::NOT_CONFIRMED,
            why.words(),
        );
        say(event, cx);
    }

    /// Leaves the mode when it no longer holds, with a notice that stays.
    /// No mode is in effect after.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let now = now_ist();
        let (held, title, name) = match self.mode {
            None => return,
            Some(Mode::Practice) => (self.check(now, cx), w::LEFT_PRACTICE, "Practice"),
            Some(Mode::Live) => (self.check_live(now, cx), go_live::LEFT, "Live"),
        };
        let Err(why) = held else {
            return;
        };
        self.mode = None;
        self.book = None;
        self.drop_live();
        logbook::note(&format!("mode: left {name} ({why:?}); {NO_MODE}"));
        say(
            Event::new(Category::Safety, Tone::Warning, title, why.words())
                .link(WidgetKind::Safety),
            cx,
        );
        cx.notify();
    }

    /// Says which groups with one stop moved on since the last read.
    fn tell_groups(&self, now: &PracticeSnapshot, cx: &mut Context<'_, Self>) {
        let before = self.book.as_ref().and_then(|book| book.groups.read());
        let (Some(before), Some(now)) = (before, now.groups.read()) else {
            return;
        };
        for group in group_stops::news(before, now) {
            let tone = match group.state {
                GroupState::Closed => Tone::Info,
                GroupState::NotClosed => Tone::Error,
                _ => Tone::Warning,
            };
            let text = group_stops::state_words(group);
            logbook::note("safety: a group's stop moved on");
            say(
                Event::new(Category::Safety, tone, group_stops::name(group), text)
                    .link(WidgetKind::GroupStop),
                cx,
            );
        }
    }

    /// Says which positions closed by themselves, or are closing, since the
    /// last read.
    fn tell_exits(&self, now: &PracticeSnapshot, cx: &mut Context<'_, Self>) {
        let before = self.book.as_ref().and_then(|book| book.exits.read());
        let (Some(before), Some(now)) = (before, now.exits.read()) else {
            return;
        };
        for exit in position_exits::news(before, now) {
            let tone = match exit.state {
                ExitState::Closed => Tone::Info,
                ExitState::NotClosed => Tone::Error,
                _ => Tone::Warning,
            };
            let text = position_exits::state_words(exit, 1, crate::engine::now_ist().date());
            logbook::note("safety: a position's own exit moved on");
            say(
                Event::new(Category::Safety, tone, exit.symbol.as_str(), text)
                    .link(WidgetKind::Positions),
                cx,
            );
        }
    }

    /// Says which crypto positions were liquidated since the last read.
    fn tell_liquidations(&self, now: &PracticeSnapshot, cx: &mut Context<'_, Self>) {
        let before = self.book.as_ref().and_then(|book| book.orders.read());
        let (Some(before), Some(now)) = (before, now.orders.read()) else {
            return;
        };
        for order in crypto::liquidations(before, now) {
            logbook::note("safety: a crypto position was liquidated in Practice");
            // The order that ended it is on the other side.
            let bought = order.action.trim().eq_ignore_ascii_case("SELL");
            let text = crypto_words::was_liquidated(
                &en_in::quantity(order.quantity),
                &flinttrade_view::crypto_options::title(&order.symbol),
                bought,
            );
            say(
                Event::new(
                    Category::Safety,
                    Tone::Error,
                    crypto_words::LIQUIDATED_NOTICE,
                    text,
                )
                .link(WidgetKind::Orders),
                cx,
            );
        }
    }

    /// Tells once of a clock that went wrong.
    fn tell_clock(&self, now: &ModeReading, cx: &mut Context<'_, Self>) {
        let before = self.reading.as_ref().and_then(|r| r.clock.as_ref());
        if let Some(text) = practice::clock_notice(before, now.clock.as_ref()) {
            logbook::note("safety: this computer's clock is wrong");
            say(
                Event::new(Category::Safety, Tone::Warning, go_live::CLOCK, text),
                cx,
            );
        }
    }

    /// Reads the session's mode and the broker sessions, and in Practice
    /// the account. One read at a time; then checks that Practice still
    /// holds.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.follow(cx);
        self.refresh_live(cx);
        if self.busy.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            self.reading = None;
            return;
        };
        let with_book = self.in_practice();
        let Reader {
            client,
            session,
            generation,
        } = reader;
        let job = cx.background_executor().spawn(async move {
            let status = client.operator_status(&session)?;
            // Practice needs a connected broker. A count the session may not
            // read, or a vault that is not open, counts as none.
            let brokers = client.account_status(&session)?;
            let now = now_ist();
            let reading = ModeReading::of(&status, brokers.read().map(|page| &page.summary), now);
            // The account is read only while the session still reads as
            // Practice.
            let book = if with_book && practice::check(true, Some(&reading), now).is_ok() {
                Some(client.practice(&session, now)?)
            } else {
                None
            };
            // Limits that can't be read leave what was read before standing.
            let limits = client.order_limits(&session);
            // So does the kill switch.
            let kill = client.kill_switch(&session);
            let accounts = brokers.read().map(live_account::signed_in);
            Ok::<_, LinkError>((reading, accounts.unwrap_or_default(), book, limits, kill))
        });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok((reading, accounts, book, limits, kill)) => {
                        this.tell_clock(&reading, cx);
                        this.reading = Some(reading);
                        this.accounts = accounts;
                        if let Ok(limits) = limits {
                            this.take_limits(limits, cx);
                        }
                        if let Ok(kill) = kill {
                            this.take_kill_switch(kill, cx);
                        }
                        if this.in_practice() {
                            if let Some(book) = &book {
                                this.line.add(book);
                                this.tell_groups(book, cx);
                                this.tell_exits(book, cx);
                                this.tell_liquidations(book, cx);
                            }
                            this.book = book;
                        }
                    }
                    // The step ended the session this was read with.
                    Err(LinkError::SessionEnded) if this.engine.read(cx).stepping() => {
                        return;
                    }
                    Err(error) => {
                        this.reading = None;
                        this.book = None;
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                if this.wanted.is_some() {
                    this.arrive(cx);
                }
                this.follow(cx);
                cx.notify();
            });
        }));
    }
}

/// What decides whether a position can be closed from its row or its window
/// now.
pub fn closer_of<'a>(
    practice: &'a PracticeDesk,
    market: &'a crate::market::Market,
    account: &'a crate::order_gate::Account,
) -> flinttrade_desk_core::close_position::Closer<'a> {
    flinttrade_desk_core::close_position::Closer {
        book: market.live.book(),
        account,
        read_at: if practice.in_live() {
            practice.live_book().map(|book| book.read_at)
        } else {
            practice.book().map(|book| book.read_at)
        },
    }
}

#[cfg(test)]
mod tests {
    /// Every Rust source of the desk and of its core, by its path under
    /// `src`.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).expect("dir") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).expect("source");
                    out.push((path.display().to_string(), text));
                }
            }
        }
        let mut out = Vec::new();
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        walk(&manifest.join("src"), &mut out);
        walk(&manifest.join("../core/src"), &mut out);
        out
    }

    #[::core::prelude::v1::test]
    fn the_mode_changes_only_from_the_mode_chip() {
        let pick = concat!("ScreenPick::", "clicked(");
        let choose = concat!("p.choose(mode, ", "pick, cx)");
        let mut picked_in = Vec::new();
        for (path, text) in sources() {
            if text.contains(pick) {
                picked_in.push(path.clone());
            }
            if path.ends_with("top_bar.rs") {
                assert_eq!(text.matches(pick).count(), 1);
                assert_eq!(text.matches(choose).count(), 1);
                // Made from the click itself, in the menu item's handler.
                assert!(
                    text.contains("move |click: &ClickEvent, window: &mut Window, cx: &mut App|")
                );
            } else {
                assert!(!text.contains(choose), "{path} changes the mode");
            }
            // Setup's last button starts Practice, and nothing else does.
            let first = concat!("FirstDesk::", "opened(");
            assert_eq!(
                text.matches(first).count(),
                usize::from(path.ends_with("first_run_window.rs")),
                "{path}"
            );
            // Only this module asks the engine for another mode, and Live
            // only with the PIN typed in its window.
            if !path.ends_with("practice.rs") {
                let step = concat!("link.", "step(");
                assert!(!text.contains(step), "{path} asks for a mode");
            }
            if !path.ends_with("go_live_window.rs") {
                let live = concat!(".go_", "live(pin");
                assert!(!text.contains(live), "{path} goes Live");
            }
        }
        assert_eq!(picked_in.len(), 1, "{picked_in:?}");
        assert!(picked_in[0].ends_with("top_bar.rs"));
    }

    #[::core::prelude::v1::test]
    fn a_notice_waits_until_the_mode_can_be_read() {
        // `announce` reads the mode from `PracticeDesk`, so nothing here may
        // call it while the desk is being changed.
        let source = include_str!("practice.rs");
        let call = concat!("notices::", "announce(");
        assert_eq!(source.matches(call).count(), 1);
        assert!(source.contains(&format!(
            "cx.defer(move |cx| {{\n        {call}&event, None, cx);"
        )));
    }
}
