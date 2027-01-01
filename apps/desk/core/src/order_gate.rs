//! The one way an order is made on this desk.
//!
//! Every order, from a button or a hotkey, from any widget, goes through
//! the desk's `submit` and [`order_gate`]. The gate checks, in order: that a mode is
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

use std::cell::Cell;

use flinttrade_core::{
    Decimal,
    codes::{Mode, Product, Side},
    ist::IstDateTime,
    orders::lots::LotLimits,
};
use flinttrade_view::{
    practice::Blocked,
    words::{
        chart_orders as chart_words, crypto as crypto_words, desk, live_order as live_words,
        practice as practice_words,
    },
};

use crate::practice_order::Part;
use crate::{
    crypto::CryptoOrder,
    engine::client::{AccountId, LinkError},
    exits::{ExitProblem, Exits},
    instrument::Instrument,
    live::{prices::LivePrices, prices::PriceRefusal},
    practice_order::{self, Answer, Ticket},
};

/// The fewest lots one order may carry.
pub const MIN_LOTS: u32 = 1;
/// The most lots one order of the user's may carry until the engine says
/// what its limit is: what FlintTrade starts with.
pub const START_LOTS: u32 = LotLimits::START.user;

thread_local! {
    // The desk's widgets, its order gate and what it reads from the engine
    // all run on the UI thread.
    static MOST_LOTS: Cell<u32> = const { Cell::new(START_LOTS) };
}

/// What a lots box is held to when the user switched the limit off. The
/// engine still refuses more than the exchange's freeze.
pub const NO_LIMIT_LOTS: u32 = 10_000;

/// The most lots one order of the user's may carry: FlintTrade's one size
/// limit, as the engine last said it, or [`NO_LIMIT_LOTS`].
#[must_use]
pub fn max_lots() -> u32 {
    MOST_LOTS.get()
}

/// Takes the engine's limit, 0 for none, or [`START_LOTS`] when it is not known. The
/// engine checks every order against its own whatever is set here.
pub fn set_max_lots(most: Option<u32>) {
    MOST_LOTS.set(match most {
        None => START_LOTS,
        Some(0) => NO_LIMIT_LOTS,
        Some(most) => most,
    });
}

/// Lots held to [`MIN_LOTS`]..=[`max_lots`].
#[must_use]
pub fn clamp_lots(lots: i64) -> u32 {
    clamp_of(Instrument::NIFTY_FUT, lots)
}

/// Lots read from a field: a whole number, held to the limits. `None` when
/// the text is not a whole number.
#[must_use]
pub fn read_lots(text: &str) -> Option<u32> {
    read_of(Instrument::NIFTY_FUT, text)
}

/// The most shares one order of the user's may carry. FlintTrade sets no
/// rupee limit on a share order; the broker's own checks still apply.
pub const MOST_SHARES: u32 = 50_000;

/// The most one order of `instrument` may carry: [`max_lots`], or
/// [`MOST_SHARES`] for a share, which is ordered one by one.
#[must_use]
pub fn most_of(instrument: Instrument) -> u32 {
    if instrument.as_share().is_some() {
        MOST_SHARES
    } else {
        max_lots()
    }
}

/// `lots` of `instrument` held to [`MIN_LOTS`]..=[`most_of`].
#[must_use]
pub fn clamp_of(instrument: Instrument, lots: i64) -> u32 {
    let clamped = lots.clamp(i64::from(MIN_LOTS), i64::from(most_of(instrument)));
    u32::try_from(clamped).unwrap_or(MIN_LOTS)
}

/// [`read_lots`] for `instrument`: a share's count is held to its own most.
#[must_use]
pub fn read_of(instrument: Instrument, text: &str) -> Option<u32> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Too many digits for an i64 is still "more than the most".
    Some(
        text.parse::<i64>()
            .map_or_else(|_| most_of(instrument), |lots| clamp_of(instrument, lots)),
    )
}

/// The longest note an order carries, in characters: the most the engine
/// asks its decision model about.
pub const MOST_NOTE_CHARS: usize = 4_000;

/// A note as typed: one line, held to [`MOST_NOTE_CHARS`].
#[must_use]
pub fn read_note(text: &str) -> String {
    text.trim_end_matches(['\r', '\n'])
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MOST_NOTE_CHARS)
        .collect()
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
        /// How many lots, or shares, from [`MIN_LOTS`] to [`most_of`] it.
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
    /// One leg of a basket, which Live does not take yet.
    Basket,
    /// A share or its future, placed as one with the other.
    Pair,
    /// A press on a row of the order ladder.
    Ladder,
    /// One part of an order sent in parts.
    Parts,
    /// A row of the chart's menu, in Practice only.
    Chart,
}

/// An order on its way to the gate. The gate, not the widget, decides
/// which mode it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeskOrder {
    /// What it asks for.
    pub intent: Intent,
    /// Where it came from.
    pub source: Source,
    /// Why the user places it, for the engine's decision model; empty when
    /// they wrote none.
    pub note: String,
    /// At the market rather than at the live price: an option then goes as a
    /// limit just past the best price.
    pub at_market: bool,
    /// The product it is ordered in.
    pub product: Product,
    /// The limit the user set. `None`: the live price.
    pub limit: Option<Decimal>,
    /// The price that sets it off, for a stop: it waits until the price
    /// reaches this. In Practice only.
    pub stop: Option<Decimal>,
    /// It only closes a position: the engine cuts it to what is open, so no
    /// halt or size limit of the desk's holds it.
    pub closes: bool,
    /// The stop-loss and target that go with it.
    pub exits: Exits,
    /// The larger order it is a part of. In Live each part stands alone.
    pub part: Option<Part>,
}

impl DeskOrder {
    /// An order for `intent` from `source`, with no note.
    #[must_use]
    pub const fn new(intent: Intent, source: Source) -> Self {
        Self {
            intent,
            source,
            note: String::new(),
            at_market: false,
            product: practice_order::PRODUCT,
            limit: None,
            stop: None,
            closes: false,
            exits: Exits {
                stop: None,
                target: None,
                trail: None,
                stop_gap: None,
            },
            part: None,
        }
    }

    /// The same order as `part` of a larger one.
    #[must_use]
    pub fn as_part(mut self, part: Part) -> Self {
        self.part = Some(part);
        self
    }

    /// The same order as one that only closes what is held in `product`, at
    /// the market.
    #[must_use]
    pub const fn closing(mut self, product: Product) -> Self {
        self.product = product;
        self.at_market = true;
        self.closes = true;
        self
    }

    /// The same order with the stop-loss and target the user typed.
    #[must_use]
    pub const fn with_exits(mut self, exits: Exits) -> Self {
        self.exits = exits;
        self
    }

    /// The same order at the limit the user typed.
    #[must_use]
    pub const fn at_limit(mut self, limit: Option<Decimal>) -> Self {
        self.limit = limit;
        self
    }

    /// The same order as a stop that `trigger` sets off.
    #[must_use]
    pub const fn at_stop(mut self, trigger: Decimal) -> Self {
        self.stop = Some(trigger);
        self
    }

    /// The same order in `product`: delivery is for shares only, and carry
    /// forward for contracts only.
    #[must_use]
    pub const fn for_product(mut self, product: Product) -> Self {
        let Intent::Trade { instrument, .. } = self.intent;
        let share = instrument.as_share().is_some();
        if !matches!(
            (product, share),
            (Product::Cnc, false) | (Product::Nrml, true)
        ) {
            self.product = product;
        }
        self
    }

    /// The same order at the market.
    #[must_use]
    pub const fn at_market(mut self, at_market: bool) -> Self {
        self.at_market = at_market;
        self
    }

    /// The same order with the user's `note`.
    #[must_use]
    pub fn with_note(mut self, note: &str) -> Self {
        read_note(note).trim().clone_into(&mut self.note);
        self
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
    /// How many lots, or shares, it asked for.
    pub lots: u32,
    /// The product it asked for.
    pub product: Product,
    /// The live price it was sent with, when it was sent.
    pub price: Option<Decimal>,
    /// What became of it.
    pub outcome: Outcome,
    /// When the engine's answer came, once it has.
    pub answered: Option<IstDateTime>,
}

/// The most journal lines kept; older ones are dropped first.
pub const MAX_JOURNAL: usize = 5_000;

/// Why the gate refused an order. Nothing was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No mode is in effect, or it is Live while Live is locked.
    NoMode,
    /// A Live order with no signed-in account to go to.
    NoAccount,
    /// A share and its future at once in Live, where a broker could fill one
    /// of them alone.
    PairInLive,
    /// An order from the chart, or a stop of its own, in Live.
    ChartInLive,
    /// A crypto future in Live, which the desk does not send yet.
    CryptoInLive,
    /// A crypto order for no contracts.
    CryptoCount,
    /// A crypto order that waits for no price.
    CryptoPrice,
    /// The lots were outside [`MIN_LOTS`]..=[`max_lots`].
    Lots(u32),
    /// The shares were outside [`MIN_LOTS`]..=[`MOST_SHARES`].
    Shares(u32),
    /// The account is halted, so new trades are refused.
    Halted(Halt),
    /// A Practice order, refused because the engine did not confirm that
    /// the session is Practice with a broker connected: signed out, not
    /// read, stale, unknown, another mode or no broker.
    Practice(Blocked),
    /// A Practice order with no contract the engine named, or no live price
    /// streamed in the last 30 seconds.
    Price(PriceRefusal),
    /// Its stop-loss or target can't go with it.
    Exits(ExitProblem),
    /// A Practice order that passed every check, refused at the send
    /// because the engine was not running.
    NotRunning,
}

/// What became of an order at the gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The gate refused it. Nothing was sent.
    Refused(Refusal),
    /// Sent to the engine; its answer has not come yet.
    Sent,
    /// The broker took a Live order.
    Accepted {
        /// The order's id at the broker.
        order_id: String,
        /// What the engine warned about, or empty.
        warning: String,
    },
    /// The engine placed it in the Practice account and it filled.
    Filled {
        /// The Practice order's id.
        order_id: String,
        /// What the engine warned about, or empty.
        warning: String,
    },
    /// The engine placed it in the Practice account, resting at its limit.
    Resting {
        /// The Practice order's id.
        order_id: String,
        /// What the engine warned about, or empty.
        warning: String,
    },
    /// The engine refused it, in its own words when it gave them. Nothing
    /// was placed.
    EngineRefused(String),
    /// Sent, and the desk cannot tell whether the engine placed it.
    Unknown,
}

/// `text`, then the engine's `warning` when there is one.
#[must_use]
pub fn and_warning(text: &str, warning: &str) -> String {
    if warning.is_empty() {
        text.to_owned()
    } else {
        format!("{text} {warning}")
    }
}

impl Outcome {
    /// What became of an order made in `mode`, in words.
    #[must_use]
    pub fn words(&self, mode: Option<Mode>) -> String {
        let live = mode == Some(Mode::Live);
        match self {
            Self::Sent if live => live_words::STATUS_SENT.to_owned(),
            Self::Unknown if live => live_words::UNKNOWN_DETAIL.to_owned(),
            Self::Accepted { warning, .. } => and_warning(live_words::ACCEPTED_DETAIL, warning),
            Self::Refused(refusal) => refusal.words().to_owned(),
            Self::Sent => practice_words::STATUS_SENT.to_owned(),
            Self::Filled { warning, .. } => and_warning(practice_words::STATUS_FILLED, warning),
            Self::Resting { warning, .. } => and_warning(practice_words::STATUS_RESTING, warning),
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
                warning,
            } => Self::Filled { order_id, warning },
            Answer::Placed {
                order_id,
                resting: true,
                warning,
            } => Self::Resting { order_id, warning },
            Answer::Accepted { order_id, warning } => Self::Accepted { order_id, warning },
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
    /// Send `ticket` to the engine; its answer goes to the journal line
    /// `id`.
    Send {
        /// The journal line.
        id: u64,
        /// The order to send.
        ticket: Box<Ticket>,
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
            Self::NoAccount => live_words::NO_ACCOUNT,
            Self::ChartInLive => chart_words::PRACTICE_ONLY,
            Self::PairInLive => live_words::NO_PAIR,
            Self::CryptoInLive => crypto_words::REFUSED_LIVE,
            Self::CryptoCount => crypto_words::REFUSED_COUNT,
            Self::CryptoPrice => crypto_words::REFUSED_PRICE,
            Self::Lots(_) => desk::REFUSED_LOTS,
            Self::Shares(_) => desk::REFUSED_SHARES,
            Self::Halted(Halt::KillSwitch) => desk::REFUSED_KILL_SWITCH,
            Self::Halted(Halt::Breaker) => desk::REFUSED_BREAKER,
            Self::Practice(why) => why.words(),
            Self::Price(PriceRefusal::NoContract) => practice_words::REFUSED_NO_CONTRACT,
            Self::Price(PriceRefusal::NoPrice) => practice_words::REFUSED_NO_PRICE,
            Self::Price(PriceRefusal::Stale) => practice_words::REFUSED_STALE_PRICE,
            Self::Price(PriceRefusal::NoStep) => practice_words::REFUSED_NO_STEP,
            Self::Exits(why) => why.words(),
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
    /// A press of the kill switch the engine has not taken yet, and whether
    /// it closes everything.
    waiting: Option<bool>,
    /// How often the kill switch was pressed here.
    presses: u64,
    next_id: u64,
    /// A crypto order the engine has not answered yet.
    crypto_sent: bool,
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

    /// What stops a new order in `mode`. In Live the desk can't tell an
    /// order that only closes a position, and the engine can: once it has
    /// taken a press of the switch both share, it decides, and a way out is
    /// never held up here.
    #[must_use]
    pub fn holds(&self, mode: Option<Mode>) -> Option<Halt> {
        self.halt
            .filter(|_| mode != Some(Mode::Live) || self.waiting.is_some())
    }

    /// A press of the kill switch the engine has not taken yet: whether it
    /// closes everything.
    #[must_use]
    pub const fn waiting(&self) -> Option<bool> {
        self.waiting
    }

    /// How often the kill switch was pressed here, to tell a press made
    /// while it was being turned off ([`switched_off`]).
    #[must_use]
    pub const fn presses(&self) -> u64 {
        self.presses
    }

    /// The lots sent for the same instrument, side and product as `order`
    /// that an account read at `read_at` may not show yet: no answer, or one
    /// that came since.
    #[must_use]
    pub fn unread_lots(&self, order: &DeskOrder, read_at: IstDateTime) -> u32 {
        let Intent::Trade {
            instrument, side, ..
        } = order.intent;
        self.journal
            .iter()
            .filter(|e| e.instrument == instrument && e.side == side && e.product == order.product)
            .filter(|e| match e.outcome {
                Outcome::Sent => true,
                Outcome::Filled { .. }
                | Outcome::Resting { .. }
                | Outcome::Accepted { .. }
                | Outcome::Unknown => e.answered.is_some_and(|at| at >= read_at),
                Outcome::Refused(_) | Outcome::EngineRefused(_) => false,
            })
            .fold(0, |lots, e| lots.saturating_add(e.lots))
    }

    /// Whether a crypto order is on its way to the engine.
    #[must_use]
    pub const fn crypto_sent(&self) -> bool {
        self.crypto_sent
    }

    /// The crypto order on its way has its answer, or never went.
    pub const fn crypto_answered(&mut self) {
        self.crypto_sent = false;
    }

    fn note(&mut self, entry: Entry) {
        if self.journal.len() == MAX_JOURNAL {
            self.journal.remove(0);
        }
        self.journal.push(entry);
    }

    /// Records what became of the order on journal line `id`: the engine's
    /// answer, or a refusal at the send. Only a line still waiting changes.
    /// Returns whether one did. `at` is when it came.
    pub fn answer(&mut self, id: u64, outcome: Outcome, at: IstDateTime) -> bool {
        match self.journal.iter_mut().rev().find(|e| e.id == id) {
            Some(entry) if entry.outcome == Outcome::Sent => {
                entry.outcome = outcome;
                entry.answered = Some(at);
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
    account.waiting = None;
    changed
}

/// Presses the kill switch: this desk refuses new orders from now, and the
/// engine is to be told. A press that closes everything is not taken back
/// by a later one that only stops new orders.
pub fn press_kill_switch(account: &mut Account, close: bool) {
    account.halt = Some(Halt::KillSwitch);
    account.waiting = Some(close || account.waiting == Some(true));
    account.presses += 1;
}

/// A press that closes everything could not be given to the engine, or its
/// answer was lost. Closing is only ever done at the moment it was asked
/// for, so what waits from now is a press that stops new orders. Returns
/// whether such a press was waiting.
pub fn close_lapsed(account: &mut Account) -> bool {
    let lapsed = account.waiting == Some(true);
    if lapsed {
        account.waiting = Some(false);
    }
    lapsed
}

/// The engine turned its switch off, asked when [`Account::presses`] read
/// `presses`: the desk's goes off too, unless it was pressed since. That
/// press may have reached the engine first, so it is told again. Returns
/// whether the desk's went off.
pub fn switched_off(account: &mut Account, presses: u64) -> bool {
    if account.presses == presses {
        return set_kill_switch(account, false);
    }
    account.halt = Some(Halt::KillSwitch);
    account.waiting = account.waiting.or(Some(false));
    false
}

/// The engine answered the press that `close`d everything or not: it need
/// not be told again. A later, larger press still waits.
pub fn kill_switch_answered(account: &mut Account, close: bool) {
    if close || account.waiting == Some(false) {
        account.waiting = None;
    }
}

/// Takes the engine's word on the kill switch both share, and on the day's
/// loss when it `watches` that. A press it has not taken yet stays on.
/// Returns whether anything changed.
pub fn follow_engine(account: &mut Account, active: Option<bool>, watches: bool) -> bool {
    let before = account.halt;
    match active {
        Some(true) => account.halt = Some(Halt::KillSwitch),
        Some(false) if account.halt == Some(Halt::KillSwitch) && account.waiting.is_none() => {
            account.halt = None;
        }
        _ => {}
    }
    if watches && account.halt == Some(Halt::Breaker) {
        account.halt = None;
    }
    account.halt != before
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
/// `check` whether the engine reports the session as that mode right now
/// and `priced` the order as the engine's
/// contract and live price make it ([`ticket_for`]). Checks the mode, then
/// the engine's word, then the halt, the lots and the price, and decides:
/// refuse, or send to the engine. The order is
/// journalled at `placed` with the decision.
pub fn order_gate(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    priced: Result<Ticket, PriceRefusal>,
    placed: IstDateTime,
    account: &mut Account,
) -> Decision {
    let decided = decide(
        crate::LIVE_OPEN,
        order,
        mode,
        check,
        priced,
        account.holds(mode),
    );
    let price = decided
        .as_ref()
        .map(|ticket| ticket.price)
        .map_err(|why| *why);
    let id = journal(order, mode, price, placed, account);
    match decided {
        Ok(ticket) => Decision::Send {
            id,
            ticket: Box::new(ticket),
        },
        Err(refusal) => Decision::Refused(refusal),
    }
}

/// Writes `order`'s line: sent at a price, or refused. Returns its number.
fn journal(
    order: &DeskOrder,
    mode: Option<Mode>,
    decided: Result<Decimal, Refusal>,
    placed: IstDateTime,
    account: &mut Account,
) -> u64 {
    let Intent::Trade {
        instrument,
        side,
        lots,
    } = order.intent;
    let id = account.next_id;
    account.next_id += 1;
    account.note(Entry {
        id,
        placed,
        mode,
        source: order.source,
        instrument,
        side,
        lots,
        product: order.product,
        price: decided.ok(),
        outcome: match decided {
            Ok(_) => Outcome::Sent,
            Err(refusal) => Outcome::Refused(refusal),
        },
        answered: None,
    });
    id
}

/// What the engine or the live market says of one order: whether the
/// session is confirmed, and the order as it would go.
pub type LookedAt = (Result<(), Blocked>, Result<Ticket, PriceRefusal>);

/// [`order_gate`] for a share and its future, which go as one: both pass, or
/// neither is sent and both are journalled with the refusal.
///
/// # Errors
///
/// The first refusal.
pub fn pair_gate(
    orders: &[DeskOrder; 2],
    mode: Option<Mode>,
    [first, second]: [LookedAt; 2],
    placed: IstDateTime,
    account: &mut Account,
) -> Result<[(u64, Ticket); 2], Refusal> {
    let halt = account.holds(mode);
    let [share, future] = orders;
    let decided = decide(crate::LIVE_OPEN, share, mode, first.0, first.1, halt).and_then(|one| {
        decide(crate::LIVE_OPEN, future, mode, second.0, second.1, halt).map(|other| [one, other])
    });
    match decided {
        Ok([one, other]) => Ok([
            (journal(share, mode, Ok(one.price), placed, account), one),
            (
                journal(future, mode, Ok(other.price), placed, account),
                other,
            ),
        ]),
        Err(refusal) => {
            for order in orders {
                journal(order, mode, Err(refusal), placed, account);
            }
            Err(refusal)
        }
    }
}

/// The gate for a crypto future, in Practice alone: the mode, the engine's
/// word on the session, the halt, then the count. The engine reads the price
/// and the contract's terms from the exchange itself, and its own order list
/// keeps the order. One goes at a time.
///
/// # Errors
///
/// The refusal. Nothing may be sent.
pub fn crypto_gate(
    order: &CryptoOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    account: &mut Account,
) -> Result<(), Refusal> {
    match mode {
        Some(Mode::Practice) => {}
        Some(Mode::Live) => return Err(Refusal::CryptoInLive),
        _ => return Err(Refusal::NoMode),
    }
    check.map_err(Refusal::Practice)?;
    if let Some(halt) = account.holds(mode)
        && !order.closes()
    {
        return Err(Refusal::Halted(halt));
    }
    if order.contracts == 0 {
        return Err(Refusal::CryptoCount);
    }
    if !order.priced() {
        return Err(Refusal::CryptoPrice);
    }
    account.crypto_sent = true;
    Ok(())
}

/// The gate for a position moved to a later expiry, in Practice alone: the
/// mode, the engine's word on the session, then the halt, as it opens a new
/// contract. The engine knows both contracts and their prices, checks the
/// new one as any entry, and its own order list keeps both orders.
///
/// # Errors
///
/// The refusal. Nothing may be sent, and the position can still be closed.
pub fn roll_gate(
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    account: &Account,
) -> Result<(), Refusal> {
    match mode {
        Some(Mode::Practice) => {}
        Some(Mode::Live) => return Err(Refusal::PairInLive),
        _ => return Err(Refusal::NoMode),
    }
    check.map_err(Refusal::Practice)?;
    account
        .holds(mode)
        .map_or(Ok(()), |halt| Err(Refusal::Halted(halt)))
}

/// What [`order_gate`] would decide for `order` now, with nothing
/// journalled and nothing sent: the same checks, in the same order, by the
/// same code. The order ticket shows it before its button is pressed; the
/// press still goes through [`order_gate`], which checks again.
///
/// # Errors
///
/// The refusal [`order_gate`] would give.
pub fn preview(
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    priced: Result<Ticket, PriceRefusal>,
    halt: Option<Halt>,
) -> Result<Ticket, Refusal> {
    decide(crate::LIVE_OPEN, order, mode, check, priced, halt)
}

/// [`preview`], with Live open or locked as `live_open` says.
///
/// # Errors
///
/// The refusal.
pub(crate) fn decide(
    live_open: bool,
    order: &DeskOrder,
    mode: Option<Mode>,
    check: Result<(), Blocked>,
    priced: Result<Ticket, PriceRefusal>,
    halt: Option<Halt>,
) -> Result<Ticket, Refusal> {
    // No mode sends nothing, and neither does Live while it is locked.
    match mode {
        Some(Mode::Practice) => {}
        Some(Mode::Live) if live_open && order.stop.is_some() => {
            return Err(Refusal::ChartInLive);
        }
        Some(Mode::Live) if live_open => match order.source {
            Source::Chart => return Err(Refusal::ChartInLive),
            Source::Pair => return Err(Refusal::PairInLive),
            Source::Button | Source::Hotkey | Source::Basket | Source::Ladder | Source::Parts => {}
        },
        _ => return Err(Refusal::NoMode),
    }
    check.map_err(Refusal::Practice)?;
    // What only closes a position still goes.
    if let Some(halt) = halt
        && !order.closes
        && !priced.as_ref().is_ok_and(|ticket| ticket.closes)
    {
        return Err(Refusal::Halted(halt));
    }
    let Intent::Trade {
        instrument, lots, ..
    } = order.intent;
    let most = if order.closes {
        u32::MAX
    } else {
        most_of(instrument)
    };
    if !(MIN_LOTS..=most).contains(&lots) {
        return Err(if instrument.as_share().is_some() {
            Refusal::Shares(lots)
        } else {
            Refusal::Lots(lots)
        });
    }
    let mut ticket = priced.map_err(Refusal::Price)?;
    if ticket.unpriced && !ticket.closes && !order.closes {
        return Err(Refusal::Price(PriceRefusal::NoStep));
    }
    // The ticket is for this order and nothing else.
    if ticket.lots != lots {
        return Err(Refusal::Lots(lots));
    }
    // And for this mode: a Live one names its account, a Practice one none.
    if mode != Some(ticket.mode()) {
        return Err(if mode == Some(Mode::Live) {
            Refusal::NoAccount
        } else {
            Refusal::NoMode
        });
    }
    // What the user asked to go with it goes with it, or nothing goes.
    if !order.exits.is_none() {
        let live = mode == Some(Mode::Live);
        if live && order.exits.stop_gap.is_some() {
            return Err(Refusal::Exits(ExitProblem::GapInLive));
        }
        if !live && order.exits.trail.is_some() {
            return Err(Refusal::Exits(ExitProblem::TrailInPractice));
        }
        // One that closes a position leaves nothing to protect, and goes.
        let protects = live || !(order.closes || ticket.closes);
        ticket = ticket.with_exits(if protects {
            order.exits
        } else {
            Exits::default()
        });
        ticket
            .exits
            .placed(ticket.side, ticket.price)
            .map_err(Refusal::Exits)?;
    }
    ticket.note.clone_from(&order.note);
    ticket.exit_only = order.closes;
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
        .and_then(|book| book.contract(instrument))
        .ok_or(PriceRefusal::NoContract)?;
    let price = live.order_price(instrument, now)?;
    Ok(Ticket::new(&contract, side, lots, price))
}

/// `order` as a Practice order on the live market at `now`: [`ticket_for`]
/// in its product, and at the market when it asks for that.
///
/// # Errors
///
/// Why there is no such order to send.
pub fn ticket_of(
    live: &LivePrices,
    order: &DeskOrder,
    now: IstDateTime,
) -> Result<Ticket, PriceRefusal> {
    let ticket = ticket_for(live, order.intent, now)?
        .for_product(order.product)
        .as_part(order.part.clone());
    if let Some(trigger) = order.stop {
        return Ok(ticket.at_stop(trigger, now.date()));
    }
    if !order.at_market {
        return Ok(match order.limit {
            Some(limit) => ticket.at_limit(limit),
            None => ticket,
        });
    }
    let Intent::Trade { instrument, .. } = order.intent;
    let best = live
        .best_against(instrument, ticket.side, now)
        .unwrap_or(ticket.price);
    Ok(ticket.at_market(best))
}

/// `order` as a Live order for `account` on the live market at `now`, in its
/// product: always a limit ([`Ticket::live`]). With no `account` it is the
/// Practice order, which the gate refuses in Live.
///
/// # Errors
///
/// Why there is no such order to send.
pub fn live_ticket_of(
    live: &LivePrices,
    order: &DeskOrder,
    account: Option<&AccountId>,
    now: IstDateTime,
) -> Result<Ticket, PriceRefusal> {
    let Some(account) = account else {
        return ticket_of(live, order, now);
    };
    let Intent::Trade {
        instrument,
        side,
        lots,
    } = order.intent;
    let contract = live
        .book()
        .and_then(|book| book.contract(instrument))
        .ok_or(PriceRefusal::NoContract)?;
    let last = live.order_price(instrument, now)?;
    let price = if order.at_market {
        live.best_against(instrument, side, now).unwrap_or(last)
    } else {
        last
    };
    let priced = (price, order.at_market);
    Ok(
        Ticket::live(&contract, (side, lots), account, order.limit, priced)
            .for_product(order.product)
            .with_exits(order.exits),
    )
}

/// The day's loss at which the MTM breaker trips: ₹25,000.
pub const MTM_LIMIT: Decimal = Decimal::from_parts(25_000, 0, 0, false, 0);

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::source::Stage;
    use crate::practice_order::Pricing;
    use flinttrade_view::engine::PriceQuote;
    use flinttrade_view::practice as practice_view;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    const CALL: Instrument = Instrument::nifty_call(26_000);
    const PUT: Instrument = Instrument::nifty_put(25_950);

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
            clock: None,
            risk_notice: None,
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

    #[test]
    fn a_crypto_order_goes_in_practice_alone() {
        let open = CryptoOrder {
            symbol: "BTCUSD".to_owned(),
            side: Side::Buy,
            contracts: 5,
            leverage: Some(3),
            kind: crate::crypto::Kind::Market,
            price: Decimal::ONE_HUNDRED,
            coins: Decimal::ONE,
        };
        let close = CryptoOrder {
            leverage: None,
            ..open.clone()
        };
        let mut account = Account::default();
        for (mode, why) in [
            (None, Refusal::NoMode),
            (Some(Mode::Live), Refusal::CryptoInLive),
        ] {
            assert_eq!(crypto_gate(&open, mode, Ok(()), &mut account), Err(why));
        }
        let mode = Some(Mode::Practice);
        let signed_out = Err(Blocked::SignedOut);
        assert_eq!(
            crypto_gate(&open, mode, signed_out, &mut account),
            Err(Refusal::Practice(Blocked::SignedOut))
        );
        assert!(!account.crypto_sent());
        // The kill switch stops what opens, never what closes.
        set_kill_switch(&mut account, true);
        assert_eq!(
            crypto_gate(&open, mode, Ok(()), &mut account),
            Err(Refusal::Halted(Halt::KillSwitch))
        );
        assert_eq!(crypto_gate(&close, mode, Ok(()), &mut account), Ok(()));
        assert!(account.crypto_sent());
        account.crypto_answered();
        set_kill_switch(&mut account, false);
        let none = CryptoOrder {
            contracts: 0,
            ..open.clone()
        };
        assert_eq!(
            crypto_gate(&none, mode, Ok(()), &mut account),
            Err(Refusal::CryptoCount)
        );
        let priceless = CryptoOrder {
            kind: crate::crypto::Kind::Limit,
            price: Decimal::ZERO,
            ..open.clone()
        };
        assert_eq!(
            crypto_gate(&priceless, mode, Ok(()), &mut account),
            Err(Refusal::CryptoPrice)
        );
        assert_eq!(crypto_gate(&open, mode, Ok(()), &mut account), Ok(()));
    }

    #[test]
    fn a_roll_goes_in_practice_alone_and_not_while_entries_are_held() {
        let mut account = Account::default();
        let practice = Some(Mode::Practice);
        assert_eq!(roll_gate(practice, Ok(()), &account), Ok(()));
        assert_eq!(
            roll_gate(Some(Mode::Live), Ok(()), &account),
            Err(Refusal::PairInLive)
        );
        assert_eq!(roll_gate(None, Ok(()), &account), Err(Refusal::NoMode));
        assert_eq!(
            roll_gate(practice, Err(Blocked::SignedOut), &account),
            Err(Refusal::Practice(Blocked::SignedOut))
        );
        account.halt = Some(Halt::KillSwitch);
        assert_eq!(
            roll_gate(practice, Ok(()), &account),
            Err(Refusal::Halted(Halt::KillSwitch))
        );
    }

    #[test]
    fn a_pair_is_journalled_whole_and_refused_whole() {
        let one = |lots| {
            let mut order = trade(CALL, Side::Buy, lots);
            order.source = Source::Pair;
            order
        };
        let looked = |order: &DeskOrder| (confirmed(), ticket_of(&live(), order, placed()));
        let sent = |orders: [DeskOrder; 2], mode, account: &mut Account| {
            let looks = [looked(&orders[0]), looked(&orders[1])];
            pair_gate(&orders, mode, looks, placed(), account)
        };
        let mut account = Account::default();
        let passed = sent([one(1), one(2)], Some(Mode::Practice), &mut account).expect("both");
        assert_ne!(passed[0].0, passed[1].0);
        assert_eq!([passed[0].1.lots, passed[1].1.lots], [1, 2]);
        assert_eq!(account.journal().len(), 2);
        // The second is over the size limit, so neither goes.
        let mut account = Account::default();
        let refused = sent(
            [one(1), one(START_LOTS + 1)],
            Some(Mode::Practice),
            &mut account,
        );
        assert!(refused.is_err());
        let outcomes: Vec<_> = account
            .journal()
            .iter()
            .map(|entry| entry.outcome.clone())
            .collect();
        assert_eq!(outcomes.len(), 2);
        assert!(
            outcomes
                .iter()
                .all(|one| matches!(one, Outcome::Refused(_)))
        );
        // No broker takes two as one, whatever else holds.
        let order = one(1);
        let (check, priced) = looked(&order);
        assert_eq!(
            decide(true, &order, Some(Mode::Live), check, priced, None),
            Err(Refusal::PairInLive)
        );
    }

    /// A close goes past a halt and the desk's size limit, marked for the
    /// engine; the same order without the mark is refused.
    #[test]
    fn what_only_closes_goes_past_a_halt_and_the_size_limit() {
        let lots = START_LOTS + 1;
        let order = trade(CALL, Side::Sell, lots).closing(Product::Nrml);
        let priced = || ticket_of(&live(), &order, placed());
        let sent = |order: &DeskOrder, halt| {
            decide(
                false,
                order,
                Some(Mode::Practice),
                confirmed(),
                priced(),
                halt,
            )
        };
        set_max_lots(Some(START_LOTS));
        for halt in [None, Some(Halt::KillSwitch), Some(Halt::Breaker)] {
            let ticket = sent(&order, halt).expect("sent");
            assert!(ticket.exit_only);
            assert_eq!((ticket.lots, ticket.product), (lots, Product::Nrml));
        }
        let plain = trade(CALL, Side::Sell, lots);
        assert_eq!(sent(&plain, None), Err(Refusal::Lots(lots)));
        assert_eq!(
            sent(&plain, Some(Halt::KillSwitch)),
            Err(Refusal::Halted(Halt::KillSwitch))
        );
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
                    instrument: Instrument::NIFTY_FUT,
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

    #[test]
    fn the_engines_lot_limit_is_the_gates() {
        set_max_lots(Some(9));
        assert_eq!((clamp_lots(12), read_lots("8")), (9, Some(8)));
        set_max_lots(Some(2));
        assert_eq!((clamp_lots(5), read_lots("3")), (2, Some(2)));
        set_max_lots(Some(0));
        assert_eq!(clamp_lots(500), 500, "switched off");
        set_max_lots(None);
        assert_eq!(clamp_lots(12), START_LOTS);
    }

    #[test]
    fn lots_are_clamped_and_validated() {
        assert_eq!(clamp_lots(0), 1);
        assert_eq!(clamp_lots(-7), 1);
        assert_eq!(clamp_lots(4), 4);
        assert_eq!(clamp_lots(6), 5);
        assert_eq!(read_lots(" 3 "), Some(3));
        assert_eq!(read_lots("0"), Some(1));
        assert_eq!(read_lots("900"), Some(START_LOTS));
        assert_eq!(read_lots("99999999999999999999999"), Some(START_LOTS));
        assert_eq!(read_lots("-2"), None);
        assert_eq!(read_lots("1.5"), None);
        assert_eq!(read_lots(""), None);
        // The gate refuses lots a field would have clamped, in Practice.
        for lots in [0, START_LOTS + 1, u32::MAX] {
            let order = trade(CALL, Side::Buy, lots);
            assert_eq!(
                gate(&order, Some(Mode::Practice), confirmed()),
                Decision::Refused(Refusal::Lots(lots))
            );
        }
    }

    #[test]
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
                instrument: Instrument::NIFTY_FUT,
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

    #[test]
    fn a_sent_order_carries_its_note_to_the_engine() {
        let note = "Breakout above the day's high on volume.";
        let order = trade(CALL, Side::Buy, 1).with_note(&format!("  {note}\n"));
        let Decision::Send { ticket, .. } = gate(&order, Some(Mode::Practice), confirmed()) else {
            panic!("sent");
        };
        assert_eq!(ticket.note, note);
        // An order without one goes without one: the desk writes no note.
        let bare = trade(CALL, Side::Buy, 1);
        let Decision::Send { ticket, .. } = gate(&bare, Some(Mode::Practice), confirmed()) else {
            panic!("sent");
        };
        assert_eq!(ticket.note, "");
    }

    #[test]
    fn a_note_is_kept_as_typed_up_to_the_engines_limit() {
        assert_eq!(read_note("  gap\tfill\nlong "), "  gap fill long ");
        let long = read_note(&"₹".repeat(MOST_NOTE_CHARS + 10));
        assert_eq!(long.chars().count(), MOST_NOTE_CHARS);
    }

    #[test]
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
            warning: "Decision model: note shows tilt or revenge.".to_owned(),
        });
        assert!(
            filled
                .words(Some(Mode::Practice))
                .ends_with(" Decision model: note shows tilt or revenge.")
        );
        assert!(account.answer(1, filled.clone(), placed()));
        // An answer comes once; a line not waiting does not change.
        assert!(!account.answer(1, Outcome::Unknown, placed()));
        assert!(!account.answer(99, Outcome::Unknown, placed()));
        assert!(account.answer(0, Outcome::of(Answer::Refused("No.".to_owned())), placed()));
        assert!(account.answer(2, Outcome::of(Answer::Unknown), placed()));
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
        assert!(!account.answer(3, filled, placed()));
    }

    #[test]
    fn the_kill_switch_turns_on_and_off() {
        let mut account = Account::default();
        assert_eq!(account.halt(), None);
        assert!(set_kill_switch(&mut account, true));
        assert!(!set_kill_switch(&mut account, true));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert!(set_kill_switch(&mut account, false));
        assert_eq!(account.halt(), None);
    }

    #[test]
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

    #[test]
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

    #[test]
    fn the_switch_follows_the_engine_except_while_a_press_waits() {
        let mut account = Account::default();
        assert!(follow_engine(&mut account, Some(true), true));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert!(follow_engine(&mut account, Some(false), true));
        assert_eq!(account.halt(), None);

        press_kill_switch(&mut account, true);
        press_kill_switch(&mut account, false);
        assert_eq!(account.waiting(), Some(true), "still to close everything");
        assert!(!follow_engine(&mut account, Some(false), true));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        kill_switch_answered(&mut account, false);
        assert_eq!(account.waiting(), Some(true));
        kill_switch_answered(&mut account, true);
        assert_eq!(account.waiting(), None);
        // An engine without the read leaves the desk's own switch alone.
        assert!(!follow_engine(&mut account, None, false));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));

        // The engine's own loss steps take the place of the breaker.
        let mut account = Account::default();
        check_breaker(&mut account, d("-30000"), MTM_LIMIT);
        assert!(follow_engine(&mut account, Some(false), true));
        assert_eq!(account.halt(), None);
    }

    #[test]
    fn a_close_that_could_not_be_sent_waits_as_a_stop() {
        let mut account = Account::default();
        press_kill_switch(&mut account, true);
        assert!(close_lapsed(&mut account));
        assert_eq!(account.waiting(), Some(false));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert!(!close_lapsed(&mut account), "said once");
    }

    #[test]
    fn a_press_while_the_switch_is_turned_off_stays() {
        let mut account = Account::default();
        press_kill_switch(&mut account, false);
        kill_switch_answered(&mut account, false);
        let asked = account.presses();
        press_kill_switch(&mut account, false);
        kill_switch_answered(&mut account, false);
        assert!(!switched_off(&mut account, asked));
        assert_eq!(account.halt(), Some(Halt::KillSwitch));
        assert_eq!(account.waiting(), Some(false), "told again");
        let asked = account.presses();
        assert!(switched_off(&mut account, asked));
        assert_eq!((account.halt(), account.waiting()), (None, None));
    }

    #[test]
    fn lots_sent_since_the_account_was_read_are_counted() {
        let later = |seconds| {
            IstDateTime::from_offset(placed().as_offset() + time::Duration::seconds(seconds))
        };
        let mut account = Account::default();
        let order = trade(CALL, Side::Sell, 2);
        let _ = order_gate(
            &order,
            Some(Mode::Practice),
            confirmed(),
            priced(&order),
            placed(),
            &mut account,
        );
        let unread = |a: &Account, at| a.unread_lots(&order, at);
        assert_eq!(unread(&account, later(5)), 2, "no answer yet");
        account.answer(0, Outcome::Unknown, later(3));
        assert_eq!(unread(&account, later(1)), 2);
        assert_eq!(unread(&account, later(5)), 0, "read since");
        for other in [trade(CALL, Side::Buy, 2), trade(PUT, Side::Sell, 2)] {
            assert_eq!(account.unread_lots(&other, later(1)), 0);
        }
    }

    #[test]
    fn shares_have_their_own_most_and_their_product() {
        let share = Instrument::Share(
            crate::share::Share::new(crate::share::Listed::Nse, "ITC").expect("share"),
        );
        let decided = |lots| {
            let order = trade(share, Side::Buy, lots).for_product(Product::Cnc);
            let mut account = Account::default();
            let decided = order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                priced(&trade(CALL, Side::Buy, lots)),
                placed(),
                &mut account,
            );
            assert_eq!(account.journal()[0].product, Product::Cnc);
            decided
        };
        // Far past an option's most, and up to what one order may have.
        for lots in [1, max_lots() + 1, MOST_SHARES] {
            assert!(matches!(decided(lots), Decision::Send { .. }), "{lots}");
        }
        for lots in [0, MOST_SHARES + 1] {
            assert_eq!(decided(lots), Decision::Refused(Refusal::Shares(lots)));
        }
        // Delivery is for shares only, and carry forward for contracts.
        for (on, product, goes) in [
            (CALL, Product::Cnc, Product::Mis),
            (CALL, Product::Nrml, Product::Nrml),
            (share, Product::Nrml, Product::Mis),
        ] {
            let order = trade(on, Side::Buy, 1).for_product(product);
            assert_eq!(order.product, goes);
        }
        // Two products of one share are two positions.
        let mut account = Account::default();
        let delivery = trade(share, Side::Buy, 3).for_product(Product::Cnc);
        let _ = order_gate(
            &delivery,
            Some(Mode::Practice),
            confirmed(),
            priced(&trade(CALL, Side::Buy, 3)),
            placed(),
            &mut account,
        );
        assert_eq!(account.unread_lots(&delivery, placed()), 3);
        assert_eq!(
            account.unread_lots(&trade(share, Side::Buy, 1), placed()),
            0
        );
    }

    #[test]
    fn without_a_price_step_a_market_entry_is_refused_and_an_exit_goes() {
        let order = trade(CALL, Side::Sell, 1).at_market(true);
        for (closes, sent) in [(false, false), (true, true)] {
            let ticket = priced(&order).map(|mut ticket| {
                ticket.price_step = None;
                let mut ticket = ticket.at_market(Decimal::from(100));
                ticket.closes = closes;
                ticket
            });
            let decided = order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                ticket,
                placed(),
                &mut Account::default(),
            );
            if sent {
                assert!(matches!(decided, Decision::Send { .. }));
            } else {
                assert_eq!(
                    decided,
                    Decision::Refused(Refusal::Price(PriceRefusal::NoStep))
                );
            }
        }
    }

    #[test]
    fn an_order_that_only_closes_still_goes_while_halted() {
        let order = trade(CALL, Side::Sell, 1);
        for halt in [Halt::KillSwitch, Halt::Breaker] {
            for (closes, sent) in [(false, false), (true, true)] {
                let mut account = Account {
                    halt: Some(halt),
                    ..Account::default()
                };
                let ticket = priced(&order).map(|ticket| Ticket { closes, ..ticket });
                let decision = order_gate(
                    &order,
                    Some(Mode::Practice),
                    confirmed(),
                    ticket,
                    placed(),
                    &mut account,
                );
                assert_eq!(
                    decision != Decision::Refused(Refusal::Halted(halt)),
                    sent,
                    "{halt:?} {closes}"
                );
            }
        }
    }

    #[test]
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
        }
        assert!(
            Refusal::Halted(Halt::KillSwitch)
                .words()
                .contains("kill switch")
        );
    }

    #[::core::prelude::v1::test]
    fn an_open_live_takes_only_a_live_ticket_for_an_account() {
        let to = AccountId {
            adapter: "upstox".to_owned(),
            account: "AB12CD".to_owned(),
        };
        let order = trade(CALL, Side::Buy, 1);
        let live_mode = Some(Mode::Live);
        let at = |order: &DeskOrder, to| live_ticket_of(&live(), order, to, placed());
        let sent = decide(true, &order, live_mode, Ok(()), at(&order, Some(&to)), None);
        let ticket = sent.expect("sent");
        assert_eq!(ticket.account.as_ref(), Some(&to));
        assert_eq!(ticket.pricing, practice_order::Pricing::Limit);
        // Locked, the same order goes nowhere.
        let locked = |priced| decide(false, &order, live_mode, Ok(()), priced, None);
        assert_eq!(locked(at(&order, Some(&to))), Err(Refusal::NoMode));
        // Neither mode takes the other's ticket.
        assert_eq!(
            decide(true, &order, live_mode, Ok(()), at(&order, None), None),
            Err(Refusal::NoAccount)
        );
        let practice = Some(Mode::Practice);
        assert_eq!(
            decide(true, &order, practice, Ok(()), at(&order, Some(&to)), None),
            Err(Refusal::NoMode)
        );
        // The engine's word, a halt and the price still count.
        let not_live = Err(Blocked::NotLive);
        assert_eq!(
            decide(
                true,
                &order,
                live_mode,
                not_live,
                at(&order, Some(&to)),
                None
            ),
            Err(Refusal::Practice(Blocked::NotLive))
        );
        let halt = Some(Halt::KillSwitch);
        assert_eq!(
            decide(true, &order, live_mode, Ok(()), at(&order, Some(&to)), halt),
            Err(Refusal::Halted(Halt::KillSwitch))
        );
        let later = IstDateTime::from_unix_millis(placed().unix_millis() + 31_000).expect("t");
        let stale = live_ticket_of(&live(), &order, Some(&to), later);
        assert_eq!(
            decide(true, &order, live_mode, Ok(()), stale, None),
            Err(Refusal::Price(PriceRefusal::Stale))
        );
        // A basket's leg goes like any other order.
        let mut leg = order.clone();
        leg.source = Source::Basket;
        assert!(decide(true, &leg, live_mode, Ok(()), at(&leg, Some(&to)), None).is_ok());
    }

    #[::core::prelude::v1::test]
    fn a_stop_and_a_target_go_with_a_live_order_or_nothing_goes() {
        let to = AccountId {
            adapter: "dhan".to_owned(),
            account: "1100".to_owned(),
        };
        let exits = |stop: &str| Exits {
            stop: Some(d(stop)),
            ..Exits::default()
        };
        let (live_mode, practice) = (Some(Mode::Live), Some(Mode::Practice));
        let order = |stop| trade(CALL, Side::Buy, 1).with_exits(exits(stop));
        let sent = |order: &DeskOrder| {
            let priced = live_ticket_of(&live(), order, Some(&to), placed());
            decide(true, order, live_mode, Ok(()), priced, None)
        };
        let ticket = sent(&order("170")).expect("sent");
        assert_eq!(ticket.exits.stop, Some(d("170.00")));
        assert_eq!(
            sent(&order("500")),
            Err(Refusal::Exits(ExitProblem::StopSide(Side::Buy)))
        );
        // A stop measured from the fill is FlintTrade's own, in Practice.
        let gap = trade(CALL, Side::Buy, 1).with_exits(Exits {
            stop_gap: Some(d("10.02")),
            ..Exits::default()
        });
        assert_eq!(sent(&gap), Err(Refusal::Exits(ExitProblem::GapInLive)));
        let tried = |order: &DeskOrder, closes| {
            let priced =
                ticket_of(&live(), order, placed()).map(|ticket| Ticket { closes, ..ticket });
            decide(true, order, practice, Ok(()), priced, None)
        };
        let ticket = tried(&order("170"), false).expect("sent");
        assert_eq!(ticket.exits.stop, Some(d("170.00")));
        assert_eq!(ticket.route(), "/api/v1/orders/bracket");
        let ticket = tried(&gap, false).expect("sent");
        assert_eq!(ticket.exits.stop_gap, Some(d("10.00")));
        assert_eq!(
            tried(&order("500"), false),
            Err(Refusal::Exits(ExitProblem::StopSide(Side::Buy)))
        );
        // One that closes a position is never held by them.
        let ticket = tried(&order("500"), true).expect("sent");
        assert!(ticket.exits.is_none());
        let trail = trade(CALL, Side::Buy, 1).with_exits(Exits {
            trail: Some(d("2")),
            ..exits("170")
        });
        assert_eq!(
            tried(&trail, false),
            Err(Refusal::Exits(ExitProblem::TrailInPractice))
        );
    }

    #[::core::prelude::v1::test]
    fn in_live_the_engine_decides_once_it_has_the_kill_switch() {
        let (live, practice) = (Some(Mode::Live), Some(Mode::Practice));
        let mut account = Account::default();
        press_kill_switch(&mut account, false);
        // Until the engine has it, the desk stops everything itself.
        assert_eq!(account.holds(live), Some(Halt::KillSwitch));
        kill_switch_answered(&mut account, false);
        assert_eq!(account.holds(live), None);
        assert_eq!(account.holds(practice), Some(Halt::KillSwitch));
    }
}
