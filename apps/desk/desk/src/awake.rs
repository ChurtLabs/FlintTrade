//! Keeps the computer from falling asleep while a position is open in a
//! market that is open. A sleeping computer gets no prices, so it watches no
//! stop. Only idle sleep is held off: closing a laptop's lid or choosing
//! Sleep still works. Settings > Window turns it off.

use std::time::Duration;

use flinttrade_desk_core::open_now::OpenNow;
use flinttrade_view::words::settings as w;
use gpui_kit::*;

use crate::{logbook, practice::PracticeDesk};
use flinttrade_desk_core::engine::now_ist;

/// How often the market's hours are looked at again.
const EVERY: Duration = Duration::from_secs(60);

/// The open positions, and the hold on the computer's sleep.
pub struct Awake {
    open: OpenNow,
    /// Settings > Window.
    on: bool,
    /// The system lets go when this is dropped.
    held: Option<ActivityGuard>,
    asking: Option<Task<()>>,
    /// The system refused, which is logged once.
    refused: bool,
    _clock: Task<()>,
    _practice: Subscription,
}

impl Awake {
    pub fn new(practice: &Entity<PracticeDesk>, on: bool, cx: &mut Context<'_, Self>) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                if this.update(cx, Self::settle).is_err() {
                    break;
                }
            }
        });
        Self {
            open: OpenNow::default(),
            on,
            held: None,
            asking: None,
            refused: false,
            _clock: clock,
            _practice: cx.observe(practice, |this, practice, cx| {
                let practice = practice.read(cx);
                this.open.read(practice.book(), practice.live_book());
                this.settle(cx);
            }),
        }
    }

    /// The quit question's line on the Practice positions.
    pub fn before_quitting(&self) -> Option<String> {
        self.open.before_quitting()
    }

    /// Takes the setting.
    pub fn turn(&mut self, on: bool, cx: &mut Context<'_, Self>) {
        self.on = on;
        self.refused = false;
        self.settle(cx);
    }

    /// Asks the system to stay awake, or lets it sleep again.
    fn settle(&mut self, cx: &mut Context<'_, Self>) {
        if !(self.on && self.open.needs_watching(now_ist())) {
            self.asking = None;
            self.held = None;
            return;
        }
        if self.held.is_some() || self.asking.is_some() || self.refused {
            return;
        }
        let asked = cx.prevent_idle_sleep(w::AWAKE_REASON);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, _| {
                this.asking = None;
                match answer {
                    Ok(guard) => this.held = Some(guard),
                    Err(error) => {
                        this.refused = true;
                        logbook::note(&format!("awake: the system refused ({error})"));
                    }
                }
            });
        }));
    }
}
