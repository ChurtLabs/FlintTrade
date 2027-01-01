//! The order ticket's view model: one order at a time, in the mode the
//! desk is in.
//!
//! The ticket shows the desk's mode and never changes it: the mode changes
//! only from the Mode chip in the top bar. Its layout follows the mode
//! ([`Layout`]):
//!
//! - **Practice** (and no mode, which lays out the same): product MIS
//!   (intraday), or CNC (delivery) for a share and NRML (carry forward) for
//!   a contract; a future or a share at MARKET
//!   at the live price, or at a LIMIT the user sets; an option as a LIMIT at
//!   the live price, prefilled, or at the user's own. These are exactly what the order
//!   gate's [`order_gate::ticket_for`] builds, and the ticket shows the
//!   [`crate::practice_order::Ticket`] it would build, so what the ticket shows is what the gate
//!   sends. The gate's verdict is shown before sending, from
//!   [`order_gate::preview`], the gate's own checks.
//! - **Live**: a LIMIT within the exchange's price band, never MARKET, for
//!   the account picked for Live. While Live is locked it sends nothing:
//!   [`intent`] refuses it, its button is disabled, and the gate refuses it
//!   as well.
//!
//! Sending builds an [`Intent`] only. The desk hands it to its one order
//! function (the desk's `order_gate::submit`), which decides and sends;
//! nothing here talks to the engine. The outcome line reads the gate's
//! journal line for the ticket's last order, with the journal's own
//! headings (Refused, Sent, Filled, Resting, Not known).
//!
//! Money is exact [`Decimal`]: a typed limit is read as a decimal and moved
//! to the contract's own price step by `flinttrade-core`'s tick rounding (as
//! typed while the engine has not named one), and lots, or shares, are held
//! to the gate's limits by [`order_gate::read_of`] and
//! [`order_gate::clamp_of`]. Times are IST and the words en-IN.

use std::str::FromStr as _;

use flinttrade_core::{
    Decimal,
    codes::{Exchange, Mode, OptionKind, OrderType, Product, Side},
    instrument::commodity::Ending,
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
    words::{
        self, chart_orders as chart_words, crypto as crypto_words, desk, go_live,
        live_order as live_words, practice as practice_words, ticket as w, top_bar,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    exits::{ExitProblem, Exits},
    instrument::Instrument,
    live::prices::{LivePrices, PriceRefusal},
    live_account::LiveAccount,
    order_gate::{
        self, DeskOrder, Entry, Halt, Intent, MIN_LOTS, Refusal, Source, clamp_of, most_of,
        read_note, read_of,
    },
    orders_view::{self, Tone},
    practice_order::{PRODUCT, Pricing, limit_way},
    underlying::Underlying,
};

/// The products a ticket offers for `instrument`: intraday, and the one it
/// is kept in past today: delivery for a share, carry forward for a contract.
#[must_use]
pub fn products(instrument: Instrument) -> Vec<Product> {
    if instrument.as_share().is_some() {
        vec![Product::Mis, Product::Cnc]
    } else {
        vec![PRODUCT, Product::Nrml]
    }
}

/// The order-rules row that gives the exchange's price range for a limit on
/// `instrument`; `None` for a share, whose range is its day's circuit, and
/// for a commodity or a currency, whose range is not known here.
fn band_rule(instrument: Instrument) -> Option<&'static str> {
    let on = instrument.written_on()?;
    if on.commodity().is_some() {
        return None;
    }
    let bse = matches!(on.as_str(), "SENSEX" | "BANKEX");
    Some(match (instrument.as_option().is_some(), bse) {
        (true, false) => "nse-limit-price-protection-options",
        (true, true) => "bse-limit-price-protection",
        (false, true) => "bse-lpp-index-futures",
        (false, false) if on.is_index() => "nse-limit-price-protection-index-futures",
        (false, false) => "nse-limit-price-protection-futures",
    })
}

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
    /// Live: a limit within the price band.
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
    /// The limit, as typed. Empty: the live price.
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
    /// At a limit, for a future or a share in Practice, which go at the
    /// market otherwise. Never saved.
    #[serde(default)]
    pub at_limit: bool,
    /// It is kept past today: a share for delivery, a contract carried
    /// forward.
    #[serde(default)]
    pub delivery: bool,
    /// The Live layout's stop-loss, as typed. Never saved, as the target and
    /// the step are not: they belong to this order.
    #[serde(default)]
    pub stop: String,
    /// The Live layout's target, as typed.
    #[serde(default)]
    pub target: String,
    /// The step in which the stop follows the price, as typed.
    #[serde(default)]
    pub trail: String,
}

/// One of the fields of what goes with an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitField {
    /// The stop-loss.
    Stop,
    /// The target.
    Target,
    /// The step in which the stop follows the price.
    Trail,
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
            at_limit: false,
            delivery: false,
            stop: String::new(),
            target: String::new(),
            trail: String::new(),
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
            form.lots = clamp_of(form.instrument, l).to_string();
        }
        form.delivery = saved.get("delivery").and_then(Value::as_bool) == Some(true);
        form
    }

    /// What the ticket saves.
    #[must_use]
    pub fn to_saved(&self) -> Value {
        serde_json::json!({
            "instrument": self.instrument,
            "side": self.side,
            "lots": read_of(self.instrument, &self.lots).unwrap_or(MIN_LOTS),
            "delivery": self.delivery,
        })
    }

    /// Picks `instrument`. A typed limit and the note belonged to the last
    /// one, so they go, and so does the count between lots and shares.
    /// Returns whether anything changed.
    pub fn pick(&mut self, instrument: Instrument) -> bool {
        if self.instrument == instrument {
            return false;
        }
        if self.instrument.as_share().is_some() != instrument.as_share().is_some() {
            self.lots = MIN_LOTS.to_string();
            self.delivery = false;
        }
        self.instrument = instrument;
        self.limit.clear();
        self.drop_exits();
        self.at_market = false;
        self.at_limit = false;
        self.drop_note();
        true
    }

    /// Empties the stop-loss, the target and the step.
    pub fn drop_exits(&mut self) {
        self.stop.clear();
        self.target.clear();
        self.trail.clear();
    }

    /// Whether a stop or a target can go with this order. Delivery shares
    /// sold are gone: nothing is left to protect.
    #[must_use]
    pub fn takes_exits(&self) -> bool {
        self.side == Side::Buy || self.product() != Product::Cnc
    }

    /// `field` as typed. Returns whether it changed.
    pub fn set_exit(&mut self, field: ExitField, text: &str) -> bool {
        let text = typed(text);
        let kept = match field {
            ExitField::Stop => &mut self.stop,
            ExitField::Target => &mut self.target,
            ExitField::Trail => &mut self.trail,
        };
        let changed = *kept != text;
        *kept = text;
        changed
    }

    /// The stop-loss, the target and the step as typed, for a broker that
    /// takes them all with an order (`whole`) or only one of the first two.
    ///
    /// # Errors
    ///
    /// Why they can't go with the order.
    pub fn exits(&self, whole: bool) -> Result<Exits, ExitProblem> {
        if !self.takes_exits() {
            return Ok(Exits::default());
        }
        let read = |text: &str| {
            if text.trim().is_empty() {
                return Ok(None);
            }
            read_price(text, None)
                .map(Some)
                .map_err(|_| ExitProblem::NotRead)
        };
        let exits = Exits {
            stop: read(&self.stop)?,
            target: read(&self.target)?,
            trail: read(&self.trail)?,
            stop_gap: None,
        };
        exits.taken(whole).map(|()| exits)
    }

    /// The stop-loss and the target as typed, for Practice, where FlintTrade
    /// watches both and no stop follows the price.
    ///
    /// # Errors
    ///
    /// That one does not read.
    pub fn practice_exits(&self) -> Result<Exits, ExitProblem> {
        let whole = Self {
            trail: String::new(),
            ..self.clone()
        };
        whole.exits(true)
    }

    fn drop_note(&mut self) {
        self.note.clear();
        self.note_reset = self.note_reset.wrapping_add(1);
    }

    /// The order went to the engine: its note went with it, and the next
    /// order needs a reason of its own. MARKET picked for an option was for
    /// that order only. A limit the user picked or typed stays, so a second
    /// press never goes at a price they did not ask for.
    pub fn sent(&mut self) {
        self.at_market = false;
        self.drop_exits();
        self.drop_note();
    }

    /// Picks the order type at `index` of [`order_types`]. Returns whether
    /// it changed.
    pub fn set_order_type(&mut self, layout: Layout, index: usize) -> bool {
        let Some(&kind) = order_types(layout, self.instrument).get(index) else {
            return false;
        };
        let usual = practice_order_type(self.instrument);
        let other = layout != Layout::Live && kind != usual;
        let now = (
            other && kind == OrderType::Market,
            other && kind == OrderType::Limit,
        );
        let changed = now != (self.at_market, self.at_limit);
        (self.at_market, self.at_limit) = now;
        if changed {
            self.limit.clear();
        }
        changed
    }

    /// The limit the user set for an order in `layout`, moved to `step`:
    /// `None` when it goes at the live price or at the market.
    fn own_limit(
        &self,
        layout: Layout,
        step: Option<Decimal>,
    ) -> Option<Result<Decimal, PriceProblem>> {
        let option = self.instrument.as_option().is_some();
        let takes = layout == Layout::Live || self.at_limit || (option && !self.at_market);
        let set = self.at_limit || !self.limit.trim().is_empty();
        (takes && set).then(|| read_limit(&self.limit, self.side, step))
    }

    /// The product this order goes in.
    #[must_use]
    pub const fn product(&self) -> Product {
        match (self.delivery, self.instrument) {
            (false, _) => PRODUCT,
            (true, Instrument::Share(_)) => Product::Cnc,
            (true, _) => Product::Nrml,
        }
    }

    /// Picks the product at `index` of [`products`]. Returns whether it
    /// changed.
    pub fn set_product(&mut self, index: usize) -> bool {
        let Some(&product) = products(self.instrument).get(index) else {
            return false;
        };
        let changed = self.product() != product;
        self.delivery = product != PRODUCT;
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
        let now = read_of(self.instrument, &self.lots).unwrap_or(MIN_LOTS);
        let next = clamp_of(self.instrument, i64::from(now).saturating_add(by));
        self.set_lots(&next.to_string())
    }

    /// The limit as typed. Returns whether it changed.
    pub fn set_limit(&mut self, text: &str) -> bool {
        let text = typed(text);
        let changed = self.limit != text;
        self.limit = text;
        changed
    }

    /// The fields as they will go, once the user leaves them: the lots held
    /// to the gate's limits and the limit moved to the contract's price
    /// `step`. A field that does not read is left as typed, for the user to
    /// see and fix.
    pub fn settle(&mut self, step: Option<Decimal>) -> bool {
        let mut changed = false;
        if let Some(lots) = read_of(self.instrument, &self.lots) {
            changed |= self.set_lots(&lots.to_string());
        }
        if let Ok(limit) = read_limit(&self.limit, self.side, step) {
            changed |= self.set_limit(&limit.to_string());
        }
        for field in [&mut self.stop, &mut self.target, &mut self.trail] {
            if let Ok(price) = read_price(field, step) {
                let price = price.to_string();
                changed |= *field != price;
                *field = price;
            }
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
/// allowed, moved to the nearest whole `step` (a price half way between two
/// goes up) and written with the step's places. With no step known it stays
/// as typed.
///
/// # Errors
///
/// Why it is not a limit.
pub fn read_price(text: &str, step: Option<Decimal>) -> Result<Decimal, PriceProblem> {
    read_on(text, step, TickRounding::Nearest)
}

/// [`read_price`] for a limit on `side`: moved to a whole `step` that is no
/// worse than what was typed, down for a buy and up for a sell.
///
/// # Errors
///
/// Why it is not a limit.
pub fn read_limit(text: &str, side: Side, step: Option<Decimal>) -> Result<Decimal, PriceProblem> {
    read_on(text, step, limit_way(side))
}

/// A typed price, moved the given `way` to a whole `step`.
fn read_on(text: &str, step: Option<Decimal>, way: TickRounding) -> Result<Decimal, PriceProblem> {
    let price = typed_price(text)?;
    if price <= Decimal::ZERO {
        return Err(PriceProblem::NotPositive);
    }
    let Some(step) = step else {
        return Ok(price);
    };
    let mut snapped = round_to_tick(price, step, way).map_err(|_| PriceProblem::NotRead)?;
    if snapped <= Decimal::ZERO {
        return Err(PriceProblem::NotPositive);
    }
    // Rupees are written with their paise: 24250.10 on a step of 0.1.
    if snapped.scale() < 2 {
        snapped.rescale(2);
    }
    Ok(snapped)
}

/// A typed price as written, before it moves to the price step.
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
/// option, MARKET for a future or a share. The same rule as
/// [`crate::practice_order::Ticket::new`].
#[must_use]
pub const fn practice_order_type(instrument: Instrument) -> OrderType {
    if instrument.as_option().is_some() {
        OrderType::Limit
    } else {
        OrderType::Market
    }
}

/// The order types a layout offers for `instrument`, the usual one first: in
/// Practice a LIMIT or at the market, and in Live a LIMIT only.
#[must_use]
pub fn order_types(layout: Layout, instrument: Instrument) -> Vec<OrderType> {
    match layout {
        Layout::Live => vec![OrderType::Limit],
        Layout::NoMode | Layout::Practice if instrument.as_option().is_some() => {
            vec![OrderType::Limit, OrderType::Market]
        }
        Layout::NoMode | Layout::Practice => vec![OrderType::Market, OrderType::Limit],
    }
}

const fn order_type_of(pricing: Pricing) -> OrderType {
    match pricing {
        Pricing::Market => OrderType::Market,
        Pricing::Limit => OrderType::Limit,
        Pricing::Stop => OrderType::StopLimit,
    }
}

/// Why the ticket has no order to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    /// Live is locked: the ticket sends nothing in Live.
    LiveLocked,
    /// The Live limit does not read as a price.
    Limit(PriceProblem),
    /// The lots do not read as a whole number.
    Lots,
    /// The stop-loss or the target can't go with it.
    Exits(ExitProblem),
}

/// The order `form` asks for, for the gate, in `mode`. In Live there is
/// none unless `live_open`, whatever the form says.
///
/// # Errors
///
/// Why there is no order to send.
pub fn intent(form: &Form, mode: Option<Mode>, live_open: bool) -> Result<Intent, Block> {
    if mode == Some(Mode::Live) && !live_open {
        return Err(Block::LiveLocked);
    }
    let lots = read_of(form.instrument, &form.lots).ok_or(Block::Lots)?;
    Ok(Intent::Trade {
        instrument: form.instrument,
        side: form.side,
        lots,
    })
}

/// [`intent`] as a desk order from a button, with the stop-loss and target
/// typed. `whole` says whether the broker takes both.
///
/// # Errors
///
/// Why there is no order to send.
pub fn order(
    form: &Form,
    mode: Option<Mode>,
    live_open: bool,
    whole: bool,
) -> Result<DeskOrder, Block> {
    let live = mode == Some(Mode::Live);
    let intent = intent(form, mode, live_open)?;
    // The gate moves it to the contract's step.
    let limit = form
        .own_limit(Layout::of(mode), None)
        .transpose()
        .map_err(Block::Limit)?;
    let exits = if live {
        form.exits(whole)
    } else {
        form.practice_exits()
    }
    .map_err(Block::Exits)?;
    Ok(DeskOrder::new(intent, Source::Button)
        .with_note(&form.note)
        .at_market(form.at_market && !live)
        .at_limit(limit)
        .for_product(form.product())
        .with_exits(exits))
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

/// `lots` of `instrument`, counted: `2 lots`, `40 shares`.
#[must_use]
pub fn count(instrument: Instrument, lots: u32) -> String {
    let text = en_in::quantity(i64::from(lots));
    if instrument.as_share().is_some() {
        w::shares(&text, lots == 1)
    } else {
        w::lots(&text, lots == 1)
    }
}

/// The ticket's last order, from its journal line.
#[must_use]
pub fn outcome_line(entry: &Entry) -> OutcomeLine {
    let lots = count(entry.instrument, entry.lots);
    OutcomeLine {
        heading: orders_view::outcome_word(&entry.outcome),
        what: w::last_order(
            words::side(entry.side),
            &lots,
            &entry.instrument.symbol(),
            &en_in::clock(entry.placed),
        ),
        detail: entry.outcome.words(entry.mode),
        tone: orders_view::tone(&entry.outcome),
    }
}

/// The Live layout's stop-loss and target fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExitsView {
    /// The stop-loss field's text.
    pub stop: String,
    /// The target field's text.
    pub target: String,
    /// The step field's text; `None` for a broker whose stop does not follow
    /// the price.
    pub trail: Option<String>,
    /// What becomes of them once the order is sent.
    pub note: &'static str,
}

/// What the ticket shows, worded and ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketView {
    /// How it is laid out.
    pub layout: Layout,
    /// The desk's mode: `Practice`, `No mode`.
    pub mode: &'static str,
    /// Whether this desk may trade in Live.
    pub live_open: bool,
    /// The strip under the mode, heading and detail: that Live is locked,
    /// or, in Live, the account and that the money is real. Empty for none.
    pub live: (String, String),
    /// The instrument: `NIFTY 26,000 CE`.
    pub instrument: String,
    /// The instruments it offers to switch to.
    pub choices: Vec<Choice>,
    /// The contract and its lot, or that it is not named yet.
    pub contract: String,
    /// Buy or sell.
    pub side: Side,
    /// The products it offers.
    pub products: Vec<Product>,
    /// The product it uses.
    pub product: Product,
    /// The order types this layout offers.
    pub order_types: Vec<OrderType>,
    /// The order type it uses.
    pub order_type: OrderType,
    /// Whether it counts shares rather than lots.
    pub shares: bool,
    /// The lots field's text.
    pub lots: String,
    /// The lots and units: `2 lots · 130 units`, or `40 shares`.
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
    /// What becomes of a commodity that ends in goods.
    pub delivery: Option<&'static str>,
    /// The Live layout's price band, when known.
    pub band: Option<String>,
    /// The stop-loss and target to send with the order.
    pub exits: Option<ExitsView>,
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
    /// Whether this desk may trade in Live ([`crate::LIVE_OPEN`]).
    pub live_open: bool,
    /// The account Live orders go to, when one is signed in.
    pub account: Option<&'a LiveAccount>,
    /// The engine's word on the session now: Practice's in Practice, Live's
    /// in Live.
    pub check: Result<(), Blocked>,
    /// What stops a new order in this mode, if anything
    /// ([`order_gate::Account::holds`]).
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
        Refusal::NoAccount => live_words::NO_ACCOUNT,
        Refusal::ChartInLive => chart_words::PRACTICE_ONLY,
        Refusal::PairInLive => live_words::NO_PAIR,
        Refusal::CryptoInLive => crypto_words::REFUSED_LIVE,
        Refusal::CryptoCount => crypto_words::REFUSED_COUNT,
        Refusal::CryptoPrice => crypto_words::REFUSED_PRICE,
        Refusal::Lots(_) => desk::REFUSED_LOTS,
        Refusal::Shares(_) => desk::REFUSED_SHARES,
        Refusal::Halted(Halt::KillSwitch) => desk::REFUSED_KILL_SWITCH,
        Refusal::Halted(Halt::Breaker) => desk::REFUSED_BREAKER,
        Refusal::Practice(why) => why.words(),
        Refusal::Price(why) => price_words(why),
        Refusal::Exits(why) => why.words(),
        Refusal::NotRunning => practice_words::REFUSED_NOT_RUNNING,
    }
}

const fn price_words(why: PriceRefusal) -> &'static str {
    match why {
        PriceRefusal::NoContract => w::PRICE_NO_CONTRACT,
        PriceRefusal::NoPrice => w::PRICE_NONE,
        PriceRefusal::Stale => w::PRICE_STALE,
        PriceRefusal::NoStep => w::PRICE_NO_STEP,
    }
}

/// The instruments to offer on what `shown` is written on: the share
/// itself, the future, and the call and the put at the listed strike nearest
/// the money, each once the engine has named it; with the one shown first
/// when it is none of them.
fn choices(shown: Instrument, live: &LivePrices) -> Vec<Choice> {
    let mut list = Vec::new();
    let named = |i: Instrument| live.book().is_some_and(|book| book.id(i).is_some());
    if let Some(on) = shown.underlying() {
        if let Some(share) = on.share() {
            let share = Instrument::Share(share);
            if share == shown || named(share) {
                list.push((share, share.short()));
            }
        }
        let future = Instrument::future(on);
        if future == Instrument::NIFTY_FUT || named(future) {
            list.push((future, desk::FUTURE.to_owned()));
        }
        if let Some(atm) = live.atm_strike(on) {
            for kind in [OptionKind::Call, OptionKind::Put] {
                let option = Instrument::option(on, kind, atm);
                if named(option) {
                    list.push((
                        option,
                        format!("{} {}", desk::ATM, words::option_kind(kind)),
                    ));
                }
            }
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

/// The exchange's price range for a limit on `instrument`, around `reference`, on
/// `now`'s day: a buy above it or a sell below it is refused. `None` when
/// the rules table gives none.
#[must_use]
pub fn band(
    instrument: Instrument,
    reference: Decimal,
    now: IstDateTime,
) -> Option<(Decimal, Decimal)> {
    let row = rule_by_id(band_rule(instrument)?).ok()?;
    if !row.in_force(now.date()) {
        return None;
    }
    let params = PriceBand::of(row).ok()?;
    price_band(reference, &params).ok()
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
    let step = contract.as_ref().and_then(|c| c.price_step);
    let places = contract
        .as_ref()
        .map_or(2, |c| en_in::places_on(c.exchange));
    let rupees = |price: Decimal| en_in::rupees(price, places.max(en_in::price_places(price)));
    let shares = instrument.as_share().is_some();
    let commodity = instrument.written_on().and_then(Underlying::commodity);
    let live = cx.live.order_price(instrument, cx.now);
    let live_snapped = live
        .ok()
        .and_then(|p| step.map_or(Some(p), |s| round_to_tick(p, s, TickRounding::Nearest).ok()));
    let mut problems = Vec::new();

    // The lots, held to the gate's limits.
    let lots = read_of(instrument, &form.lots);
    let (held_high, held_low, not_read) = if shares {
        (w::SHARES_HELD_HIGH, w::SHARES_HELD_LOW, w::SHARES_NOT_READ)
    } else {
        (w::LOTS_HELD_HIGH, w::LOTS_HELD_LOW, w::LOTS_NOT_READ)
    };
    let lots_note = match (lots, form.lots.trim().parse::<u64>()) {
        (Some(held), Ok(typed)) if held == most_of(instrument) && typed > u64::from(held) => {
            Some(held_high.to_owned())
        }
        (Some(MIN_LOTS), Ok(0)) => Some(held_low.to_owned()),
        _ => None,
    };
    if lots.is_none() {
        problems.push(not_read.to_owned());
    }
    let units_count = lots.zip(lot).map(|(l, lot)| u64::from(l) * u64::from(lot));
    let units = match lots {
        Some(l) if shares => count(instrument, l),
        // Its units are what the price is for, not goods.
        Some(l) if let Some(one) = commodity => w::lots_of(&count(instrument, l), one.lot),
        Some(l) => w::units(
            &count(instrument, l),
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
            let own = form.own_limit(layout, step);
            let order_type = match &preview {
                _ if form.at_market => OrderType::Market,
                _ if form.at_limit => OrderType::Limit,
                Some(Ok(t)) => order_type_of(t.pricing),
                _ => practice_order_type(instrument),
            };
            let price = match (own, &preview) {
                (Some(limit), _) => limit.ok(),
                (None, Some(Ok(t))) => Some(t.price),
                _ => live_snapped,
            };
            let mut note = match order_type {
                _ if form.at_market => w::LIMIT_PAST_BEST,
                _ if own.is_some() => w::LIMIT_YOURS,
                OrderType::Limit => w::LIMIT_AT_LIVE,
                _ => w::MARKET_AT_LIVE,
            }
            .to_owned();
            if let Some(Err(why)) = own {
                problems.push(why.words().to_owned());
            }
            if let (Some(Ok(limit)), Some(step)) = (own, step)
                && typed_price(&form.limit).is_ok_and(|typed| typed != limit)
            {
                note = format!("{note} {}", w::snapped(&rupees(limit), &rupees(step)));
            }
            let text = if own.is_some() {
                form.limit.clone()
            } else {
                price.map(|p| p.to_string()).unwrap_or_default()
            };
            let editable = order_type == OrderType::Limit;
            (order_type, text, editable, note, price, None)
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
                match read_limit(&text, form.side, step) {
                    Ok(limit) => Some(limit),
                    Err(why) => {
                        problems.push(why.words().to_owned());
                        None
                    }
                }
            };
            let mut note = if cx.live_open {
                live_words::LIMIT_NOTE
            } else {
                w::LIVE_LIMIT
            }
            .to_owned();
            if let (Some(limit), Some(step)) = (limit, step)
                && typed_price(&text).is_ok_and(|typed| typed != limit)
            {
                note = format!("{note} {}", w::snapped(&rupees(limit), &rupees(step)));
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
                // A share's range is its day's circuit, which the engine
                // checks.
                None => {
                    if !shares && commodity.is_none() && live.is_ok() {
                        problems.push(w::BAND_UNKNOWN.to_owned());
                    }
                    None
                }
            };
            (OrderType::Limit, text, true, note, limit, band_line)
        }
    };

    let whole = cx.account.is_some_and(|account| account.whole);
    let in_live = layout == Layout::Live;
    let exits = form.takes_exits().then(|| {
        let read = if in_live {
            form.exits(whole)
        } else {
            form.practice_exits()
        };
        if let Err(why) = read {
            problems.push(why.words().to_owned());
        }
        ExitsView {
            stop: form.stop.clone(),
            target: form.target.clone(),
            trail: (in_live && whole).then(|| form.trail.clone()),
            note: match read {
                Ok(exits) if !in_live && !exits.is_none() => w::EXITS_WATCHED,
                _ if !in_live => w::EXITS_PRACTICE,
                Ok(exits) if exits.trail.is_some() => w::EXITS_TRAIL,
                Ok(exits) if exits.both() => w::EXITS_BOTH,
                Ok(exits) if !exits.is_none() => w::EXITS_ONE,
                _ if whole => w::EXITS_WHOLE,
                _ => w::EXITS_EITHER,
            },
        }
    });

    let value = match (units_count, priced_at) {
        (Some(units), Some(price)) => en_in::rupees(Decimal::from(units) * price, 2),
        _ => desk::NO_VALUE.to_owned(),
    };

    // The gate's verdict, and the button.
    let side_word = words::side(form.side);
    let (gate, gate_ready, send, send_enabled) = match layout {
        Layout::Live if !cx.live_open => (
            w::LIVE_LOCKED_REASON.to_owned(),
            false,
            w::LIVE_LOCKED.to_owned(),
            false,
        ),
        Layout::Live if let Some(one) = commodity => (
            if one.exchange == Exchange::Cds {
                w::NO_LIVE_CURRENCY
            } else {
                w::NO_LIVE_COMMODITY
            }
            .to_owned(),
            false,
            live_words::send(side_word),
            false,
        ),
        Layout::Live => {
            let send = live_words::send(side_word);
            match order(form, cx.mode, true, whole) {
                Ok(o) => {
                    let to = cx.account.map(|account| &account.id);
                    let priced = order_gate::live_ticket_of(cx.live, &o, to, cx.now);
                    match order_gate::decide(true, &o, cx.mode, cx.check, priced, cx.halt) {
                        Ok(_) => (w::READY_LIVE.to_owned(), true, send, true),
                        Err(why) => (ready_words(why).to_owned(), false, send, true),
                    }
                }
                Err(Block::Limit(why)) => (why.words().to_owned(), false, send, false),
                Err(Block::Exits(why)) => (why.words().to_owned(), false, send, false),
                Err(_) => (not_read.to_owned(), false, send, false),
            }
        }
        Layout::NoMode | Layout::Practice => {
            let practice = layout == Layout::Practice;
            let send = w::send(side_word, practice);
            match order(form, cx.mode, false, whole) {
                Ok(o) => {
                    let priced = order_gate::ticket_of(cx.live, &o, cx.now)
                        .map(|ticket| ticket.against(cx.held, 0));
                    match order_gate::preview(&o, cx.mode, cx.check, priced, cx.halt) {
                        Ok(_) => (w::READY.to_owned(), true, send, true),
                        Err(why) => (ready_words(why).to_owned(), false, send, true),
                    }
                }
                Err(Block::Limit(why)) => (why.words().to_owned(), false, send, false),
                Err(_) => (not_read.to_owned(), false, send, false),
            }
        }
    };

    TicketView {
        layout,
        mode: cx.mode.map_or(top_bar::NO_MODE, words::mode),
        live_open: cx.live_open,
        live: match (cx.live_open, layout, cx.account) {
            (false, ..) => (w::LIVE_LOCKED.to_owned(), w::LIVE_LOCKED_REASON.to_owned()),
            (true, Layout::Live, Some(to)) => (
                go_live::ENTERED.to_owned(),
                live_words::real_money(&to.name),
            ),
            (true, Layout::Live, None) => (
                go_live::ENTERED.to_owned(),
                live_words::NO_ACCOUNT.to_owned(),
            ),
            (true, ..) => (String::new(), String::new()),
        },
        instrument: instrument.symbol(),
        choices: choices(instrument, cx.live),
        contract: contract.map_or_else(
            || w::CONTRACT_NOT_NAMED.to_owned(),
            |c| {
                if shares {
                    let named = w::share(&c.symbol, c.exchange);
                    let company = instrument.as_share().and_then(|s| book?.company(s));
                    company.map_or(named.clone(), |company| format!("{named} · {company}"))
                } else if let Some(one) = commodity {
                    w::contract(&c.symbol, one.lot)
                } else {
                    w::contract(&c.symbol, &en_in::quantity(i64::from(c.lot_size)))
                }
            },
        ),
        side: form.side,
        products: products(instrument),
        product: form.product(),
        order_types,
        order_type,
        shares,
        lots: form.lots.clone(),
        units,
        lots_note,
        price,
        price_editable,
        price_note,
        live_price,
        delivery: commodity
            .is_some_and(|one| {
                instrument.is_future() && matches!(one.ending, Ending::Delivery { .. })
            })
            .then_some(w::BEFORE_DELIVERY),
        band: band_line,
        exits,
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
