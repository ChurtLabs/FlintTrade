//! What the agent asks its AI model each time it looks at the market, and
//! how the answer is read.
//!
//! One question holds every share the agent may act on: its price, its day
//! and a few common measures of its five-minute candles, worked out here.
//! The model answers buy, sell or hold for each, or rise, fall or hold for an
//! index whose options it trades, with its reason. It has no
//! tools, and its answer can't change a limit: what is done with it is
//! decided in [`super::work`].

use std::collections::BTreeMap;
use std::fmt::Write as _;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::indicators::{average, momentum, trend, volume};
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::candles_of;
use flinttrade_strategy::file::CandleSize;
use flinttrade_strategy::orders::Candle;
use flinttrade_studio::api::{ChatMessage, ChatRequest, Role};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::plan::{Plan, Trades};
use super::work::Held;

/// The longest reason kept.
const LONGEST_REASON: usize = 300;
/// The size of the candles the measures are of.
const MINUTES: u16 = 5;

const RULES: &str = "You trade Indian shares within the day, on a practice account. For each \
share below, answer BUY, SELL or HOLD and give one short, concrete reason taken from the figures \
you were given. Where a position is open, the opposite answer closes it. Hold when nothing \
stands out: most minutes need no trade. Never trade to win back a loss. Stops, targets and sizes \
are set by the person and handled for you.";

const INDEX_RULES: &str = "You trade options on Indian share indices within the day, on a practice \
account. For each index below, answer RISE, FALL or HOLD and give one short, concrete reason taken \
from the figures you were given. RISE buys one lot of a call option, FALL buys one lot of a put \
option, both with the strike nearest to the index. Where a position is open, the opposite answer \
closes it. An option loses worth while the index stands still, so answer RISE or FALL only when a \
clear move is likely soon, and HOLD otherwise: most minutes need no trade. Never trade to win back \
a loss. Stops, targets and sizes are set by the person and handled for you.";

/// What the model chose for one share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// It expects the price to rise.
    Buy,
    /// It expects the price to fall.
    Sell,
    Hold,
}

impl Act {
    const ALL: [Self; 3] = [Self::Buy, Self::Sell, Self::Hold];

    /// Its word in an answer about what is traded.
    pub const fn code(self, trades: Trades) -> &'static str {
        match (self, trades) {
            (Self::Buy, Trades::Shares) => "BUY",
            (Self::Sell, Trades::Shares) => "SELL",
            (Self::Buy, Trades::IndexOptions) => "RISE",
            (Self::Sell, Trades::IndexOptions) => "FALL",
            (Self::Hold, _) => "HOLD",
        }
    }
}

/// That, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub act: Act,
    pub reason: String,
}

/// The measures of a share's candles. One is missing while there are too few
/// candles for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Figures {
    /// The last candle's close, and when that candle ended.
    pub last: Decimal,
    pub until: Option<IstDateTime>,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub volume: Decimal,
    pub previous_close: Option<Decimal>,
    pub rsi: Option<f64>,
    /// The fast average is above the slow one.
    pub averages_up: Option<bool>,
    pub macd_up: Option<bool>,
    pub supertrend_up: Option<bool>,
    pub vwap: Option<f64>,
    /// The last closes, the oldest first.
    pub closes: Vec<Decimal>,
}

/// One share as the agent sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub symbol: String,
    pub last: Decimal,
    pub figures: Figures,
    pub held: Option<Held>,
    /// The option held on an index, and its price.
    pub option: Option<(String, Option<Decimal>)>,
    pub entries_left: u64,
}

fn float(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}

fn last(values: Option<&Vec<f64>>) -> Option<f64> {
    values?.last().copied().filter(|value| value.is_finite())
}

/// The measures of one-minute `candles`, the oldest first, for the day of
/// `now`; `None` before its first candle.
pub fn figures(candles: &[Candle], exchange: Exchange, now: IstDateTime) -> Option<Figures> {
    let today = candles.partition_point(|candle| candle.open_time.date() < now.date());
    let (before, day) = candles.split_at(today);
    let first = day.first()?;
    let size = CandleSize::Minutes(MINUTES);
    let larger = candles_of(size, exchange, candles);
    let column = |pick: fn(&Candle) -> Decimal, of: &[Candle]| -> Vec<f64> {
        of.iter().map(|candle| float(pick(candle))).collect()
    };
    let high = column(|candle| candle.high, &larger);
    let low = column(|candle| candle.low, &larger);
    let close = column(|candle| candle.close, &larger);
    let fast = last(average::ema(&close, 20).ok().as_ref());
    let slow = last(average::ema(&close, 50).ok().as_ref());
    let macd = momentum::macd(&close, 12, 26, 9).ok();
    let trend = trend::supertrend(&high, &low, &close, 10, 3.0).ok();
    let vwap = volume::vwap(
        &column(|candle| candle.high, day),
        &column(|candle| candle.low, day),
        &column(|candle| candle.close, day),
        &column(|candle| candle.volume, day),
    );
    let closes = larger.len().saturating_sub(6);
    Some(Figures {
        last: day.last()?.close,
        until: day.last().map(|candle| candle.close_time),
        open: first.open,
        high: day.iter().map(|candle| candle.high).max()?,
        low: day.iter().map(|candle| candle.low).min()?,
        volume: day.iter().map(|candle| candle.volume).sum(),
        previous_close: before.last().map(|candle| candle.close),
        rsi: last(momentum::rsi(&close, 14).ok().as_ref()),
        averages_up: fast.zip(slow).map(|(fast, slow)| fast > slow),
        macd_up: last(macd.as_ref().map(|(_, _, histogram)| histogram)).map(|bar| bar > 0.0),
        supertrend_up: trend.and_then(|(line, up)| {
            last(Some(&line))?;
            up.last().copied()
        }),
        vwap: last(vwap.ok().as_ref()),
        closes: larger[closes..].iter().map(|candle| candle.close).collect(),
    })
}

fn way(up: bool) -> &'static str {
    if up { "up" } else { "down" }
}

/// One share's lines of the question.
fn about(seen: &Seen) -> String {
    let Seen {
        symbol,
        last,
        figures,
        ..
    } = seen;
    let named = field(symbol);
    let mut text = symbol.clone();
    if named != *symbol {
        let _ = write!(text, " ({named} in your answer)");
    }
    let _ = write!(text, ": last price {last}");
    if let Some(before) = figures.previous_close.filter(|price| !price.is_zero()) {
        let change = (*last - before) / before * Decimal::ONE_HUNDRED;
        let _ = write!(text, ", {change:+.2}% from the previous close of {before}");
    }
    let _ = write!(
        text,
        "\n  Today: open {}, high {}, low {}",
        figures.open, figures.high, figures.low,
    );
    // An index has none.
    if !figures.volume.is_zero() {
        let _ = write!(text, ", volume {}", figures.volume.normalize());
    }
    let mut measures = Vec::new();
    if let Some(vwap) = figures.vwap {
        measures.push(format!("VWAP {vwap:.2}"));
    }
    if let Some(rsi) = figures.rsi {
        measures.push(format!("RSI(14) {rsi:.0}"));
    }
    if let Some(up) = figures.averages_up {
        let side = if up { "above" } else { "below" };
        measures.push(format!("EMA(20) {side} EMA(50)"));
    }
    if let Some(up) = figures.macd_up {
        measures.push(format!("MACD momentum {}", way(up)));
    }
    if let Some(up) = figures.supertrend_up {
        measures.push(format!("Supertrend {}", way(up)));
    }
    if !measures.is_empty() {
        let _ = write!(text, "\n  Five-minute candles: {}", measures.join(", "));
    }
    if !figures.closes.is_empty() {
        let closes: Vec<_> = figures.closes.iter().map(ToString::to_string).collect();
        let _ = write!(text, "\n  Last five-minute closes: {}", closes.join(", "));
    }
    match &seen.held {
        Some(held) if seen.option.is_some() => {
            let (option, price) = seen.option.clone().unwrap_or_default();
            let price = price.map_or_else(String::new, |price| format!(", now {price}"));
            let _ = write!(
                text,
                "\n  Open position: one lot of the {} option {option}, bought at {}{price}, \
                 stop-loss {}, target {}",
                if held.rises { "call" } else { "put" },
                held.entry,
                held.stop.normalize(),
                held.target.normalize()
            );
        }
        Some(held) => {
            let _ = write!(
                text,
                "\n  Open position: {} {} at {}, stop-loss {}, target {}",
                if held.long { "bought" } else { "sold short" },
                held.units,
                held.entry,
                held.stop,
                held.target
            );
        }
        None => {
            let _ = write!(
                text,
                "\n  No position. Entries left today: {}",
                seen.entries_left
            );
        }
    }
    text
}

/// `symbol` as it stands in the answer: some providers take only these
/// characters in a name.
fn field(symbol: &str) -> String {
    let plain = |c: char| {
        if c.is_ascii_alphanumeric() || "_.-".contains(c) {
            c
        } else {
            '_'
        }
    };
    symbol.chars().map(plain).collect()
}

/// The question for the model named in `plan`. `notes` are what the person
/// asked their AIs to remember.
pub fn ask(
    plan: &Plan,
    day_pnl: Decimal,
    seen: &[Seen],
    notes: &[String],
    now: IstDateTime,
) -> ChatRequest {
    let time = now.time();
    let mut text = format!(
        "It is {:02}:{:02} in India. Closed trades today: ₹{day_pnl}, of a loss limit of ₹{}.\n",
        time.hour(),
        time.minute(),
        plan.day_loss().normalize()
    );
    if !plan.entry_rationale.is_empty() {
        let _ = writeln!(text, "The person's plan: {}", plan.entry_rationale);
    }
    if !notes.is_empty() {
        text.push_str("What the person asked you to remember:\n");
        for note in notes {
            let _ = writeln!(text, "- {note}");
        }
    }
    for one in seen {
        let _ = write!(text, "\n{}\n", about(one));
    }
    let names: Vec<String> = seen.iter().map(|one| field(&one.symbol)).collect();
    let answer = json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": Act::ALL.map(|act| act.code(plan.trades))},
            "reason": {"type": "string", "maxLength": LONGEST_REASON},
        },
        "required": ["action", "reason"],
        "additionalProperties": false,
    });
    let answers: Map<_, _> = names
        .iter()
        .map(|name| (name.clone(), answer.clone()))
        .collect();
    let schema = json!({
        "type": "object",
        "properties": answers,
        "required": names,
        "additionalProperties": false,
    });
    let message = |role, content| ChatMessage { role, content };
    let messages = vec![
        message(
            Role::System,
            match plan.trades {
                Trades::Shares => RULES,
                Trades::IndexOptions => INDEX_RULES,
            }
            .to_owned(),
        ),
        message(Role::User, text),
    ];
    ChatRequest {
        max_tokens: Some(plan.output_limit(seen.len())),
        ..ChatRequest::strict_json(plan.model.clone(), messages, "choices", schema, 0)
    }
}

/// What the model chose for each of `symbols`; `None` when the answer is not
/// one to the question. A share it left out is held.
pub fn read(answer: &str, trades: Trades, symbols: &[String]) -> Option<BTreeMap<String, Choice>> {
    #[derive(Deserialize)]
    struct Said {
        action: String,
        #[serde(default)]
        reason: String,
    }
    // A model not held to the schema may put the JSON in a code block.
    let inner = answer.get(answer.find('{')?..=answer.rfind('}')?)?;
    let said: BTreeMap<String, Value> = serde_json::from_str(inner).ok()?;
    let mut choices = BTreeMap::new();
    for symbol in symbols {
        let choice = match said.get(symbol).or_else(|| said.get(&field(symbol))) {
            None => Choice {
                act: Act::Hold,
                reason: String::new(),
            },
            Some(one) => {
                let one: Said = serde_json::from_value(one.clone()).ok()?;
                Choice {
                    act: Act::ALL
                        .into_iter()
                        .find(|act| one.action.trim().eq_ignore_ascii_case(act.code(trades)))?,
                    reason: one_line(&one.reason),
                }
            }
        };
        choices.insert(symbol.clone(), choice);
    }
    let fields: Vec<_> = symbols.iter().map(|symbol| field(symbol)).collect();
    let known = |name| symbols.contains(name) || fields.contains(name);
    said.keys().any(known).then_some(choices)
}

/// `text` on one line, cut to [`LONGEST_REASON`].
fn one_line(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    let line = words.join(" ");
    line.chars()
        .filter(|c| !c.is_control())
        .take(LONGEST_REASON)
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn at(minutes: i64) -> IstDateTime {
        IstDateTime::new(
            date!(2026 - 12 - 18),
            time!(9:20) + time::Duration::minutes(minutes),
        )
    }

    fn rising(minutes: i64) -> Vec<Candle> {
        (0..minutes)
            .map(|minute| Candle {
                open_time: at(minute),
                close_time: at(minute + 1),
                open: Decimal::from(100 + minute),
                high: Decimal::from(102 + minute),
                low: Decimal::from(99 + minute),
                close: Decimal::from(101 + minute),
                volume: Decimal::from(10),
            })
            .collect()
    }

    fn plan() -> Plan {
        Plan::read(&json!({"symbols": ["ITC"], "entry_rationale": "Only with the trend."}))
            .expect("plan")
    }

    #[test]
    fn a_rising_day_reads_as_rising() {
        let seen = figures(&rising(300), Exchange::Nse, at(300)).expect("figures");
        assert_eq!(seen.open, Decimal::from(100));
        assert_eq!(seen.high, Decimal::from(401));
        assert_eq!(seen.volume, Decimal::from(3_000));
        assert_eq!(seen.averages_up, Some(true));
        assert_eq!(seen.supertrend_up, Some(true));
        assert!(seen.rsi.is_some_and(|rsi| rsi > 90.0), "{seen:?}");
        assert!(seen.vwap.is_some_and(|vwap| vwap < 400.0));
        assert_eq!(seen.closes.len(), 6);
        assert_eq!(seen.previous_close, None);
    }

    #[test]
    fn a_measure_with_too_few_candles_is_left_out() {
        let seen = figures(&rising(5), Exchange::Nse, at(5)).expect("figures");
        assert_eq!((seen.rsi, seen.averages_up), (None, None));
        assert!(figures(&[], Exchange::Nse, at(5)).is_none());
    }

    #[test]
    fn the_question_names_each_share_and_its_position() {
        let seen = Seen {
            symbol: "ITC".to_owned(),
            last: Decimal::from(105),
            figures: Figures {
                previous_close: Some(Decimal::from(100)),
                ..Figures::default()
            },
            held: Some(Held::new((true, true), 5, Decimal::from(104), &plan())),
            option: None,
            entries_left: 2,
        };
        let asked = ask(&plan(), Decimal::ZERO, &[seen], &[], at(10));
        let text = &asked.messages[1].content;
        for part in [
            "ITC: last price 105, +5.00% from the previous close of 100",
            "Open position: bought 5 at 104, stop-loss 101.92, target 108.16",
            "The person's plan: Only with the trend.",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!asked.stream);
    }

    #[test]
    fn about_an_index_it_asks_for_a_direction() {
        let plan = Plan::read(&json!({"trades": "index_options", "symbols": ["NIFTY"]}));
        let plan = plan.expect("plan");
        let seen = Seen {
            symbol: "NIFTY".to_owned(),
            last: Decimal::from(25_960),
            figures: Figures::default(),
            held: Some(Held::new((true, false), 65, Decimal::from(100), &plan)),
            option: Some(("NIFTY22DEC2625950PE".to_owned(), Some(Decimal::from(101)))),
            entries_left: 2,
        };
        let asked = ask(
            &plan,
            Decimal::ZERO,
            &[seen],
            &["No trade in the first hour.".to_owned()],
            at(10),
        );
        let text = &asked.messages[1].content;
        assert!(text.contains("remember:\n- No trade in the first hour.\n"));
        let position = "one lot of the put option NIFTY22DEC2625950PE, bought at 100, now 101, \
                        stop-loss 98, target 104";
        assert!(text.contains(position), "{text}");
        assert!(!text.contains("volume"), "{text}");
        let schema = serde_json::to_string(&asked).expect("json");
        assert!(schema.contains(r#"["RISE","FALL","HOLD"]"#), "{schema}");

        let names = ["NIFTY".to_owned()];
        let read = |action: &str| {
            let answer = json!({"NIFTY": {"action": action, "reason": ""}}).to_string();
            super::read(&answer, Trades::IndexOptions, &names)
        };
        assert_eq!(read("fall").expect("read")["NIFTY"].act, Act::Sell);
        assert_eq!(read("BUY"), None, "not an answer to this question");
    }

    #[test]
    fn only_an_answer_to_the_question_is_taken() {
        let names = ["ITC".to_owned(), "TCS".to_owned()];
        let read = |text: &str| super::read(text, Trades::Shares, &names);
        let said =
            read("```json\n{\"ITC\": {\"action\": \"buy\", \"reason\": \"Above\\nVWAP.\"}}\n```")
                .expect("read");
        assert_eq!(said["ITC"].act, Act::Buy);
        assert_eq!(said["ITC"].reason, "Above VWAP.");
        assert_eq!(said["TCS"].act, Act::Hold, "left out");
        assert_eq!(read("BUY"), None);
        let named = ["M&M".to_owned()];
        let said =
            super::read("{\"M_M\": {\"action\": \"SELL\"}}", Trades::Shares, &named).expect("read");
        assert_eq!(said["M&M"].act, Act::Sell, "as the question names it");
        assert_eq!(read("{}"), None);
        assert_eq!(read("{\"OTHER\": {\"action\": \"BUY\"}}"), None);
        assert_eq!(read("{\"ITC\": {\"action\": \"SHORT\"}}"), None);
    }
}
