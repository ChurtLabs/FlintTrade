//! The one way an order is placed on this desk.
//!
//! Every order, from a button or a hotkey, from any widget, goes through
//! [`demo_order_gate`]. It refuses anything that is not a Demo order and
//! anything outside the desk's limits, and fills what it accepts in memory
//! against the made-up market. Nothing here reaches a broker, a network or
//! FlintTrade's order path: there is none in the desk. A later phase can
//! put FlintTrade's own order gate behind this one function.
//!
//! The [`Account`] it fills into can only be changed here: its books and
//! its journal of orders are private to this module. The journal holds
//! every order that reached the gate, filled or refused, for the orders and
//! positions widgets.
//!
//! The account can also be halted, by the safety widget's kill switch or by
//! the MTM breaker when the day's loss reaches its limit ([`Halt`]). While
//! it is, the gate refuses every new trade; closing a position and Exit all
//! still go through, so a halted desk can always get flat.
//!
//! When the desk is in Practice ([`crate::practice`]), [`submit`] takes the
//! Practice branch, [`practice_order_gate`], instead of the Demo fill. That
//! branch checks, in order: that the engine reports the session as Practice
//! with Live locked, read in the last 30 seconds (anything else, a failed
//! read or a signed-out desk included, is [`Refusal::Practice`]); that the
//! account is not halted, for a new trade; and the lots. Then it refuses
//! with [`Refusal::PracticeNotSent`]: the engine has no order route that
//! serves Practice alone, so the desk sends no Practice order at all. It
//! has no way to send one. Every refusal is journalled like a Demo one.

use std::collections::BTreeMap;

use flinttrade_core::{
    Decimal,
    codes::{Mode, Side},
    ist::IstDateTime,
};
use flinttrade_store::notices::Category;
use flinttrade_view::{
    en_in,
    model::OrderConfirmation,
    practice::{self as practice_view, Blocked},
    theme::DayResult,
    words::{self, desk, practice as practice_words},
};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::{
    app::Desk,
    demo::{Book, MODE, ticket},
    feed::LOT,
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
    /// The market order that closes the position in `instrument`.
    Close {
        /// Whose position to close.
        instrument: Instrument,
    },
    /// Market orders that close every open position.
    CloseAll,
}

/// Where an order came from, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A button.
    Button,
    /// A scalper hotkey.
    Hotkey,
}

/// An order on its way to the gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DemoOrder {
    /// The mode it is placed in. The gate fills Demo only.
    pub mode: Mode,
    /// What it asks for.
    pub intent: Intent,
    /// Where it came from.
    pub source: Source,
}

impl DemoOrder {
    /// An order in this desk's mode.
    #[must_use]
    pub const fn new(intent: Intent, source: Source) -> Self {
        Self {
            mode: MODE,
            intent,
            source,
        }
    }
}

/// When an order reached the gate: the wall clock, in IST, and the made-up
/// market's second whose price it was filled at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// When it was placed.
    pub placed: IstDateTime,
    /// The made-up market's second (see `Feed::seconds`) it met.
    pub market_second: u64,
}

/// What the gate did with an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Filled in memory.
    Filled,
    /// Refused; nothing was filled.
    Refused(Refusal),
}

/// One line of the journal: an order that reached the gate. A refused
/// Exit all names no instrument; a fill always names its instrument, side,
/// lots and price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// When.
    pub stamp: Stamp,
    /// The mode it was placed in.
    pub mode: Mode,
    /// Where it came from.
    pub source: Source,
    /// What it was for, when it was for one instrument.
    pub instrument: Option<Instrument>,
    /// Buy or sell, when known.
    pub side: Option<Side>,
    /// How many lots, when known.
    pub lots: Option<u32>,
    /// The fill price.
    pub price: Option<Decimal>,
    /// Filled or refused.
    pub outcome: Outcome,
}

/// The most journal lines kept; older ones are dropped first.
pub const MAX_JOURNAL: usize = 5_000;

/// Why the gate refused an order. Nothing was filled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The order was not a Demo order.
    NotDemo(Mode),
    /// The lots were outside [`MIN_LOTS`]..=[`MAX_LOTS`].
    Lots(u32),
    /// There was no open position to close.
    NothingOpen,
    /// The made-up market had no usable price.
    NoPrice,
    /// The account is halted, so new trades are refused.
    Halted(Halt),
    /// A Practice order, refused because the engine did not confirm that
    /// the session is Practice: signed out, not read, stale, unknown, or
    /// another mode. Nothing was sent.
    Practice(Blocked),
    /// A Practice order that passed every check, refused because the desk
    /// sends no Practice order. Nothing was sent.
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
            Self::NotDemo(_) => desk::REFUSED_NOT_DEMO,
            Self::Lots(_) => desk::REFUSED_LOTS,
            Self::NothingOpen => desk::REFUSED_NOTHING_OPEN,
            Self::NoPrice => desk::REFUSED_NO_PRICE,
            Self::Halted(Halt::KillSwitch) => desk::REFUSED_KILL_SWITCH,
            Self::Halted(Halt::Breaker) => desk::REFUSED_BREAKER,
            Self::Practice(why) => why.words(),
            Self::PracticeNotSent => practice_words::REFUSED_NOT_SENT,
        }
    }
}

/// One order the gate filled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filled {
    /// What was filled.
    pub instrument: Instrument,
    /// The order, as its confirmation reads.
    pub confirmation: OrderConfirmation,
    /// The fill price.
    pub price: Decimal,
}

impl Filled {
    /// The fill in one line: `BUY 2 lots NIFTY 24,000 CE (made-up) at ₹112.35`.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "{} {} {}",
            self.confirmation.headline,
            desk::AT,
            en_in::rupees(self.price, 2)
        )
    }
}

/// The Demo account: a book per instrument, the last order and the journal
/// of orders, shared by every widget. Only [`demo_order_gate`] changes it.
#[derive(Default)]
pub struct Account {
    books: BTreeMap<Instrument, Book>,
    last_order: Option<OrderConfirmation>,
    journal: Vec<Entry>,
    halt: Option<Halt>,
}

impl Account {
    /// The book for `instrument`, if it was ever traded.
    #[must_use]
    pub fn book(&self, instrument: Instrument) -> Option<&Book> {
        self.books.get(&instrument)
    }

    /// The last order, as its confirmation reads.
    #[must_use]
    pub fn last_order(&self) -> Option<&OrderConfirmation> {
        self.last_order.as_ref()
    }

    /// Every book, by instrument: open and closed positions.
    pub fn books(&self) -> impl Iterator<Item = (Instrument, &Book)> {
        self.books.iter().map(|(i, b)| (*i, b))
    }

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

    /// The instruments with an open position.
    #[must_use]
    pub fn open_instruments(&self) -> Vec<Instrument> {
        self.books
            .iter()
            .filter(|(_, b)| b.net != 0)
            .map(|(i, _)| *i)
            .collect()
    }

    /// Whether any Demo position is open, which quitting would lose.
    #[must_use]
    pub fn position_open(&self) -> bool {
        self.books.values().any(|b| b.net != 0)
    }

    /// Booked and open profit and loss over every book, each at its price.
    #[must_use]
    pub fn pnl(&self, price: impl Fn(Instrument) -> Decimal) -> Decimal {
        self.books.iter().map(|(i, b)| b.pnl(price(*i))).sum()
    }

    /// Whether the day is up, down or flat, to the paisa.
    #[must_use]
    pub fn day_result(&self, price: impl Fn(Instrument) -> Decimal) -> DayResult {
        let traded = self.books.values().any(|b| !b.fills.is_empty());
        let pnl = self.pnl(price).round_dp(2);
        if !traded || pnl.is_zero() {
            DayResult::None
        } else if pnl.is_sign_positive() {
            DayResult::Profit
        } else {
            DayResult::Loss
        }
    }

    fn fill(
        &mut self,
        order: &DemoOrder,
        stamp: Stamp,
        (instrument, side, lots): (Instrument, Side, u32),
        price: Decimal,
    ) -> Filled {
        let ticket = ticket(instrument, side, lots);
        let units = i64::from(ticket.lots) * i64::from(ticket.lot_size);
        self.books
            .entry(instrument)
            .or_default()
            .fill(side, units, price);
        let confirmation = OrderConfirmation::new(&ticket);
        self.last_order = Some(confirmation.clone());
        self.note(Entry {
            stamp,
            mode: order.mode,
            source: order.source,
            instrument: Some(instrument),
            side: Some(side),
            lots: Some(ticket.lots),
            price: Some(price),
            outcome: Outcome::Filled,
        });
        Filled {
            instrument,
            confirmation,
            price,
        }
    }

    /// The order that closes `instrument`'s position, if one is open.
    fn closing(&self, instrument: Instrument) -> Option<(Side, u32)> {
        let (side, units) = self.books.get(&instrument)?.closing()?;
        // Every fill is whole lots, so the open units are too.
        let lots = u32::try_from(units / i64::from(LOT)).unwrap_or(u32::MAX);
        Some((side, lots))
    }
}

/// A usable fill price: positive, on the paisa.
fn usable(price: Option<Decimal>) -> Option<Decimal> {
    price
        .map(|p| p.round_dp(2))
        .filter(|p| p.is_sign_positive() && !p.is_zero())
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

/// The desk's single order function. Refuses anything but a Demo order
/// within the limits; fills the rest in `account` at `price`, the made-up
/// market's price for each instrument. Every order is written to the
/// account's journal at `stamp`; a refused order changes nothing else.
///
/// # Errors
///
/// The [`Refusal`] that says why nothing was filled.
pub fn demo_order_gate(
    order: &DemoOrder,
    stamp: Stamp,
    price: impl Fn(Instrument) -> Option<Decimal>,
    account: &mut Account,
) -> Result<Vec<Filled>, Refusal> {
    let result = gate(order, stamp, price, account);
    if let Err(refusal) = result {
        let (instrument, side, lots) = match order.intent {
            Intent::Trade {
                instrument,
                side,
                lots,
            } => (Some(instrument), Some(side), Some(lots)),
            Intent::Close { instrument } => {
                let closing = account.closing(instrument);
                (
                    Some(instrument),
                    closing.map(|(s, _)| s),
                    closing.map(|(_, l)| l),
                )
            }
            Intent::CloseAll => (None, None, None),
        };
        account.note(Entry {
            stamp,
            mode: order.mode,
            source: order.source,
            instrument,
            side,
            lots,
            price: None,
            outcome: Outcome::Refused(refusal),
        });
    }
    result
}

fn gate(
    order: &DemoOrder,
    stamp: Stamp,
    price: impl Fn(Instrument) -> Option<Decimal>,
    account: &mut Account,
) -> Result<Vec<Filled>, Refusal> {
    if order.mode != Mode::Demo {
        return Err(Refusal::NotDemo(order.mode));
    }
    match order.intent {
        Intent::Trade {
            instrument,
            side,
            lots,
        } => {
            if let Some(halt) = account.halt {
                return Err(Refusal::Halted(halt));
            }
            if !(MIN_LOTS..=MAX_LOTS).contains(&lots) {
                return Err(Refusal::Lots(lots));
            }
            let at = usable(price(instrument)).ok_or(Refusal::NoPrice)?;
            Ok(vec![account.fill(
                order,
                stamp,
                (instrument, side, lots),
                at,
            )])
        }
        Intent::Close { instrument } => {
            let (side, lots) = account.closing(instrument).ok_or(Refusal::NothingOpen)?;
            let at = usable(price(instrument)).ok_or(Refusal::NoPrice)?;
            Ok(vec![account.fill(
                order,
                stamp,
                (instrument, side, lots),
                at,
            )])
        }
        Intent::CloseAll => {
            let open: Vec<(Instrument, Side, u32)> = account
                .books
                .keys()
                .filter_map(|&i| account.closing(i).map(|(s, l)| (i, s, l)))
                .collect();
            if open.is_empty() {
                return Err(Refusal::NothingOpen);
            }
            // Every price first, so a missing one closes nothing.
            let priced = open
                .into_iter()
                .map(|(i, s, l)| usable(price(i)).map(|p| (i, s, l, p)))
                .collect::<Option<Vec<_>>>()
                .ok_or(Refusal::NoPrice)?;
            Ok(priced
                .into_iter()
                .map(|(i, s, l, p)| account.fill(order, stamp, (i, s, l), p))
                .collect())
        }
    }
}

/// The order gate's Practice branch. `check` is whether the engine reports
/// the session as Practice right now ([`practice_view::check`]). Checks
/// the mode, then the halt (new trades only) and the lots, and refuses:
/// the desk sends no Practice order. The order is journalled as refused,
/// in Practice, and the Demo books are not touched.
///
/// # Errors
///
/// Always the [`Refusal`] that says why nothing was sent.
pub fn practice_order_gate(
    order: &DemoOrder,
    stamp: Stamp,
    check: Result<(), Blocked>,
    account: &mut Account,
) -> Result<Vec<Filled>, Refusal> {
    let refusal = practice_refusal(order, check, account.halt);
    let (instrument, side, lots) = match order.intent {
        Intent::Trade {
            instrument,
            side,
            lots,
        } => (Some(instrument), Some(side), Some(lots)),
        Intent::Close { instrument } => (Some(instrument), None, None),
        Intent::CloseAll => (None, None, None),
    };
    account.note(Entry {
        stamp,
        mode: Mode::Practice,
        source: order.source,
        instrument,
        side,
        lots,
        price: None,
        outcome: Outcome::Refused(refusal),
    });
    Err(refusal)
}

fn practice_refusal(order: &DemoOrder, check: Result<(), Blocked>, halt: Option<Halt>) -> Refusal {
    if let Err(why) = check {
        return Refusal::Practice(why);
    }
    if let Intent::Trade { lots, .. } = order.intent {
        if let Some(halt) = halt {
            return Refusal::Halted(halt);
        }
        if !(MIN_LOTS..=MAX_LOTS).contains(&lots) {
            return Refusal::Lots(lots);
        }
    }
    Refusal::PracticeNotSent
}

/// `notice` made to stay on screen until it is closed, as every safety
/// notice is: the toasts' own switch for not fading.
#[must_use]
pub fn sticky(notice: Notification) -> Notification {
    notice.autohide(false)
}

/// The day's loss at which the Demo MTM breaker trips: ₹25,000.
pub const MTM_LIMIT: Decimal = Decimal::from_parts(25_000, 0, 0, false, 0);

/// The Demo account's marked-to-market P&L at the made-up market's prices.
#[must_use]
pub fn mtm(account: &Account, market: &crate::market::Market) -> Decimal {
    let feed = &market.feed;
    account.pnl(|i| flinttrade_ui::chart::decimal(feed.price(i)))
}

/// The MTM the breaker watches now: the Demo account's at the made-up
/// market's prices in Demo; in Practice, the Practice account's realised
/// and open P&L as the engine last reported it, or `None` before it has
/// been read.
#[must_use]
pub fn current_mtm(desk: &Desk, cx: &App) -> Option<Decimal> {
    watched_mtm(
        desk.account.read(cx),
        desk.market.read(cx),
        desk.practice.read(cx),
    )
}

/// [`current_mtm`], from the parts it reads.
#[must_use]
pub fn watched_mtm(
    account: &Account,
    market: &crate::market::Market,
    practice: &PracticeDesk,
) -> Option<Decimal> {
    if !practice.in_practice() {
        return Some(mtm(account, market));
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

/// Turns the Demo account's kill switch on or off, and says so in `window`
/// with a notice that stays, the safety alert and a log line.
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

/// What a refusal says: a safety notice, which stays until acknowledged,
/// when the account is halted; an orders notice otherwise.
#[must_use]
pub fn refusal_event(refusal: &Refusal) -> Event {
    refusal_event_in(Mode::Demo, refusal)
}

/// What a refusal of an order placed in `mode` says. A halted account and a
/// Practice session the engine did not confirm are safety notices, which
/// stay until acknowledged; anything else is an orders notice.
#[must_use]
pub fn refusal_event_in(mode: Mode, refusal: &Refusal) -> Event {
    let heading = if mode == Mode::Practice {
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

/// Places `order` through [`demo_order_gate`] at the made-up market's
/// prices, then says what happened: a toast in `window`, a sound, a line in
/// the notice history and a log line. Returns whether anything was filled.
pub fn submit(order: DemoOrder, window: &mut Window, cx: &mut App) -> bool {
    let desk = Desk::global(cx);
    let (market, account, practice) = {
        let d = desk.read(cx);
        (d.market.clone(), d.account.clone(), d.practice.clone())
    };
    let stamp = Stamp {
        placed: crate::top_bar::now(),
        market_second: market.read(cx).feed.seconds.saturating_sub(1),
    };
    if practice.read(cx).in_practice() {
        return submit_practice(order, stamp, &practice, window, cx);
    }
    // The made-up market's price for everything the order touches.
    let touched = match order.intent {
        Intent::Trade { instrument, .. } | Intent::Close { instrument } => vec![instrument],
        Intent::CloseAll => account.read(cx).open_instruments(),
    };
    let prices: BTreeMap<Instrument, Decimal> = {
        let feed = &market.read(cx).feed;
        touched
            .into_iter()
            .map(|i| (i, flinttrade_ui::chart::decimal(feed.price(i))))
            .collect()
    };
    // A loss past the limit trips the breaker before the order is looked at.
    watch_breaker(Some(window), cx);
    let result = account.update(cx, |a, cx| {
        let r = demo_order_gate(&order, stamp, |i| prices.get(&i).copied(), a);
        // The journal changed either way.
        cx.notify();
        r
    });
    let source = match order.source {
        Source::Button => "button",
        Source::Hotkey => "hotkey",
    };
    match result {
        Ok(filled) => {
            for f in &filled {
                logbook::note(&format!(
                    "order: {} ({source}): {}",
                    words::mode(order.mode),
                    f.line()
                ));
            }
            let message = match (order.intent, filled.as_slice()) {
                (Intent::Trade { .. } | Intent::Close { .. }, [one]) => one.line(),
                _ => desk::EXITED_ALL.to_owned(),
            };
            notices::announce(
                &Event::new(Category::Orders, Tone::Success, desk::ORDER_FILLED, message)
                    .link(WidgetKind::Orders),
                Some(window),
                cx,
            );
            true
        }
        Err(refusal) => {
            logbook::note(&format!("order: refused ({source}): {refusal:?}"));
            notices::announce(&refusal_event(&refusal), Some(window), cx);
            false
        }
    }
}

/// [`submit`]'s Practice branch: checks the engine's word on the session
/// at the moment of the order, after the breaker has been looked at, then
/// refuses through [`practice_order_gate`]. Sends nothing.
fn submit_practice(
    order: DemoOrder,
    stamp: Stamp,
    practice: &Entity<PracticeDesk>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let order = DemoOrder {
        mode: Mode::Practice,
        ..order
    };
    let account = Desk::global(cx).read(cx).account.clone();
    watch_breaker(Some(window), cx);
    let check = practice.read(cx).check(crate::engine::now_ist(), cx);
    let result = account.update(cx, |a, cx| {
        let r = practice_order_gate(&order, stamp, check, a);
        cx.notify();
        r
    });
    let source = match order.source {
        Source::Button => "button",
        Source::Hotkey => "hotkey",
    };
    match result {
        Ok(_) => true,
        Err(refusal) => {
            logbook::note(&format!(
                "order: Practice refused ({source}): {refusal:?}; nothing sent"
            ));
            notices::announce(
                &refusal_event_in(Mode::Practice, &refusal),
                Some(window),
                cx,
            );
            false
        }
    }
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

    fn prices(i: Instrument) -> Option<Decimal> {
        Some(match i {
            Instrument::Future => d("24000.05"),
            Instrument::Call { .. } => d("112.35"),
            Instrument::Put { .. } => d("98.10"),
            Instrument::Stock { .. } => d("1240.00"),
        })
    }

    fn stamp() -> Stamp {
        let date = time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date");
        let at = time::Time::from_hms(10, 20, 30).expect("time");
        Stamp {
            placed: IstDateTime::new(date, at),
            market_second: 1_234,
        }
    }

    /// Places `order` through the gate at [`stamp`].
    fn place(
        order: &DemoOrder,
        price: impl Fn(Instrument) -> Option<Decimal>,
        account: &mut Account,
    ) -> Result<Vec<Filled>, Refusal> {
        demo_order_gate(order, stamp(), price, account)
    }

    fn trade(instrument: Instrument, side: Side, lots: u32) -> DemoOrder {
        DemoOrder::new(
            Intent::Trade {
                instrument,
                side,
                lots,
            },
            Source::Button,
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
        // The gate refuses lots a field would have clamped.
        let mut account = Account::default();
        for lots in [0, 501, u32::MAX] {
            let refused = place(&trade(CALL, Side::Buy, lots), prices, &mut account);
            assert_eq!(refused, Err(Refusal::Lots(lots)));
        }
        assert!(place(&trade(CALL, Side::Buy, 500), prices, &mut account).is_ok());
        assert_eq!(account.book(CALL).expect("book").net, 500 * i64::from(LOT));
    }

    /// The engine's word on the session, read `age` seconds before
    /// [`stamp`].
    fn reading(
        claim: Option<Mode>,
        unlocked: Option<bool>,
        age: i64,
    ) -> practice_view::ModeReading {
        let read_at =
            IstDateTime::from_unix_millis(stamp().placed.unix_millis() - age * 1000).expect("time");
        practice_view::ModeReading {
            claim,
            live_unlocked: unlocked,
            engine_kill_switch: Some(false),
            read_at,
        }
    }

    /// What [`submit`] would hand the Practice branch at [`stamp`].
    fn practice_check(
        signed_in: bool,
        reading: Option<practice_view::ModeReading>,
    ) -> Result<(), Blocked> {
        practice_view::check(signed_in, reading.as_ref(), stamp().placed)
    }

    fn every_order() -> Vec<DemoOrder> {
        vec![
            trade(CALL, Side::Buy, 1),
            trade(PUT, Side::Sell, 3),
            DemoOrder::new(Intent::Close { instrument: CALL }, Source::Button),
            DemoOrder::new(Intent::CloseAll, Source::Hotkey),
        ]
    }

    #[::core::prelude::v1::test]
    fn practice_orders_are_refused_unless_the_engine_confirms_practice() {
        let fresh_practice = Some(reading(Some(Mode::Practice), Some(false), 2));
        let cases = [
            // Signed out, even with a reading left over.
            (practice_check(false, fresh_practice), Blocked::SignedOut),
            // Signed in, nothing read yet.
            (practice_check(true, None), Blocked::NotRead),
            // Read too long ago.
            (
                practice_check(true, Some(reading(Some(Mode::Practice), Some(false), 31))),
                Blocked::Stale,
            ),
            // A reading from the future beyond a little clock slack.
            (
                practice_check(true, Some(reading(Some(Mode::Practice), Some(false), -60))),
                Blocked::Stale,
            ),
            // The engine could not say the mode, or whether Live is locked.
            (
                practice_check(true, Some(reading(None, Some(false), 2))),
                Blocked::Unknown,
            ),
            (
                practice_check(true, Some(reading(Some(Mode::Practice), None, 2))),
                Blocked::Unknown,
            ),
            // Live, locked or not, and example data.
            (
                practice_check(true, Some(reading(Some(Mode::Live), Some(true), 2))),
                Blocked::NotPractice(Mode::Live),
            ),
            (
                practice_check(true, Some(reading(Some(Mode::Live), Some(false), 2))),
                Blocked::NotPractice(Mode::Live),
            ),
            // A Practice claim with Live unlocked does not add up.
            (
                practice_check(true, Some(reading(Some(Mode::Practice), Some(true), 2))),
                Blocked::Unknown,
            ),
            (
                practice_check(true, Some(reading(Some(Mode::Demo), Some(false), 2))),
                Blocked::NotPractice(Mode::Demo),
            ),
        ];
        for (check, why) in cases {
            assert_eq!(check, Err(why));
            for order in every_order() {
                let mut account = Account::default();
                assert_eq!(
                    practice_order_gate(&order, stamp(), check, &mut account),
                    Err(Refusal::Practice(why))
                );
                // Nothing filled, and the refusal is journalled in Practice.
                assert!(account.books().next().is_none());
                assert!(account.last_order().is_none());
                let entry = account.journal().last().expect("journalled");
                assert_eq!(entry.mode, Mode::Practice);
                assert_eq!(entry.outcome, Outcome::Refused(Refusal::Practice(why)));
                assert_eq!(entry.price, None);
                // A refusal the engine did not confirm stays on screen.
                let event = refusal_event_in(Mode::Practice, &Refusal::Practice(why));
                assert_eq!(event.category, Category::Safety);
                assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
                assert!(!event.body.is_empty());
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_confirmed_practice_order_is_still_not_sent() {
        let check = practice_check(true, Some(reading(Some(Mode::Practice), Some(false), 2)));
        assert_eq!(check, Ok(()));
        for order in every_order() {
            let mut account = Account::default();
            assert_eq!(
                practice_order_gate(&order, stamp(), check, &mut account),
                Err(Refusal::PracticeNotSent)
            );
            assert!(account.books().next().is_none());
            assert_eq!(account.journal().len(), 1);
            assert_eq!(account.journal()[0].mode, Mode::Practice);
        }
        assert!(
            Refusal::PracticeNotSent
                .words()
                .contains("Nothing was sent")
        );
        let event = refusal_event_in(Mode::Practice, &Refusal::PracticeNotSent);
        assert_eq!(event.category, Category::Orders);
        assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
    }

    #[::core::prelude::v1::test]
    fn a_halted_desk_refuses_practice_trades_and_lets_exits_reach_the_last_check() {
        let check = practice_check(true, Some(reading(Some(Mode::Practice), Some(false), 2)));
        for halt in [Halt::KillSwitch, Halt::Breaker] {
            let mut account = Account {
                halt: Some(halt),
                ..Account::default()
            };
            for order in [trade(CALL, Side::Buy, 1), trade(PUT, Side::Sell, 0)] {
                assert_eq!(
                    practice_order_gate(&order, stamp(), check, &mut account),
                    Err(Refusal::Halted(halt))
                );
            }
            // Exits are not stopped by the halt; they are still not sent.
            for order in [
                DemoOrder::new(Intent::Close { instrument: PUT }, Source::Button),
                DemoOrder::new(Intent::CloseAll, Source::Button),
            ] {
                assert_eq!(
                    practice_order_gate(&order, stamp(), check, &mut account),
                    Err(Refusal::PracticeNotSent)
                );
            }
            // The mode check comes before the halt.
            assert_eq!(
                practice_order_gate(
                    &trade(CALL, Side::Buy, 1),
                    stamp(),
                    practice_check(false, None),
                    &mut account
                ),
                Err(Refusal::Practice(Blocked::SignedOut))
            );
            assert_eq!(account.halt(), Some(halt));
        }
    }

    #[::core::prelude::v1::test]
    fn practice_lots_are_checked_before_the_refusal() {
        let check = practice_check(true, Some(reading(Some(Mode::Practice), Some(false), 2)));
        let mut account = Account::default();
        for lots in [0, MAX_LOTS + 1] {
            assert_eq!(
                practice_order_gate(&trade(CALL, Side::Buy, lots), stamp(), check, &mut account),
                Err(Refusal::Lots(lots))
            );
        }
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
        // The gate reaches no client at all.
        let gate = include_str!("order_gate.rs");
        assert!(!gate.contains(concat!("engine::", "client")));
        assert!(!gate.contains(concat!("reader", "()")));
    }

    #[::core::prelude::v1::test]
    fn the_gate_fills_demo_only() {
        let mut account = Account::default();
        for mode in [Mode::Practice, Mode::Live] {
            let order = DemoOrder {
                mode,
                ..trade(CALL, Side::Buy, 1)
            };
            assert_eq!(
                place(&order, prices, &mut account),
                Err(Refusal::NotDemo(mode))
            );
            let close_all = DemoOrder {
                mode,
                intent: Intent::CloseAll,
                source: Source::Hotkey,
            };
            assert_eq!(
                place(&close_all, prices, &mut account),
                Err(Refusal::NotDemo(mode))
            );
        }
        assert!(!account.position_open());
        assert!(account.last_order().is_none());
        assert_eq!(
            DemoOrder::new(Intent::CloseAll, Source::Button).mode,
            Mode::Demo
        );
        assert!(Refusal::NotDemo(Mode::Live).words().contains("stay locked"));
    }

    #[::core::prelude::v1::test]
    fn orders_are_demo_market_orders_on_each_instrument() {
        let mut account = Account::default();
        let filled = place(&trade(CALL, Side::Buy, 2), prices, &mut account).expect("filled");
        assert_eq!(filled.len(), 1);
        assert_eq!(
            filled[0].line(),
            "BUY 2 lots NIFTY 24,000 CE (made-up) at ₹112.35"
        );
        let confirmation = account.last_order().expect("order");
        assert_eq!(confirmation.quantity, "150 qty (2 × 75)");
        assert_eq!(confirmation.price, "MARKET");
        assert!(confirmation.mode_notice.starts_with("Demo:"));
        place(&trade(PUT, Side::Sell, 1), prices, &mut account).expect("filled");
        place(
            &trade(Instrument::Future, Side::Buy, 1),
            prices,
            &mut account,
        )
        .expect("filled");
        assert_eq!(account.book(CALL).expect("call").net, 150);
        assert_eq!(account.book(PUT).expect("put").net, -75);
        assert!(account.position_open());

        // Closing one position closes that one only.
        let closed = place(
            &DemoOrder::new(Intent::Close { instrument: PUT }, Source::Hotkey),
            |_| Some(d("90.10")),
            &mut account,
        )
        .expect("closed");
        assert_eq!(
            closed[0].confirmation.headline,
            "BUY 1 lot NIFTY 24,000 PE (made-up)"
        );
        assert_eq!(account.book(PUT).expect("put").net, 0);
        assert_eq!(account.book(PUT).expect("put").realised, d("600"));
        assert_eq!(
            place(
                &DemoOrder::new(Intent::Close { instrument: PUT }, Source::Button),
                prices,
                &mut account
            ),
            Err(Refusal::NothingOpen)
        );

        // Exit all closes the rest at once.
        let all = place(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            prices,
            &mut account,
        )
        .expect("closed");
        assert_eq!(all.len(), 2);
        assert!(!account.position_open());
        assert_eq!(
            place(
                &DemoOrder::new(Intent::CloseAll, Source::Button),
                prices,
                &mut account
            ),
            Err(Refusal::NothingOpen)
        );
        // P&L adds up over the books: the put's ₹600, the rest flat.
        let pnl = account.pnl(|i| prices(i).expect("price"));
        assert_eq!(pnl, d("600"));
        assert_eq!(
            account.day_result(|i| prices(i).expect("price")),
            DayResult::Profit
        );
    }

    #[::core::prelude::v1::test]
    fn a_missing_price_fills_nothing() {
        let mut account = Account::default();
        assert_eq!(
            place(&trade(CALL, Side::Buy, 1), |_| None, &mut account),
            Err(Refusal::NoPrice)
        );
        assert_eq!(
            place(&trade(CALL, Side::Buy, 1), |_| Some(d("0")), &mut account),
            Err(Refusal::NoPrice)
        );
        assert!(account.book(CALL).is_none());
        place(&trade(CALL, Side::Buy, 1), prices, &mut account).expect("filled");
        place(&trade(PUT, Side::Buy, 1), prices, &mut account).expect("filled");
        // One price missing: Exit all closes nothing at all.
        let refused = place(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            |i| (i != PUT).then(|| d("100")),
            &mut account,
        );
        assert_eq!(refused, Err(Refusal::NoPrice));
        assert_eq!(account.book(CALL).expect("call").net, 75);
        assert_eq!(account.book(PUT).expect("put").net, 75);
        assert_eq!(account.day_result(|_| d("112.35")), DayResult::Profit);
        let empty = Account::default();
        assert_eq!(empty.day_result(|_| d("1")), DayResult::None);
    }

    #[::core::prelude::v1::test]
    fn the_journal_keeps_every_order_filled_or_refused() {
        let mut account = Account::default();
        place(&trade(CALL, Side::Buy, 2), prices, &mut account).expect("filled");
        let _ = place(&trade(PUT, Side::Sell, 0), prices, &mut account);
        let _ = place(
            &DemoOrder::new(Intent::Close { instrument: PUT }, Source::Hotkey),
            prices,
            &mut account,
        );
        let live = DemoOrder {
            mode: Mode::Live,
            ..trade(CALL, Side::Sell, 1)
        };
        let _ = place(&live, prices, &mut account);
        place(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            prices,
            &mut account,
        )
        .expect("closed");
        let _ = place(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            prices,
            &mut account,
        );
        let journal = account.journal();
        assert_eq!(journal.len(), 6);
        assert!(journal.iter().all(|e| e.stamp == stamp()));
        // The fill: everything named.
        assert_eq!(journal[0].outcome, Outcome::Filled);
        assert_eq!(journal[0].instrument, Some(CALL));
        assert_eq!(journal[0].side, Some(Side::Buy));
        assert_eq!(journal[0].lots, Some(2));
        assert_eq!(journal[0].price, Some(d("112.35")));
        // Refusals keep what was asked and why, with no price.
        assert_eq!(journal[1].outcome, Outcome::Refused(Refusal::Lots(0)));
        assert_eq!(journal[1].lots, Some(0));
        assert_eq!(journal[1].price, None);
        assert_eq!(journal[2].outcome, Outcome::Refused(Refusal::NothingOpen));
        assert_eq!((journal[2].instrument, journal[2].side), (Some(PUT), None));
        assert_eq!(journal[2].source, Source::Hotkey);
        assert_eq!(
            journal[3].outcome,
            Outcome::Refused(Refusal::NotDemo(Mode::Live))
        );
        assert_eq!(journal[3].mode, Mode::Live);
        // Exit all: one fill per position, then a refusal for nothing.
        assert_eq!(journal[4].side, Some(Side::Sell));
        assert_eq!(journal[5].instrument, None);
        assert_eq!(journal[5].outcome, Outcome::Refused(Refusal::NothingOpen));
        // The refused Live order filled nothing.
        assert_eq!(account.book(CALL).expect("call").fills.len(), 2);
        assert_eq!(account.books().count(), 1);
    }

    #[::core::prelude::v1::test]
    fn the_kill_switch_refuses_new_trades_but_not_exits() {
        let mut account = Account::default();
        place(&trade(CALL, Side::Buy, 2), prices, &mut account).expect("filled");
        place(&trade(PUT, Side::Buy, 1), prices, &mut account).expect("filled");
        assert_eq!(account.halt(), None);
        assert!(set_kill_switch(&mut account, true));
        assert!(!set_kill_switch(&mut account, true));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        // Every new trade is refused, either side, any lots, and changes
        // nothing but the journal.
        for (side, lots) in [(Side::Buy, 1), (Side::Sell, 2), (Side::Sell, 0)] {
            assert_eq!(
                place(&trade(CALL, side, lots), prices, &mut account),
                Err(Refusal::Halted(Halt::KillSwitch))
            );
        }
        assert_eq!(account.book(CALL).expect("call").net, 150);
        let refused = account.journal().last().expect("journal");
        assert_eq!(
            refused.outcome,
            Outcome::Refused(Refusal::Halted(Halt::KillSwitch))
        );
        assert!(
            Refusal::Halted(Halt::KillSwitch)
                .words()
                .contains("kill switch")
        );
        // Exits still go through: one position, then the rest.
        place(
            &DemoOrder::new(Intent::Close { instrument: PUT }, Source::Button),
            prices,
            &mut account,
        )
        .expect("closed");
        place(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            prices,
            &mut account,
        )
        .expect("closed");
        assert!(!account.position_open());
        // Off again: trades are taken.
        assert!(set_kill_switch(&mut account, false));
        assert_eq!(account.halt(), None);
        assert!(place(&trade(CALL, Side::Buy, 1), prices, &mut account).is_ok());
        // Still Demo only: a Live order says so first, halted or not.
        set_kill_switch(&mut account, true);
        let live = DemoOrder {
            mode: Mode::Live,
            ..trade(CALL, Side::Buy, 1)
        };
        assert_eq!(
            place(&live, prices, &mut account),
            Err(Refusal::NotDemo(Mode::Live))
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
        assert_eq!(
            place(&trade(CALL, Side::Buy, 1), prices, &mut account),
            Err(Refusal::Halted(Halt::Breaker))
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
            let _ = place(&trade(CALL, Side::Buy, 0), prices, &mut account);
        }
        assert_eq!(account.journal().len(), MAX_JOURNAL);
    }

    #[::core::prelude::v1::test]
    fn refusals_are_orders_notices_unless_the_account_is_halted() {
        for refusal in [
            Refusal::NotDemo(Mode::Live),
            Refusal::Lots(0),
            Refusal::NothingOpen,
            Refusal::NoPrice,
        ] {
            let e = refusal_event(&refusal);
            assert_eq!(e.category, Category::Orders);
            assert_eq!(e.tone, Tone::Error);
            assert_eq!(e.title, desk::ORDER_NOT_PLACED);
            assert_eq!(e.body, refusal.words());
            assert_eq!(e.link, Some(WidgetKind::Orders));
            assert!(!e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::OrderFailed);
        }
        for halt in [Halt::KillSwitch, Halt::Breaker] {
            let e = refusal_event(&Refusal::Halted(halt));
            assert_eq!(e.category, Category::Safety);
            assert_eq!(e.link, Some(WidgetKind::Safety));
            // It stays until acknowledged and sounds the safety alert.
            assert!(e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::Safety);
        }
    }
}
