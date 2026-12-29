//! What happens to a candidate when a model is slow, missing or broken: it is
//! skipped. Positions already open keep their stops, which no model's answer
//! can hold up.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;

use crate::forms::{Brief, Candidate, Decision, Forecast, Pause, Skip, id};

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
    let forecast = forecast.filter(|forecast| {
        forecast.symbol == candidate.symbol
            && forecast.day == now.date()
            && forecast.known_at <= now
    });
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
