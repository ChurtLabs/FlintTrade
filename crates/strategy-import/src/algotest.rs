//! Reads AlgoTest's strategies.
//!
//! The form is the one AlgoTest publishes for its Signals API: an index or a
//! share (`Ticker`) and its `Legs`, each with a `PositionConfig`. It does not
//! say when to enter, since there a signal does, so [`convert`] asks for that.

use flinttrade_strategy::file::{Action, CompareOp, Expiry, Level, Protection, Right, Side};
use serde_json::{Map, Value};

use crate::Import;
use crate::legs::{Leg, Read, Writer, nothing, word};
use crate::pine::value::{clock, compare, name, num};

const NO_ENTRY: &str = "the file does not say when to enter, as a signal does that at AlgoTest; write the time or the question here, and then take this line away";

/// The part of a file that holds the strategy.
fn strategy(value: &Value) -> Option<&Map<String, Value>> {
    let own = value.as_object()?;
    let own = match own.get("strategy") {
        Some(inner) => inner.as_object()?,
        None => own,
    };
    let legs = own.get("Legs")?.as_array()?;
    let is_leg = |leg: &Value| leg.get("PositionConfig").is_some_and(Value::is_object);
    legs.iter().all(is_leg).then_some(own)
}

/// Whether this is such a file.
pub fn is_own(value: &Value) -> bool {
    strategy(value).is_some()
}

/// Converts an AlgoTest strategy, as JSON.
///
/// The answer always has a report, with a line for each leg. The strategy,
/// when there is one, always passes
/// [`StrategyFile::check`](flinttrade_strategy::StrategyFile::check).
#[must_use]
pub fn convert(source: &str) -> Import {
    let value: Option<Value> = serde_json::from_str(source).ok();
    let Some((value, own)) = value
        .as_ref()
        .and_then(|value| Some((value, strategy(value)?)))
    else {
        return nothing(
            "This is not an AlgoTest strategy that can be read.",
            Vec::new(),
        );
    };
    let mut writer = Writer::new(word(own, "Name").unwrap_or("AlgoTest strategy"));
    if let Some(ticker) = word(own, "Ticker") {
        writer.notes.push(format!(
            "It trades options on {ticker}: pick that instrument when you test or start it."
        ));
    }
    let at = writer.line("when to enter");
    let step = writer.refused(at, NO_ENTRY);
    writer.enter.push(step);
    writer.unknown("", own, &["Ticker", "Legs", "Name"]);
    let legs = own.get("Legs").and_then(Value::as_array);
    for leg in legs.into_iter().flatten() {
        let Some(config) = leg.get("PositionConfig").and_then(Value::as_object) else {
            continue;
        };
        let text = |key: &str| config.get(key).and_then(Value::as_str).map(last);
        let at = writer.line(
            &[
                "PositionType",
                "InstrumentKind",
                "ExpiryKind",
                "StrikeParameter",
            ]
            .iter()
            .filter_map(|key| text(key))
            .collect::<Vec<_>>()
            .join(" "),
        );
        let step = match read_leg(config) {
            Ok(leg) => writer.leg(leg),
            Err(reason) => writer.refused(at, &reason),
        };
        writer.enter.push(step);
        writer.unknown("leg: ", config, READ);
        if let Some(how) = leg.get("ExecutionConfig").and_then(Value::as_object) {
            match how.get("ProductType").and_then(Value::as_str).map(last) {
                None | Some("NRML") => {}
                Some(_) => {
                    let at = writer.line("leg: ProductType");
                    writer.changed(at, "FlintTrade keeps its options as NRML");
                }
            }
            writer.unknown("leg: ", how, &["ProductType"]);
        }
    }
    let exit = value.get("exit_time").and_then(Value::as_str);
    match exit {
        Some(time) => {
            let at = writer.line(&format!("exit_time: {time}"));
            let of_day = time.rsplit('T').next().unwrap_or(time);
            match time_of_day(of_day).and_then(clock) {
                Some(time) => {
                    writer.changed(at, "it names one day; here it is this time on every day");
                    writer.hold.push(
                        Action::If {
                            when: compare(CompareOp::AtLeast, name("close_time"), time),
                            then: vec![Action::Close { id: None, part: None }.into()],
                            otherwise_if: Vec::new(),
                            otherwise: Vec::new(),
                        }
                        .into(),
                    );
                }
                None => {
                    let step = writer.refused(at, "it is not a time of day");
                    writer.hold.push(step);
                }
            }
        }
        None => writer.notes.push(
            "The file has no time to get out. What its stops and targets leave open is closed when it expires."
                .to_owned(),
        ),
    }
    writer.finish()
}

/// `PositionType.Sell` is `Sell`.
fn last(text: &str) -> &str {
    text.rsplit('.').next().unwrap_or(text)
}

/// `15:15` in minutes.
fn time_of_day(text: &str) -> Option<u16> {
    let mut parts = text.split(':');
    let hour: u16 = parts.next()?.parse().ok()?;
    let minute: u16 = parts.next()?.parse().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

/// What [`read_leg`] looks at.
const READ: &[&str] = &[
    "PositionType",
    "InstrumentKind",
    "ExpiryKind",
    "EntryType",
    "StrikeParameter",
    "Lots",
    "LegStopLoss",
    "LegTarget",
    "LegTrailSL",
];

fn read_leg(config: &Map<String, Value>) -> Read<Leg> {
    let text = |key: &str| {
        config
            .get(key)
            .and_then(Value::as_str)
            .map(last)
            .ok_or_else(|| format!("it has no {key}"))
    };
    let side = match text("PositionType")? {
        "Buy" => Side::Buy,
        "Sell" => Side::Sell,
        other => return Err(format!("its PositionType is {other}")),
    };
    let right = match text("InstrumentKind")? {
        "CE" => Right::Call,
        "PE" => Right::Put,
        "FUT" => {
            return Err("it trades a future, and a strategy here trades options or its own instrument, not both".to_owned());
        }
        other => return Err(format!("its InstrumentKind is {other}")),
    };
    let expiry = match text("ExpiryKind")? {
        "Weekly" => Expiry::Week,
        "NextWeekly" => Expiry::NextWeek,
        "Monthly" => Expiry::Month,
        other => {
            return Err(format!(
                "its expiry is {other}; here it is this week's or next week's, or this month's or next month's"
            ));
        }
    };
    if text("EntryType")? != "EntryByStrikeType" {
        return Err("its strike is not counted from the price; here a strike is so many from the one at the money".to_owned());
    }
    let strike = text("StrikeParameter")?;
    let strikes = match strike.split_at_checked(3) {
        Some(("ATM", "")) => Some(0),
        Some(("OTM", count)) => count.parse().ok(),
        Some(("ITM", count)) => count.parse().ok().map(|count: i32| -count),
        _ => None,
    };
    let strikes = strikes
        .filter(|strikes| (-50..=50).contains(strikes))
        .ok_or_else(|| format!("its strike is {strike}"))?;
    let lots = config.get("Lots").and_then(Value::as_f64);
    let lots = lots
        .filter(|lots| *lots >= 1.0 && lots.fract() == 0.0)
        .ok_or("it does not say how many lots")?;
    if level(config, "LegTrailSL")?.is_some() {
        return Err("its stop follows the price in steps, which isn't read yet".to_owned());
    }
    Ok(Leg {
        right,
        strikes,
        expiry,
        side,
        lots,
        protection: Protection {
            stop: level(config, "LegStopLoss")?,
            target: level(config, "LegTarget")?,
            trail: None,
        },
    })
}

/// How far a stop or a target is from the option's own price.
fn level(config: &Map<String, Value>, key: &str) -> Read<Option<Level>> {
    let Some(own) = config.get(key).and_then(Value::as_object) else {
        return Ok(None);
    };
    let kind = own.get("Type").and_then(Value::as_str).map_or("None", last);
    if kind == "None" {
        return Ok(None);
    }
    if key == "LegTrailSL" {
        return Ok(Some(Level::Points(num(0.0))));
    }
    let value = own.get("Value").and_then(Value::as_f64);
    let value = value
        .filter(|value| *value > 0.0)
        .ok_or_else(|| format!("its {key} has no number"))?;
    match kind {
        "Points" => Ok(Some(Level::Points(num(value)))),
        "Percentage" => Ok(Some(Level::Percent(num(value)))),
        "UnderlyingPoints" | "UnderlyingPercentage" => Err(format!(
            "its {key} is on the index's price; here an option's stop and target are on its own price"
        )),
        other => Err(format!("its {key} is {other}")),
    }
}
