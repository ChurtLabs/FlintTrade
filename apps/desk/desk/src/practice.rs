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
//! in effect, and says why in a notice that stays. Live stays locked.
//!
//! In Practice the Positions, Orders and Safety widgets read the engine's
//! Practice account (`GET /v1/sandbox/funds`, `/v1/sandbox/positions` and
//! `/v1/sandbox/orders`), the same reads the React terminal makes. Every
//! read is a GET; nothing here places, changes or cancels an order. Orders
//! go through the order gate, which sends them to the engine's Practice
//! account only while this module says the desk is in Practice
//! ([`crate::order_gate`]). The engine's own mode is the session's signed
//! claim; the desk never asks the engine to change it.

use std::time::Duration;

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::engine::{KillSwitchPage, OrderLimitsPage, PracticePositions};
use flinttrade_view::practice::{self, Blocked, ModeReading};
use flinttrade_view::words::settings;
use flinttrade_view::words::top_bar::NO_MODE;
use flinttrade_view::words::{desk, practice as w};
use gpui_kit::{App, ClickEvent, Context, Entity, Subscription, Task};

use flinttrade_desk_core::pnl_view::DayLine;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{KillAnswer, LinkError, Part, PracticeSnapshot},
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
/// bar calls it; nothing else in the desk can change the mode.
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

/// Says `event` once this desk is no longer being changed: a notice records
/// the mode, which it reads from here, and reading it any sooner stops the
/// desk.
fn say(event: Event, cx: &mut App) {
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
                this.lose_close(cx);
                this.follow(cx);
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

    /// The desk's mode: Practice, or `None` while no mode is in effect.
    /// Never Live.
    #[must_use]
    pub const fn mode(&self) -> Option<Mode> {
        self.mode
    }

    /// Whether the desk is in Practice.
    #[must_use]
    pub fn in_practice(&self) -> bool {
        self.mode == Some(Mode::Practice)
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
            Mode::Practice => {
                self.check(now_ist(), cx)?;
                if !self.in_practice() {
                    self.mode = Some(Mode::Practice);
                    logbook::note("mode: Practice");
                    say(
                        Event::new(
                            Category::System,
                            Tone::Info,
                            w::ENTERED_PRACTICE,
                            w::ENTERED_PRACTICE_DETAIL,
                        ),
                        cx,
                    );
                    self.busy = None;
                    self.refresh(cx);
                    cx.notify();
                }
                Ok(())
            }
        }
    }

    /// Leaves Practice when it no longer holds, with a notice that stays.
    /// No mode is in effect after.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        if !self.in_practice() {
            return;
        }
        let Err(why) = self.check(now_ist(), cx) else {
            return;
        };
        self.mode = None;
        self.book = None;
        logbook::note(&format!("mode: left Practice ({why:?}); {NO_MODE}"));
        say(
            Event::new(
                Category::Safety,
                Tone::Warning,
                w::LEFT_PRACTICE,
                why.words(),
            )
            .link(WidgetKind::Safety),
            cx,
        );
        cx.notify();
    }

    /// Reads the session's mode and the broker sessions, and in Practice
    /// the account. One read at a time; then checks that Practice still
    /// holds.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.follow(cx);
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
            Ok::<_, LinkError>((reading, book, limits, kill))
        });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok((reading, book, limits, kill)) => {
                        this.reading = Some(reading);
                        if let Ok(limits) = limits {
                            this.take_limits(limits, cx);
                        }
                        if let Ok(kill) = kill {
                            this.take_kill_switch(kill, cx);
                        }
                        if this.in_practice() {
                            if let Some(book) = &book {
                                this.line.add(book);
                            }
                            this.book = book;
                        }
                    }
                    Err(error) => {
                        this.reading = None;
                        this.book = None;
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                this.follow(cx);
                cx.notify();
            });
        }));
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
            // Nothing in the desk asks the engine to change its mode.
            for route in [concat!("/v1/auth/", "mode"), concat!("/v1/auth/", "live")] {
                assert!(!text.contains(route), "{path} names {route}");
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
