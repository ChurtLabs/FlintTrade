//! What happens to a candidate when a model is slow, missing or broken: it is
//! skipped. A trade already open is kept with its stop, which no model's answer
//! can hold up or move away.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;

use crate::forms::{Act, Brief, Candidate, Decision, Forecast, Held, Keep, Pause, Skip, Step, id};
use crate::keep::{beyond, nearer};

/// What the reader has said about the day.
#[derive(Debug, Clone, Copy)]
pub enum Reading<'a> {
    /// No reader is switched on: the event calendar does the pausing.
    Calendar(&'a [Pause]),
    /// A reader is switched on. `None` means its brief has not come, and then
    /// there are no new trades.
    Reader(Option<&'a Brief>),
}

/// A chooser's answer about one candidate.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// The [`id`] of the candidate it is about.
    pub candidate: String,
    /// The odds the trade makes money after costs.
    pub odds: f64,
    /// Whether it expects the trade to pay for its costs and its risk.
    pub take: bool,
    /// When the answer came.
    pub at: IstDateTime,
}

/// Puts a candidate through everything that can skip it, and answers with the
/// decision to log. `version` names the chooser, and an answer after
/// `deadline` is no answer.
#[must_use]
pub fn decide(
    version: &str,
    candidate: &Candidate,
    forecast: Option<&Forecast>,
    reading: Reading<'_>,
    choice: Option<&Choice>,
    now: IstDateTime,
    deadline: IstDateTime,
) -> Decision {
    let name = id(candidate);
    let forecast = forecast.filter(|forecast| current(forecast, &candidate.symbol, now));
    let brief = match reading {
        Reading::Calendar(_) | Reading::Reader(None) => None,
        Reading::Reader(Some(brief)) => {
            Some(brief).filter(|brief| brief.day == now.date() && brief.known_at <= now)
        }
    };
    let pauses = match reading {
        Reading::Calendar(pauses) => pauses,
        Reading::Reader(_) => brief.map_or(&[][..], |brief| &brief.pauses),
    };
    let paused = pauses.iter().any(|pause| {
        pause.from <= now
            && now < pause.until
            && (pause.symbols.is_empty() || pause.symbols.contains(&candidate.symbol))
    });
    let skip = if !good_stop(candidate) {
        Some(Skip::NoStop)
    } else if matches!(reading, Reading::Reader(_)) && brief.is_none() {
        Some(Skip::NoBrief)
    } else if brief.is_some_and(|brief| !brief.playbooks.contains(&candidate.playbook)) {
        Some(Skip::PlaybookOff)
    } else if paused {
        Some(Skip::Paused)
    } else if forecast.is_none() {
        Some(Skip::NoForecast)
    } else {
        match choice {
            None => Some(Skip::NoAnswer),
            Some(choice) if choice.at > deadline || now > deadline => Some(Skip::NoAnswer),
            Some(choice) if choice.candidate != name || !(0.0..=1.0).contains(&choice.odds) => {
                Some(Skip::BadAnswer)
            }
            Some(choice) if !choice.take => Some(Skip::NotWorthIt),
            Some(_) => None,
        }
    };
    Decision {
        version: version.to_owned(),
        odds: choice
            .filter(|choice| choice.candidate == name && (0.0..=1.0).contains(&choice.odds))
            .map(|choice| choice.odds),
        candidate: name,
        forecast: forecast.map(id),
        brief: brief.map(id),
        at: now,
        skip,
    }
}

/// A model's answer about one open trade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Care {
    /// The [`id`] of the open trade it is about.
    pub held: String,
    /// What it would do.
    pub act: Act,
    /// When the answer came.
    pub at: IstDateTime,
}

/// Puts an answer about an open trade through everything that can stop it,
/// and answers with the step to log. Anything late, missing or odd leaves the
/// trade and its stop as they were. `version` names the model, and an answer
/// after `deadline` is no answer.
#[must_use]
pub fn mind(
    version: &str,
    held: &Held,
    forecast: Option<&Forecast>,
    answer: Option<&Care>,
    now: IstDateTime,
    deadline: IstDateTime,
) -> Step {
    let name = id(held);
    let forecast = forecast.filter(|forecast| current(forecast, &held.symbol, now));
    let sound = held.stop > Decimal::ZERO
        && held.known_at <= now
        && beyond(held.side, held.price, held.stop);
    let checked = if !sound {
        Err(Keep::AtStop)
    } else if held.changed {
        Err(Keep::AlreadyChanged)
    } else if forecast.is_none() {
        Err(Keep::NoForecast)
    } else {
        match answer {
            None => Err(Keep::NoAnswer),
            Some(answer) if answer.at > deadline || now > deadline => Err(Keep::NoAnswer),
            Some(answer) if answer.held != name => Err(Keep::BadAnswer),
            Some(answer) if answer.act == Act::Tighten => {
                nearer(held.side, held.price, held.stop, held.tick)
                    .map(|stop| (Act::Tighten, stop))
                    .ok_or(Keep::NoRoom)
            }
            Some(answer) => Ok((answer.act, held.stop)),
        }
    };
    let (act, stop) = checked.unwrap_or((Act::Hold, held.stop));
    Step {
        version: version.to_owned(),
        held: name,
        forecast: forecast.map(id),
        at: now,
        act,
        stop,
        kept: checked.err(),
    }
}

fn current(forecast: &Forecast, symbol: &str, now: IstDateTime) -> bool {
    forecast.symbol == symbol && forecast.day == now.date() && forecast.known_at <= now
}

fn good_stop(candidate: &Candidate) -> bool {
    candidate.entry > Decimal::ZERO
        && candidate.stop.is_some_and(|stop| {
            stop > Decimal::ZERO
                && match candidate.side {
                    Side::Buy => stop < candidate.entry,
                    Side::Sell => stop > candidate.entry,
                }
        })
}
