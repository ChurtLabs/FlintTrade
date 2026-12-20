//! The one way an order is made on this desk.
//!
//! Every order, from a button or a hotkey, from any widget, goes through
//! [`submit`] and [`order_gate`]. The gate checks, in order: that a mode is
//! in effect (anything else is [`Refusal::NoMode`], and Live is never the
//! desk's mode); that the engine reports the session as Practice with Live
//! locked and a broker connected, read in the last 30 seconds (anything
//! else, a failed or unreadable read and a signed-out desk included, is
//! [`Refusal::Practice`]); that the account is not halted; the lots; and
//! that the engine has named the instrument's contract and streamed its
//! price in the last 30 seconds ([`Refusal::Price`]). An order that passes
//! every check is sent to the engine's one place route as a Practice order
//! ([`crate::practice_order`]); every other order is refused and nothing is
//! sent. The engine checks again by the session's signed claim and refuses
//! the order unless the session is Practice, so a Live order is never sent
//! from this desk and never placed from it.
//!
//! The [`Account`] keeps a journal of every order that reached the gate,
//! with what became of it: the gate's refusal, or the engine's answer once
//! it comes. Only this module writes it.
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
    engine::{Reader, client::LinkError},
    instrument::Instrument,
    live::{UNDERLYING, prices::LivePrices, prices::PriceRefusal},
    logbook,
    notices::{self, Event, Tone},
    practice::PracticeDesk,
    practice_order::{Answer, Ticket},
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

/// One line of the journal: an order that reached the gate, and what
/// became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its number in this run of the desk, so the engine's answer finds it.
    pub id: u64,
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
    /// The live price it was sent with, when it was sent.
    pub price: Option<Decimal>,
    /// What became of it.
    pub outcome: Outcome,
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
    /// A Practice order with no contract the engine named, or no live price
    /// streamed in the last 30 seconds.
    Price(PriceRefusal),
    /// A Practice order that passed every check, refused at the send
    /// because the engine was not running.
    NotRunning,
}

/// What became of an order at the gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The gate refused it. Nothing was sent.
    Refused(Refusal),
    /// Sent to the engine's Practice account; its answer has not come yet.
    Sent,
    /// The engine placed it in the Practice account and it filled.
    Filled {
        /// The Practice order's id.
        order_id: String,
    },
    /// The engine placed it in the Practice account, resting at its limit.
    Resting {
        /// The Practice order's id.
        order_id: String,
    },
    /// The engine refused it, in its own words when it gave them. Nothing
    /// was placed.
    EngineRefused(String),
    /// Sent, and the desk cannot tell whether the engine placed it.
    Unknown,
}

impl Outcome {
    /// What became of it, in words.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Refused(refusal) => refusal.words().to_owned(),
            Self::Sent => practice_words::STATUS_SENT.to_owned(),
            Self::Filled { .. } => practice_words::STATUS_FILLED.to_owned(),
            Self::Resting { .. } => practice_words::STATUS_RESTING.to_owned(),
            Self::EngineRefused(why) if why.is_empty() => practice_words::ENGINE_REFUSED.to_owned(),
            Self::EngineRefused(why) => why.clone(),
            Self::Unknown => practice_words::UNKNOWN.to_owned(),
        }
    }

    /// The engine's answer, as an outcome.
    #[must_use]
    pub fn of(answer: Answer) -> Self {
        match answer {
            Answer::Placed {
                order_id,
                resting: false,
            } => Self::Filled { order_id },
            Answer::Placed {
                order_id,
                resting: true,
            } => Self::Resting { order_id },
            Answer::Refused(why) => Self::EngineRefused(why),
            Answer::Unknown => Self::Unknown,
        }
    }
}

/// What the gate decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Refused; nothing is sent.
    Refused(Refusal),
    /// Send `ticket` to the engine's Practice account; its answer goes to
    /// the journal line `id`.
    Send {
        /// The journal line.
        id: u64,
        /// The order to send.
        ticket: Ticket,
    },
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
            Self::Price(PriceRefusal::NoContract) => practice_words::REFUSED_NO_CONTRACT,
            Self::Price(PriceRefusal::NoPrice) => practice_words::REFUSED_NO_PRICE,
            Self::Price(PriceRefusal::Stale) => practice_words::REFUSED_STALE_PRICE,
            Self::NotRunning => practice_words::REFUSED_NOT_RUNNING,
        }
    }
}

/// The desk's order journal and its halt, shared by every widget. Only
/// [`order_gate`] and the safety functions here change it.
#[derive(Default)]
pub struct Account {
    journal: Vec<Entry>,
    halt: Option<Halt>,
    next_id: u64,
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

    /// Records what became of the order on journal line `id`: the engine's
    /// answer, or a refusal at the send. Only a line still waiting changes.
    /// Returns whether one did.
    pub fn answer(&mut self, id: u64, outcome: Outcome) -> bool {
        match self.journal.iter_mut().rev().find(|e| e.id == id) {
            Some(entry) if entry.outcome == Outcome::Sent => {
                entry.outcome = outcome;
                true
            }
            _ => false,
        }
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
/// `check` whether the engine reports the session as Practice right now
/// ([`practice_view::check`]) and `priced` the order as the engine's
/// contract and live price make it ([`ticket_for`]). Checks the mode, then
/// the engine's word, then the halt, the lots and the price, and decides:
/// refuse, or send to the engine's Practice account. The order is
/// journalled at `placed` with the decision.
pub fn order_gate(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    priced: Result<Ticket, PriceRefusal>,
    placed: IstDateTime,
    account: &mut Account,
) -> Decision {
    let decided = decide(order, mode, check, priced, account.halt);
    let Intent::Trade {
        instrument,
        side,
        lots,
    } = order.intent;
    let id = account.next_id;
    account.next_id += 1;
    let (outcome, price) = match &decided {
        Ok(ticket) => (Outcome::Sent, Some(ticket.price)),
        Err(refusal) => (Outcome::Refused(*refusal), None),
    };
    account.note(Entry {
        id,
        placed,
        mode,
        source: order.source,
        instrument,
        side,
        lots,
        price,
        outcome,
    });
    match decided {
        Ok(ticket) => Decision::Send { id, ticket },
        Err(refusal) => Decision::Refused(refusal),
    }
}

fn decide(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    priced: Result<Ticket, PriceRefusal>,
    halt: Option<Halt>,
) -> Result<Ticket, Refusal> {
    // Practice is the only mode an order goes out in. Live is never the
    // desk's mode, and no mode sends nothing.
    if mode != Some(Mode::Practice) {
        return Err(Refusal::NoMode);
    }
    check.map_err(Refusal::Practice)?;
    if let Some(halt) = halt {
        return Err(Refusal::Halted(halt));
    }
    let Intent::Trade { lots, .. } = order.intent;
    if !(MIN_LOTS..=MAX_LOTS).contains(&lots) {
        return Err(Refusal::Lots(lots));
    }
    let ticket = priced.map_err(Refusal::Price)?;
    // The ticket is for this order and nothing else.
    if ticket.lots != lots {
        return Err(Refusal::Lots(lots));
    }
    Ok(ticket)
}

/// `intent` as a Practice order on the live market at `now`: the contract
/// the engine named and its last live price.
///
/// # Errors
///
/// Why there is no such order to send.
pub fn ticket_for(
    live: &LivePrices,
    intent: Intent,
    now: IstDateTime,
) -> Result<Ticket, PriceRefusal> {
    let Intent::Trade {
        instrument,
        side,
        lots,
    } = intent;
    let contract = live
        .book()
        .and_then(|book| book.contract(instrument, UNDERLYING))
        .ok_or(PriceRefusal::NoContract)?;
    let price = live.order_price(instrument, now)?;
    Ok(Ticket::new(&contract, side, lots, price))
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

/// What the desk says when it sends `ticket` to the engine's Practice
/// account: an orders notice, kept in the history.
#[must_use]
pub fn sent_event(ticket: &Ticket) -> Event {
    Event::new(
        Category::Orders,
        Tone::Info,
        practice_words::ORDER_SENT,
        format!(
            "{} {} {} {}. {}",
            words::side(ticket.side),
            en_in::quantity(i64::try_from(ticket.quantity()).unwrap_or(i64::MAX)),
            ticket.symbol,
            en_in::rupees(ticket.price, 2),
            practice_words::SENT_DETAIL
        ),
    )
    .link(WidgetKind::Orders)
}

/// What the desk says once the engine has answered for `ticket`. `None`
/// while it is still waiting.
#[must_use]
pub fn answer_event(ticket: &Ticket, outcome: &Outcome) -> Option<Event> {
    let (tone, title, text) = match outcome {
        Outcome::Sent => return None,
        Outcome::Refused(refusal) => return Some(refusal_event(Some(Mode::Practice), refusal)),
        Outcome::Filled { .. } => (
            Tone::Info,
            practice_words::ORDER_PLACED,
            practice_words::FILLED.to_owned(),
        ),
        Outcome::Resting { .. } => (
            Tone::Info,
            practice_words::ORDER_PLACED,
            practice_words::RESTING.to_owned(),
        ),
        Outcome::EngineRefused(_) => (
            Tone::Error,
            practice_words::ORDER_NOT_PLACED,
            outcome.words(),
        ),
        Outcome::Unknown => (
            Tone::Warning,
            practice_words::ORDER_UNKNOWN,
            practice_words::UNKNOWN.to_owned(),
        ),
    };
    Some(
        Event::new(
            Category::Orders,
            tone,
            title,
            format!("{}: {text}", ticket.symbol),
        )
        .link(WidgetKind::Orders),
    )
}

/// What the engine's answer to the send means for the journal: `None` when
/// the session ended, which the engine link is told of, so the desk signs
/// out and leaves Practice.
#[must_use]
pub fn sent_outcome(result: &Result<Answer, LinkError>) -> Option<Outcome> {
    match result {
        Ok(answer) => Some(Outcome::of(answer.clone())),
        Err(LinkError::NotRunning) => Some(Outcome::Refused(Refusal::NotRunning)),
        Err(LinkError::SessionEnded) => None,
        // An answer that could not be read: it may have been placed.
        Err(LinkError::Unreadable(_)) => Some(Outcome::Unknown),
    }
}

/// Hands `order` to [`order_gate`] with the desk's mode, the engine's word
/// on the session and the live market at this moment, after the breaker
/// has been looked at. A refusal is said at once: a toast in `window`, a
/// sound, a line in the notice history and a log line. An order the gate
/// passes is sent to the engine's Practice account on the background
/// executor, and its answer is journalled and said the same way when it
/// comes. Returns whether the order was sent.
pub fn submit(order: DeskOrder, window: &mut Window, cx: &mut App) -> bool {
    let desk = Desk::global(cx);
    let (account, practice, market, engine) = {
        let d = desk.read(cx);
        (
            d.account.clone(),
            d.practice.clone(),
            d.market.clone(),
            d.engine.clone(),
        )
    };
    let placed = crate::top_bar::now();
    // A loss past the limit trips the breaker before the order is looked at.
    watch_breaker(Some(window), cx);
    let now = crate::engine::now_ist();
    let mode = practice.read(cx).mode();
    let check = practice.read(cx).check(now, cx);
    let priced = ticket_for(&market.read(cx).live, order.intent, now);
    let decision = account.update(cx, |a, cx| {
        let d = order_gate(&order, mode, check, priced, placed, a);
        // The journal changed.
        cx.notify();
        d
    });
    let source = match order.source {
        Source::Button => "button",
        Source::Hotkey => "hotkey",
    };
    let mode_word = mode.map_or(words::top_bar::NO_MODE, words::mode);
    let (id, ticket) = match decision {
        Decision::Refused(refusal) => {
            logbook::note(&format!(
                "order: refused in {mode_word} ({source}): {refusal:?}; nothing sent"
            ));
            notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
            return false;
        }
        Decision::Send { id, ticket } => (id, ticket),
    };
    // Signed out between the check and the send: nothing goes.
    let Some(reader) = engine.read(cx).reader() else {
        let refusal = Refusal::Practice(Blocked::SignedOut);
        account.update(cx, |a, cx| {
            a.answer(id, Outcome::Refused(refusal));
            cx.notify();
        });
        logbook::note(&format!(
            "order: refused in {mode_word} ({source}): {refusal:?}; nothing sent"
        ));
        notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
        return false;
    };
    logbook::note(&format!(
        "order: sent to Practice ({source}): {} {} x {} at {}",
        ticket.side.code(),
        ticket.symbol,
        ticket.quantity(),
        ticket.price
    ));
    notices::announce(&sent_event(&ticket), Some(window), cx);
    let Reader {
        client,
        session,
        generation,
    } = reader;
    let job = cx.background_executor().spawn({
        let ticket = ticket.clone();
        async move { client.place_practice_order(&session, &ticket) }
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            let outcome = sent_outcome(&result);
            let outcome =
                outcome.unwrap_or(Outcome::Refused(Refusal::Practice(Blocked::SignedOut)));
            // The link learns that the session ended or the engine stopped,
            // as it does from any read.
            if let Err(error @ (LinkError::SessionEnded | LinkError::NotRunning)) = &result {
                engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
            }
            account.update(cx, |a, cx| {
                a.answer(id, outcome.clone());
                cx.notify();
            });
            logbook::note(&format!(
                "order: Practice answer for {}: {outcome:?}",
                ticket.symbol
            ));
            if let Some(event) = answer_event(&ticket, &outcome) {
                notices::announce(&event, None, cx);
            }
            // A fill moves the Practice account: read it now.
            practice.update(cx, |p, cx| p.refresh(cx));
        });
    })
    .detach();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, tests::engine_answer};
    use crate::live::source::Stage;
    use crate::practice_order::Pricing;
    use flinttrade_view::engine::PriceQuote;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    const CALL: Instrument = Instrument::Call { strike: 26_000 };
    const PUT: Instrument = Instrument::Put { strike: 25_950 };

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

    /// The live market as the engine streams it: the recorded ids and lots,
    /// a price for the future, the 26,000 call and the 25,950 put a second
    /// before [`placed`].
    fn live() -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        let at = IstDateTime::from_unix_millis(placed().unix_millis() - 1000).expect("time");
        for (id, last) in [
            ("NFO:49229", "26102.35"),
            ("NFO:50112", "181.10"),
            ("NFO:50111", "95.05"),
        ] {
            live.apply(
                &PriceQuote {
                    instrument: id.to_owned(),
                    detail: Some("last".to_owned()),
                    snapshot: true,
                    last_price: Some(d(last)),
                    last_quantity: None,
                    last_traded_at: Some(at),
                    previous_close: None,
                    volume: None,
                    open_interest: None,
                    greeks: None,
                    depth: Vec::new(),
                },
                at,
            );
        }
        live
    }

    fn priced(order: &DeskOrder) -> Result<Ticket, PriceRefusal> {
        ticket_for(&live(), order.intent, placed())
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

    fn gate(order: &DeskOrder, mode: Option<Mode>, check: Result<(), Blocked>) -> Decision {
        order_gate(
            order,
            mode,
            check,
            priced(order),
            placed(),
            &mut Account::default(),
        )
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
        for lots in [0, MAX_LOTS + 1, u32::MAX] {
            let order = trade(CALL, Side::Buy, lots);
            assert_eq!(
                gate(&order, Some(Mode::Practice), confirmed()),
                Decision::Refused(Refusal::Lots(lots))
            );
        }
    }

    #[::core::prelude::v1::test]
    fn with_no_mode_or_in_live_nothing_is_sent() {
        // The desk opens with no mode; Live is never the desk's mode, and
        // the engine's word and a good price do not matter until Practice
        // is in effect.
        for mode in [None, Some(Mode::Live)] {
            for check in [confirmed(), practice_check(false, None)] {
                for order in every_order() {
                    let mut account = Account::default();
                    let decision =
                        order_gate(&order, mode, check, priced(&order), placed(), &mut account);
                    assert_eq!(decision, Decision::Refused(Refusal::NoMode));
                    let entry = account.journal().last().expect("journalled");
                    assert_eq!(entry.mode, mode);
                    assert_eq!(entry.outcome, Outcome::Refused(Refusal::NoMode));
                    assert_eq!(entry.price, None);
                    assert_eq!(entry.placed, placed());
                }
            }
        }
        // A Live session the engine reports, with Live unlocked and the
        // desk in Practice: refused, never sent.
        let live_session = practice_check(
            true,
            Some(reading(Some(Mode::Live), Some(true), Some(1), 2)),
        );
        for order in every_order() {
            assert_eq!(
                gate(&order, Some(Mode::Practice), live_session),
                Decision::Refused(Refusal::Practice(Blocked::NotPractice(Mode::Live)))
            );
        }
        // A halt does not change what a desk with no mode says.
        let mut halted = Account::default();
        set_kill_switch(&mut halted, true);
        let order = trade(CALL, Side::Buy, 1);
        assert_eq!(
            order_gate(
                &order,
                None,
                confirmed(),
                priced(&order),
                placed(),
                &mut halted
            ),
            Decision::Refused(Refusal::NoMode)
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
            // Signed in, nothing read yet, or the last read failed.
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
            // The engine could not say the mode, or whether Live is locked:
            // an unreadable mode sends nothing.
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
                    order_gate(
                        &order,
                        Some(Mode::Practice),
                        check,
                        priced(&order),
                        placed(),
                        &mut account
                    ),
                    Decision::Refused(Refusal::Practice(why))
                );
                let entry = account.journal().last().expect("journalled");
                assert_eq!(entry.mode, Some(Mode::Practice));
                assert_eq!(entry.outcome, Outcome::Refused(Refusal::Practice(why)));
                // A refusal the engine did not confirm stays on screen.
                let event = refusal_event(Some(Mode::Practice), &Refusal::Practice(why));
                assert_eq!(event.category, Category::Safety);
                assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
                assert!(!event.body.is_empty());
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_confirmed_practice_order_is_sent_at_the_live_price() {
        assert_eq!(confirmed(), Ok(()));
        let mut account = Account::default();
        let order = trade(CALL, Side::Buy, 2);
        let Decision::Send { id, ticket } = order_gate(
            &order,
            Some(Mode::Practice),
            confirmed(),
            priced(&order),
            placed(),
            &mut account,
        ) else {
            panic!("sent");
        };
        assert_eq!(ticket.symbol, "NIFTY22DEC2626000CE");
        assert_eq!(ticket.exchange, "NFO");
        assert_eq!(
            (ticket.lots, ticket.lot_size, ticket.quantity()),
            (2, 65, 130)
        );
        assert_eq!(ticket.pricing, Pricing::Limit);
        assert_eq!(ticket.price, d("181.10"));
        let entry = account.journal().last().expect("journalled");
        assert_eq!(entry.id, id);
        assert_eq!(entry.outcome, Outcome::Sent);
        assert_eq!(entry.price, Some(d("181.10")));
        // The future goes at market, marked as the live price.
        let future = DeskOrder::new(
            Intent::Trade {
                instrument: Instrument::Future,
                side: Side::Sell,
                lots: 1,
            },
            Source::Hotkey,
        );
        let Decision::Send { id: next, ticket } = gate(&future, Some(Mode::Practice), confirmed())
        else {
            panic!("sent");
        };
        assert_eq!(next, 0, "each account numbers its own lines");
        assert_eq!(ticket.pricing, Pricing::Market);
        assert_eq!(ticket.price, d("26102.35"));
        assert_eq!(ticket.symbol, "NIFTY29DEC26FUT");
    }

    #[::core::prelude::v1::test]
    fn a_practice_order_with_no_contract_or_fresh_price_is_not_sent() {
        let order = trade(CALL, Side::Buy, 1);
        let unlisted = trade(Instrument::Call { strike: 30_000 }, Side::Buy, 1);
        let stock = trade(Instrument::Stock { index: 0 }, Side::Buy, 1);
        let later = IstDateTime::from_unix_millis(placed().unix_millis() + 31_000).expect("t");
        let mut stopped = live();
        stopped.set_ended();
        let cases = [
            (
                ticket_for(&LivePrices::default(), order.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), unlisted.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), stock.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), order.intent, later),
                PriceRefusal::Stale,
            ),
            (
                ticket_for(&stopped, order.intent, placed()),
                PriceRefusal::NoPrice,
            ),
        ];
        for (priced, why) in cases {
            assert_eq!(priced, Err(why));
            let mut account = Account::default();
            assert_eq!(
                order_gate(
                    &order,
                    Some(Mode::Practice),
                    confirmed(),
                    priced,
                    placed(),
                    &mut account
                ),
                Decision::Refused(Refusal::Price(why))
            );
            assert!(Refusal::Price(why).words().contains("Nothing was sent"));
            assert_eq!(
                refusal_event(Some(Mode::Practice), &Refusal::Price(why)).category,
                Category::Orders
            );
        }
        // A ticket for other lots than the order is never sent.
        let other = ticket_for(&live(), trade(CALL, Side::Buy, 4).intent, placed());
        assert_eq!(
            order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                other,
                placed(),
                &mut Account::default()
            ),
            Decision::Refused(Refusal::Lots(1))
        );
    }

    #[::core::prelude::v1::test]
    fn the_engines_answer_finds_its_line() {
        let mut account = Account::default();
        let mut ids = Vec::new();
        for order in every_order() {
            let Decision::Send { id, .. } = order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                priced(&order),
                placed(),
                &mut account,
            ) else {
                panic!("sent");
            };
            ids.push(id);
        }
        assert_eq!(ids, [0, 1, 2]);
        let filled = Outcome::of(Answer::Placed {
            order_id: "SB-1".to_owned(),
            resting: false,
        });
        assert!(account.answer(1, filled.clone()));
        // An answer comes once; a line not waiting does not change.
        assert!(!account.answer(1, Outcome::Unknown));
        assert!(!account.answer(99, Outcome::Unknown));
        assert!(account.answer(0, Outcome::of(Answer::Refused("No.".to_owned()))));
        assert!(account.answer(2, Outcome::of(Answer::Unknown)));
        let outcomes: Vec<&Outcome> = account.journal().iter().map(|e| &e.outcome).collect();
        assert_eq!(
            outcomes,
            [
                &Outcome::EngineRefused("No.".to_owned()),
                &filled,
                &Outcome::Unknown
            ]
        );
        // A refused line never takes an answer.
        let order = trade(CALL, Side::Buy, 0);
        let _ = order_gate(
            &order,
            None,
            confirmed(),
            priced(&order),
            placed(),
            &mut account,
        );
        assert!(!account.answer(3, filled));
    }

    #[::core::prelude::v1::test]
    fn answers_are_said_plainly() {
        let ticket = priced(&trade(CALL, Side::Buy, 1)).expect("ticket");
        let sent = sent_event(&ticket);
        assert_eq!(sent.title, practice_words::ORDER_SENT);
        assert!(sent.body.contains("NIFTY22DEC2626000CE"));
        assert!(sent.body.contains("₹181.10"));
        assert_eq!(sent.category, Category::Orders);
        assert_eq!(answer_event(&ticket, &Outcome::Sent), None);
        let filled = answer_event(
            &ticket,
            &Outcome::Filled {
                order_id: "SB-1".to_owned(),
            },
        )
        .expect("event");
        assert_eq!(filled.title, practice_words::ORDER_PLACED);
        assert_eq!(filled.tone, Tone::Info);
        let refused = answer_event(
            &ticket,
            &Outcome::EngineRefused("Insufficient capital.".to_owned()),
        )
        .expect("event");
        assert_eq!(refused.tone, Tone::Error);
        assert!(refused.body.ends_with("Insufficient capital."));
        let bare = answer_event(&ticket, &Outcome::EngineRefused(String::new())).expect("e");
        assert!(bare.body.ends_with(practice_words::ENGINE_REFUSED));
        let unknown = answer_event(&ticket, &Outcome::Unknown).expect("event");
        assert_eq!(unknown.title, practice_words::ORDER_UNKNOWN);
        assert!(unknown.body.contains("Check Practice orders"));
        // What the send's failure means for the line.
        assert_eq!(
            sent_outcome(&Err(LinkError::NotRunning)),
            Some(Outcome::Refused(Refusal::NotRunning))
        );
        assert_eq!(sent_outcome(&Err(LinkError::SessionEnded)), None);
        assert_eq!(
            sent_outcome(&Err(LinkError::Unreadable("x".to_owned()))),
            Some(Outcome::Unknown)
        );
    }

    #[::core::prelude::v1::test]
    fn the_desk_sends_only_practice_orders_to_one_route() {
        // The client sends one order, to the one place route, and every
        // such request carries the Practice mode header; no other request
        // does.
        let client = include_str!("engine/client.rs");
        assert_eq!(client.matches("Method::Post").count(), 3);
        assert_eq!(client.matches("Method::Put").count(), 1);
        assert_eq!(client.matches("practice_only: true").count(), 1);
        assert_eq!(client.matches("practice_order::ROUTE").count(), 1);
        let order = include_str!("practice_order.rs");
        assert!(order.contains("pub const ROUTE: &str = route::ORDER_PLACE;"));
        let routes = include_str!("../../../../crates/view/src/engine.rs");
        assert_eq!(routes.matches("/api/v1/orders").count(), 1);
        for (name, text) in [("routes", routes), ("client", client), ("order", order)] {
            for route in [
                "placeorder",
                "placesmartorder",
                "basketorder",
                "splitorder",
                "modifyorder",
                "cancelorder",
                "closeposition",
                "orders/modify",
                "orders/cancel",
                "orders/basket",
                "auth/live",
                "auth/mode",
            ] {
                assert!(!text.contains(route), "{name}: {route}");
            }
        }
        // Only the gate's submit sends an order.
        let gate = include_str!("order_gate.rs");
        assert_eq!(
            gate.matches(concat!(".place_practice", "_order(")).count(),
            1
        );
        assert!(!gate.contains(concat!(".fi", "ll(")));
        assert_eq!(
            include_str!("panels/scalper.rs")
                .matches(concat!("place_practice", "_order"))
                .count(),
            0
        );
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
                        priced(&order),
                        placed(),
                        &mut account
                    ),
                    Decision::Refused(Refusal::Halted(halt))
                );
            }
            // The engine's word comes before the halt.
            let order = trade(CALL, Side::Buy, 1);
            assert_eq!(
                order_gate(
                    &order,
                    Some(Mode::Practice),
                    practice_check(false, None),
                    priced(&order),
                    placed(),
                    &mut account
                ),
                Decision::Refused(Refusal::Practice(Blocked::SignedOut))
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
        let order = trade(CALL, Side::Buy, 1);
        assert_eq!(
            order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                priced(&order),
                placed(),
                &mut account
            ),
            Decision::Refused(Refusal::Halted(Halt::Breaker))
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
        let order = trade(CALL, Side::Buy, 0);
        for _ in 0..(MAX_JOURNAL + 3) {
            let _ = order_gate(
                &order,
                None,
                confirmed(),
                priced(&order),
                placed(),
                &mut account,
            );
        }
        assert_eq!(account.journal().len(), MAX_JOURNAL);
        assert_eq!(account.journal()[0].id, 3);
    }

    #[::core::prelude::v1::test]
    fn refusals_are_orders_notices_unless_the_account_is_halted() {
        for refusal in [
            Refusal::NoMode,
            Refusal::Lots(0),
            Refusal::Price(PriceRefusal::Stale),
            Refusal::NotRunning,
        ] {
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
