//! The eight forms the models pass to each other and to the gate.
//!
//! The models never talk to each other. Each fills in one form, which carries
//! the time its facts were known, the exact version that made it and the
//! [`id`] of the form before it, so a wrong answer can be traced to the model
//! that gave it. Skipped candidates are kept too: without them a chooser
//! would only ever learn from the trades it liked.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::Date;

time::serde::format_description!(iso_day, Date, "[year]-[month]-[day]");

/// The name of exactly this form: the SHA-256 of its JSON.
///
/// # Panics
///
/// Never: the forms hold nothing JSON cannot.
#[must_use]
pub fn id(form: &impl Serialize) -> String {
    let text = serde_json::to_vec(form).expect("a form is plain data");
    Sha256::digest(text)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// How careful the day asks a trader to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Nothing planned that usually moves prices.
    Usual,
    /// Something planned that may.
    Raised,
    /// Something planned or happening that often does.
    High,
}

/// A stretch of the day without new trades.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pause {
    /// From this moment.
    pub from: IstDateTime,
    /// Until just before this one.
    pub until: IstDateTime,
    /// The symbols it covers; none means every one.
    pub symbols: Vec<String>,
    /// Why, in the reader's words. Text for a person, never an instruction.
    pub reason: String,
    /// The ids of the news or calendar entries it rests on.
    pub sources: Vec<String>,
}

/// The day brief: from the reader to the gate and the user. It can only make
/// the day quieter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    /// The reader's exact version.
    pub version: String,
    /// The trading day, `2026-12-29`.
    #[serde(with = "iso_day")]
    pub day: Date,
    /// When its answer came. It is not known before then.
    pub known_at: IstDateTime,
    /// How careful to be.
    pub risk: Risk,
    /// A few sentences for the user.
    pub summary: String,
    /// When not to open trades.
    pub pauses: Vec<Pause>,
    /// The approved playbooks that may run today.
    pub playbooks: Vec<String>,
}

/// How much a price will move: from the forecaster to the chooser. It never
/// says which way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Forecast {
    /// The forecaster's exact version.
    pub version: String,
    /// What it is about.
    pub symbol: String,
    /// The day it is about, `2026-12-29`.
    #[serde(with = "iso_day")]
    pub day: Date,
    /// 0 for the whole day, else which of the day's moments it starts from.
    pub moment: usize,
    /// When the last price it used was known.
    pub known_at: IstDateTime,
    /// The expected sum of squared returns until the close.
    pub variance: f64,
    /// The expected highest less lowest price until the close, as a share of
    /// the price.
    pub range: f64,
    /// A range only one day in ten stays under.
    pub range_low: f64,
    /// A range only one day in ten passes.
    pub range_high: f64,
    /// The range that counts as a big move: one day in five passed it.
    pub big_move: f64,
    /// The odds of passing it, from 0 to 1.
    pub big_move_odds: f64,
}

/// A trade a playbook would make: from the playbook to the chooser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Candidate {
    /// The playbook.
    pub playbook: String,
    /// The playbook's exact version.
    pub version: String,
    /// What it would trade.
    pub symbol: String,
    /// Buy or sell.
    pub side: Side,
    /// The price it would enter at.
    pub entry: Decimal,
    /// Where it would get out if wrong. A candidate without one is skipped.
    pub stop: Option<Decimal>,
    /// The expected cost of getting in and out, as a share of the price.
    pub cost: Decimal,
    /// When the last price it used was known.
    pub known_at: IstDateTime,
}

/// Why a candidate was skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skip {
    /// It names no stop, or one on the wrong side of the entry.
    NoStop,
    /// A reader is switched on and there is no brief for the day.
    NoBrief,
    /// The brief switched the playbook off for the day.
    PlaybookOff,
    /// The brief, or the event calendar, says to wait.
    Paused,
    /// There is no forecast for this symbol and day.
    NoForecast,
    /// The chooser gave no answer, or gave it too late.
    NoAnswer,
    /// The answer was not about this candidate, or its odds are not odds.
    BadAnswer,
    /// The chooser does not expect it to pay its costs.
    NotWorthIt,
}

/// Take or skip: from the chooser to the limits. Taking is a wish. The user's
/// limits, the order gate and the stop button still decide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// The chooser's exact version.
    pub version: String,
    /// The [`id`] of the candidate.
    pub candidate: String,
    /// The [`id`] of the forecast it used.
    pub forecast: Option<String>,
    /// The [`id`] of the brief it used.
    pub brief: Option<String>,
    /// When it was made.
    pub at: IstDateTime,
    /// Why it was skipped; `None` to take it.
    pub skip: Option<Skip>,
    /// The odds the trade makes money after costs, where the chooser
    /// answered.
    pub odds: Option<f64>,
}

impl Decision {
    /// Whether to take the trade.
    #[must_use]
    pub const fn take(&self) -> bool {
        self.skip.is_none()
    }
}

/// A taken trade as an order for the gate, which places it or refuses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrderRequest {
    /// The [`id`] of the decision.
    pub decision: String,
    /// What to trade.
    pub symbol: String,
    /// Buy or sell.
    pub side: Side,
    /// The limit price.
    pub limit: Decimal,
    /// Where to get out if wrong.
    pub stop: Decimal,
    /// Always one lot.
    pub lots: u32,
    /// The order's note, filled from recorded facts. No model writes it, so
    /// none can talk its way past the check that reads it.
    pub note: String,
}

impl OrderRequest {
    /// The order for a decision to take `candidate`. `None` when the decision
    /// is to skip, is about something else, or the stop is missing.
    #[must_use]
    pub fn of(decision: &Decision, candidate: &Candidate, forecast: &Forecast) -> Option<Self> {
        let about = decision.candidate == id(candidate)
            && decision.forecast.as_deref() == Some(id(forecast).as_str());
        if !decision.take() || !about {
            return None;
        }
        let (stop, odds) = (candidate.stop?, decision.odds?);
        let percent = |share: f64| share * 100.0;
        Some(Self {
            decision: id(decision),
            symbol: candidate.symbol.clone(),
            side: candidate.side,
            limit: candidate.entry,
            stop,
            lots: 1,
            note: format!(
                "Playbook {}, version {}. Enter at {}, stop at {}. Expected range to the \
                 close {:.2}%, with {:.0}% odds of a big move. Odds of a gain after costs {:.0}%.",
                candidate.playbook,
                candidate.version,
                candidate.entry,
                stop,
                percent(forecast.range),
                percent(forecast.big_move_odds),
                percent(odds),
            ),
        })
    }
}

/// What came of a candidate, taken or not: the record models learn from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    /// The [`id`] of the decision.
    pub decision: String,
    /// Whether the trade was made. When it was not, the figures say what it
    /// would have done.
    pub made: bool,
    /// The price it entered at.
    pub entry: Decimal,
    /// The price it left at.
    pub exit: Decimal,
    /// Charges and brokerage, in rupees.
    pub charges: Decimal,
    /// The result after costs, in rupees.
    pub net: Decimal,
    /// When it was over. Nothing may learn from it before then.
    pub closed_at: IstDateTime,
}

/// What to do with an open trade. There is no way to say "add", "reverse" or
/// "move the stop away".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// Leave it alone.
    Hold,
    /// Close it.
    Leave,
    /// Bring its stop nearer to the price.
    Tighten,
}

/// An open trade: from FlintTrade to the model that looks after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    /// The [`id`] of the decision that opened it.
    pub decision: String,
    /// What is held.
    pub symbol: String,
    /// Buy for a long trade, sell for a short one.
    pub side: Side,
    /// The price it entered at.
    pub entry: Decimal,
    /// Its stop now.
    pub stop: Decimal,
    /// The last price.
    pub price: Decimal,
    /// The price step.
    pub tick: Decimal,
    /// When it was opened.
    pub opened_at: IstDateTime,
    /// When the last price was known.
    pub known_at: IstDateTime,
    /// Whether a model has changed it before. It may do so once.
    pub changed: bool,
}

/// Why an open trade was left as it was, whatever the model said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    /// The price is at or past the stop, which is closing the trade already,
    /// or a figure makes no sense.
    AtStop,
    /// A model has changed it once.
    AlreadyChanged,
    /// There is no forecast for this symbol and day.
    NoForecast,
    /// The model gave no answer, or gave it too late.
    NoAnswer,
    /// The answer was about something else.
    BadAnswer,
    /// No price step lies between the stop and the price.
    NoRoom,
}

/// What happens to an open trade: from the gate to the limits. Its stop is
/// never further from the price than it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// The model's exact version.
    pub version: String,
    /// The [`id`] of the open trade.
    pub held: String,
    /// The [`id`] of the forecast it used.
    pub forecast: Option<String>,
    /// When it was made.
    pub at: IstDateTime,
    /// What to do.
    pub act: Act,
    /// The stop from now on, which stays until the trade is closed.
    pub stop: Decimal,
    /// Why the trade was kept as it was without the model's say.
    pub kept: Option<Keep>,
}
