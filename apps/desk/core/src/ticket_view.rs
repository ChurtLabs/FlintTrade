//! The order ticket's view model: one order at a time, in the mode the
//! desk is in.
//!
//! The ticket shows the desk's mode and never changes it: the mode changes
//! only from the Mode chip in the top bar. Its layout follows the mode
//! ([`Layout`]):
//!
//! - **Practice** (and no mode, which lays out the same): product MIS
//!   (intraday); the future at MARKET at the live price; an option as a
//!   LIMIT at the live price, prefilled. These are exactly what the order
//!   gate's [`order_gate::ticket_for`] builds, and the ticket shows the
//!   [`crate::practice_order::Ticket`] it would build, so what the ticket shows is what the gate
//!   sends. The gate's verdict is shown before sending, from
//!   [`order_gate::preview`], the gate's own checks.
//! - **Live** is locked. It is laid out as every Live order will be (a
//!   LIMIT within the exchange's price band, never MARKET), and it sends
//!   nothing: [`intent`] refuses it, its button is disabled, and the gate
//!   refuses any mode but Practice as well.
//!
//! Sending builds an [`Intent`] only. The desk hands it to its one order
//! function (the desk's `order_gate::submit`), which decides and sends;
//! nothing here talks to the engine. The outcome line reads the gate's
//! journal line for the ticket's last order, with the journal's own
//! headings (Refused, Sent, Filled, Resting, Not known).
//!
//! Money is exact [`Decimal`]: a typed limit is read as a decimal and moved
//! to the nearest [`TICK`] by `flinttrade-core`'s tick rounding, and lots
//! are held to the gate's limits by [`order_gate::read_lots`] and
//! [`order_gate::clamp_lots`]. Times are IST and the words en-IN.

use std::str::FromStr as _;

use flinttrade_core::{
    Decimal,
    codes::{Mode, OrderType, Product, Side},
    ist::IstDateTime,
    orders::{
        rules::{PriceBand, price_band, rule_by_id},
        tick::{TickRounding, round_to_tick},
    },
};
use flinttrade_view::{
    en_in,
    engine::PracticePositions,
    practice::Blocked,
    words::{self, desk, practice as practice_words, ticket as w, top_bar},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::underlying::{Strike, Underlying};
use crate::{
    instrument::Instrument,
    live::prices::{LivePrices, PriceRefusal},
    order_gate::{
        self, DeskOrder, Entry, Halt, Intent, MIN_LOTS, Refusal, Source, clamp_lots, max_lots,
        read_lots, read_note,
    },
    orders_view::{self, Tone},
    practice_order::Pricing,
};

/// The exchange's tick for NIFTY's futures and options: ₹0.05. The engine
/// does not name a tick with its contracts yet; this is the same step the
/// test market draws its prices on ([`crate::feed::TICK`]).
pub const TICK: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The product every ticket order uses: intraday, as every desk Practice
/// order is ([`crate::practice_order::PRODUCT`]).
pub const PRODUCT: Product = Product::Mis;

/// The order-rules row that gives NSE's price range for option limits.
pub const OPTION_BAND_RULE: &str = "nse-limit-price-protection-options";

/// The order-rules row that gives NSE's price range for index futures.
pub const FUTURE_BAND_RULE: &str = "nse-limit-price-protection-index-futures";

/// The most characters a field keeps.
const MOST_TYPED: usize = 24;

/// How the ticket is laid out, from the desk's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// No mode is in effect: laid out as Practice, and the gate refuses.
    NoMode,
    /// Practice: the engine's Practice account, at the live price.
    Practice,
    /// Live: locked. A limit within the price band, and nothing is sent.
    Live,
}

impl Layout {
    /// The layout for the desk's mode.
    #[must_use]
    pub const fn of(mode: Option<Mode>) -> Self {
        match mode {
            None => Self::NoMode,
            Some(Mode::Practice) => Self::Practice,
            Some(Mode::Live) => Self::Live,
        }
    }
}

/// What the user has entered on the ticket. The host keeps it; the view
/// is built from it and the market each time either changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Form {
    /// The instrument, when the ticket is not following a link colour.
    pub instrument: Instrument,
    /// Buy or sell.
    pub side: Side,
    /// The lots, as typed.
    pub lots: String,
    /// The Live layout's limit, as typed. Empty: the live price.
    #[serde(default)]
    pub limit: String,
    /// Why the user places this order, as typed. Never saved: it belongs to
    /// this order.
    #[serde(default)]
    pub note: String,
    /// Moves each time the ticket, not the user, empties the note.
    #[serde(default)]
    pub note_reset: u64,
    /// At the market rather than at the live price. Never saved: it belongs
    /// to this order.
    #[serde(default)]
    pub at_market: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self {
            instrument: Instrument::NIFTY_FUT,
            side: Side::Buy,
            lots: MIN_LOTS.to_string(),
            limit: String::new(),
            note: String::new(),
            note_reset: 0,
            at_market: false,
        }
    }
}

/// Text kept short, with no control characters.
fn typed(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MOST_TYPED)
        .collect()
}

impl Form {
    /// The form a ticket saved: its instrument, side and lots. A part that
    /// does not read keeps its default.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut form = Self::default();
        let Some(saved) = saved else {
            return form;
        };
        if let Some(i) = saved
            .get("instrument")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            form.instrument = i;
        }
        if let Some(s) = saved
            .get("side")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            form.side = s;
        }
        if let Some(l) = saved.get("lots").and_then(Value::as_i64) {
            form.lots = clamp_lots(l).to_string();
        }
        form
    }

    /// What the ticket saves.
    #[must_use]
    pub fn to_saved(&self) -> Value {
        serde_json::json!({
            "instrument": self.instrument,
            "side": self.side,
            "lots": read_lots(&self.lots).unwrap_or(MIN_LOTS),
        })
    }

    /// Picks `instrument`. A typed limit and the note belonged to the last
    /// one, so they go. Returns whether anything changed.
    pub fn pick(&mut self, instrument: Instrument) -> bool {
        if self.instrument == instrument {
            return false;
        }
        self.instrument = instrument;
        self.limit.clear();
        self.at_market = false;
        self.drop_note();
        true
    }

    fn drop_note(&mut self) {
        self.note.clear();
        self.note_reset = self.note_reset.wrapping_add(1);
    }

    /// The order went to the engine: its note went with it, and the next
    /// order needs a reason of its own and goes at the live price again.
    pub fn sent(&mut self) {
        self.at_market = false;
        self.drop_note();
    }

    /// Picks the order type at `index` of [`order_types`]. Returns whether
    /// it changed.
    pub fn set_order_type(&mut self, layout: Layout, index: usize) -> bool {
        let Some(&kind) = order_types(layout, self.instrument).get(index) else {
            return false;
        };
        let at_market = layout != Layout::Live
            && self.instrument.as_option().is_some()
            && kind == OrderType::Market;
        let changed = self.at_market != at_market;
        self.at_market = at_market;
        changed
    }

    /// The note as typed. Returns whether it changed.
    pub fn set_note(&mut self, text: &str) -> bool {
        let text = read_note(text);
        let changed = self.note != text;
        self.note = text;
        changed
    }

    /// Sets the side. Returns whether it changed.
    pub fn set_side(&mut self, side: Side) -> bool {
        let changed = self.side != side;
        self.side = side;
        changed
    }

    /// The lots as typed. Returns whether they changed.
    pub fn set_lots(&mut self, text: &str) -> bool {
        let text = typed(text);
        let changed = self.lots != text;
        self.lots = text;
        changed
    }

    /// One lot more or fewer (`by`), held to the gate's limits; from one
    /// lot when the field does not read.
    pub fn step_lots(&mut self, by: i64) -> bool {
        let now = read_lots(&self.lots).unwrap_or(MIN_LOTS);
        let next = clamp_lots(i64::from(now).saturating_add(by));
        self.set_lots(&next.to_string())
    }

    /// The Live limit as typed. Returns whether it changed.
    pub fn set_limit(&mut self, text: &str) -> bool {
        let text = typed(text);
        let changed = self.limit != text;
        self.limit = text;
        changed
    }

    /// The fields as they will go, once the user leaves them: the lots held
    /// to the gate's limits and the limit moved to the tick. A field that
    /// does not read is left as typed, for the user to see and fix.
    pub fn settle(&mut self) -> bool {
        let mut changed = false;
        if let Some(lots) = read_lots(&self.lots) {
            changed |= self.set_lots(&lots.to_string());
        }
        if let Ok(limit) = read_price(&self.limit) {
            changed |= self.set_limit(&limit.to_string());
        }
        changed
    }
}

/// Why a typed price is not a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceProblem {
    /// It does not read as rupees.
    NotRead,
    /// It is zero or less.
    NotPositive,
}

impl PriceProblem {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NotRead => w::PRICE_NOT_READ,
            Self::NotPositive => w::PRICE_NOT_POSITIVE,
        }
    }
}

/// A typed price as a limit: rupees, with a rupee sign and Indian commas
/// allowed, moved to the nearest [`TICK`] (a price half way between two
/// ticks goes up), and written with the tick's two places.
///
/// # Errors
///
/// Why it is not a limit.
pub fn read_price(text: &str) -> Result<Decimal, PriceProblem> {
    let price = typed_price(text)?;
    if price <= Decimal::ZERO {
        return Err(PriceProblem::NotPositive);
    }
    let snapped =
        round_to_tick(price, TICK, TickRounding::Nearest).map_err(|_| PriceProblem::NotRead)?;
    if snapped <= Decimal::ZERO {
        return Err(PriceProblem::NotPositive);
    }
    Ok(snapped)
}

/// A typed price as written, before it moves to the tick.
fn typed_price(text: &str) -> Result<Decimal, PriceProblem> {
    let plain: String = text
        .trim()
        .trim_start_matches('₹')
        .chars()
        .filter(|&c| c != ',')
        .collect();
    let plain = plain.trim();
    if plain.is_empty()
        || !plain
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return Err(PriceProblem::NotRead);
    }
    Decimal::from_str(plain).map_err(|_| PriceProblem::NotRead)
}

/// The order type the Practice layout uses for `instrument`: a LIMIT for an
/// option, MARKET for the future. The same rule as
/// [`crate::practice_order::Ticket::new`].
#[must_use]
pub const fn practice_order_type(instrument: Instrument) -> OrderType {
    if instrument.as_option().is_some() {
        OrderType::Limit
    } else {
        OrderType::Market
    }
}

/// The order types a layout offers for `instrument`: for an option in
/// Practice a LIMIT at the live price or at the market, for the future
/// MARKET, and in Live a LIMIT only.
#[must_use]
pub fn order_types(layout: Layout, instrument: Instrument) -> Vec<OrderType> {
    match layout {
        Layout::Live => vec![OrderType::Limit],
        Layout::NoMode | Layout::Practice if instrument.as_option().is_some() => {
            vec![OrderType::Limit, OrderType::Market]
        }
        Layout::NoMode | Layout::Practice => vec![practice_order_type(instrument)],
    }
}

const fn order_type_of(pricing: Pricing) -> OrderType {
    match pricing {
        Pricing::Market => OrderType::Market,
        Pricing::Limit => OrderType::Limit,
    }
}

/// Why the ticket has no order to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    /// Live is locked: the ticket sends nothing in Live.
    LiveLocked,
    /// The lots do not read as a whole number.
    Lots,
}

/// The order `form` asks for, for the gate, in `mode`. In Live there is
/// none, whatever the form says.
///
/// # Errors
///
/// Why there is no order to send.
pub fn intent(form: &Form, mode: Option<Mode>) -> Result<Intent, Block> {
    if Layout::of(mode) == Layout::Live || mode == Some(Mode::Live) {
        return Err(Block::LiveLocked);
    }
    let lots = read_lots(&form.lots).ok_or(Block::Lots)?;
    Ok(Intent::Trade {
        instrument: form.instrument,
        side: form.side,
        lots,
    })
}

/// [`intent`] as a desk order from a button.
///
/// # Errors
///
/// Why there is no order to send.
pub fn order(form: &Form, mode: Option<Mode>) -> Result<DeskOrder, Block> {
    intent(form, mode).map(|i| {
        DeskOrder::new(i, Source::Button)
            .with_note(&form.note)
            .at_market(form.at_market)
    })
}

/// An instrument the ticket offers to switch to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Its label: `FUT`, `ATM CE`.
    pub label: String,
    /// The instrument.
    pub instrument: Instrument,
    /// Whether the ticket shows it.
    pub chosen: bool,
}

/// The ticket's last order and what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutcomeLine {
    /// The journal's heading: Refused, Sent, Filled, Resting or Not known.
    pub heading: &'static str,
    /// What the order was and when: `BUY 2 lots NIFTY 26,000 CE at
    /// 10:20:30 IST`.
    pub what: String,
    /// The gate's refusal or the engine's answer, in words.
    pub detail: String,
    /// How the heading is coloured.
    pub tone: Tone,
}

/// The ticket's last order, from its journal line.
#[must_use]
pub fn outcome_line(entry: &Entry) -> OutcomeLine {
    let lots = w::lots(&en_in::quantity(i64::from(entry.lots)), entry.lots == 1);
    OutcomeLine {
        heading: orders_view::outcome_word(&entry.outcome),
        what: w::last_order(
            words::side(entry.side),
            &lots,
            &entry.instrument.symbol(),
            &en_in::clock(entry.placed),
        ),
        detail: entry.outcome.words(),
        tone: orders_view::tone(&entry.outcome),
    }
}

/// What the ticket shows, worded and ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketView {
    /// How it is laid out.
    pub layout: Layout,
    /// The desk's mode: `Practice`, `No mode`.
    pub mode: &'static str,
    /// The instrument: `NIFTY 26,000 CE`.
    pub instrument: String,
    /// The instruments it offers to switch to.
    pub choices: Vec<Choice>,
    /// The contract and its lot, or that it is not named yet.
    pub contract: String,
    /// Buy or sell.
    pub side: Side,
    /// The product: `MIS · Intraday`.
    pub product: String,
    /// The order types this layout offers.
    pub order_types: Vec<OrderType>,
    /// The order type it uses.
    pub order_type: OrderType,
    /// The lots field's text.
    pub lots: String,
    /// The lots and units: `2 lots · 130 units`.
    pub units: String,
    /// Why the lots were held, when they were.
    pub lots_note: Option<String>,
    /// The price field's text.
    pub price: String,
    /// Whether the price can be typed (the Live layout's limit).
    pub price_editable: bool,
    /// How the price is set.
    pub price_note: String,
    /// The live price and when it came, or why there is none.
    pub live_price: String,
    /// The Live layout's price band, when known.
    pub band: Option<String>,
    /// The estimated value: units times the price.
    pub value: String,
    /// The note field's text.
    pub note: String,
    /// When it moves, the note field takes [`Self::note`].
    pub note_reset: u64,
    /// What stops the order as entered, in words.
    pub problems: Vec<String>,
    /// The gate's verdict now, or the Live lock's reason.
    pub gate: String,
    /// Whether the gate would send it now.
    pub gate_ready: bool,
    /// The button's label.
    pub send: String,
    /// Whether the button can be pressed.
    pub send_enabled: bool,
    /// The ticket's last order, once it has sent one.
    pub outcome: Option<OutcomeLine>,
}

/// What the ticket is built from, besides the form.
pub struct Context<'a> {
    /// The desk's mode.
    pub mode: Option<Mode>,
    /// The engine's word on the session now ([`flinttrade_view::practice::check`]).
    pub check: Result<(), Blocked>,
    /// The account's halt, if any.
    pub halt: Option<Halt>,
    /// The open Practice positions, as last read: an order that only closes
    /// one goes while new orders are stopped.
    pub held: Option<&'a PracticePositions>,
    /// The live prices.
    pub live: &'a LivePrices,
    /// Now, IST.
    pub now: IstDateTime,
    /// The journal line of the ticket's last order, if any.
    pub last: Option<&'a Entry>,
}

/// What a refusal the gate would give now says on the ticket, before
/// anything is sent.
#[must_use]
pub const fn ready_words(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::NoMode => w::NOT_READY_NO_MODE,
        Refusal::Lots(_) => desk::REFUSED_LOTS,
        Refusal::Halted(Halt::KillSwitch) => desk::REFUSED_KILL_SWITCH,
        Refusal::Halted(Halt::Breaker) => desk::REFUSED_BREAKER,
        Refusal::Practice(why) => why.words(),
        Refusal::Price(why) => price_words(why),
        Refusal::NotRunning => practice_words::REFUSED_NOT_RUNNING,
    }
}

const fn price_words(why: PriceRefusal) -> &'static str {
    match why {
        PriceRefusal::NoContract => w::PRICE_NO_CONTRACT,
        PriceRefusal::NoPrice => w::PRICE_NONE,
        PriceRefusal::Stale => w::PRICE_STALE,
    }
}

/// The instruments to offer: the future and the calls and puts at the
/// money, with the one shown first when it is none of them.
fn choices(shown: Instrument, atm: Option<Strike>) -> Vec<Choice> {
    let mut list = vec![(Instrument::NIFTY_FUT, desk::FUTURE.to_owned())];
    if let Some(atm) = atm {
        for kind in [
            flinttrade_core::codes::OptionKind::Call,
            flinttrade_core::codes::OptionKind::Put,
        ] {
            list.push((
                Instrument::option(Underlying::NIFTY, kind, atm),
                format!("{} {}", desk::ATM, words::option_kind(kind)),
            ));
        }
    }
    if !list.iter().any(|(i, _)| *i == shown) {
        list.insert(0, (shown, shown.short()));
    }
    list.into_iter()
        .map(|(instrument, label)| Choice {
            label,
            instrument,
            chosen: instrument == shown,
        })
        .collect()
}

/// NSE's price range for a limit on `instrument`, around `reference`, on
/// `now`'s day: a buy above it or a sell below it is refused. `None` when
/// the rules table gives none.
#[must_use]
pub fn band(
    instrument: Instrument,
    reference: Decimal,
    now: IstDateTime,
) -> Option<(Decimal, Decimal)> {
    let id = if instrument.as_option().is_some() {
        OPTION_BAND_RULE
    } else {
        FUTURE_BAND_RULE
    };
    let row = rule_by_id(id).ok()?;
    if !row.in_force(now.date()) {
        return None;
    }
    let params = PriceBand::of(row).ok()?;
    price_band(reference, &params).ok()
}

fn rupees(price: Decimal) -> String {
    en_in::rupees(price, 2)
}

/// The ticket for `form` in `cx`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build(form: &Form, cx: &Context<'_>) -> TicketView {
    let layout = Layout::of(cx.mode);
    let instrument = form.instrument;
    let book = cx.live.book();
    let contract = book.and_then(|b| b.contract(instrument));
    let lot = contract.as_ref().map(|c| c.lot_size);
    let live = cx.live.order_price(instrument, cx.now);
    let live_snapped = live
        .ok()
        .and_then(|p| round_to_tick(p, TICK, TickRounding::Nearest).ok());
    let mut problems = Vec::new();

    // The lots, held to the gate's limits.
    let lots = read_lots(&form.lots);
    let lots_note = match (lots, form.lots.trim().parse::<u64>()) {
        (Some(held), Ok(typed)) if held == max_lots() && typed > u64::from(held) => {
            Some(w::LOTS_HELD_HIGH.to_owned())
        }
        (Some(MIN_LOTS), Ok(0)) => Some(w::LOTS_HELD_LOW.to_owned()),
        _ => None,
    };
    if lots.is_none() {
        problems.push(w::LOTS_NOT_READ.to_owned());
    }
    let units_count = lots.zip(lot).map(|(l, lot)| u64::from(l) * u64::from(lot));
    let units = match lots {
        Some(l) => w::units(
            &w::lots(&en_in::quantity(i64::from(l)), l == 1),
            &units_count.map_or_else(
                || desk::NO_VALUE.to_owned(),
                |u| en_in::quantity(i64::try_from(u).unwrap_or(i64::MAX)),
            ),
        ),
        None => desk::NO_VALUE.to_owned(),
    };

    // The live price line.
    let live_price = match live {
        Ok(price) => {
            let seen = cx
                .live
                .live_quote(instrument)
                .map_or_else(|| en_in::clock(cx.now), |q| en_in::clock(q.seen_at));
            w::live_price(&rupees(price), &seen)
        }
        Err(why) => price_words(why).to_owned(),
    };

    // The price, the order type and the band, by layout.
    let order_types = order_types(layout, instrument);
    let (order_type, price, price_editable, price_note, priced_at, band_line) = match layout {
        Layout::NoMode | Layout::Practice => {
            // What the gate would build: its contract, its pricing and the
            // live price it would send with.
            let preview = lots.map(|l| {
                let intent = Intent::Trade {
                    instrument,
                    side: form.side,
                    lots: l,
                };
                let order = DeskOrder::new(intent, Source::Button).at_market(form.at_market);
                order_gate::ticket_of(cx.live, &order, cx.now)
            });
            let order_type = match &preview {
                _ if form.at_market => OrderType::Market,
                Some(Ok(t)) => order_type_of(t.pricing),
                _ => practice_order_type(instrument),
            };
            let price = match &preview {
                Some(Ok(t)) => Some(t.price),
                _ => live_snapped,
            };
            let note = match order_type {
                _ if form.at_market => w::LIMIT_PAST_BEST,
                OrderType::Limit => w::LIMIT_AT_LIVE,
                _ => w::MARKET_AT_LIVE,
            };
            (
                order_type,
                price.map(|p| p.to_string()).unwrap_or_default(),
                false,
                note.to_owned(),
                price,
                None,
            )
        }
        Layout::Live => {
            let text = if form.limit.trim().is_empty() {
                live_snapped.map(|p| p.to_string()).unwrap_or_default()
            } else {
                form.limit.clone()
            };
            let limit = if text.trim().is_empty() {
                None
            } else {
                match read_price(&text) {
                    Ok(limit) => Some(limit),
                    Err(why) => {
                        problems.push(why.words().to_owned());
                        None
                    }
                }
            };
            let mut note = w::LIVE_LIMIT.to_owned();
            if let Some(limit) = limit
                && typed_price(&text).is_ok_and(|typed| typed != limit)
            {
                note = format!("{note} {}", w::snapped(&rupees(limit)));
            }
            let known = live.ok().and_then(|p| band(instrument, p, cx.now));
            let band_line = match known {
                Some((low, high)) => {
                    if limit.is_some_and(|l| match form.side {
                        Side::Buy => l > high,
                        Side::Sell => l < low,
                    }) {
                        problems.push(w::OUTSIDE_BAND.to_owned());
                    }
                    Some(w::band(&rupees(low), &rupees(high)))
                }
                None => {
                    problems.push(w::BAND_UNKNOWN.to_owned());
                    None
                }
            };
            (OrderType::Limit, text, true, note, limit, band_line)
        }
    };

    let value = match (units_count, priced_at) {
        (Some(units), Some(price)) => rupees(Decimal::from(units) * price),
        _ => desk::NO_VALUE.to_owned(),
    };

    // The gate's verdict, and the button.
    let side_word = words::side(form.side);
    let (gate, gate_ready, send, send_enabled) = match layout {
        Layout::Live => (
            w::LIVE_LOCKED_REASON.to_owned(),
            false,
            w::LIVE_LOCKED.to_owned(),
            false,
        ),
        Layout::NoMode | Layout::Practice => {
            let practice = layout == Layout::Practice;
            let send = w::send(side_word, practice);
            match order(form, cx.mode) {
                Ok(o) => {
                    let priced = order_gate::ticket_of(cx.live, &o, cx.now)
                        .map(|ticket| ticket.against(cx.held, 0));
                    match order_gate::preview(&o, cx.mode, cx.check, priced, cx.halt) {
                        Ok(_) => (w::READY.to_owned(), true, send, true),
                        Err(why) => (ready_words(why).to_owned(), false, send, true),
                    }
                }
                Err(_) => (w::LOTS_NOT_READ.to_owned(), false, send, false),
            }
        }
    };

    TicketView {
        layout,
        mode: cx.mode.map_or(top_bar::NO_MODE, words::mode),
        instrument: instrument.symbol(),
        choices: choices(instrument, cx.live.atm_strike(Underlying::NIFTY)),
        contract: contract.map_or_else(
            || w::CONTRACT_NOT_NAMED.to_owned(),
            |c| w::contract(&c.symbol, &en_in::quantity(i64::from(c.lot_size))),
        ),
        side: form.side,
        product: format!(
            "{} · {}",
            words::product(PRODUCT),
            words::product_detail(PRODUCT)
        ),
        order_types,
        order_type,
        lots: form.lots.clone(),
        units,
        lots_note,
        price,
        price_editable,
        price_note,
        live_price,
        band: band_line,
        value,
        note: form.note.clone(),
        note_reset: form.note_reset,
        problems,
        gate,
        gate_ready,
        send,
        send_enabled,
        outcome: cx.last.map(outcome_line),
    }
}

#[cfg(test)]
mod tests;
