//! The one way an order is made on this desk.
//!
//! Every order, from a button or a hotkey, from any widget, goes through
//! [`submit`] and [`order_gate`]. The desk sends no order: it has no broker
//! order path, and the engine has no order route that serves Practice
//! alone, so the gate refuses every order and says why. It checks, in
//! order: that a mode is in effect (anything else is [`Refusal::NoMode`]);
//! that the engine reports the session as Practice with Live locked and a
//! broker connected, read in the last 30 seconds (anything else, a failed
//! read or a signed-out desk included, is [`Refusal::Practice`]); that the
//! account is not halted; and the lots. An order that passes every check is
//! refused with [`Refusal::PracticeNotSent`]. Nothing
//! here reaches a broker, a network or FlintTrade's order path.
//!
//! The [`Account`] keeps a journal of every order that reached the gate,
//! with its refusal, for the Orders widget. Only this module writes it.
//!
//! The account can also be halted, by the safety widget's kill switch or by
//! the MTM breaker when the day's loss reaches its limit ([`Halt`]). While
//! it is, the gate refuses every new trade.

use flinttrade_core::{
    Decimal,
    codes::{Mode, Side},
    ist::IstDateTime,
};
use flinttrade_store::notices::Category;
use flinttrade_view::{
    en_in,
    practice::{self as practice_view, Blocked},
    words::{self, desk, practice as practice_words},
};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::{
    app::Desk,
    instrument::Instrument,
    logbook,
    notices::{self, Event, Tone},
    practice::PracticeDesk,
    widgets::WidgetKind,
};

/// The fewest lots one order may carry.
pub const MIN_LOTS: u32 = 1;
/// The most lots one order may carry.
pub const MAX_LOTS: u32 = 500;

/// Lots held to [`MIN_LOTS`]..=[`MAX_LOTS`].
#[must_use]
pub fn clamp_lots(lots: i64) -> u32 {
    let clamped = lots.clamp(i64::from(MIN_LOTS), i64::from(MAX_LOTS));
    u32::try_from(clamped).unwrap_or(MIN_LOTS)
}

/// Lots read from a field: a whole number, held to the limits. `None` when
/// the text is not a whole number.
#[must_use]
pub fn read_lots(text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Too many digits for an i64 is still "more than the most".
    Some(text.parse::<i64>().map_or(MAX_LOTS, clamp_lots))
}

/// What an order asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// A market order of `lots` lots of `instrument` on `side`.
    Trade {
        /// What to trade.
        instrument: Instrument,
        /// Buy or sell.
        side: Side,
        /// How many lots, from [`MIN_LOTS`] to [`MAX_LOTS`].
        lots: u32,
    },
}

/// Where an order came from, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A button.
    Button,
    /// A scalper hotkey.
    Hotkey,
}

/// An order on its way to the gate. The gate, not the widget, decides
/// which mode it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeskOrder {
    /// What it asks for.
    pub intent: Intent,
    /// Where it came from.
    pub source: Source,
}

impl DeskOrder {
    /// An order for `intent` from `source`.
    #[must_use]
    pub const fn new(intent: Intent, source: Source) -> Self {
        Self { intent, source }
    }
}

/// One line of the journal: an order that reached the gate, and why it was
/// refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// When it was made, IST.
    pub placed: IstDateTime,
    /// The mode in effect, if any.
    pub mode: Option<Mode>,
    /// Where it came from.
    pub source: Source,
    /// What it was for.
    pub instrument: Instrument,
    /// Buy or sell.
    pub side: Side,
    /// How many lots it asked for.
    pub lots: u32,
    /// Why it was refused. Nothing was sent.
    pub refusal: Refusal,
}

/// The most journal lines kept; older ones are dropped first.
pub const MAX_JOURNAL: usize = 5_000;

/// Why the gate refused an order. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No mode is in effect: the desk is not in Practice, and Live stays
    /// locked.
    NoMode,
    /// The lots were outside [`MIN_LOTS`]..=[`MAX_LOTS`].
    Lots(u32),
    /// The account is halted, so new trades are refused.
    Halted(Halt),
    /// A Practice order, refused because the engine did not confirm that
    /// the session is Practice with a broker connected: signed out, not
    /// read, stale, unknown, another mode or no broker.
    Practice(Blocked),
    /// A Practice order that passed every check, refused because the desk
    /// sends no Practice order.
    PracticeNotSent,
}

/// Why the account is halted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Halt {
    /// The kill switch is on.
    KillSwitch,
    /// The MTM breaker tripped: the day's loss reached its limit.
    Breaker,
}

impl Refusal {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NoMode => desk::REFUSED_NO_MODE,
            Self::Lots(_) => desk::REFUSED_LOTS,
            Self::Halted(Halt::KillSwitch) => desk::REFUSED_KILL_SWITCH,
            Self::Halted(Halt::Breaker) => desk::REFUSED_BREAKER,
            Self::Practice(why) => why.words(),
            Self::PracticeNotSent => practice_words::REFUSED_NOT_SENT,
        }
    }
}

/// The desk's order journal and its halt, shared by every widget. Only
/// [`order_gate`] and the safety functions here change it.
#[derive(Default)]
pub struct Account {
    journal: Vec<Entry>,
    halt: Option<Halt>,
}

impl Account {
    /// Every order that reached the gate, oldest first (up to
    /// [`MAX_JOURNAL`]).
    #[must_use]
    pub fn journal(&self) -> &[Entry] {
        &self.journal
    }

    /// Why the account is halted, if it is.
    #[must_use]
    pub const fn halt(&self) -> Option<Halt> {
        self.halt
    }

    fn note(&mut self, entry: Entry) {
        if self.journal.len() == MAX_JOURNAL {
            self.journal.remove(0);
        }
        self.journal.push(entry);
    }
}

/// Turns the kill switch on or off. Turning it off also clears a tripped
/// breaker, which trips again at once if the day's loss is still past its
/// limit (see [`check_breaker`]). Returns whether anything changed.
pub fn set_kill_switch(account: &mut Account, on: bool) -> bool {
    let next = on.then_some(Halt::KillSwitch);
    let changed = account.halt != next;
    account.halt = next;
    changed
}

/// Trips the MTM breaker when `mtm`, the day's marked-to-market P&L, is a
/// loss of `limit` or more and nothing halts the account yet. Returns
/// whether it tripped now.
pub fn check_breaker(account: &mut Account, mtm: Decimal, limit: Decimal) -> bool {
    if account.halt.is_some() || !breached(mtm, limit) {
        return false;
    }
    account.halt = Some(Halt::Breaker);
    true
}

/// Whether `mtm` is a loss of `limit` or more, to the paisa.
#[must_use]
pub fn breached(mtm: Decimal, limit: Decimal) -> bool {
    mtm.round_dp(2) <= -limit.abs()
}

/// The desk's single order function. `mode` is the mode in effect, if any,
/// and `check` whether the engine reports the session as Practice right
/// now ([`practice_view::check`]). Checks the mode, then the engine's word,
/// then the halt and the lots, and refuses: the desk
/// sends no order. The order is journalled at `placed` with its refusal.
pub fn order_gate(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    placed: IstDateTime,
    account: &mut Account,
) -> Refusal {
    let refusal = refusal(order, mode, check, account.halt);
    let Intent::Trade {
        instrument,
        side,
        lots,
    } = order.intent;
    account.note(Entry {
        placed,
        mode,
        source: order.source,
        instrument,
        side,
        lots,
        refusal,
    });
    refusal
}

fn refusal(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    halt: Option<Halt>,
) -> Refusal {
    if mode != Some(Mode::Practice) {
        return Refusal::NoMode;
    }
    if let Err(why) = check {
        return Refusal::Practice(why);
    }
    if let Some(halt) = halt {
        return Refusal::Halted(halt);
    }
    let Intent::Trade { lots, .. } = order.intent;
    if !(MIN_LOTS..=MAX_LOTS).contains(&lots) {
        return Refusal::Lots(lots);
    }
    Refusal::PracticeNotSent
}

/// `notice` made to stay on screen until it is closed, as every safety
/// notice is: the toasts' own switch for not fading.
#[must_use]
pub fn sticky(notice: Notification) -> Notification {
    notice.autohide(false)
}

/// The day's loss at which the MTM breaker trips: ₹25,000.
pub const MTM_LIMIT: Decimal = Decimal::from_parts(25_000, 0, 0, false, 0);

/// The MTM the breaker watches now: in Practice, the Practice account's
/// realised and open P&L as the engine last reported it. `None` outside
/// Practice and before the account has been read.
#[must_use]
pub fn current_mtm(desk: &Desk, cx: &App) -> Option<Decimal> {
    watched_mtm(desk.practice.read(cx))
}

/// [`current_mtm`], from the Practice desk.
#[must_use]
pub fn watched_mtm(practice: &PracticeDesk) -> Option<Decimal> {
    if !practice.in_practice() {
        return None;
    }
    let book = practice.book()?;
    match (book.funds.read(), book.positions.read()) {
        (Some(funds), Some(positions)) => Some(practice_view::mtm(&funds.funds, positions)),
        _ => None,
    }
}

/// Trips the MTM breaker if the loss the desk watches ([`current_mtm`]) has
/// reached [`MTM_LIMIT`], and says so in `window` with a notice that stays,
/// a sound and a log line. Returns whether it tripped now.
pub fn watch_breaker(window: Option<&mut Window>, cx: &mut App) -> bool {
    let desk = Desk::global(cx);
    let account = desk.read(cx).account.clone();
    let Some(loss) = current_mtm(desk.read(cx), cx) else {
        return false;
    };
    let tripped = account.update(cx, |a, cx| {
        let tripped = check_breaker(a, loss, MTM_LIMIT);
        if tripped {
            cx.notify();
        }
        tripped
    });
    if tripped {
        logbook::note(&format!(
            "safety: MTM breaker tripped at {}",
            en_in::rupees(loss, 2)
        ));
        notices::announce(
            &Event::new(
                Category::Safety,
                Tone::Error,
                desk::SAFETY_NOTICE,
                desk::BREAKER_TRIPPED_NOTICE,
            )
            .link(WidgetKind::Safety),
            window,
            cx,
        );
    }
    tripped
}

/// Turns the desk's kill switch on or off, and says so in `window` with a
/// notice that stays, the safety alert and a log line.
pub fn kill_switch(on: bool, window: &mut Window, cx: &mut App) {
    let account = Desk::global(cx).read(cx).account.clone();
    let changed = account.update(cx, |a, cx| {
        let changed = set_kill_switch(a, on);
        if changed {
            cx.notify();
        }
        changed
    });
    if !changed {
        return;
    }
    logbook::note(if on {
        "safety: kill switch on"
    } else {
        "safety: kill switch off"
    });
    let (tone, text) = if on {
        (Tone::Warning, desk::KILL_SWITCH_ON_NOTICE)
    } else {
        (Tone::Info, desk::KILL_SWITCH_OFF_NOTICE)
    };
    notices::announce(
        &Event::new(Category::Safety, tone, desk::SAFETY_NOTICE, text).link(WidgetKind::Safety),
        Some(window),
        cx,
    );
}

/// What a refusal of an order made in `mode` says. A halted account and a
/// Practice session the engine did not confirm are safety notices, which
/// stay until acknowledged; anything else is an orders notice.
#[must_use]
pub fn refusal_event(mode: Option<Mode>, refusal: &Refusal) -> Event {
    let heading = if mode == Some(Mode::Practice) {
        practice_words::ORDER_NOT_PLACED
    } else {
        desk::ORDER_NOT_PLACED
    };
    let event = Event::new(Category::Orders, Tone::Error, heading, refusal.words());
    if matches!(refusal, Refusal::Halted(_) | Refusal::Practice(_)) {
        Event {
            category: Category::Safety,
            ..event
        }
        .link(WidgetKind::Safety)
    } else {
        event.link(WidgetKind::Orders)
    }
}

/// Hands `order` to [`order_gate`] with the desk's mode and the engine's
/// word on the session at this moment, after the breaker has been looked
/// at, then says what happened: a toast in `window`, a sound, a line in the
/// notice history and a log line. Sends nothing, so returns `false`: no
/// order was sent.
pub fn submit(order: DeskOrder, window: &mut Window, cx: &mut App) -> bool {
    let desk = Desk::global(cx);
    let (account, practice) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone())
    };
    let placed = crate::top_bar::now();
    // A loss past the limit trips the breaker before the order is looked at.
    watch_breaker(Some(window), cx);
    let mode = practice.read(cx).mode();
    let check = practice.read(cx).check(crate::engine::now_ist(), cx);
    let refusal = account.update(cx, |a, cx| {
        let r = order_gate(&order, mode, check, placed, a);
        // The journal changed.
        cx.notify();
        r
    });
    let source = match order.source {
        Source::Button => "button",
        Source::Hotkey => "hotkey",
    };
    let mode_word = mode.map_or(words::top_bar::NO_MODE, words::mode);
    logbook::note(&format!(
        "order: refused in {mode_word} ({source}): {refusal:?}; nothing sent"
    ));
    notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    const CALL: Instrument = Instrument::Call { strike: 24_000 };
    const PUT: Instrument = Instrument::Put { strike: 24_000 };

    fn placed() -> IstDateTime {
        let date = time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date");
        let at = time::Time::from_hms(10, 20, 30).expect("time");
        IstDateTime::new(date, at)
    }

    fn trade(instrument: Instrument, side: Side, lots: u32) -> DeskOrder {
        DeskOrder::new(
            Intent::Trade {
                instrument,
                side,
                lots,
            },
            Source::Button,
        )
    }

    /// The engine's word on the session, read `age` seconds before
    /// [`placed`], with `brokers` broker sessions connected.
    fn reading(
        claim: Option<Mode>,
        unlocked: Option<bool>,
        brokers: Option<u32>,
        age: i64,
    ) -> practice_view::ModeReading {
        let read_at =
            IstDateTime::from_unix_millis(placed().unix_millis() - age * 1000).expect("time");
        practice_view::ModeReading {
            claim,
            live_unlocked: unlocked,
            engine_kill_switch: Some(false),
            brokers_connected: brokers,
            read_at,
        }
    }

    /// What [`submit`] would hand the gate at [`placed`].
    fn practice_check(
        signed_in: bool,
        reading: Option<practice_view::ModeReading>,
    ) -> Result<(), Blocked> {
        practice_view::check(signed_in, reading.as_ref(), placed())
    }

    fn confirmed() -> Result<(), Blocked> {
        practice_check(
            true,
            Some(reading(Some(Mode::Practice), Some(false), Some(1), 2)),
        )
    }

    fn every_order() -> Vec<DeskOrder> {
        vec![
            trade(CALL, Side::Buy, 1),
            trade(PUT, Side::Sell, 3),
            DeskOrder::new(
                Intent::Trade {
                    instrument: Instrument::Future,
                    side: Side::Sell,
                    lots: 2,
                },
                Source::Hotkey,
            ),
        ]
    }

    #[::core::prelude::v1::test]
    fn lots_are_clamped_and_validated() {
        assert_eq!(clamp_lots(0), 1);
        assert_eq!(clamp_lots(-7), 1);
        assert_eq!(clamp_lots(250), 250);
        assert_eq!(clamp_lots(501), 500);
        assert_eq!(read_lots(" 3 "), Some(3));
        assert_eq!(read_lots("0"), Some(1));
        assert_eq!(read_lots("900"), Some(MAX_LOTS));
        assert_eq!(read_lots("99999999999999999999999"), Some(MAX_LOTS));
        assert_eq!(read_lots("-2"), None);
        assert_eq!(read_lots("1.5"), None);
        assert_eq!(read_lots(""), None);
        // The gate refuses lots a field would have clamped, in Practice.
        let mut account = Account::default();
        for lots in [0, MAX_LOTS + 1, u32::MAX] {
            let refused = order_gate(
                &trade(CALL, Side::Buy, lots),
                Some(Mode::Practice),
                confirmed(),
                placed(),
                &mut account,
            );
            assert_eq!(refused, Refusal::Lots(lots));
        }
    }

    #[::core::prelude::v1::test]
    fn with_no_mode_nothing_is_sent() {
        // The desk opens with no mode; Live is never the desk's mode, and
        // the engine's word does not matter until Practice is in effect.
        for mode in [None, Some(Mode::Live)] {
            for check in [confirmed(), practice_check(false, None)] {
                for order in every_order() {
                    let mut account = Account::default();
                    let refusal = order_gate(&order, mode, check, placed(), &mut account);
                    assert_eq!(refusal, Refusal::NoMode);
                    let entry = account.journal().last().expect("journalled");
                    assert_eq!(entry.mode, mode);
                    assert_eq!(entry.refusal, Refusal::NoMode);
                    assert_eq!(entry.placed, placed());
                }
            }
        }
        // A halt does not change what a desk with no mode says.
        let mut halted = Account::default();
        set_kill_switch(&mut halted, true);
        assert_eq!(
            order_gate(
                &trade(CALL, Side::Buy, 1),
                None,
                confirmed(),
                placed(),
                &mut halted
            ),
            Refusal::NoMode
        );
        assert!(Refusal::NoMode.words().contains("nothing was sent"));
        let event = refusal_event(None, &Refusal::NoMode);
        assert_eq!(event.category, Category::Orders);
        assert_eq!(event.title, desk::ORDER_NOT_PLACED);
    }

    #[::core::prelude::v1::test]
    fn practice_orders_are_refused_unless_the_engine_confirms_practice() {
        let fresh_practice = Some(reading(Some(Mode::Practice), Some(false), Some(1), 2));
        let cases = [
            // Signed out, even with a reading left over.
            (practice_check(false, fresh_practice), Blocked::SignedOut),
            // Signed in, nothing read yet.
            (practice_check(true, None), Blocked::NotRead),
            // Read too long ago.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(1), 31)),
                ),
                Blocked::Stale,
            ),
            // A reading from the future beyond a little clock slack.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(1), -60)),
                ),
                Blocked::Stale,
            ),
            // The engine could not say the mode, or whether Live is locked.
            (
                practice_check(true, Some(reading(None, Some(false), Some(1), 2))),
                Blocked::Unknown,
            ),
            (
                practice_check(true, Some(reading(Some(Mode::Practice), None, Some(1), 2))),
                Blocked::Unknown,
            ),
            // Live, locked or not.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Live), Some(true), Some(1), 2)),
                ),
                Blocked::NotPractice(Mode::Live),
            ),
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Live), Some(false), Some(1), 2)),
                ),
                Blocked::NotPractice(Mode::Live),
            ),
            // A Practice claim with Live unlocked does not add up.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(true), Some(1), 2)),
                ),
                Blocked::Unknown,
            ),
            // Practice with no broker connected, or no broker count read.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(0), 2)),
                ),
                Blocked::NoBroker,
            ),
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), None, 2)),
                ),
                Blocked::NoBroker,
            ),
        ];
        for (check, why) in cases {
            assert_eq!(check, Err(why));
            for order in every_order() {
                let mut account = Account::default();
                assert_eq!(
                    order_gate(&order, Some(Mode::Practice), check, placed(), &mut account),
                    Refusal::Practice(why)
                );
                let entry = account.journal().last().expect("journalled");
                assert_eq!(entry.mode, Some(Mode::Practice));
                assert_eq!(entry.refusal, Refusal::Practice(why));
                // A refusal the engine did not confirm stays on screen.
                let event = refusal_event(Some(Mode::Practice), &Refusal::Practice(why));
                assert_eq!(event.category, Category::Safety);
                assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
                assert!(!event.body.is_empty());
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_confirmed_practice_order_is_still_not_sent() {
        assert_eq!(confirmed(), Ok(()));
        for order in every_order() {
            let mut account = Account::default();
            assert_eq!(
                order_gate(
                    &order,
                    Some(Mode::Practice),
                    confirmed(),
                    placed(),
                    &mut account
                ),
                Refusal::PracticeNotSent
            );
            assert_eq!(account.journal().len(), 1);
            assert_eq!(account.journal()[0].mode, Some(Mode::Practice));
        }
        assert!(
            Refusal::PracticeNotSent
                .words()
                .contains("Nothing was sent")
        );
        let event = refusal_event(Some(Mode::Practice), &Refusal::PracticeNotSent);
        assert_eq!(event.category, Category::Orders);
        assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
    }

    #[::core::prelude::v1::test]
    fn a_halted_desk_refuses_every_trade() {
        for halt in [Halt::KillSwitch, Halt::Breaker] {
            let mut account = Account {
                halt: Some(halt),
                ..Account::default()
            };
            for order in [trade(CALL, Side::Buy, 1), trade(PUT, Side::Sell, 0)] {
                assert_eq!(
                    order_gate(
                        &order,
                        Some(Mode::Practice),
                        confirmed(),
                        placed(),
                        &mut account
                    ),
                    Refusal::Halted(halt)
                );
            }
            // The engine's word comes before the halt.
            assert_eq!(
                order_gate(
                    &trade(CALL, Side::Buy, 1),
                    Some(Mode::Practice),
                    practice_check(false, None),
                    placed(),
                    &mut account
                ),
                Refusal::Practice(Blocked::SignedOut)
            );
            assert_eq!(account.halt(), Some(halt));
            let e = refusal_event(Some(Mode::Practice), &Refusal::Halted(halt));
            assert_eq!(e.category, Category::Safety);
            assert_eq!(e.link, Some(WidgetKind::Safety));
            // It stays until acknowledged and sounds the safety alert.
            assert!(e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::Safety);
        }
        assert!(
            Refusal::Halted(Halt::KillSwitch)
                .words()
                .contains("kill switch")
        );
    }

    #[::core::prelude::v1::test]
    fn the_desk_has_no_way_to_send_an_order_to_the_engine() {
        // The desk writes to the engine three ways only: sign in, sign out
        // and a journal note. None places, changes or cancels an order.
        let client = include_str!("engine/client.rs");
        assert_eq!(client.matches("Method::Post").count(), 2);
        assert_eq!(client.matches("Method::Put").count(), 1);
        // No route the desk knows is an order route.
        let routes = include_str!("../../../../crates/view/src/engine.rs");
        let practice = include_str!("practice.rs");
        for route in [
            "orders/place",
            "placeorder",
            "placesmartorder",
            "basketorder",
            "splitorder",
            "modifyorder",
            "cancelorder",
            "closeposition",
            "/api/v1/orders",
        ] {
            assert!(!routes.contains(route), "{route}");
            assert!(!client.contains(route), "{route}");
            assert!(!practice.contains(route), "{route}");
        }
        // The gate reaches no client at all, and fills nothing.
        let gate = include_str!("order_gate.rs");
        assert!(!gate.contains(concat!("engine::", "client")));
        assert!(!gate.contains(concat!("reader", "()")));
        assert!(!gate.contains(concat!(".fi", "ll(")));
    }

    #[::core::prelude::v1::test]
    fn the_kill_switch_turns_on_and_off() {
        let mut account = Account::default();
        assert_eq!(account.halt(), None);
        assert!(set_kill_switch(&mut account, true));
        assert!(!set_kill_switch(&mut account, true));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert!(set_kill_switch(&mut account, false));
        assert_eq!(account.halt(), None);
    }

    #[::core::prelude::v1::test]
    fn the_breaker_trips_at_the_day_loss_limit() {
        let mut account = Account::default();
        let limit = d("25000");
        assert_eq!(MTM_LIMIT, limit);
        // Short of the limit, or a profit: armed.
        assert!(!check_breaker(&mut account, d("-24999.99"), limit));
        assert!(!check_breaker(&mut account, d("-24999.994"), limit));
        assert!(!check_breaker(&mut account, d("1000"), limit));
        assert_eq!(account.halt(), None);
        // At the limit, to the paisa: tripped, once.
        assert!(breached(d("-24999.995"), limit));
        assert!(check_breaker(&mut account, d("-25000"), limit));
        assert!(!check_breaker(&mut account, d("-30000"), limit));
        assert_eq!(account.halt(), Some(Halt::Breaker));
        assert_eq!(
            order_gate(
                &trade(CALL, Side::Buy, 1),
                Some(Mode::Practice),
                confirmed(),
                placed(),
                &mut account
            ),
            Refusal::Halted(Halt::Breaker)
        );
        assert!(
            Refusal::Halted(Halt::Breaker)
                .words()
                .contains("MTM breaker")
        );
        // The kill switch takes over from it; turning that off clears both,
        // and the breaker trips again while the loss is still there.
        set_kill_switch(&mut account, true);
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert!(!check_breaker(&mut account, d("-30000"), limit));
        set_kill_switch(&mut account, false);
        assert!(check_breaker(&mut account, d("-30000"), limit));
        set_kill_switch(&mut account, false);
        assert!(!check_breaker(&mut account, d("-100"), limit));
        assert_eq!(account.halt(), None);
    }

    #[::core::prelude::v1::test]
    fn the_journal_keeps_the_newest_orders() {
        let mut account = Account::default();
        for _ in 0..(MAX_JOURNAL + 3) {
            let _ = order_gate(
                &trade(CALL, Side::Buy, 0),
                None,
                confirmed(),
                placed(),
                &mut account,
            );
        }
        assert_eq!(account.journal().len(), MAX_JOURNAL);
    }

    #[::core::prelude::v1::test]
    fn refusals_are_orders_notices_unless_the_account_is_halted() {
        for refusal in [Refusal::NoMode, Refusal::Lots(0), Refusal::PracticeNotSent] {
            let e = refusal_event(None, &refusal);
            assert_eq!(e.category, Category::Orders);
            assert_eq!(e.tone, Tone::Error);
            assert_eq!(e.title, desk::ORDER_NOT_PLACED);
            assert_eq!(e.body, refusal.words());
            assert_eq!(e.link, Some(WidgetKind::Orders));
            assert!(!e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::OrderFailed);
        }
    }
}
