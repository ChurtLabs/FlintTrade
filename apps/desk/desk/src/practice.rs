//! Practice on the desk: the desk's mode, and the engine's Practice account.
//!
//! The desk starts in Demo. The Mode chip can switch it to Practice only
//! while the desk is signed in to the engine and the engine reports, from
//! the session's own signed claim, that the session is Practice with Live
//! locked ([`flinttrade_view::practice::check`]). The claim is read with
//! `GET /api/v1/operator/status` every [`POLL`] while signed in; a reading
//! counts for 30 seconds. When the session ends, the engine stops, a read
//! fails, the reading goes stale or the claim is anything but Practice, the
//! desk goes back to Demo by itself and says why in a notice that stays.
//!
//! In Practice the Positions, Orders and Safety widgets read the engine's
//! Practice account (`GET /v1/sandbox/funds`, `/v1/sandbox/positions` and
//! `/v1/sandbox/orders`), the same reads the React terminal makes. Every
//! read is a GET; nothing here places, changes or cancels an order. Practice
//! orders are refused by the order gate before anything is sent
//! ([`crate::order_gate`]).

use std::time::Duration;

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::practice::{self, Blocked, ModeReading};
use flinttrade_view::words::practice as w;
use gpui_kit::{App, Context, Entity, Subscription, Task};

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{LinkError, PracticeSnapshot},
        now_ist,
    },
    logbook,
    notices::{self, Event, Tone},
    widgets::WidgetKind,
};

/// How often the session's mode, and in Practice the account, is read.
pub const POLL: Duration = Duration::from_secs(5);

/// The desk's mode and what the engine said about Practice.
pub struct PracticeDesk {
    mode: Mode,
    reading: Option<ModeReading>,
    book: Option<PracticeSnapshot>,
    engine: Entity<EngineLink>,
    busy: Option<Task<()>>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl PracticeDesk {
    /// In Demo, following `engine`'s session.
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
                this.busy = None;
                this.follow(cx);
                cx.notify();
            }
        });
        Self {
            mode: Mode::Demo,
            reading: None,
            book: None,
            engine,
            busy: None,
            _poll: poll,
            _subs: vec![on_engine],
        }
    }

    /// The desk's Practice state, when the desk is running.
    #[must_use]
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        Desk::try_global(cx).map(|desk| desk.read(cx).practice.clone())
    }

    /// The desk's mode: Demo or Practice. Never Live.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether the desk is in Practice.
    #[must_use]
    pub fn in_practice(&self) -> bool {
        self.mode == Mode::Practice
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

    /// Whether the desk may be in Practice at `now`.
    ///
    /// # Errors
    ///
    /// Why not.
    pub fn check(&self, now: IstDateTime, cx: &App) -> Result<(), Blocked> {
        let signed_in = self.engine.read(cx).reader().is_some();
        practice::check(signed_in, self.reading.as_ref(), now)
    }

    /// Switches the desk to `mode`. Practice only when [`Self::check`]
    /// allows it; Live never.
    ///
    /// # Errors
    ///
    /// Why Practice could not be chosen; Live reads as not allowed.
    pub fn choose(&mut self, mode: Mode, cx: &mut Context<'_, Self>) -> Result<(), Blocked> {
        match mode {
            Mode::Live => Err(Blocked::NotPractice(Mode::Live)),
            Mode::Demo => {
                if self.mode != Mode::Demo {
                    self.mode = Mode::Demo;
                    self.book = None;
                    logbook::note("mode: Demo");
                    cx.notify();
                }
                Ok(())
            }
            Mode::Practice => {
                self.check(now_ist(), cx)?;
                if self.mode != Mode::Practice {
                    self.mode = Mode::Practice;
                    logbook::note("mode: Practice");
                    notices::announce(
                        &Event::new(
                            Category::System,
                            Tone::Info,
                            w::ENTERED_PRACTICE,
                            w::ENTERED_PRACTICE_DETAIL,
                        ),
                        None,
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
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        if self.mode != Mode::Practice {
            return;
        }
        let Err(why) = self.check(now_ist(), cx) else {
            return;
        };
        self.mode = Mode::Demo;
        self.book = None;
        logbook::note(&format!("mode: left Practice ({why:?})"));
        notices::announce(
            &Event::new(
                Category::Safety,
                Tone::Warning,
                w::LEFT_PRACTICE,
                why.words(),
            )
            .link(WidgetKind::Safety),
            None,
            cx,
        );
        cx.notify();
    }

    /// Reads the session's mode, and in Practice the account. One read at a
    /// time; then checks that Practice still holds.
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
            let now = now_ist();
            let reading = ModeReading::of(&status, now);
            // The account is read only while the session still reads as
            // Practice.
            let book = if with_book && practice::check(true, Some(&reading), now).is_ok() {
                Some(client.practice(&session, now)?)
            } else {
                None
            };
            Ok::<_, LinkError>((reading, book))
        });
        self.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok((reading, book)) => {
                        this.reading = Some(reading);
                        if this.in_practice() {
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
